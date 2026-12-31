use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, State, Window};

use crate::config::{AppConfig, PairedDevice};
use crate::engine::{chrono_like_now, DiscoveredPeer, EngineState, EngineStatus, HistoryEntry};
use crate::logger::LogEntry;

#[tauri::command]
pub async fn get_config(state: State<'_, Arc<EngineState>>) -> Result<AppConfig, String> {
    let cfg = state.config.read().await;
    Ok(cfg.clone())
}

#[tauri::command]
pub async fn save_config(
    state: State<'_, Arc<EngineState>>,
    config: serde_json::Value,
) -> Result<AppConfig, String> {
    let map = config.as_object().ok_or("Invalid settings")?;
    let folder = map.get("targetFolder").and_then(Value::as_str);
    if let Some(path) = folder {
        let path = PathBuf::from(path);
        if !path.is_absolute() { return Err("Укажите полный путь к папке".into()); }
        tempfile::NamedTempFile::new_in(path).map_err(|e| format!("Нет доступа к папке: {e}"))?;
    }
    // UI snapshots may contain stale pairing data or the virtual phone.
    let mut current = state.config.write().await;
    let mut cfg = current.clone();
    if let Some(path) = folder { cfg.target_folder = path.into(); }
    if let Some(value) = map.get("notifications").and_then(Value::as_bool) { cfg.notifications = value; }
    if let Some(value) = map.get("language").and_then(Value::as_str) { cfg.language = Some(value.into()); }
    if let Some(value) = map.get("autoStart").and_then(Value::as_bool) {
        if value != current.auto_start { crate::autostart::set_system_autostart(value)?; }
        cfg.auto_start = value;
    }
    if let Err(error) = crate::config::try_save_config(&cfg) {
        if cfg.auto_start != current.auto_start {
            let _ = crate::autostart::set_system_autostart(current.auto_start);
        }
        return Err(error.to_string());
    }
    #[cfg(target_os = "macos")]
    if cfg.notifications && !current.notifications {
        crate::notifications::enable();
    }
    *current = cfg.clone();
    state.logger.info("Config", "Configuration saved", None);
    Ok(cfg.clone())
}

#[tauri::command]
pub async fn get_status(state: State<'_, Arc<EngineState>>) -> Result<EngineStatus, String> {
    Ok(state.get_status().await)
}

#[tauri::command]
pub async fn select_folder(state: State<'_, Arc<EngineState>>) -> Result<String, String> {
    let starting_dir = {
        let cfg = state.config.read().await;
        if !cfg.target_folder.is_empty() && std::path::Path::new(&cfg.target_folder).exists() {
            cfg.target_folder.clone()
        } else {
            dirs::download_dir()
                .or_else(dirs::home_dir)
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default()
        }
    };

    #[cfg(target_os = "macos")]
    unsafe {
        use objc2::runtime::AnyObject;
        let ns_app: *mut AnyObject = objc2::msg_send![objc2::class!(NSApplication), sharedApplication];
        if !ns_app.is_null() {
            let () = objc2::msg_send![ns_app, activateIgnoringOtherApps: true];
        }
    }

    let mut dialog = rfd::AsyncFileDialog::new().set_title("Выберите папку для сохранения");
    if !starting_dir.is_empty() {
        dialog = dialog.set_directory(&starting_dir);
    }
    let res = dialog.pick_folder().await;
    if let Some(folder) = res {
        Ok(folder.path().to_string_lossy().to_string())
    } else {
        Ok("".to_string())
    }
}

#[tauri::command]
pub async fn open_folder(state: State<'_, Arc<EngineState>>) -> Result<bool, String> {
    let target = {
        let cfg = state.config.read().await;
        cfg.target_folder.clone()
    };
    if let Err(e) = open::that(&target) {
        state.logger.warn("System", "Failed to open target folder", Some(e.to_string()));
        return Ok(false);
    }
    Ok(true)
}

