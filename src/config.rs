use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const DEFAULT_RAM_MB: u32 = 4096;

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct MsAccount {
    pub name: String,
    pub uuid: String,
    pub refresh_token: String,
    pub access_token: String,
    pub xuid: String,
    pub obtained_at: u64,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Config {
    #[serde(default = "default_username")]
    pub username: String,
    #[serde(default = "default_ram")]
    pub ram_mb: u32,
    #[serde(default)]
    pub selected_version: Option<String>,
    #[serde(default = "default_loader")]
    pub selected_loader: String,
    #[serde(default)]
    pub show_snapshots: bool,
    #[serde(default)]
    pub ms: Option<MsAccount>,
    #[serde(default)]
    pub use_ms: bool,
    /// Mod pilihan user per `"<loader>:<mc>"` (slug Modrinth); mod bawaan ada di kode.
    #[serde(default)]
    pub mods: BTreeMap<String, Vec<String>>,
}

fn default_username() -> String {
    "Player".to_string()
}

fn default_loader() -> String {
    "vanilla".to_string()
}

fn default_ram() -> u32 {
    DEFAULT_RAM_MB
}

impl Default for Config {
    fn default() -> Self {
        Self {
            username: default_username(),
            ram_mb: default_ram(),
            selected_version: None,
            selected_loader: default_loader(),
            show_snapshots: false,
            ms: None,
            use_ms: false,
            mods: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Paths {
    pub root: PathBuf,
    pub game_dir: PathBuf,
}

impl Paths {
    fn root_from(data_dir: Option<PathBuf>, exe_dir: Option<PathBuf>, portable: bool) -> PathBuf {
        if portable {
            return exe_dir
                .map(|d| d.join("data"))
                .unwrap_or_else(|| PathBuf::from("data"));
        }
        data_dir
            .map(|d| d.join("mclight"))
            .unwrap_or_else(|| PathBuf::from("mclight"))
    }

    pub fn discover() -> Self {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let root = Self::root_from(dirs::data_dir(), exe_dir, cfg!(feature = "portable"));
        let game_dir = root.join("game");
        Self { root, game_dir }
    }

    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.json")
    }
}

pub fn load_config(paths: &Paths) -> Config {
    fs::read_to_string(paths.config_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_config(paths: &Paths, cfg: &Config) -> Result<(), String> {
    if let Some(parent) = paths.config_file().parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    fs::write(paths.config_file(), text).map_err(|e| e.to_string())
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[allow(dead_code)]
pub fn ensure_dir(p: &Path) -> Result<(), String> {
    fs::create_dir_all(p).map_err(|e| format!("Gagal membuat folder {}: {e}", p.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_data_lives_next_to_exe() {
        let p = Paths::root_from(Some(PathBuf::from("C:/Users/x/AppData/Roaming")), Some(PathBuf::from("D:/McLight")), true);
        assert_eq!(p, PathBuf::from("D:/McLight/data"));
        let n = Paths::root_from(Some(PathBuf::from("C:/Users/x/AppData/Roaming")), Some(PathBuf::from("D:/McLight")), false);
        assert_eq!(n, PathBuf::from("C:/Users/x/AppData/Roaming/mclight"));
    }
}
