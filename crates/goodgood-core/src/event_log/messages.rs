//! Makes events' messages away from the interface's thread.
//!
//! A message needs its provider's own files, which any program may have
//! registered and which may not answer. A provider that takes too long is given
//! up: its events are shown by their values, and the others go on.

use super::Failure;
use super::detail::{Detail, Details, Key};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long a provider may take for one message.
const PATIENCE: Duration = Duration::from_secs(4);
/// Most abandoned threads left stuck in a provider call at once.
const MOST_STUCK: usize = 4;
/// Abandoned provider threads still stuck, shared by every page.
static STUCK: LazyLock<Arc<AtomicUsize>> = LazyLock::new(|| Arc::new(AtomicUsize::new(0)));

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// The message of an event in the list; `None` when it cannot be made.
    Text(Option<String>),
    /// The selected event in full.
    Full(Result<Detail, Failure>),
}

type Reply = Box<dyn Fn(Key, Answer) + Send + Sync>;
type Reader = Box<dyn Fn(&mut Details, &Key, bool, bool) -> Answer + Send + Sync>;

#[derive(Default)]
struct State {
    /// Which thread is the current one; an older one ends when it comes back.
    generation: u64,
    /// The selected event, answered before the list's.
    full: Option<Key>,
    /// What is on screen, the first to be answered last.
    texts: Vec<Key>,
    /// Incremented whenever `texts` replaces the screen's requests.
    screen: u64,
    /// The request being read, with the screen it came from.
    busy: Option<Busy>,
    given_up: HashSet<Arc<str>>,
    closed: bool,
    /// The thread failed to start; the next call tries once more.
    stopped: bool,
}

struct Busy {
    key: Key,
    full: bool,
    screen: u64,
    since: Instant,
    /// Set once this request's thread is counted among the stuck.
    counted: Arc<AtomicBool>,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    reply: Reply,
    read: Reader,
    stuck: Arc<AtomicUsize>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct Messages {
    shared: Arc<Shared>,
}

impl Messages {
    pub fn new(reply: impl Fn(Key, Answer) + Send + Sync + 'static) -> Self {
        Self::with(Box::new(reply), Box::new(read), STUCK.clone())
    }

    fn with(reply: Reply, read: Reader, stuck: Arc<AtomicUsize>) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            wake: Condvar::new(),
            reply,
            read,
            stuck,
        });
        if !start(&shared, 0) {
            shared.state().stopped = true;
        }
        Self { shared }
    }

    fn restart(&self) {
        let generation = {
            let mut state = self.shared.state();
            if !state.stopped {
                return;
            }
            state.stopped = false;
            state.generation
        };
        if !start(&self.shared, generation) {
            self.shared.state().stopped = true;
        }
    }

    /// Asks for the messages of what is on screen now; what was asked before
    /// and has not been answered is dropped.
    pub fn texts(&self, mut keys: Vec<Key>) {
        keys.reverse();
        {
            let mut state = self.shared.state();
            state.texts = keys;
            state.screen += 1;
        }
        self.restart();
        self.give_up(PATIENCE);
        self.shared.wake.notify_one();
    }

    /// Asks for one event in full.
    pub fn full(&self, key: Key) {
        self.shared.state().full = Some(key);
        self.restart();
        self.give_up(PATIENCE);
        self.shared.wake.notify_one();
    }

    /// Gives up a provider that has not answered for too long and goes on with
    /// a new thread. To be called now and then while an answer is awaited.
    pub fn check(&self) {
        self.restart();
        self.give_up(PATIENCE);
    }

    fn give_up(&self, patience: Duration) {
        let mut state = self.shared.state();
        let Some(busy) = state.busy.take() else {
            return;
        };
        if busy.since.elapsed() < patience {
            state.busy = Some(busy);
            return;
        }
        log::warn!("event provider gave no message in time; it is skipped");
        state.given_up.insert(busy.key.provider.clone());
        // Asked again, it is answered without the provider's text. A request
        // already on the new screen or dropped from it is not put back.
        if !busy.full && state.screen == busy.screen && !state.texts.contains(&busy.key) {
            state.texts.push(busy.key);
        } else if busy.full && state.full.is_none() {
            state.full = Some(busy.key);
        }
        count(&busy.counted, &self.shared.stuck);
        state.generation += 1;
        let generation = state.generation;
        drop(state);
        if !start(&self.shared, generation) {
            self.shared.state().stopped = true;
        }
    }
}