#[tauri::command]
pub async fn open_file(
    state: State<'_, Arc<EngineState>>,
    filename: String,
) -> Result<bool, String> {
    let target = {
        let cfg = state.config.read().await;
        let root = PathBuf::from(&cfg.target_folder).canonicalize().map_err(|e| e.to_string())?;
        let path = root.join(&filename).canonicalize().map_err(|e| e.to_string())?;
        if !path.starts_with(&root) || !path.is_file() { return Err("Invalid file path".into()); }
        path
    };
    if let Err(e) = open::that(&target) {
        state.logger.warn("System", "Failed to open file", Some(e.to_string()));
        return Ok(false);
    }
    Ok(true)
}

#[tauri::command]
pub async fn get_logs(
    state: State<'_, Arc<EngineState>>,
    limit: Option<usize>,
) -> Result<Vec<LogEntry>, String> {
    Ok(state.logger.get_logs(limit))
}

#[tauri::command]
pub async fn clear_logs(state: State<'_, Arc<EngineState>>) -> Result<bool, String> {
    let cleared = state.logger.clear_logs();
    if let Ok(guard) = state.app_handle.try_read() {
        if let Some(app) = guard.as_ref() {
            use tauri::Emitter;
            let _ = app.emit("logs-cleared", ());
        }
    }
    Ok(cleared)
}

#[tauri::command]
pub async fn open_logs_folder(state: State<'_, Arc<EngineState>>) -> Result<bool, String> {
    let dir = state.logger.get_log_dir();
    if let Err(e) = open::that(&dir) {
        state.logger.warn("System", "Failed to open log folder", Some(e.to_string()));
        return Ok(false);
    }
    Ok(true)
}

#[tauri::command]
pub async fn get_mobile_share_info(
    state: State<'_, Arc<EngineState>>,
) -> Result<Value, String> {
    let token = state.mobile_token().await;
    let cfg = state.config.read().await;
    let ips = crate::net_utils::get_local_network_ips();
    let primary_ip = ips.first().cloned().unwrap_or_else(|| "127.0.0.1".to_string());

    let url = format!("http://{}:{}/mobile?token={}", primary_ip, cfg.api_port, token);

    Ok(serde_json::json!({
        "ips": ips,
        "port": cfg.api_port,
        "token": token,
        "url": url,
        "computerName": cfg.device_name
    }))
}

#[tauri::command]
pub async fn regenerate_mobile_token(
    state: State<'_, Arc<EngineState>>,
) -> Result<Value, String> {
    let _ = state.regenerate_mobile_session_token().await;
    get_mobile_share_info(state).await
}

#[tauri::command]
pub async fn get_discovered_peers(
    state: State<'_, Arc<EngineState>>,
) -> Result<Vec<DiscoveredPeer>, String> {
    let peers = state.discovered_peers.read().await;
    Ok(peers.values().cloned().collect())
}

#[tauri::command]
pub async fn scan_nearby_peers(
    state: State<'_, Arc<EngineState>>,
) -> Result<Vec<DiscoveredPeer>, String> {
    crate::discovery::trigger_manual_scan(state.inner().clone()).await;
    get_discovered_peers(state).await
}

#[tauri::command]
pub async fn respond_pairing_request(
    state: State<'_, Arc<EngineState>>,
    request_id: String,
    approved: bool,
) -> Result<bool, String> {
    let tx = {
        let mut map = state.pending_pairing_requests.lock().await;
        map.remove(&request_id)
    };
    if let Some(sender) = tx {
        let _ = sender.send(approved);
        Ok(true)
    } else {
        Ok(false)
    }
}

