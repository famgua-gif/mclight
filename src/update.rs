// Auto-update via GitHub Releases: cek rilis terbaru, unduh aset sesuai platform,
// lalu tukar exe yang sedang berjalan (rename) dan minta restart.

use std::fs;
use std::path::{Path, PathBuf};

use crate::http;

pub const REPO: &str = "famgua-gif/mclight";

/// Nama aset rilis yang dipakai per platform/varian build.
pub fn asset_name() -> &'static str {
    if cfg!(target_os = "windows") {
        if cfg!(feature = "portable") {
            "mclight-windows-x64-portable.exe"
        } else {
            "mclight-windows-x64.exe"
        }
    } else if cfg!(target_os = "macos") {
        "mclight-macos-universal"
    } else if cfg!(target_os = "linux") {
        "mclight-linux-x64"
    } else {
        ""
    }
}

#[derive(Debug)]
pub struct Release {
    pub version: String,
    /// (nama aset, url unduhan, ukuran byte)
    pub assets: Vec<(String, String, u64)>,
}

fn strip_tag(tag: &str) -> String {
    tag.trim().trim_start_matches(['v', 'V']).to_string()
}

fn version_parts(v: &str) -> Vec<u64> {
    let core = v
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()
        .unwrap_or(v);
    core.split('.')
        .map(|p| {
            let digits: String = p.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse().unwrap_or(0)
        })
        .collect()
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    let a = version_parts(latest);
    let b = version_parts(current);
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        if x != y {
            return x > y;
        }
    }
    false
}

pub fn latest() -> Result<Release, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let body = http::get_bytes(&url)?;
    let v: serde_json::Value = serde_json::from_slice(&body)
        .map_err(|e| format!("Respons rilis GitHub tidak terbaca: {e}"))?;
    let version = strip_tag(v["tag_name"].as_str().unwrap_or(""));
    if version.is_empty() {
        return Err("Rilis terbaru tidak punya tag versi.".into());
    }
    let mut assets = Vec::new();
    if let Some(arr) = v["assets"].as_array() {
        for a in arr {
            let (Some(name), Some(url)) = (
                a["name"].as_str(),
                a["browser_download_url"].as_str(),
            ) else {
                continue;
            };
            assets.push((name.to_string(), url.to_string(), a["size"].as_u64().unwrap_or(0)));
        }
    }
    Ok(Release { version, assets })
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn old_exe_path(current: &Path) -> PathBuf {
    with_suffix(current, ".old")
}

fn staged_exe_path(current: &Path) -> PathBuf {
    with_suffix(current, ".update")
}

/// Hapus exe lama sisa update; dipanggil saat start (di Windows exe lama baru bisa dihapus setelah prosesnya mati).
pub fn cleanup_old() {
    if let Ok(cur) = std::env::current_exe() {
        let _ = fs::remove_file(old_exe_path(&cur));
    }
}

fn apply(staged: &Path, current: &Path) -> Result<(), String> {
    let old = old_exe_path(current);
    let _ = fs::remove_file(&old);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(staged, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("Gagal memberi izin eksekusi update: {e}"))?;
    }
    fs::rename(current, &old)
        .map_err(|e| format!("Gagal mengganti exe lama ({}): {e}", current.display()))?;
    if let Err(e) = fs::rename(staged, current) {
        let _ = fs::rename(&old, current);
        return Err(format!("Gagal memasang update ({}): {e}", current.display()));
    }
    Ok(())
}

