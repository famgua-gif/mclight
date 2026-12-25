use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use crate::http;
use crate::launch::Event;
use crate::loaders::{Entry, LoaderKind};

/// Mod bawaan yang ikut disinkronkan di semua PC (kalau tersedia untuk versi MC itu).
pub const FABRIC_DEFAULTS: &[&str] = &["sodium", "lithium", "undead-nights"];
pub const FORGE_DEFAULTS: &[&str] = &["undead-nights", "ly-clumps"];

pub fn default_mods(loader: LoaderKind) -> &'static [&'static str] {
    match loader {
        LoaderKind::Fabric => FABRIC_DEFAULTS,
        LoaderKind::Forge => FORGE_DEFAULTS,
        _ => &[],
    }
}

pub fn key_of(loader: LoaderKind, mc: &str) -> String {
    format!("{}:{}", loader.key(), mc)
}

/// Daftar slug yang diinginkan untuk satu target (bawaan + tambahan user), urut & unik.
pub fn wanted_list(loader: LoaderKind, extra: &[String]) -> Vec<String> {
    let mut set: std::collections::BTreeSet<String> = default_mods(loader)
        .iter()
        .map(|s| s.to_string())
        .collect();
    for s in extra {
        let s = s.trim().to_lowercase();
        if !s.is_empty() {
            set.insert(s);
        }
    }
    set.into_iter().collect()
}

#[derive(Clone, Debug, Deserialize)]
pub struct ModHit {
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    client_side: String,
}

#[derive(Deserialize)]
struct SearchResp {
    #[serde(default)]
    hits: Vec<ModHit>,
}

fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Cari mod di Modrinth yang cocok dengan loader + versi MC.
pub fn search(query: &str, loader: LoaderKind, mc: &str) -> Result<Vec<ModHit>, String> {
    if !matches!(loader, LoaderKind::Fabric | LoaderKind::Forge) {
        return Err("Mod hanya tersedia untuk Fabric dan Forge.".into());
    }
    let facets = format!(
        r#"[["project_type:mod"],["categories:{}"],["versions:{}"]]"#,
        loader.key(),
        mc
    );
    let url = format!(
        "https://api.modrinth.com/v2/search?query={}&limit=20&index=downloads&facets={}",
        enc(query.trim()),
        enc(&facets)
    );
    let bytes = http::get_bytes(&url)?;
    let resp: SearchResp = serde_json::from_slice(&bytes)
        .map_err(|e| format!("Hasil pencarian mod tidak terbaca: {e}"))?;
    // Mod server-only tidak berguna di client.
    Ok(resp
        .hits
        .into_iter()
        .filter(|h| h.client_side != "unsupported")
        .collect())
}

#[derive(Clone, Deserialize)]
struct ApiDep {
    #[serde(default)]
    version_id: Option<String>,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    dependency_type: String,
}

#[derive(Clone, Deserialize, Default)]
struct ApiHashes {
    #[serde(default)]
    sha1: Option<String>,
}

#[derive(Clone, Deserialize)]
struct ApiFile {
    url: String,
    filename: String,
    #[serde(default)]
    primary: bool,
    #[serde(default)]
    hashes: ApiHashes,
    #[serde(default)]
    size: Option<u64>,
}