#[tauri::command]
pub async fn pair_device(
    state: State<'_, Arc<EngineState>>,
    input: String,
) -> Result<Value, String> {
    let raw = input.trim();
    if raw.is_empty() {
        return Ok(serde_json::json!({
            "success": false,
            "error": "Введите IP-адрес или имя устройства"
        }));
    }

    // Strip http:// or https:// prefix
    let clean = raw
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_end_matches('/')
        .trim();

    let has_explicit_port = clean.contains(':');
    let mut target_ip = String::new();
    let mut target_port: u16 = 52520;

    if has_explicit_port {
        let addr = clean.parse::<std::net::SocketAddrV4>().map_err(|_| "Неверный IPv4-адрес или порт")?;
        if addr.port() == 0 { return Err("Неверный порт".into()); }
        target_ip = addr.ip().to_string();
        target_port = addr.port();
    } else if let Ok(ip) = clean.parse::<std::net::Ipv4Addr>() {
        target_ip = ip.to_string();
    } else if clean.eq_ignore_ascii_case("localhost") {
        target_ip = "127.0.0.1".to_string();
    } else if clean.is_empty() || clean.contains('/') || (clean.contains('.') && clean.chars().all(|c| c.is_ascii_digit() || c == '.')) {
        return Err("Неверный адрес устройства".into());
    }

    // If port was NOT explicitly specified, check if this IP is known in discovered_peers or paired_devices!
    if !has_explicit_port && !target_ip.is_empty() {
        let peers = state.discovered_peers.read().await;
        if let Some(p) = peers.values().find(|p| p.ip == target_ip) {
            target_port = p.port;
        } else {
            let cfg = state.config.read().await;
            if let Some(p) = cfg.paired_devices.iter().find(|d| d.ip == target_ip) {
                target_port = p.port;
            }
        }
    }

    // If not direct IP, look up peer in discovered_peers
    if target_ip.is_empty() {
        let peers = state.discovered_peers.read().await;
        let matched = peers.values().find(|p| {
            p.device_id.eq_ignore_ascii_case(clean)
                || p.id.eq_ignore_ascii_case(clean)
                || p.device_name.eq_ignore_ascii_case(clean)
                || p.name.eq_ignore_ascii_case(clean)
                || p.ip == clean
        });

        if let Some(p) = matched {
            target_ip = p.ip.clone();
            target_port = p.port;
        } else {
            let cfg = state.config.read().await;
            if let Some(p) = cfg.paired_devices.iter().find(|d| {
                d.id.eq_ignore_ascii_case(clean)
                    || d.custom_name.eq_ignore_ascii_case(clean)
                    || d.original_name.eq_ignore_ascii_case(clean)
                    || d.ip == clean
            }) {
                target_ip = p.ip.clone();
                target_port = p.port;
            }
        }
    }

    // If not in cache, actively trigger fast subnet probe
    if target_ip.is_empty() {
        state.logger.info("Pairing", &format!("Device \"{}\" not in UDP discovery cache. Scanning local subnet...", clean), None);
        crate::discovery::probe_subnet(state.inner().clone()).await;

        let peers = state.discovered_peers.read().await;
        let clean_upper = clean.to_uppercase();
        let matched = peers.values().find(|p| {
            let p_id = p.device_id.to_uppercase();
            p.device_id.eq_ignore_ascii_case(clean)
                || p.id.eq_ignore_ascii_case(clean)
                || p.device_name.eq_ignore_ascii_case(clean)
                || p.name.eq_ignore_ascii_case(clean)
                || p.ip == clean
                || p_id.ends_with(&format!("-{}", clean_upper))
                || p_id.replace("MAC-", "").replace("PC-", "") == clean_upper
        });

        if let Some(p) = matched {
            target_ip = p.ip.clone();
            target_port = p.port;
        }
    }

    if target_ip.is_empty() {
        return Ok(serde_json::json!({
            "success": false,
            "error": format!("Устройство \"{}\" не найдено в сети. Убедитесь, что оба устройства подключены к одной сети, или введите IP-адрес напрямую.", clean)
        }));
    }

    let (device_id, device_name, our_port, wan_ip) = {
        let cfg = state.config.read().await;
        (cfg.device_id.clone(), cfg.device_name.clone(), cfg.api_port, cfg.wan_ip.clone())
    };

    let local_token: String = {
        use rand::Rng;
        let mut rng = rand::rng();
        let token_bytes: Vec<u8> = (0..24).map(|_| rng.random()).collect();
        token_bytes.iter().map(|b| format!("{:02x}", b)).collect()
    };

    let our_ip = crate::net_utils::get_local_network_ips()
        .first()
        .cloned()
        .or_else(|| local_ip_address::local_ip().ok().map(|ip| ip.to_string()))
        .unwrap_or_default();

    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(35))
        .build()
        .map_err(|e| e.to_string())?;
    let saved = state
        .config
        .read()
        .await
        .paired_devices
        .iter()
        .find(|p| p.ip == target_ip || p.id == clean)
        .and_then(|p| p.tls_certificate.clone());
    // First pairing trusts the certificate advertised on the local network.
    let certificate = if saved.is_some() {
        saved
    } else {
        let probe = |port| {
            http.get(format!("http://{target_ip}:{port}/api/status"))
                .timeout(Duration::from_secs(3))
                .send()
        };
        let mut status = probe(target_port).await;
        if !has_explicit_port && status.is_err() && matches!(target_port, 52520 | 8384) {
            target_port = if target_port == 52520 { 8384 } else { 52520 };
            status = probe(target_port).await;
        }
        let response = status.map_err(|e| crate::net_utils::connection_error(&e))?;
        if response.status().is_success() {
            let primary = response.json::<Value>().await.map_err(|e| e.to_string())?;
            let mut cert = primary["tlsCertificate"].as_str().map(String::from);
            // An older instance may occupy the main port while Tauri serves the other.
            if cert.is_none() && !has_explicit_port && matches!(target_port, 52520 | 8384) {
                let other = if target_port == 52520 { 8384 } else { 52520 };
                if let Ok(reply) = probe(other).await.and_then(|r| r.error_for_status()) {
                    if let Ok(second) = reply.json::<Value>().await {
                        cert = matching_certificate(&primary, &second);
                        if cert.is_some() {
                            target_port = other;
                        }
                    }
                }
            }
            cert
        } else {
            None
        }
    };
    let mut actual_port = target_port;
    let (client, url, our_cert) = if let Some(cert) = &certificate {
        let identity = state
            .certificate
            .read()
            .await
            .clone()
            .ok_or("HTTPS unavailable")?;
        (
            crate::secure::client(&target_ip, cert)?,
            crate::secure::endpoint("pair"),
            Some(identity),
        )
    } else {
        (
            http,
            format!("http://{target_ip}:{actual_port}/api/pair"),
            None,
        )
    };

    let payload = serde_json::json!({
        "deviceId": device_id,
        "deviceName": device_name,
        "authToken": local_token,
        "tlsCertificate": our_cert,
        "ip": our_ip,
        "port": our_port,
        "wanIp": wan_ip,
        "remotePort": our_port,
        "platform": if cfg!(target_os = "macos") { "darwin" } else { "win32" }
    });

    state.logger.info("Pairing", &format!("Initiating pairing handshake with {}:{}", target_ip, actual_port), None);

    let mut resp = client.post(&url).timeout(Duration::from_secs(35)).json(&payload).send().await;

    // Retry up to 2 times with 350ms delay if connection failed and was not a timeout
    if resp.is_err() && !resp.as_ref().err().map(|e| e.is_timeout()).unwrap_or(false) {
        for attempt in 1..=2 {
            tokio::time::sleep(Duration::from_millis(350)).await;
            state.logger.info("Pairing", &format!("Retrying handshake with {}:{} (attempt {})", target_ip, actual_port, attempt + 1), None);
            let retry_res = client.post(&url).timeout(Duration::from_secs(35)).json(&payload).send().await;
            if retry_res.is_ok() {
                resp = retry_res;
                break;
            }
        }
    }

    // Automatic fallback between standard ports 52520 <-> 8384 if initial connection failed and was not a timeout
    if resp.is_err() && !resp.as_ref().err().map(|e| e.is_timeout()).unwrap_or(false) {
        if !has_explicit_port && certificate.is_none() && (actual_port == 52520 || actual_port == 8384) {
            let fallback_port = if actual_port == 52520 { 8384 } else { 52520 };
            let fallback_url = format!("http://{}:{}/api/pair", target_ip, fallback_port);
            state.logger.info("Pairing", &format!("Handshake on port {} failed, attempting fallback port {}:{}", actual_port, target_ip, fallback_port), None);
            let fb_res = client.post(&fallback_url).json(&payload).send().await;
            if fb_res.is_ok() {
                actual_port = fallback_port;
                resp = fb_res;
            }
        }
    }

    let resp = match resp {
        Ok(r) => r,
        Err(err) => {
            let msg = if err.is_timeout() {
                "Таймаут подключения: удаленное устройство не ответило вовремя или отклонило запрос".to_string()
            } else {
                format!("Не удалось подключиться к {}. {}", target_ip, crate::net_utils::connection_error(&err))
            };
            state.logger.error("Pairing", &msg, None);
            return Ok(serde_json::json!({
                "success": false,
                "error": msg
            }));
        }
    };

    let status = resp.status();
    if status.is_success() {
        let body: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
        let peer_device_id = body.get("deviceId").and_then(|v| v.as_str()).unwrap_or(clean).to_string();
        let peer_device_name = body.get("deviceName").and_then(|v| v.as_str()).unwrap_or("Устройство").to_string();
        let shared_token = body.get("authToken").and_then(|v| v.as_str()).map(|s| s.to_string()).unwrap_or(local_token);

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;

        let mut paired_peer = PairedDevice {
            id: peer_device_id.clone(),
            original_name: peer_device_name.clone(),
            custom_name: peer_device_name.clone(),
            ip: target_ip.clone(),
            port: actual_port,
            remote_ip: body["wanIp"].as_str().and_then(|v| v.parse::<std::net::Ipv4Addr>().ok()).map(|ip| ip.to_string()),
            remote_port: Some(if certificate.is_some() { crate::secure::PORT } else { actual_port }),
            paired_at: chrono_like_now(),
            last_seen: now,
            receive_enabled: Some(true),
            connection_mode: Some("local".to_string()),
            auth_token: Some(shared_token),
            tls_certificate: certificate,
            platform: None,
        };

        {
            let mut current = state.config.write().await;
            let mut cfg = current.clone();
            if let Some(existing) = cfg.paired_devices.iter_mut().find(|d| d.id == peer_device_id) {
                if existing.tls_certificate.is_some() && existing.tls_certificate != paired_peer.tls_certificate {
                    return Err("Peer certificate changed".into());
                }
                existing.tls_certificate = paired_peer.tls_certificate.clone();
                existing.ip = target_ip.clone();
                existing.port = actual_port;
                if body.get("wanIp").is_some() {
                    existing.remote_ip = paired_peer.remote_ip.clone();
                    existing.remote_port = paired_peer.remote_port;
                }
                existing.original_name = peer_device_name.clone();
                existing.auth_token = paired_peer.auth_token.clone();
                existing.last_seen = now;
                existing.connection_mode = Some("local".to_string());
                paired_peer = existing.clone();
            } else {
                paired_peer.port = actual_port;
                cfg.paired_devices.push(paired_peer.clone());
            }
            crate::config::try_save_config(&cfg)
                .map_err(|e| format!("Не удалось сохранить привязку: {e}"))?;
            *current = cfg;
        }

        state.logger.info("Pairing", &format!("Successfully paired with device \"{}\" ({}:{})", peer_device_name, target_ip, actual_port), None);

        state.emit_status_changed().await;

        Ok(serde_json::json!({
            "success": true,
            "peer": paired_peer
        }))
    } else if status == reqwest::StatusCode::FORBIDDEN {
        let mut err_msg = "Сопряжение отклонено пользователем на удаленном устройстве".to_string();
        if let Ok(body) = resp.json::<serde_json::Value>().await {
            if let Some(e) = body.get("error").and_then(|v| v.as_str()) {
                err_msg = e.to_string();
            }
        }
        state.logger.warn("Pairing", &err_msg, None);
        Ok(serde_json::json!({
            "success": false,
            "error": err_msg
        }))
    } else if status == reqwest::StatusCode::REQUEST_TIMEOUT {
        state.logger.warn("Pairing", "Pairing request timed out", None);
        Ok(serde_json::json!({
            "success": false,
            "error": "Время ожидания подтверждения сопряжения истекло"
        }))
    } else {
        let err_msg = format!("Сервер вернул ошибку: HTTP {}", status);
        state.logger.error("Pairing", &err_msg, None);
        Ok(serde_json::json!({
            "success": false,
            "error": err_msg
        }))
    }
}

