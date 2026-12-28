//! Coalesced PnP device change notifications through `CM_Register_Notification`.
//!
//! The Windows callback only marks a shared signal; it never queries devices or
//! unregisters the notification. A short debounce thread turns a burst of
//! arrival and removal notifications into one signal, and `Drop` unregisters on
//! the owning thread without holding the callback's lock. There is no periodic
//! query: the debounce timer runs only when a notification arrives.

use std::ffi::c_void;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_NOTIFY_ACTION, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER,
    CM_NOTIFY_FILTER_FLAG_ALL_DEVICE_INSTANCES, CM_NOTIFY_FILTER_TYPE_DEVICEINSTANCE,
    CM_Register_Notification, CM_Unregister_Notification, CR_SUCCESS, HCMNOTIFICATION,
};

/// Quiet time after the last notification before one signal is delivered.
const QUIET: Duration = Duration::from_millis(150);

/// Longest time a continuous stream of notifications is held before one signal.
const MAX_WAIT: Duration = Duration::from_secs(1);

#[derive(Default)]
struct State {
    pending: bool,
    ready: bool,
    stopped: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    quiet: Duration,
    max_wait: Duration,
}

impl Shared {
    fn new(quiet: Duration, max_wait: Duration) -> Self {
        Self {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
            quiet,
            max_wait,
        }
    }

    /// Called by the Windows notification callback. It only signals.
    fn notify(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.pending = true;
        self.wake.notify_all();
    }

    fn stop(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.stopped = true;
        self.wake.notify_all();
    }
}

fn debounce(shared: Arc<Shared>) {
    let mut state = shared
        .state
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    loop {
        while !state.pending && !state.stopped {
            state = shared
                .wake
                .wait(state)
                .unwrap_or_else(|error| error.into_inner());
        }
        if state.stopped {
            return;
        }
        state.pending = false;
        let overall = Instant::now() + shared.max_wait;
        let mut quiet = Instant::now() + shared.quiet;
        loop {
            let now = Instant::now();
            let wake_at = quiet.min(overall);
            if now >= wake_at {
                break;
            }
            let (next, _) = shared
                .wake
                .wait_timeout(state, wake_at - now)
                .unwrap_or_else(|error| error.into_inner());
            state = next;
            if state.stopped {
                return;
            }
            if state.pending {
                state.pending = false;
                quiet = Instant::now() + shared.quiet;
            }
        }
        state.pending = false;
        state.ready = true;
        shared.wake.notify_all();
    }
}

/// A subscription to device arrival and removal notifications.
///
/// Callback work is limited to setting a flag and waking a condition variable.
/// Consecutive notifications are merged until the burst goes quiet, and a
/// pending signal stays one until [`DeviceWatch::changed`],
/// [`DeviceWatch::changed_timeout`], or [`DeviceWatch::try_changed`] consumes
/// it. Dropping the watch unregisters the notification; drop it from the owning
/// thread, never from inside a Windows notification callback.
pub struct DeviceWatch {
    handle: HCMNOTIFICATION,
    context: *const Shared,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

/// Ends a [`DeviceWatch`]'s wait from another thread without waiting for it.
#[derive(Clone)]
pub struct DeviceWatchStop(Arc<Shared>);

impl DeviceWatchStop {
    pub fn stop(&self) {
        self.0.stop();
    }
}

// SAFETY: the registration handle is only passed to CM_Unregister_Notification
// in Drop, and all shared state is synchronized.
unsafe impl Send for DeviceWatch {}
// SAFETY: shared state is behind a Mutex and Condvar; the handle is immutable.
unsafe impl Sync for DeviceWatch {}

impl DeviceWatch {
    /// Registers for every present device instance's change notifications.
    pub fn subscribe() -> Option<Self> {
        Self::with_timing(QUIET, MAX_WAIT)
    }

    fn with_timing(quiet: Duration, max_wait: Duration) -> Option<Self> {
        let shared = Arc::new(Shared::new(quiet, max_wait));
        let raw = Arc::into_raw(shared.clone());
        let filter = CM_NOTIFY_FILTER {
            cbSize: std::mem::size_of::<CM_NOTIFY_FILTER>() as u32,
            Flags: CM_NOTIFY_FILTER_FLAG_ALL_DEVICE_INSTANCES,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINSTANCE,
            ..Default::default()
        };
        let mut handle = HCMNOTIFICATION::default();
        let result = unsafe {
            CM_Register_Notification(&filter, Some(raw.cast()), Some(on_change), &mut handle)
        };
        if result != CR_SUCCESS {
            // Reclaim the strong count handed to the registration.
            unsafe { drop(Arc::from_raw(raw)) };
            return None;
        }
        let thread_shared = shared.clone();
        let thread = match thread::Builder::new()
            .name("goodgood-device-watch".into())
            .spawn(move || debounce(thread_shared))
        {
            Ok(thread) => thread,
            Err(_) => {
                // Unregister before releasing the context pointer.
                unsafe {
                    let _ = CM_Unregister_Notification(handle);
                    drop(Arc::from_raw(raw));
                }
                return None;
            }
        };
        Some(Self {
            handle,
            context: raw,
            shared,
            thread: Some(thread),
        })
    }