impl Drop for Messages {
    fn drop(&mut self) {
        let mut state = self.shared.state();
        state.closed = true;
        if let Some(busy) = &state.busy {
            count(&busy.counted, &self.shared.stuck);
        }
        drop(state);
        self.shared.wake.notify_all();
    }
}

fn count(counted: &AtomicBool, stuck: &AtomicUsize) {
    if !counted.swap(true, Ordering::Relaxed) {
        stuck.fetch_add(1, Ordering::Relaxed);
    }
}

fn read(details: &mut Details, key: &Key, full: bool, skip: bool) -> Answer {
    if full {
        Answer::Full(details.read(key, skip))
    } else if skip {
        Answer::Text(None)
    } else {
        Answer::Text(details.text(key).ok().flatten())
    }
}

fn start(shared: &Arc<Shared>, generation: u64) -> bool {
    let shared = shared.clone();
    let started = std::thread::Builder::new()
        .name("event messages".into())
        .spawn(move || work(&shared, generation));
    match started {
        Ok(_) => true,
        Err(error) => {
            log::warn!(
                "event message thread not started; os={:?}",
                error.raw_os_error()
            );
            false
        }
    }
}

struct Count {
    counted: Arc<AtomicBool>,
    stuck: Arc<AtomicUsize>,
}

impl Drop for Count {
    fn drop(&mut self) {
        if self.counted.swap(false, Ordering::Relaxed) {
            self.stuck.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

struct Stop<'a> {
    shared: &'a Shared,
    generation: u64,
    armed: bool,
}

impl Drop for Stop<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut state = self.shared.state();
        if state.generation == self.generation {
            state.stopped = true;
            state.busy = None;
        }
    }
}

fn work(shared: &Shared, generation: u64) {
    let mut details = Details::default();
    let mut stop = Stop {
        shared,
        generation,
        armed: true,
    };
    let mut state = shared.state();
    loop {
        if state.closed || state.generation != generation {
            stop.armed = false;
            return;
        }
        let (key, full) = if let Some(key) = state.full.take() {
            (key, true)
        } else if let Some(key) = state.texts.pop() {
            (key, false)
        } else {
            state = shared
                .wake
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
            continue;
        };
        let skip = shared.stuck.load(Ordering::Relaxed) >= MOST_STUCK
            || state.given_up.contains(&key.provider);
        let counted = Arc::new(AtomicBool::new(false));
        state.busy = Some(Busy {
            key: key.clone(),
            full,
            screen: state.screen,
            since: Instant::now(),
            counted: counted.clone(),
        });
        drop(state);
        let count = Count {
            counted,
            stuck: shared.stuck.clone(),
        };
        let answer = (shared.read)(&mut details, &key, full, skip);
        state = shared.state();
        // Given up or closed meanwhile.
        if state.closed || state.generation != generation {
            stop.armed = false;
            return;
        }
        state.busy = None;
        drop(state);
        drop(count);
        // Checked once more right before replying.
        {
            let state = shared.state();
            if state.closed || state.generation != generation {
                stop.armed = false;
                return;
            }
        }
        (shared.reply)(key, answer);
        state = shared.state();
    }
}

#[cfg(test)]
mod tests {
    use super::{Answer, Messages, Reader, STUCK};
    use crate::event_log::Source;
    use crate::event_log::detail::{Details, Key};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc::{Receiver, channel};
    use std::sync::{Arc, Condvar, Mutex, PoisonError};
    use std::time::{Duration, Instant};

    type Gate = Arc<(Mutex<bool>, Condvar)>;
    type Gated = (Reader, Receiver<()>, Gate);

