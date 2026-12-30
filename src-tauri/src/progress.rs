use crate::{
    engine::{EngineState, TransferProgress},
    streaming::Counter,
};
use std::{
    sync::{Arc, Mutex, atomic::Ordering},
    time::{Duration, Instant},
};
use tauri::Emitter;
use tokio_util::sync::CancellationToken;

// The UI displays one transfer. Keep concurrent requests independently cancellable.
pub type Active = Arc<Mutex<Vec<Arc<CancellationToken>>>>;
pub type Running = Arc<Mutex<std::collections::HashMap<String, crate::engine::HistoryEntry>>>;
pub struct Progress {
    running: Running,
    id: String,
    active: Active,
    pub cancel: Arc<CancellationToken>,
    handle: Option<tauri::AppHandle>,
    data: TransferProgress,
    pub count: Counter,
    last: Instant,
}
impl Progress {
    pub async fn start(state: &EngineState, data: TransferProgress) -> Self {
        let handle = state.app_handle.read().await.clone();
        let cancel = Arc::new(CancellationToken::new());
        let active = state.active.clone();
        active.lock().unwrap().push(cancel.clone());
        let id = uuid::Uuid::new_v4().to_string();
        let running = state.running.clone();
        running.lock().unwrap().insert(
            id.clone(),
            crate::engine::HistoryEntry {
                id: id.clone(),
                filename: data.filename.clone(),
                size: data.total_bytes,
                timestamp: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as i64,
                direction: data.direction.clone(),
                status: "active".into(),
                peer_device_id: data.peer_device_id.clone(),
                peer_name: data.peer_name.clone(),
            },
        );
        let p = Self {
            running,
            id,
            active,
            cancel,
            handle,
            data,
            count: Counter::default(),
            last: Instant::now(),
        };
        p.emit();
        p
    }
    fn emit(&self) {
        if self
            .active
            .lock()
            .unwrap()
            .last()
            .is_some_and(|c| Arc::ptr_eq(c, &self.cancel))
        {
            if let Some(h) = &self.handle {
                let _ = h.emit("progress-update", &self.data);
            }
        }
    }
    pub fn set_total(&mut self, size: u64) {
        self.data.total_bytes = size;
        if let Some(item) = self.running.lock().unwrap().get_mut(&self.id) {
            item.size = size;
        }
    }
    pub fn reset(&mut self) {
        self.count = Counter::default();
        self.data.bytes_transferred = 0;
        self.data.speed_bps = 0.;
        self.data.bytes_per_second = 0.;
        self.data.percent = 0.;
        self.last = Instant::now();
        self.emit();
    }
    pub fn update(&mut self, done: bool) {
        let elapsed = self.last.elapsed();
        let bytes = self.count.load(Ordering::Relaxed);
        let speed = (bytes - self.data.bytes_transferred) as f64 / elapsed.as_secs_f64().max(0.001);
        self.last = Instant::now();
        self.data.bytes_transferred = bytes;
        self.data.speed_bps = speed;
        self.data.bytes_per_second = speed;
        self.data.completed = Some(done);
        self.data.percent = if done {
            100.
        } else if self.data.total_bytes > 0 {
            (100. * bytes as f64 / self.data.total_bytes as f64).min(99.9)
        } else {
            0.
        };
        self.emit();
    }
    pub async fn track<F: Future>(&mut self, work: F) -> Result<F::Output, std::io::Error> {
        tokio::pin!(work);
        let mut tick = tokio::time::interval_at(
            tokio::time::Instant::now() + Duration::from_millis(200),
            Duration::from_millis(200),
        );
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last_activity = Instant::now();
        loop {
            tokio::select! {
                biased;
                _ = self.cancel.cancelled() => return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted, "Transfer cancelled"
                )),
                result = &mut work => return Ok(result),
                _ = tick.tick() => {
                    if self.count.load(Ordering::Relaxed) != self.data.bytes_transferred {
                        last_activity = Instant::now();
                    } else if last_activity.elapsed() >= Duration::from_secs(300) {
                        return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "Transfer stalled"));
                    }
                    self.update(false);
                },
            }
        }
    }
}
impl Drop for Progress {
    fn drop(&mut self) {
        self.running.lock().unwrap().remove(&self.id);
        self.cancel.cancel();
        let mut active = self.active.lock().unwrap();
        let visible = active.last().is_some_and(|c| Arc::ptr_eq(c, &self.cancel));
        active.retain(|c| !Arc::ptr_eq(c, &self.cancel));
        if visible {
            if let Some(h) = &self.handle {
                let _ = h.emit("progress-update", &None::<TransferProgress>);
            }
        }
    }
}
