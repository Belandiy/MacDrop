use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedDevice {
    pub id: String,
    pub original_name: String,
    pub custom_name: String,
    pub ip: String,
    pub port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_ip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_port: Option<u16>,
    pub paired_at: String,
    pub last_seen: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receive_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_certificate: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    pub target_folder: String,
    pub auto_start: bool,
    pub notifications: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub device_id: String,
    pub device_name: String,
    #[serde(default)]
    pub paired_devices: Vec<PairedDevice>,
    pub api_port: u16,
    pub api_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upnp_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wan_ip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_remote_host: Option<String>,
}

#[cfg(test)]
pub fn get_config_dir() -> PathBuf {
    thread_local! {
        static TEST_DIR: tempfile::TempDir = tempfile::tempdir().unwrap();
    }
    TEST_DIR.with(|dir| dir.path().to_owned())
}

#[cfg(not(test))]
pub fn get_config_dir() -> PathBuf {
    // 1. Try system data directory (e.g. ~/Library/Application Support/MacDrop on macOS)
    if let Some(mut dir) = dirs::data_dir() {
        dir.push("MacDrop");
        return dir;
    }
    // 2. Fallback to ~/.macdrop
    if let Some(mut home) = dirs::home_dir() {
        home.push(".macdrop");
        return home;
    }
    PathBuf::from("./macdrop_config")
}

pub fn get_config_file_path() -> PathBuf {
    let mut path = get_config_dir();
    path.push("settings.json");
    path
}

pub fn get_default_folder() -> String {
    #[cfg(target_os = "windows")]
    {
        if Path::new("E:\\").exists() {
            return "E:\\MacDrop".to_string();
        }
        if let Some(mut home) = dirs::home_dir() {
            home.push("MacDrop");
            return home.to_string_lossy().to_string();
        }
        "C:\\MacDrop".to_string()
    }

    #[cfg(not(target_os = "windows"))]
    {
        if let Some(mut home) = dirs::home_dir() {
            home.push("MacDrop");
            return home.to_string_lossy().to_string();
        }
        "./MacDrop".to_string()
    }
}

pub fn generate_random_key(len: usize) -> String {
    use rand::Rng;
    let mut rng = rand::rng();
    let bytes: Vec<u8> = (0..len).map(|_| rng.random()).collect();
    let hex_chars: Vec<String> = bytes.iter().map(|b| format!("{:02x}", b)).collect();
    let full = hex_chars.join("");
    full[..len.min(full.len())].to_string()
}

pub fn generate_short_device_id() -> String {
    use rand::Rng;
    let mut rng = rand::rng();
    let num: u32 = rng.random_range(1000..9999);
    let prefix = if cfg!(target_os = "macos") { "MAC" } else { "PC" };
    format!("{}-{}", prefix, num)
}

pub fn get_default_device_name() -> String {
    let hostname = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_default();

    if !hostname.trim().is_empty() {
        return hostname;
    }

    if cfg!(target_os = "macos") {
        "MacDrop Mac".to_string()
    } else {
        "MacDrop PC".to_string()
    }
}

pub fn load_config() -> std::io::Result<AppConfig> {
    let dir = get_config_dir();
    fs::create_dir_all(&dir)?;
    let file_path = get_config_file_path();
    if file_path.try_exists()? {
        let content = fs::read(&file_path)?;
        if let Ok(mut cfg) = serde_json::from_slice::<AppConfig>(&content) {
            cfg.wan_ip = None;
            // Electron can persist its next free HTTP port, including the Tauri TLS port.
            if matches!(cfg.api_port, 8384 | crate::secure::PORT) {
                cfg.api_port = 52520;
                try_save_config(&cfg)?;
            }
            let _ = fs::create_dir_all(&cfg.target_folder);
            return Ok(cfg);
        }
        // Preserve damaged or incompatible settings before generating defaults.
        let backup = dir.join(format!("settings-{}.bak", uuid::Uuid::new_v4()));
        fs::rename(&file_path, &backup)?;
        eprintln!("Unreadable settings saved to {}", backup.display());
    }
    // Default configuration if no valid settings.json found
    let default_target = get_default_folder();
    if !Path::new(&default_target).exists() {
        let _ = fs::create_dir_all(&default_target);
    }

    let config = AppConfig {
        target_folder: default_target,
        auto_start: true,
        notifications: true,
        language: Some("ru".to_string()),
        device_id: generate_short_device_id(),
        device_name: get_default_device_name(),
        paired_devices: Vec::new(),
        api_port: 52520,
        api_key: generate_random_key(32),
        upnp_enabled: Some(false),
        wan_ip: None,
        custom_remote_host: None,
    };

    try_save_config(&config)?;
    Ok(config)
}

