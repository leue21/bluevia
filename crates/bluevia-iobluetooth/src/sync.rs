//! Thread-safe handoff between the IOBluetooth worker thread and async callers.

use std::collections::VecDeque;
use std::future::poll_fn;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Poll, Waker};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic while holding these short critical sections leaves consistent data behind.
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The most bytes kept for a slow reader. Settings traffic stays far below; a device that
/// sends without end must not fill the memory.
const INBOX_LIMIT: usize = 256 * 1024;

/// More arrived than [`INBOX_LIMIT`]; the stream has a gap and cannot be read on.
#[derive(Debug, PartialEq, Eq)]
pub struct Overflow;

/// Received byte chunks, in order, until the channel closes.
#[derive(Debug, Default)]
pub struct Inbox {
    state: Mutex<InboxState>,
}

#[derive(Debug, Default)]
struct InboxState {
    chunks: VecDeque<Vec<u8>>,
    /// Bytes in `chunks`.
    size: usize,
    overflowed: bool,
    closed: bool,
    waker: Option<Waker>,
}

impl Inbox {
    pub fn push(&self, chunk: Vec<u8>) {
        let mut state = lock(&self.state);
        if state.closed || state.overflowed {
            return;
        }
        if chunk.len() > INBOX_LIMIT - state.size {
            state.overflowed = true;
            state.chunks = VecDeque::new();
        } else {
            state.size += chunk.len();
            state.chunks.push_back(chunk);
        }
        if let Some(waker) = state.waker.take() {
            waker.wake();
        }
    }

    /// Marks the end of the stream; chunks already received are still delivered.
    pub fn close(&self) {
        let mut state = lock(&self.state);
        state.closed = true;
        if let Some(waker) = state.waker.take() {
            waker.wake();
        }
    }

    /// The next chunk, or `None` once closed and drained. Cancel-safe.
    pub async fn next(&self) -> Result<Option<Vec<u8>>, Overflow> {
        poll_fn(|cx| {
            let mut state = lock(&self.state);
            if state.overflowed {
                return Poll::Ready(Err(Overflow));
            }
            if let Some(chunk) = state.chunks.pop_front() {
                state.size -= chunk.len();
                return Poll::Ready(Ok(Some(chunk)));
            }
            if state.closed {
                return Poll::Ready(Ok(None));
            }
            state.waker = Some(cx.waker().clone());
            Poll::Pending
        })
        .await
    }
}

/// Sends one value from the worker to a waiting caller.
pub struct Reply<T> {
    slot: Arc<Mutex<Slot<T>>>,
}

pub struct Answer<T> {
    slot: Arc<Mutex<Slot<T>>>,
}

struct Slot<T> {
    value: Option<T>,
    sender_gone: bool,
    waker: Option<Waker>,
}

pub fn reply<T>() -> (Reply<T>, Answer<T>) {
    let slot = Arc::new(Mutex::new(Slot {
        value: None,
        sender_gone: false,
        waker: None,
    }));
    (Reply { slot: slot.clone() }, Answer { slot })
}

impl<T> Reply<T> {
    /// Whether the caller stopped waiting for the answer.
    pub fn abandoned(&self) -> bool {
        Arc::strong_count(&self.slot) == 1
    }

    pub fn send(self, value: T) {
        lock(&self.slot).value = Some(value);
        // Drop wakes the receiver.
    }
}

impl<T> Drop for Reply<T> {
    fn drop(&mut self) {
        let mut slot = lock(&self.slot);
        slot.sender_gone = true;
        if let Some(waker) = slot.waker.take() {
            waker.wake();
        }
    }
}

impl<T> Answer<T> {
    /// The value, or `None` when the worker dropped the request without answering.
    pub async fn receive(self) -> Option<T> {
        poll_fn(|cx| {
            let mut slot = lock(&self.slot);
            if let Some(value) = slot.value.take() {
                return Poll::Ready(Some(value));
            }
            if slot.sender_gone {
                return Poll::Ready(None);
            }
            slot.waker = Some(cx.waker().clone());
            Poll::Pending
        })
        .await
    }
}