/// Cek rilis terbaru; jika lebih baru dari versi berjalan, unduh aset platform lalu
/// pasang (tukar exe). `Ok(Some(versi))` berarti update siap dan butuh restart.
pub fn check_and_apply(emit_log: &dyn Fn(String)) -> Result<Option<String>, String> {
    let rel = latest()?;
    if !is_newer(&rel.version, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }
    let want = asset_name();
    let Some((_, url, size)) = rel.assets.iter().find(|(n, _, _)| n == want) else {
        return Err(format!("Rilis v{} tidak punya aset {want}.", rel.version));
    };
    let exe = std::env::current_exe().map_err(|e| format!("Tidak tahu lokasi exe: {e}"))?;
    let staged = staged_exe_path(&exe);
    let _ = fs::remove_file(&staged);
    emit_log(format!("Update v{} ditemukan, mengunduh {want}...", rel.version));

    let mut got = 0u64;
    let mut last_log = std::time::Instant::now() - std::time::Duration::from_secs(5);
    let res = http::fetch_to_file(
        &http::agent(),
        url,
        &staged,
        None,
        if *size > 0 { Some(*size) } else { None },
        &mut |n| {
            got += n;
            if last_log.elapsed() >= std::time::Duration::from_secs(3) {
                last_log = std::time::Instant::now();
                emit_log(format!(
                    "Mengunduh update v{}: {:.1} MB",
                    rel.version,
                    got as f64 / 1_048_576.0
                ));
            }
        },
    );
    if let Err(e) = res {
        let _ = fs::remove_file(&staged);
        return Err(e);
    }
    let meta = fs::metadata(&staged).map_err(|e| format!("Update tidak terunduh: {e}"))?;
    if *size > 0 && meta.len() != *size {
        let _ = fs::remove_file(&staged);
        return Err(format!(
            "Ukuran update tidak cocok ({} != {size}).",
            meta.len()
        ));
    }
    if let Err(e) = apply(&staged, &exe) {
        let _ = fs::remove_file(&staged);
        return Err(e);
    }
    Ok(Some(rel.version.clone()))
}

/// Jalankan ulang exe yang sudah diperbarui.
pub fn restart() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("Tidak tahu lokasi exe: {e}"))?;
    std::process::Command::new(&exe)
        .spawn()
        .map_err(|e| format!("Gagal menjalankan ulang McLight: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_compare() {
        assert!(is_newer("0.3.0", "0.2.0"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("v1.0", "0.9.9"));
        assert!(is_newer("0.2.1", "0.2.0"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
        assert!(!is_newer("0.2.0-beta.1", "0.2.0"));
        assert!(!is_newer("0.2.0", "0.2.0-beta.1"));
        assert!(is_newer("1.0.0", "0.99.99"));
    }

    #[test]
    fn tag_is_stripped() {
        assert_eq!(strip_tag("v0.2.0"), "0.2.0");
        assert_eq!(strip_tag("V1.2.3"), "1.2.3");
        assert_eq!(strip_tag(" 0.4.0 "), "0.4.0");
    }

    #[test]
    fn asset_name_matches_current_build() {
        let name = asset_name();
        assert!(!name.is_empty());
        if cfg!(all(target_os = "windows", feature = "portable")) {
            assert_eq!(name, "mclight-windows-x64-portable.exe");
        } else if cfg!(target_os = "windows") {
            assert_eq!(name, "mclight-windows-x64.exe");
        } else if cfg!(target_os = "macos") {
            assert_eq!(name, "mclight-macos-universal");
        } else if cfg!(target_os = "linux") {
            assert_eq!(name, "mclight-linux-x64");
        }
    }

    #[test]
    fn suffix_paths() {
        let p = Path::new("C:/x/mclight.exe");
        assert_eq!(old_exe_path(p), PathBuf::from("C:/x/mclight.exe.old"));
        assert_eq!(staged_exe_path(p), PathBuf::from("C:/x/mclight.exe.update"));
    }

    #[test]
    fn apply_swaps_executable() {
        let dir = std::env::temp_dir().join(format!("mclight-apply-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cur = dir.join("mclight.exe");
        let staged = staged_exe_path(&cur);
        fs::write(&cur, b"old").unwrap();
        fs::write(&staged, b"new").unwrap();
        apply(&staged, &cur).unwrap();
        assert_eq!(fs::read(&cur).unwrap(), b"new");
        assert_eq!(fs::read(old_exe_path(&cur)).unwrap(), b"old");
        assert!(!staged.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
