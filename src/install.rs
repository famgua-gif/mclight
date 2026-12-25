use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::http;
use crate::launch::{ensure_java, pump, Event};
use crate::loaders::{Entry, LoaderKind};
use crate::mojang::{self, Arguments, ArgEntry, Library, ManifestVersion, VersionJson};

fn read_json(path: &Path) -> Option<VersionJson> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn manifest_version(root: &Path, id: &str) -> Result<ManifestVersion, String> {
    let m = match mojang::read_cached_manifest(root) {
        Some(m) => m,
        None => mojang::fetch_manifest(root)?,
    };
    m.versions
        .into_iter()
        .find(|v| v.id == id)
        .ok_or_else(|| format!("Versi dasar {id} tidak ada di manifest Mojang"))
}

fn download_with_progress(
    url: &str,
    dest: &Path,
    sha1: Option<&str>,
    size: Option<u64>,
    label: &str,
    emit: &(dyn Fn(Event) + Send + Sync),
) -> Result<(), String> {
    if let Some(p) = dest.parent() {
        fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let total = size.unwrap_or(0);
    let mut done = 0u64;
    let mut last = Instant::now() - Duration::from_secs(1);
    http::fetch_to_file(
        &http::agent(),
        url,
        dest,
        sha1,
        if total > 0 { Some(total) } else { None },
        &mut |delta| {
            done += delta;
            if last.elapsed() >= Duration::from_millis(120) {
                last = Instant::now();
                let t = total.max(done);
                emit(Event::Progress {
                    label: label.to_string(),
                    done: done.min(t),
                    total: t,
                });
            }
        },
    )?;
    let t = total.max(done);
    emit(Event::Progress {
        label: label.to_string(),
        done: t,
        total: t,
    });
    Ok(())
}

/// Pastikan JSON + client jar vanilla ada di versions/<mc>/ (dibutuhkan installer Forge/OptiFine).
fn ensure_base(
    root: &Path,
    mc: &str,
    emit: &(dyn Fn(Event) + Send + Sync),
) -> Result<VersionJson, String> {
    let mv = manifest_version(root, mc)?;
    let vj = mojang::load_version_json(root, &mv)?;
    let dir = root.join("versions").join(mc);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let jar = dir.join(format!("{mc}.jar"));
    let client = vj
        .downloads
        .as_ref()
        .and_then(|d| d.client.as_ref())
        .ok_or_else(|| format!("Versi {mc} tidak punya client jar"))?;
    let size = client.size.unwrap_or(0);
    let ok = fs::metadata(&jar).map(|m| (size > 0 && m.len() == size) || (size == 0 && m.len() > 0)).unwrap_or(false);
    if !ok {
        download_with_progress(
            &client.url,
            &jar,
            client.sha1.as_deref(),
            client.size,
            &format!("Mengunduh Minecraft {mc}"),
            emit,
        )?;
    }
    Ok(vj)
}

fn run_pumped(
    cmd: &mut Command,
    label: &str,
    emit: &(dyn Fn(Event) + Send + Sync),
) -> Result<(), String> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    emit(Event::Status(format!("Menjalankan installer {label}...")));
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Gagal menjalankan installer {label}: {e}"))?;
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
    let status = status.map_err(|e| format!("Gagal menunggu installer {label}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "Installer {label} gagal (exit code {}). Lihat log untuk detail.",
            status.code().unwrap_or(-1)
        ))
    }
}

fn copy_dir_all(src: &Path, dest: &Path) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let rd = fs::read_dir(src).map_err(|e| format!("Gagal membaca {}: {e}", src.display()))?;
    for e in rd.flatten() {
        let p = e.path();
        let target = dest.join(e.file_name());
        if p.is_dir() {
            copy_dir_all(&p, &target)?;
        } else {
            fs::copy(&p, &target)
                .map_err(|e| format!("Gagal menyalin {}: {e}", p.display()))?;
        }
    }
    Ok(())
}