/// Tasks that wait for something: those with different keys advance side by side, those
/// with the same key one after another, in the order they were added.
pub struct Lanes<T> {
    tasks: Vec<(String, T)>,
}

impl<T> Default for Lanes<T> {
    fn default() -> Self {
        Self { tasks: Vec::new() }
    }
}

impl<T> Lanes<T> {
    pub fn push(&mut self, key: String, task: T) {
        self.tasks.push((key, task));
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.tasks.iter().map(|(_, task)| task)
    }

    /// Calls `step` with the first task of every key; it returns the task while that still
    /// waits. A finished task lets the next one with its key start at once.
    pub fn advance(&mut self, mut step: impl FnMut(T) -> Option<T>) {
        let mut waiting: Vec<(String, T)> = Vec::with_capacity(self.tasks.len());
        for (key, task) in std::mem::take(&mut self.tasks) {
            if waiting.iter().any(|(busy, _)| *busy == key) {
                waiting.push((key, task));
            } else if let Some(task) = step(task) {
                waiting.push((key, task));
            }
        }
        self.tasks = waiting;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::pin::pin;
    use std::task::Context;

    fn poll_once<F: Future>(future: F) -> Poll<F::Output> {
        let mut future = pin!(future);
        future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
    }

    #[test]
    fn inbox_delivers_in_order_then_ends_after_close() {
        let inbox = Inbox::default();
        assert!(poll_once(inbox.next()).is_pending());
        inbox.push(vec![1]);
        inbox.push(vec![2]);
        inbox.close();
        inbox.push(vec![3]); // ignored after close
        assert_eq!(poll_once(inbox.next()), Poll::Ready(Ok(Some(vec![1]))));
        assert_eq!(poll_once(inbox.next()), Poll::Ready(Ok(Some(vec![2]))));
        assert_eq!(poll_once(inbox.next()), Poll::Ready(Ok(None)));
    }

    #[test]
    fn inbox_stops_at_its_limit_and_frees_what_it_held() {
        let inbox = Inbox::default();
        // Bytes that were read no longer count.
        for _ in 0..3 {
            inbox.push(vec![0; INBOX_LIMIT]);
            assert!(matches!(poll_once(inbox.next()), Poll::Ready(Ok(Some(_)))));
        }
        inbox.push(vec![0; INBOX_LIMIT]);
        inbox.push(vec![0]);
        assert_eq!(lock(&inbox.state).chunks.capacity(), 0);
        inbox.push(vec![0]);
        assert_eq!(poll_once(inbox.next()), Poll::Ready(Err(Overflow)));
        inbox.close();
        assert_eq!(poll_once(inbox.next()), Poll::Ready(Err(Overflow)));
    }

    #[test]
    fn lanes_keep_order_per_key_without_blocking_other_keys() {
        let mut lanes = Lanes::default();
        for (key, task) in [("a", "a1"), ("a", "a2"), ("b", "b1")] {
            lanes.push(key.to_owned(), task);
        }
        let mut stepped = Vec::new();
        // a1 keeps waiting: a2 must not start, b1 may.
        lanes.advance(|task| {
            stepped.push(task);
            (task == "a1").then_some(task)
        });
        assert_eq!(stepped, ["a1", "b1"]);
        assert_eq!(lanes.iter().copied().collect::<Vec<_>>(), ["a1", "a2"]);
        // Once a1 is done, a2 starts in the same pass.
        stepped.clear();
        lanes.advance(|task| {
            stepped.push(task);
            None
        });
        assert_eq!(stepped, ["a1", "a2"]);
        assert_eq!(lanes.iter().count(), 0);
    }

    #[test]
    fn a_reply_knows_when_nobody_waits_for_it() {
        let (sender, answer) = reply::<u8>();
        assert!(!sender.abandoned());
        drop(answer);
        assert!(sender.abandoned());
    }

    #[test]
    fn reply_delivers_a_value_or_reports_a_dropped_request() {
        let (sender, answer) = reply::<u8>();
        sender.send(7);
        assert_eq!(poll_once(answer.receive()), Poll::Ready(Some(7)));

        let (sender, answer) = reply::<u8>();
        drop(sender);
        assert_eq!(poll_once(answer.receive()), Poll::Ready(None));
    }
}
