use axum::{
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, Path as AxumPath, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use crate::{progress::Progress, streaming};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{Emitter, Manager};
use tokio::sync::RwLock;
use tower_http::cors::CorsLayer;

use crate::config::{AppConfig, PairedDevice};
use crate::logger::AppLogger;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferProgress {
    pub filename: String,
    pub bytes_transferred: u64,
    pub total_bytes: u64,
    pub speed_bps: f64,
    pub direction: String, // "incoming" | "outgoing"
    pub peer_device_id: String,
    pub peer_name: String,
    #[serde(default)]
    pub percent: f64,
    pub completed: Option<bool>,
    #[serde(default)]
    pub bytes_per_second: f64,
}

impl TransferProgress {
    pub fn new(
        filename: String,
        bytes_transferred: u64,
        total_bytes: u64,
        speed_bps: f64,
        direction: String,
        peer_device_id: String,
        peer_name: String,
    ) -> Self {
        let percent = if total_bytes > 0 {
            ((bytes_transferred as f64 / total_bytes as f64) * 100.0).min(100.0)
        } else {
            0.0
        };
        Self {
            filename,
            bytes_transferred,
            total_bytes,
            speed_bps,
            direction,
            peer_device_id,
            peer_name,
            percent,
            completed: Some(false),
            bytes_per_second: speed_bps,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: String,
    pub filename: String,
    pub size: u64,
    pub timestamp: i64,
    pub direction: String,
    pub status: String, // "completed" | "failed" | "cancelled"
    pub peer_device_id: String,
    pub peer_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineStatus {
    pub is_discoverable: bool,
    pub active_transfers: u32,
    pub ip: String,
    pub port: u16,
    pub device_name: String,
    pub device_id: String,
    pub paired_devices: Vec<PairedDevice>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredPeer {
    pub id: String,
    pub name: String,
    pub device_id: String,
    pub device_name: String,
    pub ip: String,
    pub port: u16,
    pub platform: Option<String>,
    pub last_seen: i64,
    pub is_paired: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileFileQueueItem {
    #[serde(skip)]
    pub archive: Option<Arc<tempfile::TempPath>>,
    pub filename: String,
    pub path: String,
    pub size: u64,
    pub mtime_ms: i64,
}

#[derive(Clone)]
struct MobileSession {
    token: String,
    expires: tokio::time::Instant,
    revoked: tokio_util::sync::CancellationToken,
}
impl Default for MobileSession {
    fn default() -> Self {
        Self {
            token: uuid::Uuid::new_v4().simple().to_string(),
            expires: tokio::time::Instant::now() + std::time::Duration::from_secs(3600),
            revoked: Default::default(),
        }
    }
}
impl MobileSession {
    async fn ended(&self) {
        tokio::select! {
            _=self.revoked.cancelled()=>{},
            _=tokio::time::sleep_until(self.expires)=>{},
        }
    }
}

#[derive(Clone)]
pub struct EngineState {
    pub config: Arc<RwLock<AppConfig>>,
    pub logger: AppLogger,
    pub active: crate::progress::Active,
    pub history: Arc<RwLock<Vec<HistoryEntry>>>,
    pub running: crate::progress::Running,
    pub certificate: Arc<RwLock<Option<String>>>,
    pub receipts: Arc<crate::receipts::Receipts>,
    pub outbound: Arc<tokio::sync::Semaphore>,
    pub slots: Arc<tokio::sync::Semaphore>,
    mobile: Arc<RwLock<MobileSession>>,
    pub mobile_queue: Arc<RwLock<Vec<MobileFileQueueItem>>>,
    pub last_mobile_seen: Arc<RwLock<i64>>,
    pub discovered_peers: Arc<RwLock<HashMap<String, DiscoveredPeer>>>,
    pub pending_pairing_requests: Arc<tokio::sync::Mutex<HashMap<String, tokio::sync::oneshot::Sender<bool>>>>,
    pub app_handle: Arc<RwLock<Option<tauri::AppHandle>>>,
}

impl EngineState {
    pub fn new(config: AppConfig, logger: AppLogger) -> Self {
        Self {
            config: Arc::new(RwLock::new(config)),
            logger,
            active: Default::default(),
            running: Default::default(),
            history: Arc::new(RwLock::new(Vec::new())),
            certificate: Default::default(),
            receipts: Default::default(),
            outbound: Arc::new(tokio::sync::Semaphore::new(4)),
            slots: Arc::new(tokio::sync::Semaphore::new(4)),
            mobile: Default::default(),
            mobile_queue: Arc::new(RwLock::new(Vec::new())),
            last_mobile_seen: Arc::new(RwLock::new(0)),
            discovered_peers: Arc::new(RwLock::new(HashMap::new())),
            pending_pairing_requests: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
            app_handle: Arc::new(RwLock::new(None)),
        }
    }

    pub fn set_app_handle(&self, handle: tauri::AppHandle) {
        let _ = self.logger.handle.set(handle.clone());
        if let Ok(mut h) = self.app_handle.try_write() {
            *h = Some(handle);
        }
    }

    pub async fn is_mobile_session_active(&self) -> bool {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let last = *self.last_mobile_seen.read().await;
        let has_files = !self.mobile_queue.read().await.is_empty();
        (last > 0 && (now - last) < 60_000) || has_files
    }

    pub async fn mark_mobile_activity(&self) {
        let was_active = self.is_mobile_session_active().await;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        *self.last_mobile_seen.write().await = now;
        if !was_active {
            self.emit_status_changed().await;
        }
    }

    async fn mobile_session(&self, rotate: bool) -> MobileSession {
        let mut session = self.mobile.write().await;
        if rotate || session.expires <= tokio::time::Instant::now() {
            session.revoked.cancel();
            self.mobile_queue.write().await.clear();
            *self.last_mobile_seen.write().await = 0;
            *session = MobileSession::default();
        }
        session.clone()
    }

    pub(crate) async fn queue_mobile(&self, token: &str, item: MobileFileQueueItem) -> Result<(), String> {
        // Hold the session until insertion, so rotation cannot publish an old file to a new phone.
        let session = self.mobile.read().await;
        if session.token != token || session.expires <= tokio::time::Instant::now() {
            return Err("Сессия телефона завершена".into());
        }
        let mut queue = self.mobile_queue.write().await;
        queue.retain(|entry| entry.filename != item.filename);
        queue.insert(0, item);
        Ok(())
    }

    pub async fn mobile_token(&self) -> String {
        self.mobile_session(false).await.token
    }

    pub async fn regenerate_mobile_session_token(&self) -> String {
        let session = self.mobile_session(true).await;
        self.emit_status_changed().await;
        session.token
    }

    pub async fn emit_status_changed(&self) {
        if let Some(handle) = self.app_handle.read().await.as_ref() {
            let status = self.get_status().await;
            let _ = handle.emit("status-update", &status);
            let _ = handle.emit("status-changed", &status);
        }
    }

    pub async fn get_status(&self) -> EngineStatus {
        let cfg = self.config.read().await;
        let active = self.active.lock().unwrap().len();
        let ips = crate::net_utils::get_local_network_ips();
        let local_ip = ips.first().cloned().unwrap_or_else(|| "127.0.0.1".to_string());

        let is_mobile_active = self.is_mobile_session_active().await;
        let mut paired = cfg.paired_devices.clone();

        if is_mobile_active {
            let last_seen_val = {
                let l = *self.last_mobile_seen.read().await;
                if l > 0 {
                    l
                } else {
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis() as i64
                }
            };

            paired.push(PairedDevice {
                id: "mobile-web".to_string(),
                original_name: "Телефон (Web Drop)".to_string(),
                custom_name: "Телефон (Web Drop)".to_string(),
                ip: "127.0.0.1".to_string(),
                port: cfg.api_port,
                remote_ip: None,
                remote_port: None,
                paired_at: "2026-10-14T00:00:00.000Z".to_string(),
                last_seen: last_seen_val,
                receive_enabled: Some(true),
                connection_mode: Some("local".to_string()),
                auth_token: None,
                tls_certificate: None,
                platform: Some("mobile".to_string()),
            });
        }

        EngineStatus {
            is_discoverable: true,
            active_transfers: active as u32,
            ip: local_ip,
            port: cfg.api_port,
            device_name: cfg.device_name.clone(),
            device_id: cfg.device_id.clone(),
            paired_devices: paired,
        }
    }
}

// -----------------------------------------------------------------------------
// Path Resolution and Conflict Prevention Helpers
// -----------------------------------------------------------------------------

pub fn get_safe_resolved_path(target_folder: &str, rel_path: &str, filename: &str) -> Option<PathBuf> {
    let raw_name = Path::new(filename)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(filename);

    let sanitized_filename: String = raw_name
        .chars()
        .map(|c| if ['/', '\\', '?', '*', ':', '|', '"', '<', '>'].contains(&c) { '_' } else { c })
        .collect::<String>()
        .trim()
        .to_string();

    if sanitized_filename.is_empty() || sanitized_filename == "." || sanitized_filename == ".." {
        return None;
    }

    if Path::new(rel_path).components().any(|c| !matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir)) {
        return None;
    }
    let base = PathBuf::from(target_folder);
    let candidate = if !rel_path.is_empty() {
        let p = Path::new(rel_path);
        if p.file_name().and_then(|s| s.to_str()) == Some(&sanitized_filename) {
            base.join(rel_path)
        } else {
            base.join(rel_path).join(&sanitized_filename)
        }
    } else {
        base.join(&sanitized_filename)
    };

    // Check for traversal components like ".."
    for component in candidate.components() {
        if let std::path::Component::ParentDir = component {
            return None;
        }
    }

    Some(candidate)
}

pub fn get_non_conflicting_path(target_path: PathBuf) -> PathBuf {
    if !target_path.exists() {
        return target_path;
    }

    let parent = target_path.parent().unwrap_or_else(|| Path::new("."));
    let file_stem = target_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let ext = target_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{}", e))
        .unwrap_or_default();

    let mut counter = 1;
    loop {
        let new_name = format!("{} ({}){}", file_stem, counter, ext);
        let new_path = parent.join(new_name);
        if !new_path.exists() {
            return new_path;
        }
        counter += 1;
        if counter > 9999 {
            return target_path;
        }
    }
}

// -----------------------------------------------------------------------------
// Axum HTTP Server Handlers
// -----------------------------------------------------------------------------

#[derive(Deserialize)]
struct PairingPayload {
    #[serde(rename = "deviceId")]
    device_id: String,
    #[serde(rename = "deviceName")]
    device_name: String,
    ip: Option<String>,
    port: Option<u16>,
    #[serde(rename = "authToken")]
    auth_token: Option<String>,
    #[serde(rename = "tlsCertificate")]
    tls_certificate: Option<String>,
    #[serde(rename = "wanIp")]
    wan_ip: Option<String>,
    #[serde(rename = "remotePort")]
    remote_port: Option<u16>,
    platform: Option<String>,
}

async fn handle_status(State(state): State<Arc<EngineState>>) -> impl IntoResponse {
    let status = state.get_status().await;
    let cfg = state.config.read().await;

    Json(serde_json::json!({
        "tlsCertificate": state.certificate.read().await.clone(),
        "status": "ok",
        "deviceId": status.device_id,
        "deviceName": status.device_name,
        "platform": if cfg!(target_os = "macos") { "darwin" } else { "win32" },
        "wanIp": cfg.wan_ip,
        "remotePort": cfg.api_port
    }))
}

async fn handle_pair(
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    State(state): State<Arc<EngineState>>,
    tls: Option<axum::Extension<SecureTransport>>,
    Json(payload): Json<PairingPayload>,
) -> impl IntoResponse {
    let clean_ip = match addr.ip() {
        std::net::IpAddr::V4(v4) => v4.to_string(),
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                v4.to_string()
            } else {
                v6.to_string()
            }
        }
    };
    let effective_ip = if (clean_ip == "127.0.0.1" || clean_ip == "::1") && payload.ip.is_some() {
        payload.ip.clone().unwrap()
    } else {
        clean_ip
    };

    if payload.tls_certificate.is_some() != tls.is_some() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let previous = state.config.read().await.paired_devices.iter()
        .find(|d| d.id == payload.device_id).cloned();
    if let Some(old) = &previous {
        if old.tls_certificate.is_some() && old.tls_certificate != payload.tls_certificate {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    // Rotating a token or upgrading a legacy peer needs local approval.
    if previous.as_ref().is_some_and(|p| p.auth_token.is_some() &&
        p.auth_token == payload.auth_token && p.tls_certificate == payload.tls_certificate) {
        let token = payload.auth_token.clone().unwrap_or_else(|| {
            use rand::Rng;
            let mut rng = rand::rng();
            let bytes: Vec<u8> = (0..24).map(|_| rng.random()).collect();
            bytes.iter().map(|b| format!("{:02x}", b)).collect()
        });

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;

        let (resp_device_id, resp_device_name) = {
            let mut current = state.config.write().await;
            let mut cfg = current.clone();
            if let Some(existing) = cfg.paired_devices.iter_mut().find(|d| d.id == payload.device_id) {
                existing.original_name = payload.device_name.clone();
                existing.ip = effective_ip.clone();
                existing.port = payload.port.unwrap_or(52520);
                existing.remote_ip = payload.wan_ip.clone();
                existing.remote_port = payload.remote_port;
                existing.auth_token = Some(token.clone());
                existing.last_seen = now;
                existing.connection_mode = Some("local".to_string());
            }
            if let Err(error) = crate::config::try_save_config(&cfg) {
                state.logger.error("Pairing", &format!("Cannot save pairing: {error}"), None);
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
            *current = cfg;
            (current.device_id.clone(), current.device_name.clone())
        };

        // Keep discovered_peers in sync so the device is immediately visible on radar / pairing UI
        {
            let mut peers = state.discovered_peers.write().await;
            peers.insert(
                payload.device_id.clone(),
                DiscoveredPeer {
                    id: payload.device_id.clone(),
                    name: payload.device_name.clone(),
                    device_id: payload.device_id.clone(),
                    device_name: payload.device_name.clone(),
                    ip: effective_ip.clone(),
                    port: payload.port.unwrap_or(52520),
                    platform: payload.platform.clone().or_else(|| Some(crate::discovery::guess_platform_from_name(&payload.device_name).to_string())),
                    last_seen: now,
                    is_paired: true,
                },
            );
        }

        if let Some(handle) = state.app_handle.read().await.as_ref() {
            let all_peers: Vec<DiscoveredPeer> = {
                let peers = state.discovered_peers.read().await;
                peers.values().cloned().collect()
            };
            let _ = handle.emit("peers-update", &all_peers);
        }

        // Reciprocal ping: notify the remote device that we are reachable and active
        let ping_ip = effective_ip.clone();
        let ping_port = payload.port.unwrap_or(52520);
        tokio::spawn(async move {
            let client = reqwest::Client::builder()
                .no_proxy()
                .timeout(std::time::Duration::from_millis(500))
                .build();
            if let Ok(c) = client {
                let url = format!("http://{}:{}/api/ping", ping_ip, ping_port);
                let _ = c.get(&url).send().await;
            }
        });

        state.logger.info("Pairing", &format!("Re-paired with existing device \"{}\" ({})", payload.device_name, effective_ip), None);

        state.emit_status_changed().await;

        return (StatusCode::OK, Json(serde_json::json!({
            "success": true,
            "deviceId": resp_device_id,
            "deviceName": resp_device_name,
            "wanIp": state.config.read().await.wan_ip,
            "authToken": token,
        }))).into_response();
    }

    // New device: request user approval in UI
    let request_id = uuid::Uuid::new_v4().to_string();
    let (tx, rx) = tokio::sync::oneshot::channel::<bool>();

    {
        let mut map = state.pending_pairing_requests.lock().await;
        map.insert(request_id.clone(), tx);
    }

    let peer_port = payload.port.unwrap_or(52520);
    state.logger.info(
        "Security",
        &format!("Incoming pairing request [{}] from \"{}\" ({}:{}). Awaiting user approval...",
            request_id, payload.device_name, effective_ip, peer_port
        ),
        None
    );

    // Also register peer immediately in discovered_peers so UI radar sees it
    {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let mut peers = state.discovered_peers.write().await;
        peers.insert(
            payload.device_id.clone(),
            DiscoveredPeer {
                id: payload.device_id.clone(),
                name: payload.device_name.clone(),
                device_id: payload.device_id.clone(),
                device_name: payload.device_name.clone(),
                ip: effective_ip.clone(),
                port: peer_port,
                platform: payload.platform.clone().or_else(|| Some(crate::discovery::guess_platform_from_name(&payload.device_name).to_string())),
                last_seen: now,
                is_paired: false,
            },
        );
    }

    if let Some(handle) = state.app_handle.read().await.as_ref() {
        let event = serde_json::json!({
            "requestId": request_id.clone(),
            "deviceId": payload.device_id.clone(),
            "deviceName": payload.device_name.clone(),
            "ip": effective_ip.clone(),
            "port": peer_port,
        });

        // Unminimize, show and focus window so the user clearly sees the incoming approval dialog
        if let Some(win) = handle.get_webview_window("main") {
            let _ = win.unminimize();
            let _ = win.show();
            let _ = win.set_focus();
        }
        let _ = handle.emit("pairing-request", &event);

        // Update radar peer list in UI
        let all_peers: Vec<DiscoveredPeer> = {
            let peers = state.discovered_peers.read().await;
            peers.values().cloned().collect()
        };
        let _ = handle.emit("peers-update", &all_peers);
    }

    let device_id = payload.device_id.clone();
    let device_name = payload.device_name.clone();
    let auth_token = payload.auth_token.clone();

    match tokio::time::timeout(std::time::Duration::from_secs(30), rx).await {
        Ok(Ok(true)) => {
            let token = auth_token.unwrap_or_else(|| {
                use rand::Rng;
                let mut rng = rand::rng();
                let bytes: Vec<u8> = (0..24).map(|_| rng.random()).collect();
                bytes.iter().map(|b| format!("{:02x}", b)).collect()
            });
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64;

            let mut paired = PairedDevice {
                id: device_id.clone(),
                original_name: device_name.clone(),
                custom_name: device_name.clone(),
                ip: effective_ip.clone(),
                port: peer_port,
                remote_ip: payload.wan_ip,
                remote_port: payload.remote_port,
                paired_at: chrono_like_now(),
                last_seen: now,
                receive_enabled: Some(true),
                connection_mode: Some("local".to_string()),
                auth_token: Some(token.clone()),
                tls_certificate: payload.tls_certificate.clone(),
                platform: None,
            };

            let (resp_device_id, resp_device_name) = {
                let mut current = state.config.write().await;
                let mut cfg = current.clone();
                if let Some(old) = cfg.paired_devices.iter().find(|d| d.id == device_id) {
                    paired.custom_name = old.custom_name.clone();
                    paired.receive_enabled = old.receive_enabled;
                }
                cfg.paired_devices.retain(|d| d.id != device_id);
                cfg.paired_devices.push(paired);
                if let Err(error) = crate::config::try_save_config(&cfg) {
                    state.logger.error("Pairing", &format!("Cannot save pairing: {error}"), None);
                    return StatusCode::INTERNAL_SERVER_ERROR.into_response();
                }
                *current = cfg;
                (current.device_id.clone(), current.device_name.clone())
            };

            // Keep discovered_peers in sync
            {
                let mut peers = state.discovered_peers.write().await;
                peers.insert(
                    device_id.clone(),
                    DiscoveredPeer {
                        id: device_id.clone(),
                        name: device_name.clone(),
                        device_id: device_id.clone(),
                        device_name: device_name.clone(),
                        ip: effective_ip.clone(),
                        port: peer_port,
                        platform: Some(crate::discovery::guess_platform_from_name(&device_name).to_string()),
                        last_seen: now,
                        is_paired: true,
                    },
                );
            }

            if let Some(handle) = state.app_handle.read().await.as_ref() {
                let all_peers: Vec<DiscoveredPeer> = {
                    let peers = state.discovered_peers.read().await;
                    peers.values().cloned().collect()
                };
                let _ = handle.emit("peers-update", &all_peers);
            }

            state.logger.info("Pairing", &format!("Device \"{}\" successfully paired and saved", device_name), None);

            state.emit_status_changed().await;

            (StatusCode::OK, Json(serde_json::json!({
                "success": true,
                "deviceId": resp_device_id,
                "deviceName": resp_device_name,
                "wanIp": state.config.read().await.wan_ip,
                "authToken": token,
            }))).into_response()
        }
        Ok(Ok(false)) => {
            state.logger.warn("Security", &format!("Pairing request [{}] rejected by user", request_id), None);
            (StatusCode::FORBIDDEN, Json(serde_json::json!({
                "error": "Сопряжение отклонено пользователем"
            }))).into_response()
        }
        _ => {
            state.logger.warn("Security", &format!("Pairing request [{}] timed out waiting for approval", request_id), None);
            let mut map = state.pending_pairing_requests.lock().await;
            map.remove(&request_id);
            (StatusCode::REQUEST_TIMEOUT, Json(serde_json::json!({
                "error": "Время ожидания подтверждения сопряжения истекло"
            }))).into_response()
        }
    }
}

pub fn chrono_like_now() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format!("timestamp-{}", now)
}

fn internal_error(error: std::io::Error) -> (StatusCode, String) {
    if error.kind() == std::io::ErrorKind::StorageFull {
        return (
            StatusCode::INSUFFICIENT_STORAGE,
            "Insufficient disk space".into(),
        );
    }
    (StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
}

async fn receive_upload(
    state: &EngineState,
    headers: &HeaderMap,
    body: Body,
    target: &Path,
    id: &str,
    peer: &str,
) -> Result<(PathBuf, u64, String), (StatusCode, String)> {
    let _permit = state
        .slots
        .try_acquire()
        .map_err(|_| (StatusCode::TOO_MANY_REQUESTS, "Busy".into()))?;
    let expected = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok());
    let filename = target
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let mut progress = Progress::start(
        state,
        TransferProgress::new(
            filename,
            0,
            expected.unwrap_or(0),
            0.0,
            "incoming".into(),
            id.into(),
            peer.into(),
        ),
    )
    .await;
    let receive = streaming::receive(body, target, expected, progress.count.clone());
    let saved = progress
        .track(receive)
        .await
        .map_err(|e| (StatusCode::CONFLICT, e.to_string()))?
        .map_err(internal_error)?;
    progress.update(true);
    Ok(saved)
}

#[derive(Clone)]
struct SecureTransport;

async fn handle_upload(
    tls: Option<axum::Extension<SecureTransport>>,
    State(state): State<Arc<EngineState>>,
    headers: HeaderMap,
    body: Body,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    let sender_id = headers
        .get("x-device-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();

    let auth_token = headers
        .get("x-auth-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();

    // Verify paired device & token
    let (peer_name, target_folder) = {
        let cfg = state.config.read().await;
        let peer = cfg.paired_devices.iter().find(|d| d.id == sender_id);
        if peer.is_none() {
            state.logger.warn(
                "Security",
                "Blocked upload from unpaired device",
                Some(sender_id.to_string()),
            );
            return Err((
                StatusCode::UNAUTHORIZED,
                "Устройство не сопряжено".to_string(),
            ));
        }

        let peer = peer.unwrap();
        if peer.tls_certificate.is_some() && tls.is_none() {
            return Err((StatusCode::FORBIDDEN, "HTTPS required".into()));
        }
        if peer.receive_enabled == Some(false) {
            return Err((StatusCode::FORBIDDEN, "Прием файлов отключен".to_string()));
        }

        if let Some(expected_token) = &peer.auth_token {
            if expected_token != auth_token {
                state.logger.warn(
                    "Security",
                    "Invalid auth token in upload",
                    Some(sender_id.to_string()),
                );
                return Err((StatusCode::UNAUTHORIZED, "Неверный auth токен".to_string()));
            }
        }
        (peer.custom_name.clone(), cfg.target_folder.clone())
    };

    let raw_filename = headers
        .get("x-filename")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("uploaded_file");

    let filename = urlencoding_decode(raw_filename);
    let rel_path = headers
        .get("x-relative-path")
        .and_then(|v| v.to_str().ok())
        .map(urlencoding_decode)
        .unwrap_or_default();

    let safe_target =
        get_safe_resolved_path(&target_folder, &rel_path, &filename).ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                "Недопустимый путь файла".to_string(),
            )
        })?;

    let mut reservation = if let Some(value) = headers.get("x-transfer-id") {
        let id = value
            .to_str()
            .ok()
            .and_then(|v| uuid::Uuid::parse_str(v).ok())
            .ok_or_else(|| (StatusCode::BAD_REQUEST, "Invalid transfer ID".into()))?;
        let guard = state
            .receipts
            .reserve(sender_id, id)
            .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "Already uploading".into()))?;
        if let Some(saved) = guard.as_ref() {
            return Ok(upload_response(saved, true));
        }
        Some(guard)
    } else {
        None
    };
    let (final_path, bytes_transferred, digest) =
        receive_upload(&state, &headers, body, &safe_target, sender_id, &peer_name).await?;

    let actual_name = final_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&filename)
        .to_string();

    let receipt = crate::receipts::Receipt {
        filename: actual_name.clone(),
        size: bytes_transferred,
        digest,
    };
    if let Some(ref mut guard) = reservation {
        **guard = Some(receipt.clone());
    }
    drop(reservation);

    // Add to history
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;

    let history_entry = HistoryEntry {
        id: format!("{}-{}", now, bytes_transferred),
        filename: actual_name.clone(),
        size: bytes_transferred,
        timestamp: now,
        direction: "incoming".to_string(),
        status: "completed".to_string(),
        peer_device_id: sender_id.to_string(),
        peer_name,
    };

    state.history.write().await.push(history_entry);
    state.emit_status_changed().await;
    state.logger.info(
        "Engine",
        &format!(
            "Received file: {} ({} bytes)",
            actual_name, bytes_transferred
        ),
        None,
    );

    // Show native notification if enabled
    let cfg = state.config.read().await;
    if cfg.notifications {
        show_desktop_notification(
            "MacDrop: Файл получен!",
            &format!("{} сохранён в папку", actual_name),
        );
    }

    Ok(upload_response(&receipt, false))
}

fn upload_response(saved: &crate::receipts::Receipt, replay: bool) -> Response {
    ([("x-content-sha256", saved.digest.as_str()),("x-macdrop-replay",if replay {"1"} else {"0"})],
    Json(serde_json::json!({
        "success":true, "filename":saved.filename,"bytesReceived":saved.size,"sha256":saved.digest
    }))).into_response()
}

pub fn show_desktop_notification(title: &str, body: &str) {
    #[cfg(target_os = "macos")]
    {
        let escaped_title = title.replace('\\', "\\\\").replace('"', "\\\"");
        let escaped_body = body.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!(
            "display notification \"{}\" with title \"{}\"",
            escaped_body, escaped_title
        );
        let _ = std::process::Command::new("osascript")
            .arg("-e")
            .arg(script)
            .spawn();
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = notify_rust::Notification::new()
            .summary(title)
            .body(body)
            .show();
    }
}

fn urlencoding_decode(s: &str) -> String {
    let with_spaces = s.replace('+', " ");
    urlencoding::decode(&with_spaces)
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| with_spaces)
}