#[tauri::command]
pub async fn unpair_device(
    state: State<'_, Arc<EngineState>>,
    device_id: Option<String>,
) -> Result<bool, String> {
    if device_id.as_deref() == Some("mobile-web") {
        state.regenerate_mobile_session_token().await;
        return Ok(true);
    }
    {
        let mut cfg = state.config.write().await;
        if let Some(id) = &device_id {
            cfg.paired_devices.retain(|d| &d.id != id);
            crate::config::save_config(&cfg);
            state.logger.info("Pairing", "Device unpaired", Some(id.clone()));
        } else {
            cfg.paired_devices.clear();
            crate::config::save_config(&cfg);
            state.logger.info("Pairing", "All devices unpaired", None);
        }
    }
    state.emit_status_changed().await;
    Ok(true)
}

#[tauri::command]
pub async fn update_device_name(
    state: State<'_, Arc<EngineState>>,
    device_id: String,
    new_name: String,
) -> Result<bool, String> {
    let mut updated = false;
    {
        let mut cfg = state.config.write().await;
        if let Some(device) = cfg.paired_devices.iter_mut().find(|d| d.id == device_id) {
            device.custom_name = new_name;
            crate::config::save_config(&cfg);
            updated = true;
        }
    }
    if updated {
        state.emit_status_changed().await;
        return Ok(true);
    }
    Ok(false)
}

