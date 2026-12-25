use std::collections::HashMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::http;
use crate::rules::Rule;

pub const MANIFEST_URL: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct Manifest {
    pub latest: Latest,
    pub versions: Vec<ManifestVersion>,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct Latest {
    pub release: String,
    pub snapshot: String,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct ManifestVersion {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub url: String,
    #[serde(default)]
    pub sha1: Option<String>,
    #[serde(default, rename = "releaseTime")]
    pub release_time: Option<String>,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct VersionJson {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub main_class: Option<String>,
    pub assets: Option<String>,
    pub asset_index: Option<AssetIndex>,
    pub downloads: Option<VersionDownloads>,
    #[serde(default)]
    pub libraries: Vec<Library>,
    pub arguments: Option<Arguments>,
    pub java_version: Option<JavaVersion>,
    pub logging: Option<Logging>,
    pub minecraft_arguments: Option<String>,
    #[serde(default)]
    pub inherits_from: Option<String>,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AssetIndex {
    pub id: String,
    pub url: String,
    #[serde(default)]
    pub sha1: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub total_size: Option<u64>,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct VersionDownloads {
    pub client: Option<Artifact>,
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct Artifact {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub sha1: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub url: String,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct Library {
    pub name: String,
    pub downloads: Option<LibraryDownloads>,
    pub natives: Option<HashMap<String, String>>,
    pub rules: Option<Vec<Rule>>,
    pub extract: Option<Extract>,
    /// Base Maven repo untuk library loader (Fabric/Forge) tanpa blok downloads.
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub sha1: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct LibraryDownloads {
    pub artifact: Option<Artifact>,
    pub classifiers: Option<HashMap<String, Artifact>>,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct Extract {
    #[serde(default)]
    pub exclude: Vec<String>,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct Arguments {
    #[serde(default)]
    pub game: Vec<ArgEntry>,
    #[serde(default)]
    pub jvm: Vec<ArgEntry>,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(untagged)]
pub enum ArgEntry {
    Plain(String),
    Rule {
        rules: Option<Vec<Rule>>,
        value: StringOrVec,
    },
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(untagged)]
pub enum StringOrVec {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct JavaVersion {
    #[serde(default)]
    pub major_version: u32,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct Logging {
    pub client: Option<LogConfig>,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LogConfig {
    pub argument: String,
    pub file: LogFile,
    #[serde(rename = "type")]
    pub kind: Option<String>,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct LogFile {
    pub id: String,
    pub url: String,
    #[serde(default)]
    pub sha1: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
}

/// Index aset: `objects` nama -> blob di assets/objects/xx/hash.
#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct AssetIndexJson {
    #[serde(default)]
    pub objects: HashMap<String, AssetObject>,
    #[serde(default)]
    pub virtual_assets: bool,
    #[serde(default, rename = "virtual")]
    pub virtual_flag: bool,
    #[serde(default, rename = "map_to_resources")]
    pub map_to_resources: Option<bool>,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct AssetObject {
    pub hash: String,
    pub size: u64,
}

impl AssetIndexJson {
    pub fn is_virtual(&self) -> bool {
        self.virtual_flag || self.virtual_assets
    }
}

fn manifest_cache(root: &Path) -> std::path::PathBuf {
    root.join("meta").join("version_manifest_v2.json")
}

pub fn read_cached_manifest(root: &Path) -> Option<Manifest> {
    let text = fs::read_to_string(manifest_cache(root)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Ambil manifest segar dari Mojang lalu simpan ke cache.
pub fn fetch_manifest(root: &Path) -> Result<Manifest, String> {
    let bytes = http::get_bytes(MANIFEST_URL)?;
    let m: Manifest = serde_json::from_slice(&bytes)
        .map_err(|e| format!("Manifest versi tidak bisa dibaca: {e}"))?;
    let cache = manifest_cache(root);
    if let Some(p) = cache.parent() {
        let _ = fs::create_dir_all(p);
    }
    let _ = fs::write(&cache, &bytes);
    Ok(m)
}

/// JSON versi di-cache di versions/<id>/<id>.json. Versi yang sudah ada di cache
/// dianggap final; kalau belum ada, unduh dari URL manifest dan cek sha1-nya.
pub fn load_version_json(root: &Path, v: &ManifestVersion) -> Result<VersionJson, String> {
    let dir = root.join("versions").join(&v.id);
    let cache = dir.join(format!("{}.json", v.id));
    if let Ok(text) = fs::read_to_string(&cache) {
        if let Ok(j) = serde_json::from_str::<VersionJson>(&text) {
            if j.id == v.id {
                return Ok(j);
            }
        }
    }
    let bytes = http::get_bytes(&v.url)?;
    if let Some(sha) = &v.sha1 {
        if !http::sha1_hex(&bytes).eq_ignore_ascii_case(sha) {
            return Err(format!("Checksum JSON versi {} tidak cocok", v.id));
        }
    }
    let j: VersionJson = serde_json::from_slice(&bytes)
        .map_err(|e| format!("JSON versi {} tidak bisa dibaca: {e}", v.id))?;
    let _ = fs::create_dir_all(&dir);
    let _ = fs::write(&cache, &bytes);
    Ok(j)
}