// -----------------------------------------------------------------------------
// Mobile Web Drop Endpoints
// -----------------------------------------------------------------------------

#[derive(Deserialize)]
struct MobileQuery {
    token: Option<String>,
}

async fn handle_mobile_page(
    State(state): State<Arc<EngineState>>,
    Query(query): Query<MobileQuery>,
) -> Response {
    let current_token = state.mobile_token().await;
    let is_authorized = query.token.as_ref() == Some(&current_token);

    if !is_authorized {
        return (
            StatusCode::UNAUTHORIZED,
            Html("<!DOCTYPE html><html><body style=\"background:#121214;color:#fff;font-family:sans-serif;padding:30px;text-align:center;\"><h2>401 Доступ запрещен</h2><p style=\"color:#a1a1aa;\">Недействительный или устаревший токен сессии MacDrop.<br>Отсканируйте QR-код в приложении заново.</p></body></html>".to_string())
        ).into_response();
    }

    state.mark_mobile_activity().await;

    let cfg = state.config.read().await;
    let html = crate::mobile_web::get_mobile_web_html(&cfg.device_name, &current_token);
    Html(html).into_response()
}

async fn handle_mobile_logo() -> impl IntoResponse {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64">
  <defs>
    <linearGradient id="g" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="#3b82f6"/>
      <stop offset="100%" stop-color="#1d4ed8"/>
    </linearGradient>
  </defs>
  <rect width="64" height="64" rx="16" fill="url(#g)"/>
  <path d="M18 42 L24 22 L32 34 L40 22 L46 42" fill="none" stroke="#ffffff" stroke-width="5" stroke-linecap="round" stroke-linejoin="round"/>
</svg>"##;
    ([(header::CONTENT_TYPE, "image/svg+xml")], svg)
}