#[tauri::command]
pub async fn remove_device(
    state: State<'_, Arc<EngineState>>,
    device_id: String,
) -> Result<bool, String> {
    unpair_device(state, Some(device_id)).await
}

#[tauri::command]
pub async fn toggle_device_receive(
    state: State<'_, Arc<EngineState>>,
    device_id: String,
    enabled: bool,
) -> Result<bool, String> {
    let mut updated = false;
    {
        let mut cfg = state.config.write().await;
        if let Some(device) = cfg.paired_devices.iter_mut().find(|d| d.id == device_id) {
            device.receive_enabled = Some(enabled);
            crate::config::save_config(&cfg);
            updated = true;
        }
    }
    if updated {
        state.emit_status_changed().await;
        return Ok(true);
    }
    Ok(false)
}

#[tauri::command]
pub async fn get_device_history(
    state: State<'_, Arc<EngineState>>,
    device_id: String,
) -> Result<Vec<HistoryEntry>, String> {
    let history = state.history.read().await;
    let mut filtered: Vec<HistoryEntry> = history
        .iter()
        .filter(|h| h.peer_device_id == device_id)
        .cloned()
        .collect();
    filtered.extend(state.running.lock().unwrap().values().filter(|h| h.peer_device_id == device_id).cloned());
    filtered.sort_by_key(|entry| std::cmp::Reverse(entry.timestamp));
    Ok(filtered)
}

