//! A conversation's fan-out to its viewers: a broadcast channel that exists only while someone watches.
//!
//! tokio allocates a broadcast channel's whole buffer when it is made (1024 frames of a few hundred bytes each), and a
//! conversation's runtime stays loaded until its session is deleted, so a channel per runtime held ~360 KB for every
//! conversation since pdtd started (PDT-894). The channel is made by the first viewer and dropped by the first send
//! after the last one leaves.

use std::sync::Mutex;
use tokio::sync::broadcast;

/// Frames a viewer may fall behind by before it catches up from the store.
const CAPACITY: usize = 1024;

pub(super) struct Fanout<T> {
    tx: Mutex<Option<broadcast::Sender<T>>>,
}

impl<T: Clone> Fanout<T> {
    pub(super) fn new() -> Self {
        Fanout { tx: Mutex::new(None) }
    }

    fn tx(&self) -> std::sync::MutexGuard<'_, Option<broadcast::Sender<T>>> {
        self.tx.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A new viewer's receiver, making the channel when it is the first.
    pub(super) fn subscribe(&self) -> broadcast::Receiver<T> {
        self.tx().get_or_insert_with(|| broadcast::channel(CAPACITY).0).subscribe()
    }

    /// Sends to every viewer; with none left, drops the channel and its buffer.
    pub(super) fn send(&self, m: T) {
        let mut tx = self.tx();
        if let Some(sender) = tx.as_ref() {
            if sender.receiver_count() == 0 {
                *tx = None;
            } else {
                let _ = sender.send(m);
            }
        }
    }

    #[cfg(test)]
    fn allocated(&self) -> bool {
        self.tx().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_channel_exists_only_while_someone_watches() {
        let f = Fanout::<u32>::new();
        f.send(1);
        assert!(!f.allocated(), "no viewer, no channel");

        let mut a = f.subscribe();
        let mut b = f.subscribe();
        f.send(2);
        assert_eq!(a.try_recv().ok(), Some(2));
        assert_eq!(b.try_recv().ok(), Some(2));

        drop(a);
        f.send(3);
        assert!(f.allocated(), "one viewer still watches");
        assert_eq!(b.try_recv().ok(), Some(3));

        drop(b);
        f.send(4);
        assert!(!f.allocated(), "the last viewer left, so the next send drops the channel");

        let mut c = f.subscribe();
        f.send(5);
        assert_eq!(c.try_recv().ok(), Some(5), "a new viewer gets a new channel");
    }
}
