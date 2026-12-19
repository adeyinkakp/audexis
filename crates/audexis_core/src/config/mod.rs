pub use audexis_protocol::equalizer;
use std::path::PathBuf;
pub mod keyboard;
pub mod table;
pub use table::*;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserConfig {
    pub songs_table: SongsTableConfig,
    pub custom_field_definitions: Vec<CustomFieldDefinition>,
    pub metadata_fields: Vec<String>,
    pub theme: ThemePreference,
    pub density: Density,
    pub reduce_motion: bool,
    pub needs_onboarding: bool,
    pub server: Option<ServerConnection>,
    pub auto_sync: bool,
    pub auto_organize: bool,
    pub auto_update_checks: bool,
    pub cloud_audio_quality: CloudAudioQuality,
    pub playback_cache_mb: u64,
    pub download_library_root: Option<String>,
    pub keyboard: keyboard::KeyboardSettings,
    pub equalizer: equalizer::Settings,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudAudioQuality {
    #[default]
    Original,
    Balanced,
    High,
}
impl CloudAudioQuality {
    pub fn api_value(self) -> &'static str {
        match self {
            Self::Original => "original",
            Self::Balanced => "aac_128",
            Self::High => "aac_256",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerKind {
    Cloud,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerConnection {
    pub kind: ServerKind,
    pub url: String,
    pub credential_id: Option<String>,
    #[serde(default)]
    pub connection_id: Option<String>,
    #[serde(default)]
    pub server_user_id: Option<String>,
}

impl Default for UserConfig {
    fn default() -> Self {
        Self {
            songs_table: SongsTableConfig::default(),
            custom_field_definitions: Vec::new(),
            metadata_fields: vec![
                "title".into(),
                "artist".into(),
                "album".into(),
                "year".into(),
                "genre".into(),
                "albumArtist".into(),
            ],
            theme: ThemePreference::System,
            density: Density::Default,
            reduce_motion: false,
            needs_onboarding: true,
            server: None,
            auto_sync: false,
            auto_organize: false,
            auto_update_checks: true,
            cloud_audio_quality: CloudAudioQuality::Original,
            playback_cache_mb: 2048,
            download_library_root: None,
            equalizer: equalizer::Settings::default(),
            keyboard: keyboard::KeyboardSettings::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    #[default]
    Light,
    Dark,
    System,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    #[default]
    Default,
    Compact,
    Comfort,
}

impl UserConfig {
    pub fn load_config(path: &PathBuf) -> Self {
        if let Ok(contents) = std::fs::read_to_string(path) {
            match serde_json::from_str(&contents) {
                Ok(cfg) => cfg,
                Err(_) => {
                    let default = UserConfig::default();
                    let _ = UserConfig::save_config(path, &default);
                    default
                }
            }
        } else {
            let default = UserConfig::default();
            let _ = UserConfig::save_config(path, &default);
            default
        }
    }
    pub fn save_config(path: &PathBuf, config: &UserConfig) -> std::io::Result<()> {
        let json = serde_json::to_string_pretty(config)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        let result = (|| {
            use std::io::Write;
            let mut file = std::fs::File::create(&temporary)?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
            std::fs::rename(&temporary, path)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        result
    }
}