    /// A reader that says when it starts and waits until the test releases it.
    fn gated_reader() -> Gated {
        let (started, started_at) = channel();
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let reader_gate = gate.clone();
        let read: Reader = Box::new(
            move |_: &mut Details, _: &Key, _: bool, _: bool| -> Answer {
                let _ = started.send(());
                let (lock, wake) = &*reader_gate;
                let mut released = lock.lock().unwrap_or_else(PoisonError::into_inner);
                while !*released {
                    released = wake.wait(released).unwrap_or_else(PoisonError::into_inner);
                }
                Answer::Text(Some("made".into()))
            },
        );
        (read, started_at, gate)
    }

    fn release(gate: &Gate) {
        let (lock, wake) = &**gate;
        *lock.lock().unwrap_or_else(PoisonError::into_inner) = true;
        wake.notify_all();
    }

    fn key(provider: &str, record: u64) -> Key {
        Key {
            source: Source::Channel("Test".into()),
            record,
            provider: provider.into(),
        }
    }

    /// Answers with whether the provider was skipped; "stuck" providers never answer.
    fn messages() -> (Messages, Receiver<(u64, Answer)>) {
        let (send, receive) = channel();
        let messages = Messages::with(
            Box::new(move |key, answer| {
                let _ = send.send((key.record, answer));
            }),
            Box::new(|_, key, _, skip| {
                if key.provider.starts_with("stuck") && !skip {
                    std::thread::sleep(Duration::from_secs(600));
                }
                Answer::Text((!skip).then(|| "made".into()))
            }),
            Arc::new(AtomicUsize::new(0)),
        );
        (messages, receive)
    }