#[derive(Clone, Deserialize)]
struct ApiVersion {
    #[serde(default)]
    id: String,
    #[serde(default)]
    project_id: String,
    #[serde(default)]
    version_number: String,
    #[serde(default)]
    version_type: String,
    #[serde(default)]
    files: Vec<ApiFile>,
    #[serde(default)]
    dependencies: Vec<ApiDep>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct OutFile {
    filename: String,
    url: String,
    #[serde(default)]
    sha1: String,
    #[serde(default)]
    size: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct StateFile {
    #[serde(default)]
    key: String,
    #[serde(default)]
    wanted: Vec<String>,
    #[serde(default)]
    files: Vec<OutFile>,
}

fn get_versions(project: &str, loader: LoaderKind, mc: &str) -> Result<Vec<ApiVersion>, String> {
    let url = format!(
        "https://api.modrinth.com/v2/project/{}/version?loaders={}&game_versions={}",
        enc(project),
        enc(&format!(r#"["{}"]"#, loader.key())),
        enc(&format!(r#"["{}"]"#, mc))
    );
    let bytes = http::get_bytes(&url)?;
    serde_json::from_slice(&bytes)
        .map_err(|e| format!("Data versi mod {project} tidak terbaca: {e}"))
}

fn get_version(version_id: &str) -> Result<ApiVersion, String> {
    let url = format!("https://api.modrinth.com/v2/version/{}", enc(version_id));
    let bytes = http::get_bytes(&url)?;
    serde_json::from_slice(&bytes).map_err(|e| format!("Data mod tidak terbaca: {e}"))
}

fn pick_version(versions: &[ApiVersion]) -> Option<&ApiVersion> {
    versions
        .iter()
        .find(|v| v.version_type == "release" && !v.files.is_empty())
        .or_else(|| versions.iter().find(|v| !v.files.is_empty()))
}

struct Resolver<'a> {
    loader: LoaderKind,
    mc: &'a str,
    out: Vec<OutFile>,
    seen_projects: HashSet<String>,
    seen_versions: HashSet<String>,
    emit: &'a (dyn Fn(Event) + Send + Sync),
}

impl Resolver<'_> {
    fn add_project(&mut self, project: &str) -> Result<(), String> {
        if !self.seen_projects.insert(project.to_string()) {
            return Ok(());
        }
        let versions = get_versions(project, self.loader, self.mc)?;
        let Some(v) = pick_version(&versions) else {
            (self.emit)(Event::Log(format!(
                "Mod {} tidak tersedia untuk {} {}, dilewati.",
                project,
                self.loader.label(),
                self.mc
            )));
            return Ok(());
        };
        let v = v.clone();
        self.add_version(v)
    }

    fn add_version(&mut self, v: ApiVersion) -> Result<(), String> {
        if !v.project_id.is_empty() {
            self.seen_projects.insert(v.project_id.clone());
        }
        if !v.id.is_empty() && !self.seen_versions.insert(v.id.clone()) {
            return Ok(());
        }
        let Some(file) = v.files.iter().find(|f| f.primary).or_else(|| v.files.first()) else {
            return Ok(());
        };
        let filename = Path::new(&file.filename)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| file.filename.clone());
        if !self.out.iter().any(|o| o.filename == filename) {
            self.out.push(OutFile {
                filename,
                url: file.url.clone(),
                sha1: file.hashes.sha1.clone().unwrap_or_default(),
                size: file.size.unwrap_or(0),
            });
        }
        let deps = v.dependencies.clone();
        for d in deps {
            if d.dependency_type != "required" {
                continue;
            }
            let vid = d.version_id.as_deref().filter(|s| !s.is_empty());
            let pid = d.project_id.as_deref().filter(|s| !s.is_empty());
            if let Some(vid) = vid {
                if self.seen_versions.contains(vid) {
                    continue;
                }
                let dep = get_version(vid)?;
                self.add_version(dep)?;
            } else if let Some(pid) = pid {
                self.add_project(pid)?;
            }
        }
        Ok(())
    }
}

fn file_sha1(path: &Path) -> Option<String> {
    let mut f = fs::File::open(path).ok()?;
    let mut hasher = Sha1::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn ensure_file(
    agent: &ureq::Agent,
    file: &OutFile,
    mods_dir: &Path,
    emit: &(dyn Fn(Event) + Send + Sync),
) -> Result<bool, String> {
    let dest = mods_dir.join(&file.filename);
    let need_sha1 = !file.sha1.is_empty();
    if dest.is_file() {
        let ok = if need_sha1 {
            file_sha1(&dest)
                .map(|h| h.eq_ignore_ascii_case(&file.sha1))
                .unwrap_or(false)
        } else {
            true
        };
        if ok {
            return Ok(false);
        }
        let _ = fs::remove_file(&dest);
    }
    (emit)(Event::Status(format!("Mengunduh mod {}...", file.filename)));
    let label = format!("Mengunduh mod {}", file.filename);
    let size = file.size.max(1);
    let mut on_progress = |n: u64| {
        (emit)(Event::Progress {
            label: label.clone(),
            done: n.min(size),
            total: size,
        });
    };
    http::fetch_to_file(
        agent,
        &file.url,
        &dest,
        if need_sha1 { Some(file.sha1.as_str()) } else { None },
        if file.size > 0 { Some(file.size) } else { None },
        &mut on_progress,
    )?;
    Ok(true)
}

fn load_state(path: &Path) -> Option<StateFile> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
}

/// Sinkronkan mod untuk `entry` ke `<game_dir>/mods`: unduh yang belum ada / salah,
/// hapus file terkelola yang tidak lagi diinginkan. Non-Fabric/Forge tidak melakukan apa-apa.
/// Mengembalikan jumlah file mod yang dikelola.
pub fn sync(
    root: &Path,
    game_dir: &Path,
    entry: &Entry,
    extra: &[String],
    emit: &(dyn Fn(Event) + Send + Sync),
) -> Result<usize, String> {
    if !matches!(entry.loader, LoaderKind::Fabric | LoaderKind::Forge) {
        return Ok(0);
    }
    let key = key_of(entry.loader, &entry.mc);
    let wanted = wanted_list(entry.loader, extra);
    let mods_dir = game_dir.join("mods");
    let state_path = root.join("mods_state.json");
    let old = load_state(&state_path);

    let files = match old.as_ref().filter(|s| s.key == key && s.wanted == wanted) {
        Some(s) => s.files.clone(),
        None => {
            (emit)(Event::Status(format!(
                "Menyinkronkan daftar mod {} {}...",
                entry.loader.label(),
                entry.mc
            )));
            let mut resolver = Resolver {
                loader: entry.loader,
                mc: &entry.mc,
                out: Vec::new(),
                seen_projects: HashSet::new(),
                seen_versions: HashSet::new(),
                emit,
            };
            for slug in &wanted {
                resolver.add_project(slug)?;
            }
            resolver.out
        }
    };

    fs::create_dir_all(&mods_dir)
        .map_err(|e| format!("Gagal membuat folder mod: {e}"))?;
    let agent = http::agent();
    let mut downloaded = 0usize;
    for f in &files {
        if ensure_file(&agent, f, &mods_dir, emit)? {
            downloaded += 1;
        }
    }

    // Bersihkan jar yang dulu dikelola tapi tidak dipakai lagi (ganti versi/loader/mod).
    if let Some(old) = &old {
        for of in &old.files {
            if !files.iter().any(|f| f.filename == of.filename) {
                let p = mods_dir.join(&of.filename);
                if p.is_file() {
                    let _ = fs::remove_file(p);
                }
            }
        }
    }

    let state = StateFile {
        key,
        wanted,
        files: files.clone(),
    };
    if let Some(parent) = state_path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(&state).map_err(|e| e.to_string())?;
    fs::write(&state_path, text).map_err(|e| format!("Gagal menulis status mod: {e}"))?;

    if !files.is_empty() {
        (emit)(Event::Status(format!(
            "Mod siap: {} file{}.",
            files.len(),
            if downloaded > 0 {
                format!(" ({downloaded} baru diunduh)")
            } else {
                String::new()
            }
        )));
    }
    Ok(files.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wanted_merges_defaults_and_dedupes() {
        let w = wanted_list(LoaderKind::Fabric, &["Sodium".into(), " mod-x ".into(), "".into()]);
        assert_eq!(
            w,
            vec![
                "lithium".to_string(),
                "mod-x".to_string(),
                "sodium".to_string(),
                "undead-nights".to_string()
            ]
        );
        assert!(wanted_list(LoaderKind::Vanilla, &["x".into()]) == vec!["x".to_string()]);
        assert_eq!(key_of(LoaderKind::Forge, "26.4.1"), "forge:26.4.1");
    }

    #[test]
    fn url_encoding_and_search_parse() {
        assert_eq!(enc(r#"[["a:b"]]"#), "%5B%5B%22a%3Ab%22%5D%5D");
        let raw = r#"{"hits":[
            {"slug":"sodium","title":"Sodium","description":"FPS","downloads":10,"client_side":"required"},
            {"slug":"server-only","title":"S","description":"x","downloads":1,"client_side":"unsupported"}
        ]}"#;
        let resp: SearchResp = serde_json::from_str(raw).unwrap();
        let kept: Vec<_> = resp
            .hits
            .into_iter()
            .filter(|h| h.client_side != "unsupported")
            .collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].slug, "sodium");
    }

    #[test]
    fn version_pick_prefers_release_and_primary_file() {
        let raw = r#"[
            {"id":"b1","project_id":"p","version_number":"2.0-beta","version_type":"beta",
             "files":[{"url":"https://x/b.jar","filename":"b.jar","primary":true,"hashes":{"sha1":"aa"},"size":2}],
             "dependencies":[]},
            {"id":"r1","project_id":"p","version_number":"1.0","version_type":"release",
             "files":[{"url":"https://x/lib.jar","filename":"lib.jar","primary":false,"hashes":{"sha1":"bb"},"size":1},
                      {"url":"https://x/main.jar","filename":"main.jar","primary":true,"hashes":{"sha1":"cc"},"size":3}],
             "dependencies":[{"version_id":null,"project_id":"dep","dependency_type":"required"},
                             {"version_id":"","project_id":"opt","dependency_type":"optional"}]}
        ]"#;
        let versions: Vec<ApiVersion> = serde_json::from_str(raw).unwrap();
        let v = pick_version(&versions).unwrap();
        assert_eq!(v.id, "r1");
        let f = v.files.iter().find(|f| f.primary).unwrap();
        assert_eq!(f.filename, "main.jar");
        assert_eq!(f.hashes.sha1.as_deref(), Some("cc"));
        assert_eq!(v.dependencies[0].dependency_type, "required");
    }
}