#[tauri::command]
pub async fn toggle_autostart(
    state: State<'_, Arc<EngineState>>,
    enable: bool,
) -> Result<bool, String> {
    save_config(state, serde_json::json!({"autoStart":enable})).await?;
    Ok(true)
}

#[tauri::command]
pub async fn minimize_window(window: Window) -> Result<(), String> {
    window.minimize().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn maximize_window(window: Window) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let is_fs = window.is_fullscreen().unwrap_or(false);
        window.set_fullscreen(!is_fs).map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        if window.is_maximized().unwrap_or(false) {
            window.unmaximize().map_err(|e| e.to_string())
        } else {
            window.maximize().map_err(|e| e.to_string())
        }
    }
}

#[tauri::command]
pub async fn fill_window(window: Window) -> Result<(), String> {
    if window.is_maximized().unwrap_or(false) {
        window.unmaximize().map_err(|e| e.to_string())
    } else {
        window.maximize().map_err(|e| e.to_string())
    }
}

#[tauri::command]
pub async fn close_window(window: Window) -> Result<(), String> {
    window.close().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn start_dragging(window: Window) -> Result<(), String> {
    window.start_dragging().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn resize_window(
    window: Window,
    width: f64,
    height: f64,
) -> Result<(), String> {
    let size = tauri::LogicalSize::new(width, height);
    window.set_size(size).map_err(|e| e.to_string())
}

#[cfg(target_os = "macos")]
fn nsstring_from_str(s: &str) -> *mut objc2::runtime::AnyObject {
    unsafe {
        let c_str = std::ffi::CString::new(s).unwrap_or_default();
        objc2::msg_send![objc2::class!(NSString), stringWithUTF8String: c_str.as_ptr()]
    }
}

#[cfg(target_os = "macos")]
fn pick_files_and_folders_native(starting_dir: &str) -> Vec<String> {
    unsafe {
        use objc2::runtime::AnyObject;

        let ns_app: *mut AnyObject = objc2::msg_send![objc2::class!(NSApplication), sharedApplication];
        if !ns_app.is_null() {
            let () = objc2::msg_send![ns_app, activateIgnoringOtherApps: true];
        }

        let panel: *mut AnyObject = objc2::msg_send![objc2::class!(NSOpenPanel), openPanel];
        if panel.is_null() {
            return Vec::new();
        }

        // Enable choosing both files and directories, plus multi-selection
        let () = objc2::msg_send![panel, setCanChooseFiles: true];
        let () = objc2::msg_send![panel, setCanChooseDirectories: true];
        let () = objc2::msg_send![panel, setAllowsMultipleSelection: true];
        let () = objc2::msg_send![panel, setCanCreateDirectories: false];

        // Prompt button label
        let prompt_ns = nsstring_from_str("Выбрать");
        if !prompt_ns.is_null() {
            let () = objc2::msg_send![panel, setPrompt: prompt_ns];
        }

        // Title and message
        let title_ns = nsstring_from_str("Выберите файлы и папки для отправки");
        if !title_ns.is_null() {
            let () = objc2::msg_send![panel, setMessage: title_ns];
        }

        // Starting directory
        if !starting_dir.is_empty() {
            let dir_ns = nsstring_from_str(starting_dir);
            if !dir_ns.is_null() {
                let dir_url: *mut AnyObject = objc2::msg_send![
                    objc2::class!(NSURL),
                    fileURLWithPath: dir_ns
                ];
                if !dir_url.is_null() {
                    let () = objc2::msg_send![panel, setDirectoryURL: dir_url];
                }
            }
        }

        let res: isize = objc2::msg_send![panel, runModal];
        if res == 1 { // NSModalResponseOK
            let urls: *mut AnyObject = objc2::msg_send![panel, URLs];
            if urls.is_null() {
                return Vec::new();
            }
            let count: usize = objc2::msg_send![urls, count];
            let mut result = Vec::with_capacity(count);
            for i in 0..count {
                let url: *mut AnyObject = objc2::msg_send![urls, objectAtIndex: i];
                if !url.is_null() {
                    let path: *mut AnyObject = objc2::msg_send![url, path];
                    if !path.is_null() {
                        let utf8: *const std::os::raw::c_char = objc2::msg_send![path, UTF8String];
                        if !utf8.is_null() {
                            let s = std::ffi::CStr::from_ptr(utf8).to_string_lossy().to_string();
                            result.push(s);
                        }
                    }
                }
            }
            result
        } else {
            Vec::new()
        }
    }
}

#[tauri::command]
pub async fn pick_and_send_files(
    _app: AppHandle,
    state: State<'_, Arc<EngineState>>,
    target_device_id: Option<String>,
) -> Result<bool, String> {
    let starting_dir = {
        let cfg = state.config.read().await;
        if !cfg.target_folder.is_empty() && std::path::Path::new(&cfg.target_folder).exists() {
            cfg.target_folder.clone()
        } else {
            dirs::download_dir()
                .or_else(dirs::document_dir)
                .or_else(dirs::home_dir)
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default()
        }
    };

    #[cfg(target_os = "macos")]
    let paths = {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let dir = starting_dir.clone();
        _app.run_on_main_thread(move || {
            let res = pick_files_and_folders_native(&dir);
            let _ = tx.send(res);
        }).map_err(|e| e.to_string())?;
        rx.await.map_err(|e| e.to_string())?
    };

    #[cfg(not(target_os = "macos"))]
    let paths = {
        let mut dialog = rfd::AsyncFileDialog::new().set_title("Выберите файлы и папки для отправки");
        if !starting_dir.is_empty() {
            dialog = dialog.set_directory(&starting_dir);
        }
        let files = dialog.pick_files().await;
        if let Some(file_handles) = files {
            file_handles
                .into_iter()
                .map(|h| h.path().to_string_lossy().to_string())
                .collect()
        } else {
            Vec::new()
        }
    };

    if !paths.is_empty() {
        send_dropped_files(state, paths, target_device_id).await.map(|_| true)
    } else {
        Ok(false)
    }
}

#[tauri::command]
pub async fn pick_and_send_folder(
    app: AppHandle,
    state: State<'_, Arc<EngineState>>,
    target_device_id: Option<String>,
) -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    return pick_and_send_files(app, state, target_device_id).await;

    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        let Some(folder) = rfd::AsyncFileDialog::new().pick_folder().await else {
            return Ok(false);
        };
        let path = folder.path().to_string_lossy().into_owned();
        send_dropped_files(state, vec![path], target_device_id).await.map(|_| true)
    }
}

