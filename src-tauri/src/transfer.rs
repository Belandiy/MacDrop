use crate::engine::{EngineState, HistoryEntry, TransferProgress};
use crate::{progress::Progress, streaming};
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

async fn request_repair(state: &EngineState, id: &str) -> String {
    use tauri::Emitter;
    if let Some(app) = state.app_handle.read().await.as_ref() {
        let _ = app.emit("pairing-required", id);
    }
    format!("Повторно свяжите устройства и подтвердите запрос на {id}. Затем повторите отправку.")
}

fn requires_upgrade(status: &serde_json::Value, id: &str) -> bool {
    status["deviceId"].as_str() == Some(id)
        && status["tlsCertificate"].as_str().is_some_and(|s| !s.is_empty())
}

pub async fn execute_peer_transfer(
    state: Arc<EngineState>,
    file_paths: Vec<String>,
    target_device_id: Option<String>,
) -> Result<bool, String> {
    send_with_fallback(state, file_paths, target_device_id, |port| {
        if port == 52520 { 8384 } else { 52520 }
    })
    .await
}

pub(crate) async fn send_with_fallback(
    state: Arc<EngineState>,
    file_paths: Vec<String>,
    target_device_id: Option<String>,
    fallback: impl FnOnce(u16) -> u16,
) -> Result<bool, String> {
    let _permit = state.outbound.acquire().await.map_err(|e| e.to_string())?;
    if target_device_id.as_deref() == Some("mobile-web") {
        let session_token = state.mobile_token().await;
        for path_str in file_paths {
            let path = PathBuf::from(&path_str);
            let mut send_filename = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let archive = if path.is_dir() {
                send_filename.push_str(".zip");
                let progress = Progress::start(
                    &state,
                    TransferProgress::new(
                        send_filename.clone(),
                        0,
                        0,
                        0.0,
                        "outgoing".into(),
                        "mobile-web".into(),
                        "Телефон (Web Drop)".into(),
                    ),
                )
                .await;
                Some(Arc::new(
                    streaming::archive(path.clone(), (*progress.cancel).clone())
                        .await
                        .map_err(|e| e.to_string())?,
                ))
            } else {
                None
            };
            let send_path = archive.as_ref().map(|p| p.to_path_buf()).unwrap_or(path);
            let total_size = fs::metadata(&send_path).map_err(|e| e.to_string())?.len();

            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64;

            state.queue_mobile(&session_token, crate::engine::MobileFileQueueItem {
                archive,
                filename: send_filename.clone(),
                path: send_path.to_string_lossy().into_owned(),
                size: total_size,
                mtime_ms: now,
            }).await?;

            // Record in history
            let entry = HistoryEntry {
                id: format!("{}-{}", now, total_size),
                filename: send_filename,
                size: total_size,
                timestamp: now,
                direction: "outgoing".to_string(),
                status: "completed".to_string(),
                peer_device_id: "mobile-web".to_string(),
                peer_name: "Телефон (Web Drop)".to_string(),
            };

            state.history.write().await.push(entry);
            state.mark_mobile_activity().await;
        }
        state.emit_status_changed().await;
        return Ok(true);
    }
    let (target_ip, mut target_port, auth_token, certificate, peer_name, peer_id, remote_ip, remote_port) = {
        let cfg = state.config.read().await;
        let discovered = state.discovered_peers.read().await;

        if let Some(ref tid) = target_device_id {
            if let Some(paired) = cfg.paired_devices.iter().find(|d| &d.id == tid) {
                // If peer is actively discovered, prefer latest live IP and port
                let (ip, port) = if let Some(disc) = discovered.get(tid) {
                    (disc.ip.clone(), disc.port)
                } else {
                    (paired.ip.clone(), paired.port)
                };
                (
                    ip,
                    port,
                    paired.auth_token.clone(),
                    paired.tls_certificate.clone(),
                    paired.custom_name.clone(),
                    paired.id.clone(),
                    paired.remote_ip.clone(),
                    paired.remote_port,
                )
            } else if let Some(peer) = discovered.get(tid) {
                (
                    peer.ip.clone(),
                    peer.port,
                    None,
                    None,
                    peer.name.clone(),
                    peer.id.clone(),
                    None,
                    None,
                )
            } else {
                return Err("Целевое устройство не найдено".to_string());
            }
        } else if let Some(first_paired) = cfg.paired_devices.first() {
            let (ip, port) = if let Some(disc) = discovered.get(&first_paired.id) {
                (disc.ip.clone(), disc.port)
            } else {
                (first_paired.ip.clone(), first_paired.port)
            };
            (
                ip,
                port,
                first_paired.auth_token.clone(),
                first_paired.tls_certificate.clone(),
                first_paired.custom_name.clone(),
                first_paired.id.clone(),
                first_paired.remote_ip.clone(),
                first_paired.remote_port,
            )
        } else {
            return Err("Нет подключенных устройств для передачи".to_string());
        }
    };

    let mut alt_port = fallback(target_port);
    let client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(std::time::Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;

    let our_device_id = {
        let cfg = state.config.read().await;
        cfg.device_id.clone()
    };

    // Migrated HTTP records can be stale on only one side. Never send the
    // old token or file to a known TLS peer before the user approves pairing.
    if certificate.is_none() {
        if let Ok(reply) = client.get(format!("http://{target_ip}:{target_port}/api/status"))
            .timeout(std::time::Duration::from_secs(2)).send().await
        {
            if let Ok(status) = reply.json::<serde_json::Value>().await {
                if requires_upgrade(&status, &peer_id) {
                    return Err(request_repair(&state, &peer_id).await);
                }
            }
        }
    }

    for path_str in file_paths {
        let path = PathBuf::from(&path_str);
        let mut send_filename = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let folder = path.is_dir();
        if folder {
            send_filename.push_str(".zip");
        }
        let mut progress = Progress::start(
            &state,
            TransferProgress::new(
                send_filename.clone(),
                0,
                0,
                0.0,
                "outgoing".into(),
                peer_id.clone(),
                peer_name.clone(),
            ),
        )
        .await;
        let archive = if folder {
            Some(
                streaming::archive(path.clone(), (*progress.cancel).clone())
                    .await
                    .map_err(|e| e.to_string())?,
            )
        } else {
            None
        };
        let send_path = archive.as_deref().unwrap_or(&path);
        let total_size = tokio::fs::metadata(send_path)
            .await
            .map_err(|e| e.to_string())?
            .len();
        progress.set_total(total_size);

        // Progressive retry attempts across all candidate endpoints:
        // (ip, port, delay_before_attempt_ms, label)
        let mut attempts = Vec::new();
        attempts.push((target_ip.clone(), target_port, 0u64, "primary_initial"));
        attempts.push((target_ip.clone(), target_port, 500u64, "primary_retry"));
        attempts.push((target_ip.clone(), alt_port, 700u64, "alt_port"));
        if let Some(ref rip) = remote_ip {
            if rip != &target_ip && !rip.is_empty() {
                let rport = remote_port.unwrap_or(target_port);
                attempts.push((rip.clone(), rport, 800u64, "remote_ip"));
            }
        }
        attempts.push((target_ip.clone(), target_port, 1000u64, "primary_final"));

        let transfer_id = uuid::Uuid::new_v4().to_string();
        let mut previous_digest: Option<String> = None;
        let mut upload_success = false;
        let mut last_err_desc = String::new();

        for (attempt_idx, (curr_ip, curr_port, delay_ms, label)) in attempts.into_iter().enumerate()
        {
            if delay_ms > 0 {
                tokio::select! {
                    _ = progress.cancel.cancelled() => break,
                    _ = tokio::time::sleep(std::time::Duration::from_millis(delay_ms)) => {}
                }
            }

            // Check if peer announced a newer live IP while we were retrying
            let effective_ip = if label == "remote_ip" {
                curr_ip
            } else {
                let discovered = state.discovered_peers.read().await;
                if let Some(disc) = discovered.get(&peer_id) {
                    disc.ip.clone()
                } else {
                    curr_ip
                }
            };

            let wire_port = if certificate.is_some() { crate::secure::PORT } else { curr_port };
            let (client, url) = if let Some(cert) = &certificate {
                if label == "alt_port" {
                    continue;
                }
                (
                    crate::secure::client(&effective_ip, cert)?,
                    crate::secure::endpoint("upload"),
                )
            } else {
                (
                    client.clone(),
                    format!("http://{}:{}/api/upload", effective_ip, curr_port),
                )
            };
            progress.reset();
            let stream =
                match streaming::source(send_path, total_size, progress.count.clone()).await {
                    Ok(stream) => stream,
                    Err(e) => {
                        last_err_desc = e.to_string();
                        break;
                    }
                };
            let stop = progress.cancel.clone();
            let hash = Arc::new(std::sync::Mutex::new(Sha256::new()));
            let writer = hash.clone();
            let stream = stream
                .inspect(move |chunk| {
                    if let Ok(bytes) = chunk {
                        writer.lock().unwrap().update(bytes);
                    }
                })
                .take_until(async move { stop.cancelled().await });
            let mut req = client
                .post(&url)
                .header("x-device-id", &our_device_id)
                .header("x-transfer-id", &transfer_id)
                .header("x-filename", urlencoding::encode(&send_filename).as_ref())
                .header("content-length", total_size)
                .body(reqwest::Body::wrap_stream(stream));

            if let Some(ref tok) = auth_token {
                req = req.header("x-auth-token", tok);
            }

            let outcome = progress.track(req.send()).await;
            let full = progress.count.load(std::sync::atomic::Ordering::Relaxed) == total_size;
            let current = full.then(|| format!("{:x}", hash.lock().unwrap().clone().finalize()));
            let response = match outcome {
                Ok(response) => response,
                Err(error) => {
                    last_err_desc = error.to_string();
                    if progress.cancel.is_cancelled() {
                        break;
                    }
                    if current.is_some() {
                        previous_digest = current;
                    }
                    continue;
                }
            };
            match response {
                Ok(resp) => {
                    let st = resp.status();
                    let replay = resp
                        .headers()
                        .get("x-macdrop-replay")
                        .is_some_and(|v| v == "1");
                    let remote = resp
                        .headers()
                        .get("x-content-sha256")
                        .and_then(|v| v.to_str().ok());
                    let local = if replay {
                        previous_digest.as_deref()
                    } else {
                        current.as_deref()
                    };
                    if st.is_success() {
                        if local.is_none()
                            || ((certificate.is_some() || remote.is_some() || replay)
                                && remote != local)
                        {
                            last_err_desc = "Missing or mismatched SHA-256".into();
                            break;
                        }
                        if replay {
                            progress
                                .count
                                .store(total_size, std::sync::atomic::Ordering::Relaxed);
                        }
                        upload_success = true;
                        if label == "alt_port" {
                            std::mem::swap(&mut target_port, &mut alt_port);
                        }
                        state.logger.info(
                            "Transfer",
                            &format!(
                                "File \"{}\" sent successfully to {}:{} ({})",
                                send_filename, effective_ip, wire_port, label
                            ),
                            Some(format!("Target: {}:{}", effective_ip, wire_port)),
                        );

                        // A successful remote retry must not replace the last LAN endpoint.
                        let mut cfg = state.config.write().await;
                        if let Some(p) = cfg.paired_devices.iter_mut().find(|d| d.id == peer_id) {
                            p.last_seen = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
                            if label == "remote_ip" {
                                p.connection_mode = Some("remote".into());
                            } else {
                                p.connection_mode = Some("local".into());
                                if p.ip != effective_ip || p.port != curr_port {
                                    p.ip = effective_ip.clone();
                                    p.port = curr_port;
                                    crate::config::save_config(&cfg);
                                }
                            }
                        }
                        break;
                    } else {
                        if st == reqwest::StatusCode::UNAUTHORIZED
                            || (st == reqwest::StatusCode::FORBIDDEN
                                && certificate.is_none()
                                && resp.text().await.is_ok_and(|body| body == "HTTPS required"))
                        {
                            last_err_desc = request_repair(&state, &peer_id).await;
                            break;
                        }
                        last_err_desc = format!("HTTP {}", st);
                        if st.as_u16() == 507
                            || (st.is_client_error() && !matches!(st.as_u16(), 404 | 429))
                        {
                            break;
                        }
                        state.logger.warn(
                            "Transfer",
                            &format!(
                                "Upload attempt #{} ({}) to {}:{} rejected: {}",
                                attempt_idx + 1,
                                label,
                                effective_ip,
                                wire_port,
                                last_err_desc
                            ),
                            Some(format!("Target: {}:{}", effective_ip, wire_port)),
                        );
                    }
                }
                Err(e) => {
                    last_err_desc = crate::net_utils::connection_error(&e);
                    if e.is_body() || e.is_builder() {
                        break;
                    }
                    state.logger.warn(
                        "Transfer",
                        &format!(
                            "Upload attempt #{} ({}) to {}:{} failed: {}",
                            attempt_idx + 1,
                            label,
                            effective_ip,
                            wire_port,
                            last_err_desc
                        ),
                        Some(format!("Target: {}:{}", effective_ip, wire_port)),
                    );
                }
            }
            if current.is_some() {
                previous_digest = current;
            }
        }

        let success = upload_success;
        let cancelled = !success && progress.cancel.is_cancelled();
        if success {
            progress.update(true);
        }
        if cancelled {
            last_err_desc = "Transfer cancelled".into();
        }
        drop(progress);
        // Show native notification if enabled in settings
        {
            let cfg = state.config.read().await;
            if cfg.notifications && !cancelled {
                if success {
                    crate::engine::show_desktop_notification(
                        "MacDrop: Файл отправлен",
                        &format!("\"{}\" успешно передан на {}", send_filename, peer_name),
                    );
                } else {
                    crate::engine::show_desktop_notification(
                        "MacDrop: Ошибка передачи",
                        &format!(
                            "Не удалось отправить \"{}\" на {}. Проверьте, что приложение включено.",
                            send_filename, peer_name
                        ),
                    );
                }
            }
        }

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;

        let entry = HistoryEntry {
            id: format!("{}-{}", now, total_size),
            filename: send_filename,
            size: total_size,
            timestamp: now,
            direction: "outgoing".to_string(),
            status: if cancelled {
                "cancelled".into()
            } else if success {
                "completed".to_string()
            } else {
                "failed".to_string()
            },
            peer_device_id: peer_id.clone(),
            peer_name: peer_name.clone(),
        };

        state.history.write().await.push(entry);
        state.emit_status_changed().await;

        if !success {
            return Err(last_err_desc);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_pairing_upgrade_requires_matching_tls_peer() {
        let status = serde_json::json!({"deviceId":"PC", "tlsCertificate":"cert"});
        assert!(requires_upgrade(&status, "PC"));
        assert!(!requires_upgrade(&status, "OTHER"));
        assert!(!requires_upgrade(&serde_json::json!({"deviceId":"PC"}), "PC"));
    }

    #[tokio::test]
    async fn test_transfer_to_mobile_web() {
        let temp_dir = std::env::temp_dir().join("macdrop_test_mobile_transfer");
        let _ = fs::create_dir_all(&temp_dir);
        let test_file = temp_dir.join("sample.pdf");
        fs::write(&test_file, b"Dummy PDF content").expect("write");

        let cfg = crate::config::AppConfig {
            target_folder: temp_dir.to_string_lossy().to_string(),
            auto_start: false,
            notifications: false,
            language: None,
            device_id: "MAC-TEST-X".to_string(),
            device_name: "MacBook Test".to_string(),
            paired_devices: vec![],
            api_port: 52520,
            api_key: "key".to_string(),
            upnp_enabled: None,
            wan_ip: None,
            custom_remote_host: None,
        };
        let logger = crate::logger::AppLogger::new();
        let state = Arc::new(EngineState::new(cfg, logger));

        let res = execute_peer_transfer(
            state.clone(),
            vec![test_file.to_string_lossy().to_string()],
            Some("mobile-web".to_string()),
        )
        .await;

        assert!(res.is_ok());
        assert!(res.unwrap());

        // Check mobile queue item
        let queue = state.mobile_queue.read().await;
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].filename, "sample.pdf");

        // Check history
        let hist = state.history.read().await;
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0].peer_device_id, "mobile-web");
        assert_eq!(hist[0].status, "completed");

        // Clean up
        let _ = fs::remove_dir_all(&temp_dir);
    }
}
