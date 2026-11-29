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

/// Received byte chunks, in order, until the channel closes.
#[derive(Debug, Default)]
pub struct Inbox {
    state: Mutex<InboxState>,
}

#[derive(Debug, Default)]
struct InboxState {
    chunks: VecDeque<Vec<u8>>,
    closed: bool,
    waker: Option<Waker>,
}

impl Inbox {
    pub fn push(&self, chunk: Vec<u8>) {
        let mut state = lock(&self.state);
        if state.closed {
            return;
        }
        state.chunks.push_back(chunk);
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
    pub async fn next(&self) -> Option<Vec<u8>> {
        poll_fn(|cx| {
            let mut state = lock(&self.state);
            if let Some(chunk) = state.chunks.pop_front() {
                return Poll::Ready(Some(chunk));
            }
            if state.closed {
                return Poll::Ready(None);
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
        assert_eq!(poll_once(inbox.next()), Poll::Ready(Some(vec![1])));
        assert_eq!(poll_once(inbox.next()), Poll::Ready(Some(vec![2])));
        assert_eq!(poll_once(inbox.next()), Poll::Ready(None));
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