async fn handle_mobile_status(
    State(state): State<Arc<EngineState>>,
    headers: HeaderMap,
    Query(query): Query<MobileQuery>,
) -> Response {
    let current_token = state.mobile_token().await;
    let token_header = headers.get("x-mobile-token").and_then(|v| v.to_str().ok());
    let is_authorized = query.token.as_deref() == Some(&current_token)
        || token_header == Some(&current_token);

    if !is_authorized {
        return (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    }

    state.mark_mobile_activity().await;

    let cfg = state.config.read().await;
    Json(serde_json::json!({
        "status": "ok",
        "computerName": cfg.device_name,
        "deviceId": cfg.device_id
    })).into_response()
}

async fn handle_mobile_upload(
    State(state): State<Arc<EngineState>>,
    headers: HeaderMap,
    Query(query): Query<MobileQuery>,
    body: Body,
) -> Result<impl IntoResponse, (StatusCode, String)> {
    let session = state.mobile_session(false).await;
    let current_token = session.token.clone();
    let token_header = headers.get("x-mobile-token").and_then(|v| v.to_str().ok());
    let is_authorized =
        query.token.as_deref() == Some(&current_token) || token_header == Some(&current_token);

    if !is_authorized {
        return Err((StatusCode::UNAUTHORIZED, "Unauthorized".to_string()));
    }

    let raw_filename = headers
        .get("x-filename")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("mobile_upload");

    let filename = urlencoding_decode(raw_filename);
    let cfg = state.config.read().await;
    let target_folder = cfg.target_folder.clone();
    drop(cfg);

    let safe_target = get_safe_resolved_path(&target_folder, "", &filename).ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            "Недопустимое имя файла".to_string(),
        )
    })?;

    let (final_path, bytes_transferred, digest) = tokio::select! {
        biased;
        _ = session.ended() => return Err((StatusCode::UNAUTHORIZED,"Session expired".into())),
        saved = receive_upload(&state,&headers,body,&safe_target,"mobile-web","Телефон (Web Drop)") => saved?,
    };

    let actual_name = final_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&filename)
        .to_string();

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;

    let history_entry = HistoryEntry {
        id: format!("{}-{}", now, bytes_transferred),
        filename: actual_name.clone(),
        size: bytes_transferred,
        timestamp: now,
        direction: "incoming".to_string(),
        status: "completed".to_string(),
        peer_device_id: "mobile-web".to_string(),
        peer_name: "Телефон (Web Drop)".to_string(),
    };

    state.history.write().await.push(history_entry);
    state.logger.info(
        "Engine",
        &format!("Mobile uploaded file: {}", actual_name),
        None,
    );
    state.mark_mobile_activity().await;
    state.emit_status_changed().await;

    Ok(Json(serde_json::json!({
        "success": true,
        "filename": actual_name, "sha256":digest, "bytesReceived":bytes_transferred
    })))
}