#[tauri::command]
pub async fn send_dropped_files(
    state: State<'_, Arc<EngineState>>,
    file_paths: Vec<String>,
    target_device_id: Option<String>,
) -> Result<Value, String> {
    let file_names: Vec<String> = file_paths
        .iter()
        .map(|p| std::path::Path::new(p).file_name().and_then(|s| s.to_str()).unwrap_or(p).to_string())
        .collect();
    state.logger.info(
        "Engine",
        &format!("Sending {} file(s): {}", file_paths.len(), file_names.join(", ")),
        target_device_id.clone(),
    );

    // Only the explicit mobile-web destination may publish files to AirBridge.
    if file_paths.is_empty() { return Err("Не выбраны файлы".into()); }
    for path in &file_paths {
        tokio::fs::metadata(path).await.map_err(|e| format!("{path}: {e}"))?;
    }

    // Trigger peer network transfer in background task
    let transfer_state = state.inner().clone();
    let count = file_paths.len();
    tokio::spawn(async move {
        if let Err(error) = crate::transfer::execute_peer_transfer(
            transfer_state.clone(), file_paths, target_device_id,
        ).await {
            transfer_state.logger.warn("Transfer", &error, None);
        }
    });

    Ok(serde_json::json!({ "success": true, "count": count }))
}

#[tauri::command]
pub async fn cancel_transfer(state: State<'_, Arc<EngineState>>) -> Result<bool, String> {
    let Some(cancel) = state.active.lock().unwrap().last().cloned() else { return Ok(false) };
    cancel.cancel();
    state.logger.info("Engine", "Active transfer cancelled", None);
    Ok(true)
}


fn matching_certificate(primary: &Value, other: &Value) -> Option<String> {
    let id = primary["deviceId"].as_str()?;
    if id.is_empty() || other["deviceId"].as_str()? != id {
        return None;
    }
    other["tlsCertificate"].as_str().map(String::from)
}

#[test]
fn alternate_port_requires_same_device() {
    let primary = serde_json::json!({"deviceId":"pc"});
    let other = serde_json::json!({"deviceId":"pc","tlsCertificate":"cert"});
    assert_eq!(matching_certificate(&primary, &other).as_deref(), Some("cert"));
    assert_eq!(matching_certificate(&serde_json::json!({"deviceId":"other"}), &other), None);
    assert_eq!(matching_certificate(&primary, &primary), None);
}
