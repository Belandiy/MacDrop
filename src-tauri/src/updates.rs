use serde_json::{Value, json};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

#[derive(Default)]
pub struct Updates {
    status: Mutex<Value>,
    pending: tokio::sync::Mutex<Option<(Update, Vec<u8>)>>,
}

fn publish(app: &AppHandle, value: Value) {
    *app.state::<Updates>().status.lock().unwrap() = value.clone();
    let _ = app.emit("update-status", value);
}

#[tauri::command]
pub fn get_update_status(app: AppHandle) -> Value {
    let value = app.state::<Updates>().status.lock().unwrap().clone();
    if value.is_null() {
        json!({"status":"idle"})
    } else {
        value
    }
}

async fn fetch(app: &AppHandle) -> Result<Option<(Update, Vec<u8>)>, String> {
    let key = option_env!("MACDROP_UPDATER_PUBLIC_KEY")
        .unwrap_or("")
        .trim();
    if key.is_empty() {
        return Err("В этой сборке нет ключа проверки обновлений. Скачайте сборку со страницы GitHub Releases.".into());
    }
    let endpoint = "https://github.com/Belandiy/MacDrop/releases/latest/download/latest.json";
    let updater = app
        .updater_builder()
        .pubkey(key)
        .endpoints(vec![endpoint.parse().map_err(|_| "Invalid update URL")?])
        .map_err(|e| e.to_string())?
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| e.to_string())?;
    let Some(update) = updater.check().await.map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let _ = app.emit("update-available", &update.version);
    let start = Instant::now();
    let mut received = 0u64;
    let mut last = None;
    let data = update.download(|bytes, total| {
        received += bytes as u64;
        if last.is_some_and(|tick:Instant| tick.elapsed() < Duration::from_millis(150)) { return; }
        last = Some(Instant::now());
        let percent = (received * 100).checked_div(total.unwrap_or_default()).unwrap_or_default().min(100);
        let event = json!({"status":"downloading","version":update.version,"percent":percent,
            "transferred":received,"total":total.unwrap_or_default(),
            "bytesPerSecond": (received as f64 / start.elapsed().as_secs_f64().max(0.01)) as u64});
        let _ = app.emit("update-download-progress", &event);
        publish(app,event);
    }, || {}).await.map_err(|e| e.to_string())?;
    Ok(Some((update, data)))
}

#[tauri::command]
pub async fn check_for_updates(app: AppHandle) -> Value {
    let state = app.state::<Updates>();
    let Ok(mut pending) = state.pending.try_lock() else {
        return get_update_status(app.clone());
    };
    if pending.is_none() {
        publish(&app, json!({"status":"checking"}));
        match fetch(&app).await {
            Ok(Some((update, data))) => *pending = Some((update, data)),
            Ok(None) => publish(&app, json!({"status":"not-available"})),
            Err(error) => publish(&app, json!({"status":"error","error":error})),
        }
    }
    if let Some((update, _)) = pending.as_ref() {
        publish(
            &app,
            json!({"status":"downloaded","version":update.version,"percent":100}),
        );
        let _ = app.emit("update-downloaded", &update.version);
    }
    get_update_status(app.clone())
}

#[tauri::command]
pub async fn install_update(app: AppHandle) {
    let state = app.state::<Updates>();
    let mut pending = state.pending.lock().await;
    if let Some((update, data)) = pending.as_ref() {
        if let Err(error) = update.install(data) {
            publish(&app, json!({"status":"error","error":error.to_string()}));
            return;
        }
        *pending = None;
        app.restart();
    }
}
