use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use serde_json::Value;
use tokio::sync::Notify;

/// App-wide notifications: prompts, vault changes, transfers, tunnels.
pub type Emit = Arc<dyn Fn(&str, Value) + Send + Sync>;

/// What a session sends to the view that shows it.
#[derive(Debug)]
pub enum Out {
    /// Terminal output, RFB bytes, or a framed RDP update.
    Bytes(Vec<u8>),
    Event(Value),
}

pub type Sink = Arc<dyn Fn(Out) + Send + Sync>;

/// Holds a fast producer back until the view has drawn what it already received.
#[derive(Default)]
pub struct Flow {
    pending: AtomicUsize,
    drained: Notify,
}

impl Flow {
    const LIMIT: usize = 4 * 1024 * 1024;

    pub fn sent(&self, bytes: usize) {
        self.pending.fetch_add(bytes, Ordering::AcqRel);
    }

    pub fn ack(&self, bytes: usize) {
        let _ = self.pending.try_update(Ordering::AcqRel, Ordering::Acquire, |p| Some(p.saturating_sub(bytes)));
        self.drained.notify_waiters();
    }

    pub fn is_open(&self) -> bool {
        self.pending.load(Ordering::Acquire) < Self::LIMIT
    }

    pub async fn ready(&self) {
        loop {
            let drained = self.drained.notified();
            if self.is_open() {
                return;
            }
            drained.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn blocks_until_acknowledged() {
        let flow = Arc::new(Flow::default());
        flow.sent(Flow::LIMIT + 10);
        assert!(tokio::time::timeout(Duration::from_millis(20), flow.ready()).await.is_err());
        let waiting = tokio::spawn({
            let f = flow.clone();
            async move { f.ready().await }
        });
        flow.ack(Flow::LIMIT);
        tokio::time::timeout(Duration::from_secs(1), waiting).await.unwrap().unwrap();
        flow.ack(usize::MAX);
        assert!(flow.is_open());
    }
}
