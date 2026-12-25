use std::collections::{HashMap, HashSet};

use serde::Deserialize;

use crate::http;
use crate::mojang::{Manifest, ManifestVersion};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoaderKind {
    Vanilla,
    Fabric,
    Forge,
    OptiFine,
}

impl LoaderKind {
    pub fn key(self) -> &'static str {
        match self {
            LoaderKind::Vanilla => "vanilla",
            LoaderKind::Fabric => "fabric",
            LoaderKind::Forge => "forge",
            LoaderKind::OptiFine => "optifine",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LoaderKind::Vanilla => "Vanilla",
            LoaderKind::Fabric => "Fabric",
            LoaderKind::Forge => "Forge",
            LoaderKind::OptiFine => "OptiFine",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "fabric" => LoaderKind::Fabric,
            "forge" => LoaderKind::Forge,
            "optifine" | "of" => LoaderKind::OptiFine,
            _ => LoaderKind::Vanilla,
        }
    }
}

#[derive(Clone, Debug)]
pub struct OptiFineSpec {
    pub type_: String,
    pub patch: String,
    pub filename: String,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub mc: String,
    pub kind: String,
    pub release_time: Option<String>,
    pub loader: LoaderKind,
    pub loader_version: String,
    pub profile_id: String,
    pub optifine: Option<OptiFineSpec>,
    pub url: String,
    pub sha1: Option<String>,
}

impl Entry {
    pub fn vanilla(v: &ManifestVersion) -> Self {
        Self {
            mc: v.id.clone(),
            kind: v.kind.clone(),
            release_time: v.release_time.clone(),
            loader: LoaderKind::Vanilla,
            loader_version: String::new(),
            profile_id: v.id.clone(),
            optifine: None,
            url: v.url.clone(),
            sha1: v.sha1.clone(),
        }
    }

    /// Chip pendek untuk hero: "Fabric 0.20.1", "Forge 68.0.2", "OptiFine K3".
    pub fn loader_label(&self) -> String {
        match self.loader {
            LoaderKind::Vanilla => "Vanilla".to_string(),
            LoaderKind::Fabric => format!("Fabric {}", self.loader_version),
            LoaderKind::Forge => format!("Forge {}", self.loader_version),
            LoaderKind::OptiFine => match &self.optifine {
                Some(o) => format!("OptiFine {}", o.patch),
                None => format!("OptiFine {}", self.loader_version),
            },
        }
    }
}

pub fn build_vanilla(manifest: &Manifest) -> Vec<Entry> {
    manifest.versions.iter().map(Entry::vanilla).collect()
}

#[derive(Deserialize)]
struct FabricGame {
    version: String,
}

#[derive(Deserialize)]
struct FabricLoader {
    version: String,
    #[serde(default)]
    stable: bool,
}

/// Loader Fabric terbaru (stabil kalau ada).
pub fn latest_fabric_loader() -> Result<String, String> {
    let bytes = http::get_bytes("https://meta.fabricmc.net/v2/versions/loader")?;
    let list: Vec<FabricLoader> = serde_json::from_slice(&bytes)
        .map_err(|e| format!("Daftar loader Fabric tidak terbaca: {e}"))?;
    list.iter()
        .find(|l| l.stable)
        .or_else(|| list.first())
        .map(|l| l.version.clone())
        .ok_or_else(|| "Fabric tidak mengembalikan daftar loader".to_string())
}

pub fn latest_fabric_loader_for(_base: &[ManifestVersion]) -> Result<String, String> {
    latest_fabric_loader()
}

fn fetch_fabric(base: &[ManifestVersion]) -> Result<Vec<Entry>, String> {
    let games_bytes = http::get_bytes("https://meta.fabricmc.net/v2/versions/game")?;
    let games: Vec<FabricGame> = serde_json::from_slice(&games_bytes)
        .map_err(|e| format!("Daftar versi Fabric tidak terbaca: {e}"))?;
    let supported: HashSet<String> = games.into_iter().map(|g| g.version).collect();
    let loader = latest_fabric_loader()?;
    let mut out = Vec::new();
    for v in base {
        if !supported.contains(&v.id) {
            continue;
        }
        out.push(Entry {
            mc: v.id.clone(),
            kind: v.kind.clone(),
            release_time: v.release_time.clone(),
            loader: LoaderKind::Fabric,
            loader_version: loader.clone(),
            profile_id: format!("fabric-loader-{loader}-{}", v.id),
            optifine: None,
            url: v.url.clone(),
            sha1: v.sha1.clone(),
        });
    }
    if out.is_empty() {
        return Err("Tidak ada versi Minecraft yang didukung Fabric".into());
    }
    Ok(out)
}

fn version_parts(s: &str) -> Vec<u64> {
    s.split(['.', '-', '+'])
        .map(|p| p.parse::<u64>().unwrap_or(0))
        .collect()
}

