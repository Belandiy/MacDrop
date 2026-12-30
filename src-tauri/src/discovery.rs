use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::Emitter;
use tokio::net::UdpSocket;

use crate::engine::{DiscoveredPeer, EngineState};

pub const BROADCAST_PORT: u16 = 8385;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveryMessage {
    pub device_id: String,
    pub device_name: String,
    pub port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default)]
    pub reply: bool,
}

pub fn guess_platform_from_name(name: &str) -> &'static str {
    let lower = name.to_lowercase();
    if lower.contains("mac") || lower.contains("apple") || lower.contains("darwin") {
        "darwin"
    } else if lower.starts_with("desktop-")
        || lower.starts_with("win-")
        || lower.starts_with("laptop-")
        || lower.contains("pc")
        || lower.contains("windows")
    {
        "win32"
    } else {
        if cfg!(target_os = "macos") {
            "darwin"
        } else {
            "win32"
        }
    }
}

pub fn get_broadcast_addrs() -> Vec<SocketAddr> {
    let mut addrs = vec!["255.255.255.255:8385".parse().unwrap()];
    for ip_str in crate::net_utils::get_local_network_ips() {
        if let Ok(std::net::IpAddr::V4(ipv4)) = ip_str.parse::<std::net::IpAddr>() {
            let octets = ipv4.octets();
            let bcast_ip = std::net::Ipv4Addr::new(octets[0], octets[1], octets[2], 255);
            let bcast_sock = SocketAddr::new(std::net::IpAddr::V4(bcast_ip), BROADCAST_PORT);
            if !addrs.contains(&bcast_sock) {
                addrs.push(bcast_sock);
            }
        }
    }
    addrs
}

