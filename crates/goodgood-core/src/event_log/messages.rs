//! Makes events' messages away from the interface's thread.
//!
//! A message needs its provider's own files, which any program may have
//! registered and which may not answer. A provider that takes too long is given
//! up: its events are shown by their values, and the others go on.

use super::Failure;
use super::detail::{Detail, Details, Key};
use std::collections::HashSet;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long a provider may take for one message.
const PATIENCE: Duration = Duration::from_secs(4);
/// Most abandoned threads left stuck in a provider call at once.
const MOST_STUCK: usize = 4;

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
    busy: Option<(Key, bool, u64, Instant)>,
    given_up: HashSet<Arc<str>>,
    closed: bool,
    /// The thread failed to start; the next call tries once more.
    stopped: bool,
    /// Abandoned threads still stuck in a provider call.
    stuck: usize,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    reply: Reply,
    read: Reader,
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
        Self::with(Box::new(reply), Box::new(read))
    }

    fn with(reply: Reply, read: Reader) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            wake: Condvar::new(),
            reply,
            read,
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
        let Some((key, full, screen, since)) = state.busy.take() else {
            return;
        };
        if since.elapsed() < patience {
            state.busy = Some((key, full, screen, since));
            return;
        }
        log::warn!("event provider gave no message in time; it is skipped");
        state.given_up.insert(key.provider.clone());
        // Asked again, it is answered without the provider's text. A request
        // already on the new screen or dropped from it is not put back.
        if !full && state.screen == screen && !state.texts.contains(&key) {
            state.texts.push(key);
        } else if full && state.full.is_none() {
            state.full = Some(key);
        }
        state.stuck += 1;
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
        self.shared.state().closed = true;
        self.shared.wake.notify_all();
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

fn finish(state: &mut State, generation: u64) {
    if state.generation != generation {
        state.stuck = state.stuck.saturating_sub(1);
    }
}

fn work(shared: &Shared, generation: u64) {
    let mut details = Details::default();
    let mut state = shared.state();
    loop {
        if state.closed || state.generation != generation {
            finish(&mut state, generation);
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
        let skip = state.stuck >= MOST_STUCK || state.given_up.contains(&key.provider);
        state.busy = Some((key.clone(), full, state.screen, Instant::now()));
        drop(state);
        let answer = (shared.read)(&mut details, &key, full, skip);
        state = shared.state();
        // Given up meanwhile: another thread has answered in its place.
        if state.closed || state.generation != generation {
            finish(&mut state, generation);
            return;
        }
        state.busy = None;
        drop(state);
        (shared.reply)(key, answer);
        state = shared.state();
    }
}

#[cfg(test)]
mod tests {
    use super::{Answer, Messages};
    use crate::event_log::Source;
    use crate::event_log::detail::Key;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Duration;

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
        assert_eq!(messages.shared.state().stuck, 4);
        messages.texts(vec![key("stuck5", 5)]);
        assert_eq!(
            receive.recv_timeout(Duration::from_secs(20)),
            Ok((5, Answer::Text(None)))
        );
    }
}