fn ensure_fabric(root: &Path, entry: &Entry, emit: &(dyn Fn(Event) + Send + Sync)) -> Result<VersionJson, String> {
    let dir = root.join("versions").join(&entry.profile_id);
    let json_path = dir.join(format!("{}.json", entry.profile_id));
    if let Some(vj) = read_json(&json_path) {
        return Ok(vj);
    }
    emit(Event::Status(format!(
        "Mengambil profil Fabric {} untuk {}...",
        entry.loader_version, entry.mc
    )));
    let url = format!(
        "https://meta.fabricmc.net/v2/versions/loader/{}/{}/profile/json",
        entry.mc, entry.loader_version
    );
    let bytes = http::get_bytes(&url)?;
    let vj: VersionJson = serde_json::from_slice(&bytes)
        .map_err(|e| format!("Profil Fabric tidak terbaca: {e}"))?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    fs::write(&json_path, &bytes).map_err(|e| e.to_string())?;
    Ok(vj)
}

fn ensure_forge(root: &Path, entry: &Entry, emit: &(dyn Fn(Event) + Send + Sync)) -> Result<VersionJson, String> {
    let dir = root.join("versions").join(&entry.profile_id);
    let json_path = dir.join(format!("{}.json", entry.profile_id));
    if let Some(vj) = read_json(&json_path) {
        return Ok(vj);
    }
    let base = ensure_base(root, &entry.mc, emit)?;
    let java_major = base
        .java_version
        .as_ref()
        .map(|j| j.major_version)
        .filter(|m| *m > 0)
        .unwrap_or(8);
    let java = ensure_java(root, java_major, emit)?;

    let installer = root
        .join("meta")
        .join("downloads")
        .join(format!("forge-{}-{}", entry.mc, entry.loader_version))
        .join(format!(
            "forge-{}-{}-installer.jar",
            entry.mc, entry.loader_version
        ));
    if fs::metadata(&installer).map(|m| m.len() > 0).unwrap_or(false) == false {
        let url = format!(
            "https://maven.minecraftforge.net/net/minecraftforge/forge/{mc}-{fv}/forge-{mc}-{fv}-installer.jar",
            mc = entry.mc,
            fv = entry.loader_version
        );
        download_with_progress(
            &url,
            &installer,
            None,
            None,
            &format!("Mengunduh installer Forge {}", entry.loader_version),
            emit,
        )?;
    }

    let profiles = root.join("launcher_profiles.json");
    if !profiles.is_file() {
        let _ = fs::write(&profiles, "{\"profiles\":{}}");
    }

    emit(Event::Status(format!(
        "Memasang Forge {} untuk Minecraft {} (sekali saja)...",
        entry.loader_version, entry.mc
    )));
    let mut cmd = Command::new(&java);
    cmd.arg("-Djava.awt.headless=true")
        .arg("-jar")
        .arg(&installer)
        .arg("--installClient")
        .arg(root);
    run_pumped(&mut cmd, "Forge", emit)?;

    let vj = read_json(&json_path).ok_or_else(|| {
        format!(
            "Installer Forge selesai tetapi {} tidak ditemukan",
            json_path.display()
        )
    })?;
    let _ = fs::remove_file(&installer);
    Ok(vj)
}

