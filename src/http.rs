use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha1::{Digest, Sha1};

pub fn agent() -> ureq::Agent {
    let mut b = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .timeout_write(Duration::from_secs(30))
        .user_agent(concat!("McLight/", env!("CARGO_PKG_VERSION")));
    // ureq tidak memakai native-tls (schannel) otomatis; harus dipasang manual.
    if let Ok(c) = ureq::native_tls::TlsConnector::new() {
        b = b.tls_connector(std::sync::Arc::new(c));
    }
    b.build()
}

pub fn get_bytes(url: &str) -> Result<Vec<u8>, String> {
    // DNS/connect kadang gagal sesaat; ulangi beberapa kali.
    let mut last = String::new();
    for attempt in 1..=3u64 {
        match get_bytes_once(url) {
            Ok(b) => return Ok(b),
            Err(e) => {
                last = e;
                if attempt < 3 {
                    std::thread::sleep(Duration::from_millis(500 * attempt));
                }
            }
        }
    }
    Err(last)
}

fn get_bytes_once(url: &str) -> Result<Vec<u8>, String> {
    let resp = agent()
        .get(url)
        .call()
        .map_err(|e| format!("Gagal mengakses {url}: {e}"))?;
    let mut buf = Vec::new();
    resp.into_reader()
        .take(128 * 1024 * 1024)
        .read_to_end(&mut buf)
        .map_err(|e| format!("Gagal membaca respons {url}: {e}"))?;
    Ok(buf)
}

pub fn post_form(url: &str, form: &[(&str, &str)]) -> Result<(u16, String), String> {
    match agent().post(url).send_form(form) {
        Ok(r) => {
            let status = r.status();
            let text = r.into_string().map_err(|e| e.to_string())?;
            Ok((status, text))
        }
        Err(ureq::Error::Status(code, r)) => {
            Ok((code, r.into_string().unwrap_or_default()))
        }
        Err(e) => Err(format!("Gagal menghubungi {url}: {e}")),
    }
}

pub fn post_json(
    url: &str,
    bearer: Option<&str>,
    body: &serde_json::Value,
) -> Result<(u16, String), String> {
    let mut req = agent()
        .post(url)
        .set("Content-Type", "application/json")
        .set("Accept", "application/json");
    if let Some(t) = bearer {
        req = req.set("Authorization", &format!("Bearer {t}"));
    }
    match req.send_string(&body.to_string()) {
        Ok(r) => {
            let status = r.status();
            let text = r.into_string().unwrap_or_default();
            Ok((status, text))
        }
        Err(ureq::Error::Status(code, r)) => {
            Ok((code, r.into_string().unwrap_or_default()))
        }
        Err(e) => Err(format!("Gagal menghubungi {url}: {e}")),
    }
}

pub fn sha1_hex(data: &[u8]) -> String {
    let digest = Sha1::digest(data);
    let mut out = String::with_capacity(40);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn part_path(dest: &Path) -> PathBuf {
    let mut os = dest.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

/// Unduh `url` ke `dest` kalau belum ada / ukurannya beda.
/// File ditulis ke `.part` dulu lalu di-rename, jadi file jadi tidak pernah setengah.
/// Mengembalikan jumlah byte yang benar-benar diunduh (0 kalau sudah ada).
pub fn fetch_to_file(
    agent: &ureq::Agent,
    url: &str,
    dest: &Path,
    sha1: Option<&str>,
    size: Option<u64>,
    on_progress: &mut dyn FnMut(u64),
) -> Result<u64, String> {
    if let Ok(meta) = fs::metadata(dest) {
        let len = meta.len();
        if size.map_or(len > 0, |s| s == len) {
            return Ok(0);
        }
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Gagal membuat {}: {e}", parent.display()))?;
    }
    let mut last = String::new();
    for attempt in 1..=4u64 {
        match fetch_once(agent, url, dest, sha1, on_progress) {
            Ok(n) => return Ok(n),
            Err(e) => {
                last = e;
                if attempt < 4 {
                    std::thread::sleep(Duration::from_millis(600 * attempt));
                }
            }
        }
    }
    Err(last)
}

fn fetch_once(
    agent: &ureq::Agent,
    url: &str,
    dest: &Path,
    sha1: Option<&str>,
    on_progress: &mut dyn FnMut(u64),
) -> Result<u64, String> {
    let resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("Gagal mengunduh {url}: {e}"))?;
    let part = part_path(dest);
    let mut file = fs::File::create(&part)
        .map_err(|e| format!("Gagal menulis {}: {e}", part.display()))?;
    let mut reader = resp.into_reader();
    let mut hasher = Sha1::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    let result: Result<(), String> = (|| {
        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| format!("Koneksi putus saat mengunduh {url}: {e}"))?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n]).map_err(|e| format!("Gagal menulis file: {e}"))?;
            hasher.update(&buf[..n]);
            total += n as u64;
            on_progress(n as u64);
        }
        Ok(())
    })();
    drop(file);
    if let Err(e) = result {
        let _ = fs::remove_file(&part);
        return Err(e);
    }
    if let Some(want) = sha1 {
        let got = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>();
        if !want.eq_ignore_ascii_case(&got) {
            let _ = fs::remove_file(&part);
            return Err(format!("Checksum tidak cocok untuk {url}"));
        }
    }
    if dest.exists() {
        let _ = fs::remove_file(dest);
    }
    fs::rename(&part, dest).map_err(|e| format!("Gagal memindahkan {}: {e}", dest.display()))?;
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_matches_known_vector() {
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
    }
}