pub async fn start_peer_discovery(state: Arc<EngineState>) {
    let bind_addr: SocketAddr = "0.0.0.0:8385".parse().unwrap();
    let socket = match UdpSocket::bind(bind_addr).await {
        Ok(s) => {
            let _ = s.set_broadcast(true);
            Arc::new(s)
        }
        Err(e) => {
            state.logger.warn("Discovery", "Failed to bind UDP port 8385", Some(e.to_string()));
            return;
        }
    };

    state.logger.info("Discovery", "UDP Peer Discovery running on port 8385", None);

    // Periodic background subnet sweep: initial sweep after 8s, then every 60s
    let sweep_state = state.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(8000)).await;
        probe_subnet(sweep_state.clone()).await;
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            probe_subnet(sweep_state.clone()).await;
        }
    });

    // 1. Background task for broadcasting presence
    let broadcast_socket = socket.clone();
    let broadcast_state = state.clone();
    tokio::spawn(async move {
        let mut previous = get_broadcast_addrs();
        loop {
            let current = get_broadcast_addrs();
            if current != previous {
                previous = current.clone();
                broadcast_state.discovered_peers.write().await.clear();
                {
                    let mut cfg = broadcast_state.config.write().await;
                    for peer in &mut cfg.paired_devices {
                        peer.connection_mode = Some("offline".into());
                        peer.last_seen = 0;
                    }
                }
                if let Some(app) = broadcast_state.app_handle.read().await.as_ref() {
                    let _ = app.emit("peers-update", Vec::<DiscoveredPeer>::new());
                }
                broadcast_state.emit_status_changed().await;
            }
            let (device_id, device_name, port) = {
                let cfg = broadcast_state.config.read().await;
                (cfg.device_id.clone(), cfg.device_name.clone(), cfg.api_port)
            };

            let platform_str = if cfg!(target_os = "macos") { "darwin" } else { "win32" };
            let msg = DiscoveryMessage {
                device_id,
                device_name,
                port,
                platform: Some(platform_str.to_string()),
                reply: false,
            };

            if let Ok(json) = serde_json::to_string(&msg) {
                for bcast in current {
                    let _ = broadcast_socket.send_to(json.as_bytes(), bcast).await;
                }
            }

            tokio::time::sleep(Duration::from_millis(2500)).await;
        }
    });

    // 2. Background task for pruning stale peers (> 6s) and tracking offline status (> 8s)
    let prune_state = state.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(2000)).await;
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64;

            let mut peers_changed = false;
            {
                let mut peers = prune_state.discovered_peers.write().await;
                let before_len = peers.len();
                peers.retain(|_, p| (now - p.last_seen) < 6000);
                if peers.len() != before_len {
                    peers_changed = true;
                }
            }
            if peers_changed {
                let all_peers: Vec<DiscoveredPeer> = {
                    let peers = prune_state.discovered_peers.read().await;
                    peers.values().cloned().collect()
                };
                if let Some(handle) = prune_state.app_handle.read().await.as_ref() {
                    let _ = handle.emit("peers-update", &all_peers);
                }
            }

            let mut status_changed = false;
            {
                let mut devices_to_ping = Vec::new();
                {
                    let cfg = prune_state.config.read().await;
                    for device in &cfg.paired_devices {
                        if (now - device.last_seen) > 8000 && !device.ip.is_empty() {
                            devices_to_ping.push((device.id.clone(), device.ip.clone(), device.port));
                        }
                    }
                }

                if !devices_to_ping.is_empty() {
                    let ping_client = reqwest::Client::builder()
                        .no_proxy()
                        .timeout(Duration::from_millis(400))
                        .build()
                        .ok();

                    if let Some(c) = ping_client {
                        for (d_id, d_ip, d_port) in devices_to_ping {
                            let ping_url = format!("http://{}:{}/api/ping", d_ip, d_port);
                            if let Ok(resp) = c.get(&ping_url).send().await {
                                if resp.status().is_success() {
                                    let Ok(body) = resp.json::<serde_json::Value>().await else { continue };
                                    if body["deviceId"].as_str() != Some(d_id.as_str()) { continue; }
                                    let mut cfg = prune_state.config.write().await;
                                    if let Some(d) = cfg.paired_devices.iter_mut().find(|d| d.id == d_id) {
                                        d.last_seen = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
                                        if d.connection_mode.as_deref() != Some("local") {
                                            d.connection_mode = Some("local".to_string());
                                            status_changed = true;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                let mut cfg = prune_state.config.write().await;
                for device in cfg.paired_devices.iter_mut() {
                    if (now - device.last_seen) > 15000 {
                        if device.connection_mode.as_deref() != Some("offline") {
                            device.connection_mode = Some("offline".to_string());
                            status_changed = true;
                        }
                    }
                }
            }

            let mut mobile_timed_out = false;
            {
                let last = *prune_state.last_mobile_seen.read().await;
                let queue_empty = prune_state.mobile_queue.read().await.is_empty();
                if last > 0 && (now - last) >= 60_000 && queue_empty {
                    *prune_state.last_mobile_seen.write().await = 0;
                    mobile_timed_out = true;
                }
            }

            if status_changed || mobile_timed_out {
                prune_state.emit_status_changed().await;
            }
        }
    });

    // 3. Incoming listener loop
    let mut buf = [0u8; 2048];
    loop {
        match socket.recv_from(&mut buf).await {
            Ok((len, remote_addr)) => {
                if let Ok(text) = std::str::from_utf8(&buf[..len]) {
                    if let Ok(msg) = serde_json::from_str::<DiscoveryMessage>(text) {
                        let (our_id, our_name, our_port) = {
                            let cfg = state.config.read().await;
                            (cfg.device_id.clone(), cfg.device_name.clone(), cfg.api_port)
                        };

                        if msg.device_id == our_id {
                            continue;
                        }

                        let platform = msg
                            .platform
                            .unwrap_or_else(|| guess_platform_from_name(&msg.device_name).to_string());

                        let now = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_millis() as i64;

                        let clean_ip = remote_addr.ip().to_string().replace("::ffff:", "");

                        // Update paired device info and online connection mode
                        let mut status_changed = false;
                        let is_paired = {
                            let mut cfg = state.config.write().await;
                            let mut paired = false;
                            if let Some(p) = cfg.paired_devices.iter_mut().find(|d| d.id == msg.device_id) {
                                paired = true;
                                status_changed = p.ip != clean_ip || p.port != msg.port;
                                p.ip = clean_ip.clone();
                                p.port = msg.port;
                                p.last_seen = now;
                                if p.connection_mode.as_deref() != Some("local") {
                                    p.connection_mode = Some("local".to_string());
                                    status_changed = true;
                                }
                            }
                            paired
                        };

                        if status_changed {
                            state.emit_status_changed().await;
                        }

                        let peer = DiscoveredPeer {
                            id: msg.device_id.clone(),
                            name: msg.device_name.clone(),
                            device_id: msg.device_id.clone(),
                            device_name: msg.device_name.clone(),
                            ip: clean_ip,
                            port: msg.port,
                            platform: Some(platform),
                            last_seen: now,
                            is_paired,
                        };

                        // Send direct unicast reply immediately if it wasn't a reply
                        if !msg.reply {
                            let platform_str = if cfg!(target_os = "macos") { "darwin" } else { "win32" };
                            let reply_msg = DiscoveryMessage {
                                device_id: our_id,
                                device_name: our_name,
                                port: our_port,
                                platform: Some(platform_str.to_string()),
                                reply: true,
                            };
                            if let Ok(reply_json) = serde_json::to_string(&reply_msg) {
                                let _ = socket.send_to(reply_json.as_bytes(), remote_addr).await;
                            }
                        }

                        // Update in-memory peers map
                        {
                            let mut peers = state.discovered_peers.write().await;
                            peers.insert(msg.device_id.clone(), peer);
                            // Bounded capacity to prevent DoS
                            if peers.len() > 100 {
                                if let Some(oldest) = peers.keys().next().cloned() {
                                    peers.remove(&oldest);
                                }
                            }
                        }

                        // Broadcast to React frontend window
                        let all_peers: Vec<DiscoveredPeer> = {
                            let peers = state.discovered_peers.read().await;
                            peers.values().cloned().collect()
                        };

                        if let Some(handle) = state.app_handle.read().await.as_ref() {
                            let _ = handle.emit("peers-update", &all_peers);
                        }
                    }
                }
            }
            Err(e) => {
                state.logger.warn("Discovery", "Error receiving UDP packet", Some(e.to_string()));
            }
        }
    }
}

pub async fn probe_subnet(state: Arc<EngineState>) {
    let local_ips = crate::net_utils::get_local_network_ips();
    let mut subnets = Vec::new();
    for ip_str in &local_ips {
        let parts: Vec<&str> = ip_str.split('.').collect();
        if parts.len() == 4 {
            let prefix = format!("{}.{}.{}", parts[0], parts[1], parts[2]);
            if !subnets.contains(&prefix) {
                subnets.push(prefix);
            }
        }
    }

    if subnets.is_empty() {
        return;
    }

    let our_id = {
        let cfg = state.config.read().await;
        cfg.device_id.clone()
    };

    let client = match reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(350))
        .build()
    {
        Ok(c) => c,
        Err(_) => return,
    };

    let semaphore = Arc::new(tokio::sync::Semaphore::new(16));
    let mut tasks = Vec::new();

    for subnet in subnets {
        for i in 1..=254 {
            let target_ip = format!("{}.{}", subnet, i);
            if local_ips.contains(&target_ip) {
                continue;
            }

            for &port in &[52520u16, 8384u16] {
                let client = client.clone();
                let state = state.clone();
                let sem = semaphore.clone();
                let our_id = our_id.clone();
                let target_ip = target_ip.clone();

                tasks.push(tokio::spawn(async move {
                    let _permit = match sem.acquire().await {
                        Ok(p) => p,
                        Err(_) => return,
                    };

                    let url = format!("http://{}:{}/api/ping", target_ip, port);
                    if let Ok(resp) = client.get(&url).send().await {
                        if resp.status().is_success() {
                            if let Ok(json) = resp.json::<serde_json::Value>().await {
                                if json.get("status").and_then(|v| v.as_str()) == Some("ok") {
                                    if let Some(peer_id) = json.get("deviceId").and_then(|v| v.as_str()) {
                                        if peer_id != our_id {
                                            let peer_name = json.get("deviceName").and_then(|v| v.as_str()).unwrap_or("Устройство");
                                            let platform = json.get("platform").and_then(|v| v.as_str()).map(|s| s.to_string());

                                            // Prefer primary API port 52520 if reported by peer in remotePort
                                            let remote_port = json.get("remotePort").and_then(|v| v.as_u64()).map(|p| p as u16).unwrap_or(port);
                                            let effective_port = if remote_port == 52520 { 52520 } else { port };

                                            let now = SystemTime::now()
                                                .duration_since(UNIX_EPOCH)
                                                .unwrap_or_default()
                                                .as_millis() as i64;

                                            let is_paired = {
                                                let cfg = state.config.read().await;
                                                cfg.paired_devices.iter().any(|d| d.id == peer_id)
                                            };

                                            let peer = DiscoveredPeer {
                                                id: peer_id.to_string(),
                                                name: peer_name.to_string(),
                                                device_id: peer_id.to_string(),
                                                device_name: peer_name.to_string(),
                                                ip: target_ip.clone(),
                                                port: effective_port,
                                                platform,
                                                last_seen: now,
                                                is_paired,
                                            };

                                            {
                                                let mut peers = state.discovered_peers.write().await;
                                                peers.insert(peer_id.to_string(), peer);
                                            }

                                            let mut status_changed = false;
                                            {
                                                let mut cfg = state.config.write().await;
                                                if let Some(p) = cfg.paired_devices.iter_mut().find(|d| d.id == peer_id) {
                                                    p.ip = target_ip.clone();
                                                    p.port = effective_port;
                                                    p.last_seen = now;
                                                    if p.connection_mode.as_deref() != Some("local") {
                                                        p.connection_mode = Some("local".to_string());
                                                        status_changed = true;
                                                    }
                                                }
                                            }
                                            if status_changed {
                                                state.emit_status_changed().await;
                                            }

                                            let all_peers: Vec<DiscoveredPeer> = {
                                                let peers = state.discovered_peers.read().await;
                                                peers.values().cloned().collect()
                                            };

                                            if let Some(handle) = state.app_handle.read().await.as_ref() {
                                                let _ = handle.emit("peers-update", &all_peers);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }));
            }
        }
    }

    for task in tasks {
        let _ = task.await;
    }
}

pub async fn trigger_manual_scan(state: Arc<EngineState>) {
    if let Ok(socket) = UdpSocket::bind("0.0.0.0:0").await {
        let _ = socket.set_broadcast(true);
        let (device_id, device_name, port) = {
            let cfg = state.config.read().await;
            (cfg.device_id.clone(), cfg.device_name.clone(), cfg.api_port)
        };
        let platform_str = if cfg!(target_os = "macos") { "darwin" } else { "win32" };
        let msg = DiscoveryMessage {
            device_id,
            device_name,
            port,
            platform: Some(platform_str.to_string()),
            reply: false,
        };
        if let Ok(json) = serde_json::to_string(&msg) {
            for bcast in get_broadcast_addrs() {
                let _ = socket.send_to(json.as_bytes(), bcast).await;
            }
        }
    }

    probe_subnet(state).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_guess_platform() {
        assert_eq!(guess_platform_from_name("Andrey's MacBook Pro"), "darwin");
        assert_eq!(guess_platform_from_name("iMac-LivingRoom"), "darwin");
        assert_eq!(guess_platform_from_name("DESKTOP-ABC123"), "win32");
        assert_eq!(guess_platform_from_name("Gaming-PC"), "win32");
    }

    #[test]
    fn test_discovery_message_serde() {
        let msg = DiscoveryMessage {
            device_id: "MAC-1234".to_string(),
            device_name: "MacBook Air".to_string(),
            port: 52520,
            platform: Some("darwin".to_string()),
            reply: false,
        };
        let json = serde_json::to_string(&msg).expect("Serialize");
        assert!(json.contains("deviceId"));
        assert!(json.contains("MAC-1234"));

        let parsed: DiscoveryMessage = serde_json::from_str(&json).expect("Deserialize");
        assert_eq!(parsed.device_id, "MAC-1234");
        assert_eq!(parsed.port, 52520);
    }
}
