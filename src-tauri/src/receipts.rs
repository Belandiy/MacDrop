use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};
use uuid::Uuid;

#[derive(Clone)]
pub struct Receipt {
    pub filename: String,
    pub size: u64,
    pub digest: String,
}

struct Entry {
    sender: String,
    id: Uuid,
    created: Instant,
    result: Arc<AsyncMutex<Option<Receipt>>>,
}

// One lock per transfer. Dropping an unfinished request allows the next attempt.
#[derive(Default)]
pub struct Receipts(Mutex<VecDeque<Entry>>);
impl Receipts {
    pub fn reserve(&self, sender: &str, id: Uuid) -> Option<OwnedMutexGuard<Option<Receipt>>> {
        let mut entries = self.0.lock().unwrap();
        entries.retain(|e| {
            e.created.elapsed() < Duration::from_secs(3600) || Arc::strong_count(&e.result) > 1
        });
        if let Some(entry) = entries.iter().find(|e| e.id == id && e.sender == sender) {
            return entry.result.clone().try_lock_owned().ok();
        }
        if entries.len() >= 1024 {
            let index = entries
                .iter()
                .position(|e| Arc::strong_count(&e.result) == 1)?;
            entries.remove(index);
        }
        let result = Arc::new(AsyncMutex::new(None));
        entries.push_back(Entry {
            sender: sender.to_owned(),
            id,
            created: Instant::now(),
            result: result.clone(),
        });
        result.try_lock_owned().ok()
    }
}