pub fn save_config(config: &AppConfig) {
    if let Err(error) = try_save_config(config) {
        log::error!("Failed to save MacDrop settings: {error}");
    }
}

pub fn try_save_config(config: &AppConfig) -> std::io::Result<()> {
    let dir = get_config_dir();
    fs::create_dir_all(&dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
    serde_json::to_writer_pretty(temp.as_file_mut(), config)?;
    temp.as_file().sync_all()?;
    temp.persist(get_config_file_path()).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrate_legacy_settings_without_losing_pairing() {
        let dir = get_config_dir();
        for port in [8384, crate::secure::PORT] {
            let old = serde_json::json!({
                "targetFolder":dir.join("inbox"),"autoStart":false,"notifications":true,
                "deviceId":"MAC-1234","deviceName":"Mac","apiPort":port,"apiKey":"fixture",
                "pairedDevices":[{"id":"PC-1234","originalName":"Test","customName":"Office",
                 "ip":"127.0.0.1","port":52520,"pairedAt":"today","lastSeen":1,"authToken":"fixture"}]
            });
            fs::write(get_config_file_path(),old.to_string()).unwrap();
            let cfg = load_config().unwrap();
            assert_eq!(cfg.api_port,52520);
            assert_eq!(cfg.paired_devices[0].auth_token.as_deref(),Some("fixture"));
            assert!(cfg.paired_devices[0].tls_certificate.is_none());
            assert_eq!(load_config().unwrap().paired_devices[0].custom_name,"Office");
        }
    }

    #[test]
    fn test_generate_random_key_length() {
        let key = generate_random_key(32);
        assert_eq!(key.len(), 32);
        let key2 = generate_random_key(32);
        assert_ne!(key, key2);
    }

    #[test]
    fn test_generate_short_device_id_format() {
        let id = generate_short_device_id();
        assert!(id.starts_with("MAC-") || id.starts_with("PC-"));
        let parts: Vec<&str> = id.split('-').collect();
        assert_eq!(parts.len(), 2);
        let num: Result<u32, _> = parts[1].parse();
        assert!(num.is_ok());
    }

    #[test]
    fn test_config_json_serialization_roundtrip() {
        let cfg = AppConfig {
            target_folder: "/tmp/MacDrop".to_string(),
            auto_start: false,
            notifications: true,
            language: Some("ru".to_string()),
            device_id: "MAC-9999".to_string(),
            device_name: "Test Mac".to_string(),
            paired_devices: vec![PairedDevice {
                id: "PC-1111".to_string(),
                original_name: "Desktop".to_string(),
                custom_name: "My PC".to_string(),
                ip: "192.168.1.100".to_string(),
                port: 52520,
                remote_ip: None,
                remote_port: None,
                paired_at: "2026-10-12".to_string(),
                last_seen: 123456789,
                receive_enabled: Some(true),
                connection_mode: Some("local".to_string()),
                auth_token: Some("secret".to_string()),
                tls_certificate: None,
                platform: Some("win32".to_string()),
            }],
            api_port: 52520,
            api_key: "abc123".to_string(),
            upnp_enabled: Some(false),
            wan_ip: None,
            custom_remote_host: None,
        };

        let json = serde_json::to_string(&cfg).expect("Serialize error");
        assert!(json.contains("targetFolder"));
        assert!(json.contains("pairedDevices"));
        let deserialized: AppConfig = serde_json::from_str(&json).expect("Deserialize error");
        assert_eq!(deserialized.device_id, "MAC-9999");
        assert_eq!(deserialized.paired_devices.len(), 1);
        assert_eq!(deserialized.paired_devices[0].custom_name, "My PC");
    }
}

