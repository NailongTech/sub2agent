//! A queue with one writer thread, so the Host never waits for a slow peer
//! while it holds its lock.

use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use crate::jsonrpc::MAX_MESSAGE_BYTES;

/// What may wait for one peer: a few full messages. A peer further behind is
/// cut off, so it cannot delay the others (spec §13.4).
const MAX_QUEUED: usize = 4 * MAX_MESSAGE_BYTES;

/// One message, shared by the peers that get the same one.
pub type Line = Arc<[u8]>;

#[derive(Default)]
struct Queue {
    lines: VecDeque<Line>,
    bytes: usize,
    closed: bool,
    done: bool,
}

#[derive(Default)]
pub struct Outbox {
    queue: Mutex<Queue>,
    changed: Condvar,
}

impl Outbox {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Queues one message, unless the outbox is closed.
    pub fn push(&self, line: impl Into<Line>) {
        let line = line.into();
        let mut queue = self.lock();
        if queue.closed {
            return;
        }
        if queue.bytes + line.len() > MAX_QUEUED {
            queue.closed = true;
            queue.lines.clear();
        } else {
            queue.bytes += line.len();
            queue.lines.push_back(line);
        }
        self.changed.notify_all();
    }

    /// Ends the outbox once what is queued has been written.
    pub fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
    }

    /// Writes what is queued until the outbox is closed and empty, or a
    /// write fails.
    pub fn run(&self, mut write: impl FnMut(&[u8]) -> io::Result<()>) {
        while let Some(line) = self.next() {
            if write(&line).is_err() {
                break;
            }
        }
        let mut queue = self.lock();
        queue.closed = true;
        queue.done = true;
        queue.lines.clear();
        self.changed.notify_all();
    }

    fn next(&self) -> Option<Line> {
        let mut queue = self.lock();
        loop {
            if let Some(line) = queue.lines.pop_front() {
                queue.bytes -= line.len();
                return Some(line);
            }
            if queue.closed {
                return None;
            }
            queue = self
                .changed
                .wait(queue)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Waits until the writer has ended, at most for `limit`.
    pub fn wait_done(&self, limit: std::time::Duration) {
        let waited = self
            .changed
            .wait_timeout_while(self.lock(), limit, |q| !q.done);
        drop(waited);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_peer_too_far_behind_is_cut_off() {
        let outbox = Outbox::default();
        let big: Line = vec![b'x'; MAX_MESSAGE_BYTES].into();
        for _ in 0..4 {
            outbox.push(big.clone());
        }
        assert!(!outbox.lock().closed);
        outbox.push(&b"one more"[..]);
        let mut written = 0;
        outbox.run(|_| {
            written += 1;
            Ok(())
        });
        assert_eq!(written, 0);
    }

    #[test]
    fn close_writes_what_is_queued() {
        let outbox = Outbox::default();
        outbox.push(&b"a"[..]);
        outbox.push(&b"b"[..]);
        outbox.close();
        outbox.push(&b"late"[..]);
        let mut written = Vec::new();
        outbox.run(|line| {
            written.extend_from_slice(line);
            Ok(())
        });
        assert_eq!(written, b"ab");
    }
}