fn fetch_forge(base: &[ManifestVersion]) -> Result<Vec<Entry>, String> {
    let bytes = http::get_bytes("https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml")?;
    let text = String::from_utf8_lossy(&bytes);
    let re = regex_lite::Regex::new(r"<version>([^<]+)</version>")
        .map_err(|e| e.to_string())?;
    let mut latest: HashMap<String, String> = HashMap::new();
    for cap in re.captures_iter(&text) {
        let full = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        let mut parts = full.split('-');
        let (Some(mc), Some(forge)) = (parts.next(), parts.next()) else {
            continue;
        };
        if !forge.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        let better = match latest.get(mc) {
            Some(old) => version_parts(forge) > version_parts(old),
            None => true,
        };
        if better {
            latest.insert(mc.to_string(), forge.to_string());
        }
    }
    let mut out = Vec::new();
    for v in base {
        if let Some(forge) = latest.get(&v.id) {
            out.push(Entry {
                mc: v.id.clone(),
                kind: v.kind.clone(),
                release_time: v.release_time.clone(),
                loader: LoaderKind::Forge,
                loader_version: forge.clone(),
                profile_id: format!("{}-forge-{}", v.id, forge),
                optifine: None,
                url: v.url.clone(),
                sha1: v.sha1.clone(),
            });
        }
    }
    if out.is_empty() {
        return Err("Tidak ada versi Forge yang cocok".into());
    }
    Ok(out)
}

/// Nama file OptiFine: `OptiFine_<mc>_<edition>_<channel>_<patch>.jar`
/// (mis. `OptiFine_26.3_HD_U_K3.jar` → type `HD_U`, patch `K3`). Preview
/// (`..._K2_pre3.jar`) sengaja tidak cocok karena formatnya lain.
fn parse_optifine_name(name: &str) -> Option<(String, String, String)> {
    let re = regex_lite::Regex::new(
        r"^OptiFine_([0-9][^_]*)_([A-Za-z0-9]+)_([A-Za-z0-9]+)_([A-Za-z0-9]+)\.jar$",
    )
    .ok()?;
    let cap = re.captures(name)?;
    let mc = cap.get(1)?.as_str().to_string();
    let ty = format!("{}_{}", cap.get(2)?.as_str(), cap.get(3)?.as_str());
    let patch = cap.get(4)?.as_str().to_string();
    Some((mc, ty, patch))
}

fn fetch_optifine(base: &[ManifestVersion]) -> Result<Vec<Entry>, String> {
    let bytes = http::get_bytes("https://optifine.net/downloads")?;
    let text = String::from_utf8_lossy(&bytes);
    let re = regex_lite::Regex::new(r"OptiFine_[A-Za-z0-9_.]+\.jar")
        .map_err(|e| e.to_string())?;
    let by_id: HashMap<&str, &ManifestVersion> =
        base.iter().map(|v| (v.id.as_str(), v)).collect();
    let mut found: HashMap<String, OptiFineSpec> = HashMap::new();
    for m in re.find_iter(&text) {
        let name = m.as_str();
        let Some((mc, ty, patch)) = parse_optifine_name(name) else {
            continue;
        };
        if !by_id.contains_key(mc.as_str()) {
            continue;
        }
        found.entry(mc.clone()).or_insert_with(|| OptiFineSpec {
            type_: ty,
            patch,
            filename: name.to_string(),
        });
    }
    let mut out = Vec::new();
    for v in base {
        if let Some(spec) = found.get(&v.id) {
            out.push(Entry {
                mc: v.id.clone(),
                kind: v.kind.clone(),
                release_time: v.release_time.clone(),
                loader: LoaderKind::OptiFine,
                loader_version: format!("{}_{}", spec.type_, spec.patch),
                profile_id: format!("{}-OptiFine_{}_{}", v.id, spec.type_, spec.patch),
                optifine: Some(spec.clone()),
                url: v.url.clone(),
                sha1: v.sha1.clone(),
            });
        }
    }
    if out.is_empty() {
        return Err("Tidak ada versi OptiFine yang cocok".into());
    }
    Ok(out)
}

pub fn fetch_catalog(kind: LoaderKind, base: &[ManifestVersion]) -> Result<Vec<Entry>, String> {
    match kind {
        LoaderKind::Vanilla => Ok(Vec::new()),
        LoaderKind::Fabric => fetch_fabric(base),
        LoaderKind::Forge => fetch_forge(base),
        LoaderKind::OptiFine => fetch_optifine(base),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loader_keys_roundtrip() {
        for k in [
            LoaderKind::Vanilla,
            LoaderKind::Fabric,
            LoaderKind::Forge,
            LoaderKind::OptiFine,
        ] {
            assert_eq!(LoaderKind::from_key(k.key()), k);
        }
        assert_eq!(LoaderKind::from_key("of"), LoaderKind::OptiFine);
    }

    #[test]
    fn optifine_name_parsing() {
        assert_eq!(
            parse_optifine_name("OptiFine_26.3_HD_U_K3.jar"),
            Some(("26.3".into(), "HD_U".into(), "K3".into()))
        );
        assert_eq!(
            parse_optifine_name("OptiFine_1.10.2_HD_U_C1.jar"),
            Some(("1.10.2".into(), "HD_U".into(), "C1".into()))
        );
        assert_eq!(parse_optifine_name("OptiFine_26.2_HD_U_K2_pre3.jar"), None);
        assert_eq!(parse_optifine_name("preview_OptiFine_26.3_HD_U_K3.jar"), None);
    }

    #[test]
    fn version_order_compare() {
        assert!(version_parts("68.0.2") > version_parts("68.0.1"));
        assert!(version_parts("47.4.32") > version_parts("47.2.0"));
        assert!(version_parts("10.13.4.1614") > version_parts("10.13.4.999"));
    }
}