    /// A handle that makes [`DeviceWatch::changed`] return `false`.
    pub fn stopper(&self) -> DeviceWatchStop {
        DeviceWatchStop(self.shared.clone())
    }

    /// Blocks until a coalesced change is ready. Returns `false` after the
    /// watch has been stopped.
    pub fn changed(&self) -> bool {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        loop {
            if state.ready {
                state.ready = false;
                return true;
            }
            if state.stopped {
                return false;
            }
            state = self
                .shared
                .wake
                .wait(state)
                .unwrap_or_else(|error| error.into_inner());
        }
    }

    /// Waits at most `timeout` for a coalesced change.
    pub fn changed_timeout(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        loop {
            if state.ready {
                state.ready = false;
                return true;
            }
            if state.stopped {
                return false;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (next, result) = self
                .shared
                .wake
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|error| error.into_inner());
            state = next;
            if result.timed_out() {
                if state.ready {
                    state.ready = false;
                    return true;
                }
                return false;
            }
        }
    }

    /// Takes a ready coalesced change without blocking.
    pub fn try_changed(&self) -> bool {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if state.ready {
            state.ready = false;
            true
        } else {
            false
        }
    }
}

impl Drop for DeviceWatch {
    fn drop(&mut self) {
        // Unregister before releasing the context. Windows waits for a running
        // callback to return; Drop holds no lock the callback needs, and the
        // callback never calls CM_Unregister_Notification itself, so this
        // cannot deadlock.
        let result = unsafe { CM_Unregister_Notification(self.handle) };
        if result == CR_SUCCESS {
            // Callbacks have finished and the registration no longer uses the
            // context, so release the strong count handed to Windows.
            unsafe { drop(Arc::from_raw(self.context)) };
        }
        // On an unexpected failure Windows may still call the callback, so the
        // context's strong count is intentionally kept alive.
        self.shared.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

unsafe extern "system" fn on_change(
    _: HCMNOTIFICATION,
    context: *const c_void,
    _: CM_NOTIFY_ACTION,
    _: *const CM_NOTIFY_EVENT_DATA,
    _: u32,
) -> u32 {
    if let Some(shared) = unsafe { context.cast::<Shared>().as_ref() } {
        shared.notify();
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_ready(shared: &Shared, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = shared
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        loop {
            if state.ready {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (next, _) = shared
                .wake
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|error| error.into_inner());
            state = next;
        }
    }

    fn take_ready(shared: &Shared) -> bool {
        let mut state = shared
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let ready = state.ready;
        state.ready = false;
        ready
    }

    #[test]
    fn consecutive_notifications_are_coalesced_into_one_signal() {
        let shared = Arc::new(Shared::new(
            Duration::from_millis(40),
            Duration::from_millis(400),
        ));
        let thread_shared = shared.clone();
        let thread = thread::spawn(move || debounce(thread_shared));
        for _ in 0..8 {
            shared.notify();
        }
        assert!(wait_ready(&shared, Duration::from_secs(2)));
        assert!(take_ready(&shared));
        assert!(!take_ready(&shared));
        // A later notification still produces a new signal.
        let later_shared = shared.clone();
        let later = thread::spawn(move || later_shared.notify());
        later.join().unwrap();
        assert!(wait_ready(&shared, Duration::from_secs(2)));
        shared.stop();
        thread.join().unwrap();
    }

    #[test]
    fn a_stopped_watch_ends_a_blocked_wait() {
        let watch = DeviceWatch::subscribe().expect("device notification registration");
        let stop = watch.stopper();
        let waiter = thread::spawn(move || while watch.changed() {});
        stop.stop();
        waiter.join().unwrap();
    }

    #[test]
    fn a_watch_registers_and_drops_without_blocking() {
        let watch = DeviceWatch::subscribe().expect("device notification registration");
        drop(watch);
    }
}