async fn handle_mobile_files(
    State(state): State<Arc<EngineState>>,
    headers: HeaderMap,
    Query(query): Query<MobileQuery>,
) -> Response {
    let current_token = state.mobile_token().await;
    let token_header = headers.get("x-mobile-token").and_then(|v| v.to_str().ok());
    let is_authorized = query.token.as_deref() == Some(&current_token)
        || token_header == Some(&current_token);

    if !is_authorized {
        return (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    }

    state.mark_mobile_activity().await;

    let queue = state.mobile_queue.read().await;
    let files: Vec<serde_json::Value> = queue.iter().map(|item| {
        let secs = (item.mtime_ms / 1000) % 86400;
        let hours = (secs / 3600) % 24;
        let mins = (secs / 60) % 60;
        serde_json::json!({
            "name": item.filename,
            "size": item.size,
            "mtime": item.mtime_ms,
            "time": format!("{:02}:{:02}", hours, mins)
        })
    }).collect();

    Json(serde_json::json!({ "files": files })).into_response()
}

async fn handle_mobile_download(
    State(state): State<Arc<EngineState>>,
    headers: HeaderMap,
    Query(query): Query<MobileQuery>,
    AxumPath(filename): AxumPath<String>,
) -> Result<Response, (StatusCode, String)> {
    let session=state.mobile_session(false).await;
    let current_token=session.token.clone();
    let token_header = headers.get("x-mobile-token").and_then(|v| v.to_str().ok());
    let is_authorized =
        query.token.as_deref() == Some(&current_token) || token_header == Some(&current_token);

    if !is_authorized {
        return Err((StatusCode::UNAUTHORIZED, "Unauthorized".to_string()));
    }

    state.mark_mobile_activity().await;

    // Axum Path already decodes percent escapes.
    let decoded = filename;
    let queue = state.mobile_queue.read().await;
    let item = queue.iter().find(|i| i.filename == decoded);

    if let Some(entry) = item {
        let path = PathBuf::from(&entry.path);
        if !path.exists() {
            return Err((StatusCode::NOT_FOUND, "Файл не найден".to_string()));
        }

        let permit=state.outbound.clone().try_acquire_owned()
            .map_err(|_|(StatusCode::TOO_MANY_REQUESTS,"Busy".to_string()))?;
        let queued_archive = entry.archive.clone();
        drop(queue);
        let mut dl_filename = decoded.clone();
        let directory = path.is_dir();
        if directory {
            dl_filename.push_str(".zip");
        }
        let mut progress = Progress::start(
            &state,
            TransferProgress::new(
                dl_filename.clone(),
                0,
                0,
                0.0,
                "outgoing".into(),
                "mobile-web".into(),
                "Телефон (Web Drop)".into(),
            ),
        )
        .await;
        let archive = if directory {
            tokio::select! {
                _=session.ended()=>return Err((StatusCode::UNAUTHORIZED,"Session expired".into())),
                result=streaming::archive(path.clone(), (*progress.cancel).clone())=>Some(result.map_err(internal_error)?),
            }
        } else {
            None
        };
        let src = archive.as_deref().unwrap_or(&path);
        let size = tokio::fs::metadata(src)
            .await
            .map_err(internal_error)?
            .len();
        progress.set_total(size);
        progress.reset();
        if size == 0 {
            progress.update(true);
        }
        let stop = progress.cancel.clone();
        let stream = streaming::source(src, size, progress.count.clone())
            .await
            .map_err(internal_error)?;
        let mut last = std::time::Instant::now();
        let body = Body::from_stream(
            stream
                .inspect(move |chunk| {
                    let _keep_archive = (&archive, &queued_archive, &permit);
                    if chunk.is_ok() {
                        let done =
                            progress.count.load(std::sync::atomic::Ordering::Relaxed) == size;
                        if done || last.elapsed().as_millis() >= 200 {
                            progress.update(done);
                            last = std::time::Instant::now();
                        }
                    }
                })
                .take_until(async move {
                    tokio::select! {
                        _=stop.cancelled()=>{},
                        _=session.ended()=>{},
                    }
                }),
        );
        let mut res = Response::new(body);
        res.headers_mut()
            .insert(header::CONTENT_LENGTH, size.into());
        let cd_header = format!("attachment; filename*=UTF-8''{}",
            urlencoding::encode(&dl_filename));
        if let Ok(val) = cd_header.parse() {
            res.headers_mut().insert(header::CONTENT_DISPOSITION, val);
        }
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            "application/octet-stream".parse().unwrap(),
        );
        Ok(res)
    } else {
        Err((
            StatusCode::NOT_FOUND,
            "Файл не в очереди мобильной раздачи".to_string(),
        ))
    }
}