    fn wait_busy(messages: &Messages) {
        while messages.shared.state().busy.is_none() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn answers_come_in_the_order_of_the_screen() {
        let (messages, receive) = messages();
        messages.texts((1..=5).map(|record| key("fine", record)).collect());
        let order: Vec<u64> = (0..5)
            .map(|_| receive.recv_timeout(Duration::from_secs(20)).unwrap().0)
            .collect();
        assert_eq!(order, [1, 2, 3, 4, 5]);
    }

    #[test]
    fn a_provider_that_does_not_answer_is_skipped_and_the_rest_goes_on() {
        let (messages, receive) = messages();
        messages.texts(vec![key("stuck", 1), key("fine", 2), key("stuck", 3)]);
        while messages.shared.state().busy.is_none() {
            std::thread::sleep(Duration::from_millis(1));
        }
        messages.give_up(Duration::ZERO);
        let mut answers: Vec<_> = (0..3)
            .map(|_| receive.recv_timeout(Duration::from_secs(20)).unwrap())
            .collect();
        answers.sort_by_key(|(record, _)| *record);
        let made = Answer::Text(Some("made".into()));
        let none = Answer::Text(None);
        assert_eq!(answers, [(1, none.clone()), (2, made), (3, none)]);
    }

    #[test]
    fn a_key_asked_twice_is_answered_once_after_giving_up() {
        let (messages, receive) = messages();
        messages.texts(vec![key("stuck", 1)]);
        wait_busy(&messages);
        messages.texts(vec![key("stuck", 1)]);
        messages.give_up(Duration::ZERO);
        assert_eq!(
            receive.recv_timeout(Duration::from_secs(20)),
            Ok((1, Answer::Text(None)))
        );
        assert!(receive.recv_timeout(Duration::from_millis(200)).is_err());
    }

    #[test]
    fn a_key_dropped_from_the_screen_is_not_answered() {
        let (messages, receive) = messages();
        messages.texts(vec![key("stuck", 1)]);
        wait_busy(&messages);
        messages.texts(vec![key("fine", 2)]);
        messages.give_up(Duration::ZERO);
        assert_eq!(
            receive.recv_timeout(Duration::from_secs(20)),
            Ok((2, Answer::Text(Some("made".into()))))
        );
        assert!(receive.recv_timeout(Duration::from_millis(200)).is_err());
    }

    #[test]
    fn a_fifth_provider_is_not_stuck_when_four_threads_are() {
        let (messages, receive) = messages();
        for record in 1..=4 {
            let provider = format!("stuck{record}");
            messages.texts(vec![key(&provider, record)]);
            wait_busy(&messages);
            messages.give_up(Duration::ZERO);
            assert_eq!(
                receive.recv_timeout(Duration::from_secs(20)),
                Ok((record, Answer::Text(None)))
            );
        }
        assert_eq!(messages.shared.stuck.load(Ordering::Relaxed), 4);
        messages.texts(vec![key("stuck5", 5)]);
        assert_eq!(
            receive.recv_timeout(Duration::from_secs(20)),
            Ok((5, Answer::Text(None)))
        );
    }

    #[test]
    fn messages_new_shares_one_stuck_count() {
        let a = Messages::new(|_, _| {});
        let b = Messages::new(|_, _| {});
        let c = Messages::new(|_, _| {});
        assert!(Arc::ptr_eq(&a.shared.stuck, &*STUCK));
        assert!(Arc::ptr_eq(&b.shared.stuck, &*STUCK));
        assert!(Arc::ptr_eq(&c.shared.stuck, &*STUCK));
        drop(a);
        drop(b);
        drop(c);
        let d = Messages::new(|_, _| {});
        assert!(Arc::ptr_eq(&d.shared.stuck, &*STUCK));
    }

    #[test]
    fn a_stuck_thread_that_returns_is_no_longer_counted() {
        let (send, _receive) = channel();
        let (reader, started, gate) = gated_reader();
        let messages = Messages::with(
            Box::new(move |key: Key, answer: Answer| {
                let _ = send.send((key.record, answer));
            }),
            reader,
            Arc::new(AtomicUsize::new(0)),
        );
        messages.texts(vec![key("stuck", 1)]);
        started.recv_timeout(Duration::from_secs(20)).unwrap();
        messages.give_up(Duration::ZERO);
        assert_eq!(messages.shared.stuck.load(Ordering::Relaxed), 1);
        release(&gate);
        let deadline = Instant::now() + Duration::from_secs(20);
        while messages.shared.stuck.load(Ordering::Relaxed) != 0 {
            assert!(Instant::now() < deadline, "the stuck thread did not return");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn dropping_messages_stops_answers_in_flight() {
        let (send, receive) = channel();
        let (reader, started, gate) = gated_reader();
        let messages = Messages::with(
            Box::new(move |key: Key, answer: Answer| {
                let _ = send.send((key.record, answer));
            }),
            reader,
            Arc::new(AtomicUsize::new(0)),
        );
        let stuck = messages.shared.stuck.clone();
        messages.texts(vec![key("fine", 1)]);
        started.recv_timeout(Duration::from_secs(20)).unwrap();
        drop(messages);
        assert_eq!(stuck.load(Ordering::Relaxed), 1);
        release(&gate);
        let deadline = Instant::now() + Duration::from_secs(20);
        while stuck.load(Ordering::Relaxed) != 0 {
            assert!(Instant::now() < deadline, "the thread did not return");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(receive.recv_timeout(Duration::from_millis(200)).is_err());
    }

    #[test]
    fn a_panicking_reply_does_not_stop_the_next_request() {
        let (send, receive) = channel();
        let first = Arc::new(AtomicBool::new(false));
        let messages = Messages::with(
            Box::new(move |key: Key, answer: Answer| {
                if !first.swap(true, Ordering::Relaxed) {
                    panic!("test reply panic");
                }
                let _ = send.send((key.record, answer));
            }),
            Box::new(|_, _, _, _| Answer::Text(Some("made".into()))),
            Arc::new(AtomicUsize::new(0)),
        );
        messages.texts(vec![key("fine", 1)]);
        let deadline = Instant::now() + Duration::from_secs(20);
        while !messages.shared.state().stopped {
            assert!(Instant::now() < deadline, "the thread did not stop");
            std::thread::sleep(Duration::from_millis(1));
        }
        messages.texts(vec![key("fine", 2)]);
        assert_eq!(
            receive.recv_timeout(Duration::from_secs(20)),
            Ok((2, Answer::Text(Some("made".into()))))
        );
    }
}
