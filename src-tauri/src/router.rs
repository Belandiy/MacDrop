use crate::{engine::EngineState, secure::PORT};
use igd_next::{Gateway, PortMappingProtocol::TCP};
use serde_json::{Value, json};
use std::{net::UdpSocket, sync::Arc};
use tauri::State;

#[derive(Default)]
pub struct Mapping(Arc<tokio::sync::Mutex<Option<(Gateway, Value, tokio::time::Instant)>>>);

#[tauri::command]
pub async fn get_upnp_status(mapping: State<'_, Mapping>) -> Result<Value, String> {
    Ok(mapping
        .0
        .lock()
        .await
        .as_ref()
        .map(|(_, v, _)| v.clone())
        .unwrap_or_else(|| json!({"active":false})))
}

fn map_https() -> Result<(Gateway, Value), String> {
    let gateway = igd_next::search_gateway(Default::default()).map_err(|e| e.to_string())?;
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    sock.connect(gateway.addr).map_err(|e| e.to_string())?;
    let ip = sock.local_addr().map_err(|e| e.to_string())?.ip();
    let wan = gateway.get_external_ip().map_err(|e| e.to_string())?;
    gateway
        .add_port(TCP, PORT, (ip, PORT).into(), 3600, "MacDrop HTTPS")
        .map_err(|e| e.to_string())?;
    let public = matches!(wan,std::net::IpAddr::V4(v) if !v.is_private() && !v.is_loopback() && !v.is_link_local() && !(v.octets()[0]==100 && (64..128).contains(&v.octets()[1])));
    let status = json!({"active":true,"externalPort":PORT,"wanIp":wan,"isPublicIp":public,"routerName":gateway.addr.ip().to_string()});
    Ok((gateway, status))
}

#[tauri::command]
pub async fn set_upnp_enabled(
    mapping: State<'_, Mapping>,
    state: State<'_, Arc<EngineState>>,
    enable: bool,
) -> Result<Value, String> {
    let mut guard = mapping.0.lock().await;
    if enable && guard.is_none() {
        if state.certificate.read().await.is_none() {
            return Err("HTTPS unavailable".into());
        }
        let entry = tokio::task::spawn_blocking(map_https)
            .await
            .map_err(|e| e.to_string())??;
        state.config.write().await.wan_ip = entry.1["wanIp"].as_str().map(String::from);
        let expires = tokio::time::Instant::now() + std::time::Duration::from_secs(3600);
        *guard = Some((entry.0, entry.1, expires));
        let lease = mapping.0.clone();
        let engine = state.inner().clone();
        tokio::spawn(async move {
            tokio::time::sleep_until(expires).await;
            let mut current = lease.lock().await;
            if current
                .as_ref()
                .is_some_and(|(_, _, until)| *until == expires)
            {
                *current = None;
                engine.config.write().await.wan_ip = None;
            }
        });
    } else if !enable {
        if let Some((gateway, _, _)) = guard.as_ref() {
            let gateway = gateway.clone();
            tokio::task::spawn_blocking(move || gateway.remove_port(TCP, PORT))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            *guard = None;
            state.config.write().await.wan_ip = None;
        }
    }
    Ok(guard
        .as_ref()
        .map(|(_, v, _)| v.clone())
        .unwrap_or_else(|| json!({"active":false})))
}