// -----------------------------------------------------------------------------
// HTTP Server Starter
// -----------------------------------------------------------------------------

fn http_routes(state: Arc<EngineState>) -> Router {
    Router::new()
        .route("/api/status", get(handle_status))
        .route("/api/ping", get(handle_status))
        .route("/api/pair", post(handle_pair))
        .route("/api/upload", post(handle_upload))
        .route("/mobile", get(handle_mobile_page))
        .route("/api/mobile/logo", get(handle_mobile_logo))
        .route("/api/mobile/status", get(handle_mobile_status))
        .route("/api/mobile/upload", post(handle_mobile_upload))
        .route("/api/mobile/files", get(handle_mobile_files))
        .route("/api/mobile/download/{filename}", get(handle_mobile_download))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

async fn bind_http(addr: SocketAddr) -> std::io::Result<(tokio::net::TcpListener,u16)> {
    let socket = match tokio::net::TcpListener::bind(addr).await {
        Ok(listener) => listener,
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse && addr.port() != 8384 =>
            tokio::net::TcpListener::bind((addr.ip(),8384)).await?,
        Err(error) => return Err(error),
    };
    let port = socket.local_addr()?.port();
    Ok((socket,port))
}

pub async fn start_http_server(state: Arc<EngineState>) {
    let port = {
        let cfg = state.config.read().await;
        cfg.api_port
    };

    let sessions=state.clone();
    tokio::spawn(async move {
        loop {
            let current=sessions.mobile_session(false).await;
            current.ended().await;
            if !current.revoked.is_cancelled() {
                sessions.mobile_session(false).await;
                sessions.emit_status_changed().await;
            }
        }
    });
    let secure_app = Router::new()
        .route("/api/pair", post(handle_pair))
        .route("/api/upload", post(handle_upload))
        .layer(axum::Extension(SecureTransport))
        .with_state(state.clone());
    let tls_addr = SocketAddr::from(([0,0,0,0], crate::secure::PORT));
    match crate::secure::listen(&crate::config::get_config_dir(), tls_addr, secure_app).await {
        Ok((cert,_)) => *state.certificate.write().await = Some(cert),
        Err(e) => { state.logger.error("HTTPS", &e.to_string(), None); }
    }

    let app = http_routes(state.clone());

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    state.logger.info("Engine", &format!("Starting HTTP engine on port {}", port), None);

    // Advertise only a socket this process owns, including when an older client is running.
    let (listener, bound_port) = match bind_http(addr).await {
        Ok(bound) => bound,
        Err(error) => {
            state.logger.error("Engine", "Cannot start HTTP listener", Some(error.to_string()));
            return;
        }
    };
    if bound_port != port {
        state.config.write().await.api_port = bound_port;
        state.logger.warn("Engine", "Primary port occupied", Some(bound_port.to_string()));
        state.emit_status_changed().await;
    }
    let main_app = app.clone();
    let main_state = state.clone();
    tokio::spawn(async move {
        let service = main_app.into_make_service_with_connect_info::<SocketAddr>();
        if let Err(err) = axum::serve(listener, service).await {
            main_state.logger.error("Engine", &format!("HTTP server stopped: {err}"), None);
        }
    });

    // Dual-port listening: if main port is not 8384, also listen on legacy port 8384 for backward compatibility
    if bound_port != 8384 {
        let legacy_addr = SocketAddr::from(([0, 0, 0, 0], 8384));
        let legacy_app = app.clone();
        let legacy_state = state.clone();
        tokio::spawn(async move {
            match tokio::net::TcpListener::bind(legacy_addr).await {
                Ok(listener) => {
                    legacy_state.logger.info("Engine", "Legacy HTTP compatibility engine listening on http://0.0.0.0:8384", None);
                    let make_service = legacy_app.into_make_service_with_connect_info::<SocketAddr>();
                    let _ = axum::serve(listener, make_service).await;
                }
                Err(_) => {
                    // Port 8384 might already be in use by another instance or service; silently ignore
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use super::*;

    #[test]
    fn test_path_traversal_blocked() {
        let target = "/tmp/MacDrop";
        // Attempt relative path traversal
        assert!(get_safe_resolved_path(target, "../../../etc", "passwd").is_none());
        assert!(get_safe_resolved_path(target, "..", "secret.txt").is_none());
    }

    #[test]
    fn test_valid_path_resolution() {
        let target = "/tmp/MacDrop";
        let resolved = get_safe_resolved_path(target, "subfolder", "photo.jpg");
        assert!(resolved.is_some());
        let path = resolved.unwrap();
        assert!(path.to_string_lossy().contains("subfolder"));
        assert!(path.to_string_lossy().ends_with("photo.jpg"));
    }

    #[test]
    fn test_non_conflicting_path() {
        let temp_dir = std::env::temp_dir().join("macdrop_test_conflict");
        let _ = fs::create_dir_all(&temp_dir);
        let orig_file = temp_dir.join("document.pdf");
        let _ = fs::write(&orig_file, b"test");

        // First conflict should become document (1).pdf
        let conflict1 = get_non_conflicting_path(orig_file.clone());
        assert_eq!(conflict1.file_name().unwrap(), "document (1).pdf");
        let _ = fs::write(&conflict1, b"test2");

        // Second conflict should become document (2).pdf
        let conflict2 = get_non_conflicting_path(orig_file);
        assert_eq!(conflict2.file_name().unwrap(), "document (2).pdf");

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_urlencoding_decode() {
        assert_eq!(urlencoding_decode("hello%20world.txt"), "hello world.txt");
        assert_eq!(urlencoding_decode("file+name.pdf"), "file name.pdf");
        assert_eq!(urlencoding_decode("normal.png"), "normal.png");

        let cyrillic_raw = "Документ [версия 2.0] & правки.docx";
        let encoded = urlencoding::encode(cyrillic_raw);
        assert_eq!(urlencoding_decode(&encoded), cyrillic_raw);
    }

    #[tokio::test]
    async fn test_mobile_session_and_virtual_device() {
        let cfg = AppConfig {
            target_folder: "/tmp/MacDrop".to_string(),
            auto_start: false,
            notifications: true,
            language: Some("ru".to_string()),
            device_id: "MAC-TEST1".to_string(),
            device_name: "Test Mac".to_string(),
            paired_devices: vec![],
            api_port: 52520,
            api_key: "test_key".to_string(),
            upnp_enabled: Some(false),
            wan_ip: None,
            custom_remote_host: None,
        };
        let logger = AppLogger::new();
        let state = EngineState::new(cfg, logger);

        // Initially inactive
        assert!(!state.is_mobile_session_active().await);
        let status = state.get_status().await;
        assert!(status.paired_devices.iter().all(|d| d.id != "mobile-web"));

        // Activity marked
        state.mark_mobile_activity().await;
        assert!(state.is_mobile_session_active().await);
        let status_active = state.get_status().await;
        let mobile_dev = status_active.paired_devices.iter().find(|d| d.id == "mobile-web");
        assert!(mobile_dev.is_some());
        assert_eq!(mobile_dev.unwrap().custom_name, "Телефон (Web Drop)");
        assert_eq!(mobile_dev.unwrap().port, 52520);

        // Regenerate token resets activity
        state.regenerate_mobile_session_token().await;
        assert!(!state.is_mobile_session_active().await);
        let status_reset = state.get_status().await;
        assert!(status_reset.paired_devices.iter().all(|d| d.id != "mobile-web"));
    }

    fn transfer_state(dir: &Path) -> Arc<EngineState> {
        let cfg: AppConfig = serde_json::from_value(serde_json::json!({
            "deviceId":"sender", "deviceName":"test", "targetFolder":dir,
            "notifications":false, "autoStart":false, "apiKey":"test", "apiPort":52520,
            "pairedDevices":[{"id":"sender","originalName":"test","customName":"test",
                "ip":"127.0.0.1","port":52520,"pairedAt":"","lastSeen":0}]
        }))
        .unwrap();
        Arc::new(EngineState::new(cfg, AppLogger::new()))
    }

    #[tokio::test]
    async fn airbridge_roundtrip_and_session_rotation() {
        let dir = tempfile::tempdir().unwrap();
        let state = transfer_state(dir.path());
        let router = http_routes(state.clone());
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", socket.local_addr().unwrap());
        let task = tokio::spawn(async move {
            axum::serve(socket, router.into_make_service_with_connect_info::<SocketAddr>()).await.unwrap();
        });
        let token = state.mobile_token().await;
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let page = client.get(format!("{base}/mobile?token={token}")).send().await.unwrap();
        assert!(page.status().is_success());
        let name = "Тест + 20%25.bin";
        let encoded = urlencoding::encode(name);
        let data = vec![17u8; 512 * 1024 + 1];
        let upload = client.post(format!("{base}/api/mobile/upload"))
            .header("x-mobile-token", &token).header("x-filename", encoded.as_ref())
            .body(data.clone()).send().await.unwrap();
        assert_eq!(upload.status(), StatusCode::OK);
        assert!(state.mobile_queue.read().await.is_empty());
        crate::transfer::execute_peer_transfer(state.clone(),
            vec![dir.path().join(name).to_string_lossy().into_owned()],Some("mobile-web".into())).await.unwrap();
        let list = client.get(format!("{base}/api/mobile/files?token={token}")).send()
            .await.unwrap().json::<serde_json::Value>().await.unwrap();
        assert_eq!(list["files"][0]["name"], name);
        let url = format!("{base}/api/mobile/download/{encoded}?token={token}");
        let downloaded = client.get(&url).send().await.unwrap().error_for_status().unwrap().bytes().await.unwrap();
        assert_eq!(downloaded.as_ref(),data.as_slice());
        state.regenerate_mobile_session_token().await;
        assert_eq!(client.get(url).send().await.unwrap().status(),StatusCode::UNAUTHORIZED);
        assert!(state.mobile_queue.read().await.is_empty());
        task.abort();
    }

    #[tokio::test]
    async fn pairing_approval_and_rejection() {
        let dir = tempfile::tempdir().unwrap();
        let state = transfer_state(dir.path());
        for (approved, upgrade) in [(false, false), (true, false), (false, true), (true, true)] {
            let request = serde_json::from_value(serde_json::json!({
                "deviceId":"pc-test", "deviceName":"Laptop", "authToken":if upgrade { "new" } else { "test-token" },
                "tlsCertificate":upgrade.then_some("cert"), "port":52520
            })).unwrap();
            let task = tokio::spawn(handle_pair(ConnectInfo("127.0.0.1:5000".parse().unwrap()),
                State(state.clone()), upgrade.then_some(axum::Extension(SecureTransport)), Json(request)));
            let reply = tokio::time::timeout(std::time::Duration::from_secs(2), async {
                loop {
                    let mut requests = state.pending_pairing_requests.lock().await;
                    if let Some(key) = requests.keys().next().cloned() {
                        break requests.remove(&key).unwrap();
                    }
                    drop(requests);
                    tokio::task::yield_now().await;
                }
            }).await.unwrap();
            reply.send(approved).unwrap();
            let response = task.await.unwrap().into_response();
            assert_eq!(response.status(), if approved { StatusCode::OK } else { StatusCode::FORBIDDEN });
            let cfg = state.config.read().await;
            assert_eq!(cfg.paired_devices.iter().any(|p| p.id == "pc-test"), approved || upgrade);
            if upgrade {
                let saved = crate::config::load_config().unwrap();
                let peer = saved.paired_devices.iter().find(|p| p.id == "pc-test").unwrap();
                assert_eq!(peer.tls_certificate.as_deref(), approved.then_some("cert"));
                assert_eq!(peer.auth_token.as_deref(), Some(if approved { "new" } else { "test-token" }));
            }
        }
    }

    #[tokio::test]
    async fn https_authenticated_upload() {
        let dir = tempfile::tempdir().unwrap();
        let state = transfer_state(dir.path());
        let router = Router::new()
            .route("/api/upload", post(handle_upload))
            .layer(axum::Extension(SecureTransport))
            .with_state(state.clone());
        let (cert, addr) =
            crate::secure::listen(dir.path(), "127.0.0.1:0".parse().unwrap(), router)
                .await
                .unwrap();
        {
            let mut cfg = state.config.write().await;
            cfg.paired_devices[0].auth_token = Some("secret".into());
            cfg.paired_devices[0].tls_certificate = Some(cert.clone());
        }
        let mut headers = HeaderMap::new();
        headers.insert("x-device-id", "sender".parse().unwrap());
        headers.insert("x-auth-token", "secret".parse().unwrap());
        headers.insert("x-filename", "saved.bin".parse().unwrap());
        assert!(matches!(
            handle_upload(None, State(state.clone()), headers.clone(), Body::empty()).await,
            Err((StatusCode::FORBIDDEN, _))
        ));
        let client = crate::secure::client("127.0.0.1", &cert).unwrap();
        let url = format!("https://macdrop.invalid:{}/api/upload", addr.port());
        let res = client
            .post(url)
            .headers(headers)
            .body("abc")
            .send()
            .await
            .unwrap();
        assert!(res.status().is_success());
        assert_eq!(
            res.headers()["x-content-sha256"],
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(std::fs::read(dir.path().join("saved.bin")).unwrap(), b"abc");
    }

    #[tokio::test]
    async fn replay_and_limits() {
        let dir = tempfile::tempdir().unwrap();
        let state = transfer_state(dir.path());
        let mut headers = HeaderMap::new();
        headers.insert("x-device-id", "sender".parse().unwrap());
        headers.insert("x-filename", "test.bin".parse().unwrap());
        headers.insert(
            "x-transfer-id",
            uuid::Uuid::new_v4().to_string().parse().unwrap(),
        );
        let send = || {
            handle_upload(
                None,
                State(state.clone()),
                headers.clone(),
                Body::from("abc"),
            )
        };
        let permits = state.slots.acquire_many(4).await.unwrap();
        assert!(matches!(
            send().await,
            Err((StatusCode::TOO_MANY_REQUESTS, _))
        ));
        drop(permits);
        let first = send().await.unwrap().into_response();
        assert_eq!(
            first.headers()["x-content-sha256"],
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let second = send().await.unwrap().into_response();
        assert_eq!(second.headers()["x-macdrop-replay"], "1");
        assert_eq!(state.history.read().await.len(), 1);
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
        headers.remove("x-transfer-id");
        headers.insert("content-length", u64::MAX.into());
        let res = handle_upload(None, State(state.clone()), headers, Body::empty()).await;
        assert!(matches!(res, Err((StatusCode::INSUFFICIENT_STORAGE, _))));
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }

    #[tokio::test]
    async fn expires_and_revokes() {
        let dir = tempfile::tempdir().unwrap();
        let state = transfer_state(dir.path());
        let first = state.mobile_session(false).await;
        state.mobile.write().await.expires = tokio::time::Instant::now();
        let second = state.mobile_session(false).await;
        assert_ne!(first.token, second.token);
        assert!(first.revoked.is_cancelled());
        state.regenerate_mobile_session_token().await;
        assert!(second.revoked.is_cancelled());
    }

    #[tokio::test]
    async fn cancel_pending_upload() {
        let dir = tempfile::tempdir().unwrap();
        let state = transfer_state(dir.path());
        let (ready, started) = tokio::sync::oneshot::channel();
        let stream = futures_util::stream::once(async move {
            ready.send(()).unwrap();
            Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"partial"))
        })
        .chain(futures_util::stream::pending());
        let target = dir.path().join("pending");
        let receiver = state.clone();
        let task = tokio::spawn(async move {
            receive_upload(
                &receiver,
                &HeaderMap::new(),
                Body::from_stream(stream),
                &target,
                "peer",
                "test",
            )
            .await
        });
        started.await.unwrap();
        state.active.lock().unwrap().last().unwrap().cancel();
        let result = tokio::time::timeout(std::time::Duration::from_secs(3), task)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(result, Err((StatusCode::CONFLICT, _))));
        assert!(state.active.lock().unwrap().is_empty());
        assert!(dir.path().read_dir().unwrap().next().is_none());
    }

    #[tokio::test]
    async fn upload_auth_and_mobile_stream() {
        let dir = tempfile::tempdir().unwrap();
        let state = transfer_state(dir.path());
        state.config.write().await.paired_devices[0].auth_token = Some("secret".into());
        let mut headers = HeaderMap::new();
        headers.insert("x-device-id", "sender".parse().unwrap());
        headers.insert("x-filename", urlencoding::encode("пример%20.bin").parse().unwrap());
        let denied = handle_upload(None, State(state.clone()), headers.clone(), Body::from("bad")).await;
        assert!(matches!(denied, Err((StatusCode::UNAUTHORIZED, _))));
        let mobile = |headers| {
            handle_mobile_upload(
                State(state.clone()),
                headers,
                Query(MobileQuery { token: None }),
                Body::from("phone"),
            )
        };
        assert!(matches!(
            mobile(headers.clone()).await,
            Err((StatusCode::UNAUTHORIZED, _))
        ));
        assert!(dir.path().read_dir().unwrap().next().is_none());
        headers.insert(
            "x-mobile-token",
            state.mobile_token().await.parse().unwrap(),
        );
        let _ = mobile(headers.clone()).await.unwrap();
        let path = dir.path().join("пример%20.bin");
        assert_eq!(fs::read(&path).unwrap(), b"phone");
        crate::transfer::execute_peer_transfer(
            state.clone(),
            vec![path.to_string_lossy().into_owned()],
            Some("mobile-web".into()),
        )
        .await
        .unwrap();
        let response = handle_mobile_download(
            State(state.clone()),
            headers,
            Query(MobileQuery { token: None }),
            AxumPath("пример%20.bin".into()),
        )
        .await
        .unwrap();
        assert!(response.headers()[header::CONTENT_DISPOSITION].to_str().unwrap().contains("%2520"));
        let data = axum::body::to_bytes(response.into_body(), 10)
            .await
            .unwrap();
        assert_eq!(&data[..], b"phone");
        assert!(state.active.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn fallback_reopens_source_and_cancel_stops_retry() {
        use crate::transfer::send_with_fallback;
        let dir = tempfile::tempdir().unwrap();
        let state = transfer_state(dir.path());
        let primary = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let alternate = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = primary.local_addr().unwrap().port();
        let alt = alternate.local_addr().unwrap().port();
        state.discovered_peers.write().await.insert(
            "peer".into(),
            DiscoveredPeer {
                id: "peer".into(),
                name: "peer".into(),
                device_id: "peer".into(),
                device_name: "peer".into(),
                ip: "127.0.0.1".into(),
                port,
                last_seen: 0,
                platform: None,
                is_paired: false,
            },
        );
        let failed = Arc::new(tokio::sync::Semaphore::new(0));
        let signal = failed.clone();
        let reject = Router::new().route(
            "/api/upload",
            post(move |body: Body| {
                let signal = signal.clone();
                async move {
                    let mut stream = body.into_data_stream();
                    while let Some(chunk) = stream.next().await {
                        chunk.unwrap();
                    }
                    signal.add_permits(1);
                    StatusCode::SERVICE_UNAVAILABLE
                }
            }),
        );
        let accept = Router::new()
            .route("/api/upload", post(handle_upload))
            .with_state(state.clone());
        let a = tokio::spawn(async move { axum::serve(primary, reject).await.unwrap() });
        let b = tokio::spawn(async move { axum::serve(alternate, accept).await.unwrap() });
        let path = dir.path().join("файл.bin");
        let data = vec![17; 600_001];
        fs::write(&path, &data).unwrap();
        let send = || {
            send_with_fallback(
                state.clone(),
                vec![path.to_string_lossy().into_owned()],
                Some("peer".into()),
                move |_| alt,
            )
        };
        send().await.unwrap();
        assert_eq!(fs::read(dir.path().join("файл (1).bin")).unwrap(), data);
        assert_eq!(failed.available_permits(), 2);
        failed.acquire_many(2).await.unwrap().forget();
        let pending = tokio::spawn(send());
        let permit = tokio::time::timeout(std::time::Duration::from_secs(3), failed.acquire())
            .await
            .unwrap()
            .unwrap();
        permit.forget();
        state.active.lock().unwrap().last().unwrap().cancel();
        assert!(pending.await.unwrap().is_err());
        assert_eq!(
            state.history.read().await.last().unwrap().status,
            "cancelled"
        );
        assert!(state.active.lock().unwrap().is_empty());
        assert_eq!(failed.available_permits(), 0);
        a.abort();
        b.abort();
    }
}
