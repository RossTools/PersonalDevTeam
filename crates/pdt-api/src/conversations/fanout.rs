//! A conversation's fan-out to its viewers: a broadcast channel that exists only while someone watches.
//!
//! tokio allocates a broadcast channel's whole buffer when it is made (1024 frames of a few hundred bytes each), and a
//! conversation's runtime stays loaded until its session is deleted, so a channel per runtime held ~360 KB for every
//! conversation since pdtd started (PDT-894). The channel is made by the first viewer and dropped when the last one
//! leaves.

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

    /// A new viewer, making the channel when it is the first. The channel goes when the last viewer is dropped.
    pub(super) fn subscribe(&self) -> Viewer<'_, T> {
        let rx = self.tx().get_or_insert_with(|| broadcast::channel(CAPACITY).0).subscribe();
        Viewer { rx: Some(rx), fanout: self }
    }

    /// Sends to every viewer, if there are any.
    pub(super) fn send(&self, m: T) {
        if let Some(sender) = self.tx().as_ref() {
            let _ = sender.send(m);
        }
    }

    /// Drops the channel and its buffer when no viewer is left.
    fn release(&self) {
        let mut tx = self.tx();
        if tx.as_ref().is_some_and(|s| s.receiver_count() == 0) {
            *tx = None;
        }
    }

    #[cfg(test)]
    fn allocated(&self) -> bool {
        self.tx().is_some()
    }
}

/// A viewer's receiver; dropping the last one frees the channel.
pub(super) struct Viewer<'a, T: Clone> {
    rx: Option<broadcast::Receiver<T>>,
    fanout: &'a Fanout<T>,
}

impl<T: Clone> Viewer<'_, T> {
    pub(super) async fn recv(&mut self) -> Result<T, broadcast::error::RecvError> {
        match self.rx.as_mut() {
            Some(rx) => rx.recv().await,
            None => Err(broadcast::error::RecvError::Closed),
        }
    }

    #[cfg(test)]
    fn try_recv(&mut self) -> Option<T> {
        self.rx.as_mut()?.try_recv().ok()
    }
}

impl<T: Clone> Drop for Viewer<'_, T> {
    fn drop(&mut self) {
        // The receiver first, so the count it checks no longer includes this one.
        drop(self.rx.take());
        self.fanout.release();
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
        assert_eq!(a.try_recv(), Some(2));
        assert_eq!(b.try_recv(), Some(2));

        drop(a);
        assert!(f.allocated(), "one viewer still watches");
        f.send(3);
        assert_eq!(b.try_recv(), Some(3));

        drop(b);
        assert!(!f.allocated(), "the last viewer left, so the channel went at once, with nothing sent after");

        let mut c = f.subscribe();
        f.send(4);
        assert_eq!(c.try_recv(), Some(4), "a new viewer gets a new channel");
    }
}
