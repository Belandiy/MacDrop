// Tauri links its manifest only into binaries. The library test harness
// also imports TaskDialogIndirect and needs Common Controls v6 at startup.
#[cfg(all(test, target_os = "windows", target_env = "msvc"))]
#[link(name = "resource")]
unsafe extern "C" {}

mod router;
mod updates;
pub mod autostart;
pub mod commands;
pub mod config;
pub mod discovery;
pub mod engine;
#[cfg(target_os = "windows")]
pub mod firewall;
pub mod logger;
#[cfg(target_os = "macos")]
mod notifications;
pub mod mobile_web;
pub mod net_utils;
pub mod transfer;
mod streaming;
mod secure;
mod receipts;
mod progress;
pub mod tray;

use std::sync::Arc;
use tauri::Manager;

use crate::config::load_config;
use crate::engine::{start_http_server, EngineState};
use crate::logger::AppLogger;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut cfg = match load_config() {
        Ok(cfg) => cfg,
        Err(error) => {
            rfd::MessageDialog::new().set_title("MacDrop")
                .set_description(format!("Не удалось открыть настройки MacDrop: {error}"))
                .set_level(rfd::MessageLevel::Error).show();
            return;
        }
    };
    // A saved address is useful for reconnecting, but does not prove the peer is online.
    for peer in &mut cfg.paired_devices {
        peer.connection_mode = Some("offline".into());
        peer.last_seen = 0;
    }
    let app_logger = AppLogger::new();
    let engine_state = Arc::new(EngineState::new(cfg, app_logger.clone()));

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(updates::Updates::default())
        .manage(router::Mapping::default())
        .setup({
            let state_for_setup = engine_state.clone();
            move |app| {
                state_for_setup.set_app_handle(app.handle().clone());
                app.manage(state_for_setup.clone());
                #[cfg(target_os = "macos")]
                if state_for_setup.config.try_read().is_ok_and(|cfg| cfg.notifications) {
                    notifications::enable();
                }
                // On Windows, ensure firewall rules exist for UDP discovery and TCP HTTP API
                #[cfg(target_os = "windows")]
                {
                    let logger = state_for_setup.logger.clone();
                    crate::firewall::ensure_firewall_rules(&logger);
                }

                // Launch background HTTP server
                let server_state = state_for_setup.clone();
                tauri::async_runtime::spawn(async move {
                    start_http_server(server_state).await;
                });

                // Launch background UDP Peer Discovery (AirDrop radar)
                let discovery_state = state_for_setup.clone();
                tauri::async_runtime::spawn(async move {
                    crate::discovery::start_peer_discovery(discovery_state).await;
                });

                if !cfg!(debug_assertions) && state_for_setup.config.try_read().is_ok_and(|cfg| cfg.auto_start) {
                    if let Err(e) = crate::autostart::set_system_autostart(true) {
                        state_for_setup.logger.warn("Autostart", &e, None);
                    }
                }
                // Hide on close only when the tray can actually reopen the window.
                match crate::tray::setup_tray(app.handle(), state_for_setup.clone()) {
                    Ok(()) => {
                        if let Some(main) = app.get_webview_window("main") {
                            let window = main.clone();
                            main.on_window_event(move |event| {
                                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                                    if window.hide().is_ok() { api.prevent_close(); }
                                }
                            });
                        }
                    }
                    Err(e) => { state_for_setup.logger.error("Tray", &e.to_string(), None); }
                }
                if option_env!("MACDROP_UPDATER_PUBLIC_KEY").is_some_and(|key| !key.trim().is_empty()) {
                    let handle = app.handle().clone();
                    tauri::async_runtime::spawn(async move {
                        loop {
                            tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                            updates::check_for_updates(handle.clone()).await;
                            tokio::time::sleep(std::time::Duration::from_secs(6 * 3600)).await;
                        }
                    });
                }

                #[cfg(target_os = "macos")]
                {
                    if let Some(win) = app.get_webview_window("main") {
                        let _ = win.set_shadow(true);
                        let win_clone = win.clone();
                        let _ = app.run_on_main_thread(move || {
                            let _ = window_vibrancy::apply_vibrancy(
                                &win_clone,
                                window_vibrancy::NSVisualEffectMaterial::UnderWindowBackground,
                                Some(window_vibrancy::NSVisualEffectState::Active),
                                Some(14.0),
                            );

                            if let Ok(ns_window_raw) = win_clone.ns_window() {
                                unsafe {
                                    use objc2::runtime::AnyObject;
                                    let ns_window = ns_window_raw as *mut AnyObject;

                                    // Ensure contentView layer clips to match 14px rounded corners
                                    let content_view: *mut AnyObject = objc2::msg_send![ns_window, contentView];
                                    if !content_view.is_null() {
                                        let () = objc2::msg_send![content_view, setWantsLayer: true];
                                        let layer: *mut AnyObject = objc2::msg_send![content_view, layer];
                                        if !layer.is_null() {
                                            let () = objc2::msg_send![layer, setCornerRadius: 14.0f64];
                                            let () = objc2::msg_send![layer, setMasksToBounds: true];
                                        }
                                    }

                                    // Invalidate shadow to recalculate native drop shadow for rounded borders
                                    let () = objc2::msg_send![ns_window, invalidateShadow];
                                }
                            }
                        });
                    }
                }

                #[cfg(target_os = "windows")]
                {
                    if let Some(win) = app.get_webview_window("main") {
                        let win_clone = win.clone();
                        let _ = app.run_on_main_thread(move || {
                            // On Windows 11, apply Mica with dark theme
                            if window_vibrancy::apply_mica(&win_clone, Some(true)).is_err() {
                                // Fallback to Tabbed, then Acrylic on Windows 10
                                if window_vibrancy::apply_tabbed(&win_clone, Some(true)).is_err() {
                                    let _ = window_vibrancy::apply_acrylic(&win_clone, Some((20, 20, 24, 210)));
                                }
                            }
                        });
                    }
                }

                Ok(())
            }
        })
        .invoke_handler(tauri::generate_handler![
            router::get_upnp_status,
            router::set_upnp_enabled,
            updates::check_for_updates,
            updates::install_update,
            updates::get_update_status,
            commands::get_config,
            commands::save_config,
            commands::get_status,
            commands::select_folder,
            commands::open_folder,
            commands::open_file,
            commands::get_logs,
            commands::clear_logs,
            commands::open_logs_folder,
            commands::get_mobile_share_info,
            commands::regenerate_mobile_token,
            commands::get_discovered_peers,
            commands::scan_nearby_peers,
            commands::pair_device,
            commands::respond_pairing_request,
            commands::unpair_device,
            commands::update_device_name,
            commands::remove_device,
            commands::toggle_device_receive,
            commands::get_device_history,
            commands::toggle_autostart,
            commands::minimize_window,
            commands::maximize_window,
            commands::fill_window,
            commands::close_window,
            commands::start_dragging,
            commands::resize_window,
            commands::send_dropped_files,
            commands::pick_and_send_files,
            commands::pick_and_send_folder,
            commands::cancel_transfer,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app, _event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = _event {
                if let Some(window) = _app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.unminimize();
                    let _ = window.set_focus();
                }
            }
        });
}