fn ensure_optifine(root: &Path, entry: &Entry, emit: &(dyn Fn(Event) + Send + Sync)) -> Result<VersionJson, String> {
    let dir = root.join("versions").join(&entry.profile_id);
    let json_path = dir.join(format!("{}.json", entry.profile_id));
    if let Some(vj) = read_json(&json_path) {
        return Ok(vj);
    }
    let spec = entry
        .optifine
        .as_ref()
        .ok_or_else(|| "Data OptiFine tidak lengkap".to_string())?;
    let base = ensure_base(root, &entry.mc, emit)?;
    let java_major = base
        .java_version
        .as_ref()
        .map(|j| j.major_version)
        .filter(|m| *m > 0)
        .unwrap_or(8);
    let java = ensure_java(root, java_major, emit)?;

    let jar = root
        .join("meta")
        .join("downloads")
        .join(format!("optifine-{}", entry.profile_id))
        .join(&spec.filename);
    if fs::metadata(&jar).map(|m| m.len() > 0).unwrap_or(false) == false {
        let url = format!(
            "https://bmclapi2.bangbang93.com/optifine/{}/{}/{}",
            entry.mc, spec.type_, spec.patch
        );
        let label = format!("Mengunduh OptiFine {}", spec.patch);
        // BMCLAPI kadang menolak/timeout sesaat; coba ulang beberapa kali.
        let mut last_err = String::new();
        for attempt in 1..=4u64 {
            match download_with_progress(&url, &jar, None, None, &label, emit) {
                Ok(()) => {
                    last_err.clear();
                    break;
                }
                Err(e) => {
                    last_err = e;
                    emit(Event::Log(format!(
                        "Unduh OptiFine gagal (percobaan {attempt}/4): {last_err}"
                    )));
                    let _ = fs::remove_file(&jar);
                    std::thread::sleep(Duration::from_millis(1000 * attempt));
                }
            }
        }
        if !last_err.is_empty() {
            return Err(last_err);
        }
    }

    let tmp = root.join("meta").join("optifine_tmp").join(&entry.profile_id);
    let _ = fs::remove_dir_all(&tmp);
    let mc_home = tmp.join(".minecraft");
    let base_ver_dir = mc_home.join("versions").join(&entry.mc);
    fs::create_dir_all(&base_ver_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(mc_home.join("libraries")).map_err(|e| e.to_string())?;
    let _ = fs::write(mc_home.join("launcher_profiles.json"), "{\"profiles\":{}}");
    fs::copy(
        root.join("versions")
            .join(&entry.mc)
            .join(format!("{}.json", entry.mc)),
        base_ver_dir.join(format!("{}.json", entry.mc)),
    )
    .map_err(|e| format!("Gagal menyalin JSON vanilla: {e}"))?;
    fs::copy(
        root.join("versions")
            .join(&entry.mc)
            .join(format!("{}.jar", entry.mc)),
        base_ver_dir.join(format!("{}.jar", entry.mc)),
    )
    .map_err(|e| format!("Gagal menyalin jar vanilla: {e}"))?;

    emit(Event::Status(format!(
        "Memasang OptiFine {} untuk Minecraft {} (sekali saja)...",
        spec.patch, entry.mc
    )));
    let mut cmd = Command::new(&java);
    cmd.arg("-Djava.awt.headless=true")
        .arg(format!("-Duser.home={}", tmp.display()))
        .arg("-cp")
        .arg(&jar)
        .arg("optifine.Installer")
        .arg("QUIET")
        .current_dir(&tmp)
        .env("APPDATA", &tmp);
    run_pumped(&mut cmd, "OptiFine", emit)?;

    let made_ver = mc_home.join("versions").join(&entry.profile_id);
    if !made_ver.join(format!("{}.json", entry.profile_id)).is_file() {
        return Err("Installer OptiFine selesai tetapi versi tidak terbentuk".into());
    }
    let target_ver = root.join("versions").join(&entry.profile_id);
    let _ = fs::remove_dir_all(&target_ver);
    copy_dir_all(&made_ver, &target_ver)?;
    let made_lib = mc_home.join("libraries").join("optifine");
    if made_lib.is_dir() {
        copy_dir_all(&made_lib, &root.join("libraries").join("optifine"))?;
    }
    let _ = fs::remove_dir_all(&tmp);

    let vj = read_json(&json_path).ok_or_else(|| {
        format!(
            "Installer OptiFine selesai tetapi {} tidak terbaca",
            json_path.display()
        )
    })?;
    let _ = fs::remove_file(&jar);
    let _ = fs::remove_dir_all(jar.parent().unwrap_or(&root));
    Ok(vj)
}

fn lib_key(lib: &Library) -> String {
    let parts: Vec<&str> = lib.name.split(':').collect();
    let group = parts.first().copied().unwrap_or("");
    let artifact = parts.get(1).copied().unwrap_or("");
    let classifier = parts.get(3).copied().unwrap_or("");
    format!("{group}:{artifact}:{classifier}")
}

fn merge_libraries(base: Vec<Library>, child: Vec<Library>) -> Vec<Library> {
    let child_keys: HashSet<String> = child.iter().map(lib_key).collect();
    let mut out: Vec<Library> = base
        .into_iter()
        .filter(|l| !child_keys.contains(&lib_key(l)))
        .collect();
    out.extend(child);
    out
}

fn tokenize_legacy(args: &str) -> Vec<ArgEntry> {
    args.split_whitespace()
        .map(|s| ArgEntry::Plain(s.to_string()))
        .collect()
}

fn merge(mut base: VersionJson, child: VersionJson) -> VersionJson {
    let base_arguments = base.arguments.take();
    let base_mc_args = base.minecraft_arguments.take();
    let child_arguments = child.arguments;
    let child_mc_args = child.minecraft_arguments;

    let mut m = base;
    m.id = child.id;
    if child.kind.is_some() {
        m.kind = child.kind;
    }
    if child.main_class.is_some() {
        m.main_class = child.main_class;
    }
    if child.assets.is_some() {
        m.assets = child.assets;
    }
    if child.asset_index.is_some() {
        m.asset_index = child.asset_index;
    }
    if child.downloads.is_some() {
        m.downloads = child.downloads;
    }
    if child.java_version.is_some() {
        m.java_version = child.java_version;
    }
    if child.logging.is_some() {
        m.logging = child.logging;
    }
    m.inherits_from = None;
    m.libraries = merge_libraries(m.libraries, child.libraries);

    if let Some(cargs) = child_arguments {
        let mut jvm = base_arguments.as_ref().map(|a| a.jvm.clone()).unwrap_or_default();
        let mut game = base_arguments.as_ref().map(|a| a.game.clone()).unwrap_or_default();
        if let Some(legacy) = &base_mc_args {
            game.extend(tokenize_legacy(legacy));
        }
        jvm.extend(cargs.jvm);
        game.extend(cargs.game);
        m.arguments = Some(Arguments { game, jvm });
        m.minecraft_arguments = None;
    } else if let Some(cma) = child_mc_args {
        if let Some(bargs) = base_arguments {
            let mut game = bargs.game;
            game.extend(tokenize_legacy(&cma));
            m.arguments = Some(Arguments {
                game,
                jvm: bargs.jvm,
            });
            m.minecraft_arguments = None;
        } else {
            m.arguments = None;
            m.minecraft_arguments = Some(cma);
        }
    } else if let Some(bargs) = base_arguments {
        m.arguments = Some(bargs);
        m.minecraft_arguments = base_mc_args;
    } else {
        m.arguments = None;
        m.minecraft_arguments = base_mc_args;
    }
    m
}

fn load_merged(root: &Path, vj: VersionJson, depth: u32) -> Result<VersionJson, String> {
    let Some(base_id) = vj.inherits_from.clone() else {
        return Ok(vj);
    };
    if depth >= 3 {
        return Err("Rantai inheritsFrom terlalu dalam".into());
    }
    let base = if let Some(local) =
        read_json(&root.join("versions").join(&base_id).join(format!("{base_id}.json")))
    {
        local
    } else {
        let mv = manifest_version(root, &base_id)?;
        mojang::load_version_json(root, &mv)?
    };
    let base = load_merged(root, base, depth + 1)?;
    Ok(merge(base, vj))
}

/// Pastikan profil versi (vanilla / Fabric / Forge / OptiFine) terpasang lalu kembalikan
/// VersionJson yang sudah digabung dengan versi dasar (inheritsFrom).
pub fn ensure_version(
    root: &Path,
    entry: &Entry,
    emit: &(dyn Fn(Event) + Send + Sync),
) -> Result<VersionJson, String> {
    let vj = match entry.loader {
        LoaderKind::Vanilla => {
            let mv = ManifestVersion {
                id: entry.profile_id.clone(),
                kind: entry.kind.clone(),
                url: entry.url.clone(),
                sha1: entry.sha1.clone(),
                release_time: entry.release_time.clone(),
            };
            mojang::load_version_json(root, &mv)?
        }
        LoaderKind::Fabric => ensure_fabric(root, entry, emit)?,
        LoaderKind::Forge => ensure_forge(root, entry, emit)?,
        LoaderKind::OptiFine => ensure_optifine(root, entry, emit)?,
    };
    load_merged(root, vj, 0)
}

/// Salin client jar vanilla yang sudah ada ke folder versi loader (biar prepare tidak unduh ulang).
pub fn seed_client_jar(root: &Path, mc: &str, dest: &Path) {
    if dest.is_file() {
        return;
    }
    let base = root.join("versions").join(mc).join(format!("{mc}.jar"));
    if base.is_file() {
        if let Some(p) = dest.parent() {
            let _ = fs::create_dir_all(p);
        }
        let _ = fs::copy(&base, dest);
    }
}
