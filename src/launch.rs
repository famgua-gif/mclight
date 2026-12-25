use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::http;
use crate::install;
use crate::loaders::{Entry, LoaderKind};
use crate::mojang::{ArgEntry, AssetIndexJson, StringOrVec};
use crate::rules::{self, Features};

#[derive(Clone, Debug)]
pub enum Event {
    Status(String),
    Progress { label: String, done: u64, total: u64 },
    Log(String),
    Started,
}

pub struct Account {
    pub name: String,
    pub uuid: String,
    pub access_token: String,
    pub user_type: String,
    pub xuid: String,
}

pub struct LaunchRequest {
    pub root: PathBuf,
    pub game_dir: PathBuf,
    pub version: Entry,
    pub account: Account,
    pub ram_mb: u32,
    /// Mod pilihan user (slug Modrinth); mod bawaan ditambahkan oleh `mods::sync`.
    pub mods: Vec<String>,
}

pub fn offline_uuid(name: &str) -> String {
    let mut b = md5::compute(format!("OfflinePlayer:{name}")).0;
    b[6] = (b[6] & 0x0f) | 0x30;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// UUID dari profil Microsoft (32 hex tanpa strip) jadi format 8-4-4-4-12.
pub fn dashed_uuid(id: &str) -> String {
    let h: String = id.chars().filter(|c| *c != '-').collect();
    if h.len() == 32 {
        format!(
            "{}-{}-{}-{}-{}",
            &h[0..8],
            &h[8..12],
            &h[12..16],
            &h[16..20],
            &h[20..32]
        )
    } else {
        id.to_string()
    }
}

fn ext_of(name: &str) -> (&str, &str) {
    match name.split_once('@') {
        Some((a, e)) => (a, e),
        None => (name, "jar"),
    }
}

fn maven_rel(coord: &str, classifier: Option<&str>) -> String {
    let (coord, ext) = ext_of(coord);
    let parts: Vec<&str> = coord.split(':').collect();
    if parts.len() < 3 {
        return format!("{coord}.{ext}");
    }
    let group = parts[0].replace('.', "/");
    let (artifact, version) = (parts[1], parts[2]);
    let cls = classifier.or_else(|| parts.get(3).copied());
    match cls {
        Some(c) if !c.is_empty() => {
            format!("{group}/{artifact}/{version}/{artifact}-{version}-{c}.{ext}")
        }
        _ => format!("{group}/{artifact}/{version}/{artifact}-{version}.{ext}"),
    }
}

pub fn maven_path(name: &str) -> String {
    maven_rel(name, None)
}

fn maven_path_with_classifier(name: &str, classifier: &str) -> String {
    maven_rel(name, Some(classifier))
}

fn substitute(tpl: &str, vars: &HashMap<&'static str, String>) -> String {
    let mut out = tpl.to_string();
    for (k, v) in vars {
        let needle = format!("${{{k}}}");
        if out.contains(&needle) {
            out = out.replace(&needle, v);
        }
    }
    out
}

fn push_template(s: &str, vars: &HashMap<&'static str, String>, out: &mut Vec<String>) {
    for tok in s.split_whitespace() {
        out.push(substitute(tok, vars));
    }
}

fn append_arg(
    entry: &ArgEntry,
    features: &Features,
    vars: &HashMap<&'static str, String>,
    out: &mut Vec<String>,
) {
    match entry {
        // Entri polos adalah satu argumen utuh; spasi di dalamnya bermakna
        // (mis. "-DFabricMcEmu= net.minecraft.client.main.Main " milik Fabric).
        ArgEntry::Plain(s) => out.push(substitute(s, vars)),
        ArgEntry::Rule { rules, value } => {
            if !rules::allowed(rules.as_ref(), features) {
                return;
            }
            match value {
                StringOrVec::One(s) => push_template(s, vars, out),
                StringOrVec::Many(v) => {
                    for s in v {
                        push_template(s, vars, out);
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Java runtime
// ---------------------------------------------------------------------------

#[cfg(windows)]
const JAVA_BIN: &str = "java.exe";
#[cfg(not(windows))]
const JAVA_BIN: &str = "java";

fn find_java_under(dir: &Path) -> Option<PathBuf> {
    if !dir.is_dir() {
        return None;
    }
    let mut queue: VecDeque<(PathBuf, u32)> = VecDeque::new();
    queue.push_back((dir.to_path_buf(), 0));
    while let Some((d, depth)) = queue.pop_front() {
        let direct = d.join("bin").join(JAVA_BIN);
        if direct.is_file() {
            return Some(direct);
        }
        if depth >= 4 {
            continue;
        }
        if let Ok(rd) = fs::read_dir(&d) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    queue.push_back((p, depth + 1));
                }
            }
        }
    }
    None
}

fn java_major_of(java: &Path) -> Option<u32> {
    let mut cmd = Command::new(java);
    cmd.arg("-version");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().ok()?;
    let text = String::from_utf8_lossy(&out.stderr).to_string()
        + &String::from_utf8_lossy(&out.stdout);
    let start = text.find('"')? + 1;
    let end = text[start..].find('"')? + start;
    let mut parts = text[start..end].split(['.', '_', '-']);
    let first: u32 = parts.next()?.parse().ok()?;
    if first == 1 {
        parts.next()?.parse().ok()
    } else {
        Some(first)
    }
}

fn path_java(major: u32) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let p = dir.join(JAVA_BIN);
        if p.is_file() && java_major_of(&p) == Some(major) {
            return Some(p);
        }
    }
    None
}

struct JrePackage {
    link: String,
    name: String,
    size: u64,
}

fn adoptium_package(major: u32) -> Result<JrePackage, String> {
    let os = if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "mac"
    } else {
        "linux"
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        "x64"
    };
    let url = format!(
        "https://api.adoptium.net/v3/assets/latest/{major}/hotspot?architecture={arch}&image_type=jre&os={os}&vendor=eclipse"
    );
    let v: Value = http::agent()
        .get(&url)
        .call()
        .map_err(|e| format!("Gagal menghubungi Adoptium untuk Java {major}: {e}"))?
        .into_json()
        .map_err(|e| format!("Respons Adoptium tidak terbaca: {e}"))?;
    let pkg = &v[0]["binary"]["package"];
    let link = pkg["link"].as_str().ok_or("Adoptium tidak memberi link unduhan")?;
    let name = pkg["name"].as_str().unwrap_or("jre.zip");
    let size = pkg["size"].as_u64().unwrap_or(0);
    Ok(JrePackage {
        link: link.to_string(),
        name: name.to_string(),
        size,
    })
}

pub fn extract_zip(zip_path: &Path, dest: &Path) -> Result<(), String> {
    let file = fs::File::open(zip_path).map_err(|e| format!("Gagal membuka {}: {e}", zip_path.display()))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("Zip rusak: {e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| format!("Zip rusak: {e}"))?;
        let raw = entry.name().replace('\\', "/");
        if raw.starts_with('/') || raw.contains("..") || raw.contains(':') {
            continue;
        }
        let out = dest.join(&raw);
        if entry.is_dir() || raw.ends_with('/') {
            fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut f = fs::File::create(&out).map_err(|e| format!("Gagal menulis {}: {e}", out.display()))?;
        std::io::copy(&mut entry, &mut f).map_err(|e| format!("Gagal mengekstrak {}: {e}", out.display()))?;
    }
    Ok(())
}

fn extract_natives(jar: &Path, natives_dir: &Path, excludes: &[String]) -> Result<(), String> {
    let file = fs::File::open(jar).map_err(|e| format!("Gagal membuka {}: {e}", jar.display()))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("Native jar rusak: {e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| format!("Native jar rusak: {e}"))?;
        let raw = entry.name().replace('\\', "/");
        if entry.is_dir() || raw.ends_with('/') {
            continue;
        }
        if raw.starts_with('/') || raw.contains("..") || raw.contains(':') {
            continue;
        }
        if excludes.iter().any(|ex| raw.starts_with(ex.as_str())) {
            continue;
        }
        let out = natives_dir.join(&raw);
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut f = fs::File::create(&out).map_err(|e| format!("Gagal menulis {}: {e}", out.display()))?;
        std::io::copy(&mut entry, &mut f).map_err(|e| format!("Gagal mengekstrak native {}: {e}", out.display()))?;
    }
    Ok(())
}

pub fn extract_tar_gz(archive: &Path, dest: &Path) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|e| format!("Gagal membuat {}: {e}", dest.display()))?;
    let out = Command::new("tar")
        .arg("-xzf")
        .arg(archive)
        .arg("-C")
        .arg(dest)
        .output()
        .map_err(|e| format!("Gagal menjalankan tar: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "Gagal mengekstrak {}: {}",
            archive.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

pub(crate) fn ensure_java(
    root: &Path,
    major: u32,
    emit: &(dyn Fn(Event) + Send + Sync),
) -> Result<PathBuf, String> {
    let rt_dir = root.join("runtimes").join(format!("java-{major}"));
    if let Some(p) = find_java_under(&rt_dir) {
        return Ok(p);
    }
    if let Some(p) = path_java(major) {
        return Ok(p);
    }
    emit(Event::Status(format!(
        "Java {major} belum ada, mengunduh runtime (sekali saja)..."
    )));
    let pkg = adoptium_package(major)?;
    let dl_path = root.join("runtimes").join(&pkg.name);
    if let Some(p) = dl_path.parent() {
        fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let mut done = 0u64;
    let mut last = Instant::now() - Duration::from_secs(1);
    http::fetch_to_file(
        &http::agent(),
        &pkg.link,
        &dl_path,
        None,
        if pkg.size > 0 { Some(pkg.size) } else { None },
        &mut |delta| {
            done += delta;
            if last.elapsed() >= Duration::from_millis(150) {
                last = Instant::now();
                emit(Event::Progress {
                    label: format!("Mengunduh Java {major}"),
                    done,
                    total: pkg.size.max(done),
                });
            }
        },
    )?;
    emit(Event::Progress {
        label: format!("Mengunduh Java {major}"),
        done: pkg.size.max(done),
        total: pkg.size.max(done),
    });
    emit(Event::Status(format!("Mengekstrak Java {major}...")));
    let lower = pkg.name.to_ascii_lowercase();
    if lower.ends_with(".zip") {
        fs::create_dir_all(&rt_dir).map_err(|e| e.to_string())?;
        extract_zip(&dl_path, &rt_dir)?;
    } else if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        extract_tar_gz(&dl_path, &rt_dir)?;
    } else {
        return Err(format!(
            "Format paket Java tidak dikenal ({}); ekstrak manual lalu tambahkan ke PATH.",
            pkg.name
        ));
    }
    let _ = fs::remove_file(&dl_path);
    find_java_under(&rt_dir)
        .ok_or_else(|| format!("Java {major} tidak ditemukan setelah ekstrak"))
}

// ---------------------------------------------------------------------------
// Unduhan paralel
// ---------------------------------------------------------------------------

struct Job {
    url: String,
    dest: PathBuf,
    sha1: Option<String>,
    size: u64,
}

fn add_job(
    jobs: &mut Vec<Job>,
    seen: &mut HashSet<PathBuf>,
    dest: PathBuf,
    url: &str,
    sha1: Option<&str>,
    size: u64,
) -> (u64, u64) {
    if !seen.insert(dest.clone()) {
        return (0, 0);
    }
    if let Ok(m) = fs::metadata(&dest) {
        let len = m.len();
        if (size > 0 && len == size) || (size == 0 && len > 0) {
            return (len, len);
        }
    }
    jobs.push(Job {
        url: url.to_string(),
        dest,
        sha1: sha1.map(|s| s.to_string()),
        size,
    });
    (0, size)
}

struct Shared {
    queue: Mutex<VecDeque<Job>>,
    finished: AtomicU64,
    partial: AtomicU64,
    live_workers: AtomicUsize,
    error: Mutex<Option<String>>,
}

fn run_jobs(
    jobs: Vec<Job>,
    label: &str,
    already_done: u64,
    total: u64,
    emit: &(dyn Fn(Event) + Send + Sync),
) -> Result<(), String> {
    if jobs.is_empty() {
        let done = already_done.max(total);
        emit(Event::Progress { label: label.to_string(), done, total: done });
        return Ok(());
    }
    let n = jobs.len().min(12);
    let shared = Shared {
        queue: Mutex::new(jobs.into_iter().collect()),
        finished: AtomicU64::new(0),
        partial: AtomicU64::new(0),
        live_workers: AtomicUsize::new(0),
        error: Mutex::new(None),
    };
    let total = total.max(already_done);
    std::thread::scope(|scope| {
        for _ in 0..n {
            shared.live_workers.fetch_add(1, Ordering::SeqCst);
            let shared = &shared;
            scope.spawn(move || {
                let agent = http::agent();
                loop {
                    if shared.error.lock().map(|g| g.is_some()).unwrap_or(true) {
                        break;
                    }
                    let job = {
                        let mut q = shared.queue.lock().unwrap();
                        q.pop_front()
                    };
                    let Some(job) = job else { break };
                    let mut job_partial = 0u64;
                    let res = http::fetch_to_file(
                        &agent,
                        &job.url,
                        &job.dest,
                        job.sha1.as_deref(),
                        if job.size > 0 { Some(job.size) } else { None },
                        &mut |delta| {
                            job_partial += delta;
                            shared.partial.fetch_add(delta, Ordering::Relaxed);
                        },
                    );
                    shared.partial.fetch_sub(job_partial, Ordering::Relaxed);
                    match res {
                        Ok(downloaded) => {
                            let got = if job.size > 0 { job.size } else { downloaded };
                            shared.finished.fetch_add(got, Ordering::Relaxed);
                        }
                        Err(e) => {
                            let mut slot = shared.error.lock().unwrap();
                            if slot.is_none() {
                                *slot = Some(e);
                            }
                            break;
                        }
                    }
                }
                shared.live_workers.fetch_sub(1, Ordering::SeqCst);
            });
        }
        loop {
            let finished = shared.finished.load(Ordering::Relaxed);
            let partial = shared.partial.load(Ordering::Relaxed);
            let done = already_done + finished + partial;
            emit(Event::Progress {
                label: label.to_string(),
                done: done.min(total.max(done)),
                total: total.max(done),
            });
            if shared.live_workers.load(Ordering::SeqCst) == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
    });
    let err = shared.error.lock().unwrap().take();
    match err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// Menyusun perintah peluncuran
// ---------------------------------------------------------------------------

pub fn prepare(
    req: &LaunchRequest,
    emit: &(dyn Fn(Event) + Send + Sync),
) -> Result<Command, String> {
    let root = &req.root;
    fs::create_dir_all(&req.game_dir)
        .map_err(|e| format!("Gagal membuat folder game: {e}"))?;

    emit(Event::Status(format!(
        "Memuat data versi {}...",
        req.version.mc
    )));
    let vj = install::ensure_version(root, &req.version, emit)?;
    let major = vj
        .java_version
        .as_ref()
        .map(|j| j.major_version)
        .filter(|m| *m > 0)
        .unwrap_or(8);
    let java = ensure_java(root, major, emit)?;
    crate::mods::sync(root, &req.game_dir, &req.version, &req.mods, emit)?;

    let version_dir = root.join("versions").join(&vj.id);
    let natives_dir = version_dir.join("natives");
    let lib_dir = root.join("libraries");
    let assets_dir = root.join("assets");
    fs::create_dir_all(&version_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&req.game_dir).map_err(|e| e.to_string())?;

    let mut jobs: Vec<Job> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut already = 0u64;
    let mut total = 0u64;
    let mut classpath: Vec<PathBuf> = Vec::new();

    // client jar
    let client = vj
        .downloads
        .as_ref()
        .and_then(|d| d.client.as_ref())
        .ok_or_else(|| format!("Versi {} tidak punya client jar", vj.id))?;
    let client_jar = version_dir.join(format!("{}.jar", vj.id));
    if req.version.loader != LoaderKind::Vanilla {
        install::seed_client_jar(root, &req.version.mc, &client_jar);
    }
    let (a, t) = add_job(&mut jobs, &mut seen, client_jar.clone(), &client.url, client.sha1.as_deref(), client.size.unwrap_or(0));
    already += a;
    total += t;
    classpath.push(client_jar);

    // logging config (arg log4j versi baru)
    let mut log_path: Option<PathBuf> = None;
    let mut log_arg: Option<String> = None;
    if let Some(lc) = vj.logging.as_ref().and_then(|l| l.client.as_ref()) {
        let dest = assets_dir.join("log_configs").join(&lc.file.id);
        let (a, t) = add_job(&mut jobs, &mut seen, dest.clone(), &lc.file.url, lc.file.sha1.as_deref(), lc.file.size.unwrap_or(0));
        already += a;
        total += t;
        log_path = Some(dest);
        log_arg = Some(lc.argument.clone());
    }

    // libraries + natives lama
    let features = Features::default();
    let mut native_jars: Vec<(PathBuf, Vec<String>)> = Vec::new();
    for lib in &vj.libraries {
        if !rules::allowed(lib.rules.as_ref(), &features) {
            continue;
        }
        let downloads = lib.downloads.as_ref();
        let artifact = downloads.and_then(|d| d.artifact.as_ref());
        let classifiers = downloads.and_then(|d| d.classifiers.as_ref());

        let mut main_artifact: Option<PathBuf> = None;
        if let Some(art) = artifact {
            let rel = art
                .path
                .clone()
                .unwrap_or_else(|| maven_path(&lib.name));
            let dest = lib_dir.join(rel);
            if art.url.trim().is_empty() {
                // library yang sudah disiapkan installer (mis. client Forge yang sudah dipatch)
                let len = fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
                if len == 0 {
                    return Err(format!(
                        "Library {} belum terpasang; coba hapus folder versi mod loader lalu ulangi.",
                        lib.name
                    ));
                }
                already += len;
                total += len;
            } else {
                let (a, t) = add_job(&mut jobs, &mut seen, dest.clone(), &art.url, art.sha1.as_deref(), art.size.unwrap_or(0));
                already += a;
                total += t;
            }
            main_artifact = Some(dest);
        } else if classifiers.is_none() && lib.natives.is_none() {
            // format tanpa blok downloads: Fabric/Forge Maven atau library hasil installer
            let rel = maven_path(&lib.name);
            let dest = lib_dir.join(&rel);
            let base_url = lib.url.as_deref().map(str::trim).filter(|u| !u.is_empty());
            if let Some(base_url) = base_url {
                let url = format!("{}/{}", base_url.trim_end_matches('/'), rel);
                let (a, t) = add_job(&mut jobs, &mut seen, dest.clone(), &url, lib.sha1.as_deref(), lib.size.unwrap_or(0));
                already += a;
                total += t;
            } else if let Ok(m) = fs::metadata(&dest) {
                if m.len() > 0 {
                    already += m.len();
                    total += m.len();
                }
            } else {
                let url = format!("https://libraries.minecraft.net/{rel}");
                let (a, t) = add_job(&mut jobs, &mut seen, dest.clone(), &url, None, 0);
                already += a;
                total += t;
            }
            main_artifact = Some(dest);
        }
        if let Some(p) = main_artifact {
            classpath.push(p);
        }

        if let (Some(natives), Some(classifiers)) = (&lib.natives, classifiers) {
            if let Some(tpl) = natives.get(rules::current_os()) {
                let arch = if cfg!(target_arch = "x86") { "32" } else { "64" };
                let classifier = tpl.replace("${arch}", arch);
                if let Some(art) = classifiers.get(&classifier) {
                    let rel = art
                        .path
                        .clone()
                        .unwrap_or_else(|| maven_path_with_classifier(&lib.name, &classifier));
                    let dest = lib_dir.join(rel);
                    let (a, t) = add_job(&mut jobs, &mut seen, dest.clone(), &art.url, art.sha1.as_deref(), art.size.unwrap_or(0));
                    already += a;
                    total += t;
                    let excludes = lib
                        .extract
                        .as_ref()
                        .map(|e| e.exclude.clone())
                        .unwrap_or_else(|| vec!["META-INF/".to_string()]);
                    native_jars.push((dest, excludes));
                }
            }
        }
    }

    run_jobs(jobs, &format!("Mengunduh file versi {}", vj.id), already, total, emit)?;

    // ekstrak natives lama (kalau ada)
    if !native_jars.is_empty() {
        emit(Event::Status("Mengekstrak natives...".into()));
        let _ = fs::remove_dir_all(&natives_dir);
        fs::create_dir_all(&natives_dir).map_err(|e| e.to_string())?;
        for (jar, excludes) in &native_jars {
            extract_natives(jar, &natives_dir, excludes)?;
        }
    } else {
        fs::create_dir_all(&natives_dir).map_err(|e| e.to_string())?;
    }

    // assets
    let mut assets_index_name = vj
        .asset_index
        .as_ref()
        .map(|a| a.id.clone())
        .or_else(|| vj.assets.clone())
        .unwrap_or_else(|| "legacy".to_string());
    let mut virtual_assets_dir = assets_dir.join("virtual").join(&assets_index_name);
    if let Some(ai) = &vj.asset_index {
        assets_index_name = ai.id.clone();
        virtual_assets_dir = assets_dir.join("virtual").join(&ai.id);
        let index_path = assets_dir.join("indexes").join(format!("{}.json", ai.id));
        emit(Event::Status(format!("Menyiapkan indeks aset {}", ai.id)));
        let mut got = 0u64;
        let idx_size = ai.size.unwrap_or(0);
        http::fetch_to_file(
            &http::agent(),
            &ai.url,
            &index_path,
            ai.sha1.as_deref(),
            if idx_size > 0 { Some(idx_size) } else { None },
            &mut |d| {
                got += d;
                emit(Event::Progress {
                    label: "Mengunduh indeks aset".into(),
                    done: got,
                    total: idx_size.max(got),
                });
            },
        )?;
        let bytes = fs::read(&index_path).map_err(|e| format!("Indeks aset tidak terbaca: {e}"))?;
        let idx: AssetIndexJson = serde_json::from_slice(&bytes)
            .map_err(|e| format!("Indeks aset rusak: {e}"))?;

        let mut ajobs: Vec<Job> = Vec::new();
        let mut aseen: HashSet<PathBuf> = HashSet::new();
        let mut adone = 0u64;
        let mut atotal = 0u64;
        for obj in idx.objects.values() {
            if obj.hash.len() < 2 {
                continue;
            }
            let dest = assets_dir.join("objects").join(&obj.hash[..2]).join(&obj.hash);
            if !aseen.insert(dest.clone()) {
                continue;
            }
            let already_ok = fs::metadata(&dest).map(|m| m.len() == obj.size).unwrap_or(false);
            atotal += obj.size;
            if already_ok {
                adone += obj.size;
                continue;
            }
            ajobs.push(Job {
                url: format!("https://resources.download.minecraft.net/{}/{}", &obj.hash[..2], obj.hash),
                dest,
                sha1: Some(obj.hash.clone()),
                size: obj.size,
            });
        }
        run_jobs(ajobs, "Mengunduh aset", adone, atotal, emit)?;

        if idx.is_virtual() {
            emit(Event::Status("Menyalin aset virtual...".into()));
            for (name, obj) in &idx.objects {
                if name.contains("..") || name.starts_with('/') {
                    continue;
                }
                let src = assets_dir.join("objects").join(&obj.hash[..2]).join(&obj.hash);
                let dst = virtual_assets_dir.join(name);
                if fs::metadata(&dst).map(|m| m.len() == obj.size).unwrap_or(false) {
                    continue;
                }
                if let Some(p) = dst.parent() {
                    let _ = fs::create_dir_all(p);
                }
                let _ = fs::copy(&src, &dst);
            }
        }
        if idx.map_to_resources.unwrap_or(false) {
            let res_dir = req.game_dir.join("resources");
            emit(Event::Status("Menyalin resources...".into()));
            for (name, obj) in &idx.objects {
                if name.contains("..") || name.starts_with('/') {
                    continue;
                }
                let src = assets_dir.join("objects").join(&obj.hash[..2]).join(&obj.hash);
                let dst = res_dir.join(name);
                if fs::metadata(&dst).map(|m| m.len() == obj.size).unwrap_or(false) {
                    continue;
                }
                if let Some(p) = dst.parent() {
                    let _ = fs::create_dir_all(p);
                }
                let _ = fs::copy(&src, &dst);
            }
        }
    }

    // susun argumen
    let natives_s = natives_dir.to_string_lossy().to_string();
    let game_dir_s = req.game_dir.to_string_lossy().to_string();
    let assets_s = assets_dir.to_string_lossy().to_string();
    let lib_dir_s = lib_dir.to_string_lossy().to_string();
    let cp_sep = if cfg!(windows) { ";" } else { ":" };
    let classpath_string = classpath
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect::<Vec<_>>()
        .join(cp_sep);

    let mut vars: HashMap<&'static str, String> = HashMap::new();
    vars.insert("natives_directory", natives_s.clone());
    vars.insert("launcher_name", "McLight".to_string());
    vars.insert("launcher_version", env!("CARGO_PKG_VERSION").to_string());
    vars.insert("classpath", classpath_string.clone());
    vars.insert("classpath_separator", cp_sep.to_string());
    vars.insert("library_directory", lib_dir_s);
    vars.insert("version_name", vj.id.clone());
    vars.insert("version_type", vj.kind.clone().unwrap_or_else(|| "release".to_string()));
    vars.insert("game_directory", game_dir_s);
    vars.insert("assets_root", assets_s.clone());
    vars.insert("game_assets", virtual_assets_dir.to_string_lossy().to_string());
    vars.insert("assets_index_name", assets_index_name);
    vars.insert("auth_uuid", req.account.uuid.clone());
    vars.insert("auth_access_token", req.account.access_token.clone());
    vars.insert(
        "auth_session",
        format!("token:{}:{}", req.account.access_token, req.account.uuid),
    );
    vars.insert("auth_player_name", req.account.name.clone());
    vars.insert("auth_xuid", req.account.xuid.clone());
    vars.insert("clientid", "mclight".to_string());
    vars.insert("user_type", req.account.user_type.clone());
    vars.insert("user_properties", "{}".to_string());
    vars.insert("resolution_width", "854".to_string());
    vars.insert("resolution_height", "480".to_string());
    vars.insert("quickPlayPath", String::new());
    vars.insert("quickPlaySingleplayer", String::new());
    vars.insert("quickPlayMultiplayer", String::new());
    vars.insert("quickPlayRealms", String::new());
    if let Some(lp) = &log_path {
        vars.insert("path", lp.to_string_lossy().to_string());
    }

    let mut jvm: Vec<String> = vec![
        format!("-Xmx{}M", req.ram_mb.max(512)),
        format!("-Xms{}M", (req.ram_mb / 2).clamp(256, 2048)),
    ];
    if let Some(args) = &vj.arguments {
        for a in &args.jvm {
            append_arg(a, &features, &vars, &mut jvm);
        }
    } else {
        jvm.push(format!("-Djava.library.path={natives_s}"));
        jvm.push("-cp".to_string());
        jvm.push(classpath_string.clone());
    }
    if let Some(la) = &log_arg {
        // arg log4j memakai ${path}; template dipecah dulu baru disubstitusi
        push_template(la, &vars, &mut jvm);
    }

    let mut game: Vec<String> = Vec::new();
    if let Some(args) = &vj.arguments {
        for a in &args.game {
            append_arg(a, &features, &vars, &mut game);
        }
    } else if let Some(legacy) = &vj.minecraft_arguments {
        push_template(legacy, &vars, &mut game);
    } else {
        return Err("Format argumen versi ini tidak dikenal".into());
    }

    let main_class = vj
        .main_class
        .clone()
        .ok_or_else(|| "Versi ini tidak punya mainClass".to_string())?;

    emit(Event::Status(format!("Menjalankan {}...", vj.id)));
    let mut cmd = Command::new(&java);
    cmd.args(&jvm).arg(&main_class).args(&game);
    cmd.current_dir(&req.game_dir);
    Ok(cmd)
}

pub(crate) fn pump<R: Read>(reader: R, emit: &(dyn Fn(Event) + Send + Sync)) {
    let mut reader = BufReader::new(reader);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buf);
                let line = line.trim_end_matches(['\r', '\n']);
                if !line.trim().is_empty() {
                    let cut: String = line.chars().take(1500).collect();
                    emit(Event::Log(cut));
                }
            }
            Err(_) => break,
        }
    }
}

/// Siapkan semua file, jalankan Java, alirkan log keluar, tunggu sampai game ditutup.
/// Mengembalikan exit code game.
pub fn run(
    req: &LaunchRequest,
    emit: &(dyn Fn(Event) + Send + Sync),
) -> Result<i32, String> {
    let mut cmd = prepare(req, emit)?;
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW, jangan sampai kedip console
    }
    let mut child: Child = cmd
        .spawn()
        .map_err(|e| format!("Gagal menjalankan Java: {e}"))?;
    emit(Event::Started);
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let status = std::thread::scope(|scope| {
        if let Some(out) = stdout {
            scope.spawn(move || pump(out, emit));
        }
        if let Some(err) = stderr {
            scope.spawn(move || pump(err, emit));
        }
        child.wait()
    });
    match status {
        Ok(st) => Ok(st.code().unwrap_or(-1)),
        Err(e) => Err(format!("Gagal menunggu proses game: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maven_coordinates() {
        assert_eq!(
            maven_path("com.mojang:brigadier:1.0.18"),
            "com/mojang/brigadier/1.0.18/brigadier-1.0.18.jar"
        );
        assert_eq!(
            maven_path("org.ow2.asm:asm:9.6:shaded"),
            "org/ow2/asm/asm/9.6/asm-9.6-shaded.jar"
        );
        assert_eq!(
            maven_path_with_classifier("org.lwjgl.lwjgl:lwjgl-platform:2.9.4", "natives-windows"),
            "org/lwjgl/lwjgl/lwjgl-platform/2.9.4/lwjgl-platform-2.9.4-natives-windows.jar"
        );
    }

    #[test]
    fn offline_uuid_is_stable_and_v3() {
        let a = offline_uuid("Player");
        let b = offline_uuid("Player");
        assert_eq!(a, b);
        assert_eq!(a.len(), 36);
        assert_eq!(&a[14..15], "3");
        assert!(a.chars().all(|c| c.is_ascii_hexdigit() || c == '-'));
    }

    #[test]
    fn dashed_uuid_formats_profile_id() {
        assert_eq!(
            dashed_uuid("069a79f444e94726a5befca90e38aaf5"),
            "069a79f4-44e9-4726-a5be-fca90e38aaf5"
        );
    }

    #[test]
    fn substitute_leaves_unknown_placeholder() {
        let mut vars = HashMap::new();
        vars.insert("version_name", "1.21".to_string());
        assert_eq!(
            substitute("--version ${version_name} ${unknown}", &vars),
            "--version 1.21 ${unknown}"
        );
    }

    #[test]
    fn template_split_keeps_paths_with_spaces_whole() {
        let mut vars = HashMap::new();
        vars.insert("game_directory", "C:\\My Games\\mc".to_string());
        let mut out = Vec::new();
        push_template("--gameDir ${game_directory}", &vars, &mut out);
        assert_eq!(out, vec!["--gameDir", "C:\\My Games\\mc"]);
    }
}
