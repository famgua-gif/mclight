use serde_json::Value;

use crate::config::{now_secs, MsAccount};
use crate::http;

/// Client ID publik launcher Minecraft (alur device code v1 di login.live.com).
pub const MS_CLIENT_ID: &str = "00000000402b5328";
const MS_SCOPE: &str = "service::user.auth.xboxlive.com::MBI_SSL";
const DEVICE_URL: &str = "https://login.live.com/oauth20_connect.srf";
const TOKEN_URL: &str = "https://login.live.com/oauth20_token.srf";

#[derive(Clone, Debug)]
pub struct DeviceCode {
    pub user_code: String,
    pub device_code: String,
    pub verification_uri: String,
    pub interval: u64,
    pub expires_in: u64,
}

pub enum PollOutcome {
    Pending,
    Success(MsAccount),
    Error(String),
}

pub fn device_start() -> Result<DeviceCode, String> {
    let (status, body) = http::post_form(
        DEVICE_URL,
        &[
            ("client_id", MS_CLIENT_ID),
            ("scope", MS_SCOPE),
            ("response_type", "device_code"),
        ],
    )?;
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let user_code = v["user_code"].as_str().unwrap_or("").to_string();
    let device_code = v["device_code"].as_str().unwrap_or("").to_string();
    if status != 200 || user_code.is_empty() || device_code.is_empty() {
        let msg = v["error_description"]
            .as_str()
            .or_else(|| v["error"].as_str())
            .unwrap_or("permintaan kode ditolak Microsoft");
        return Err(format!("Gagal memulai login Microsoft (HTTP {status}): {msg}"));
    }
    Ok(DeviceCode {
        user_code,
        device_code,
        verification_uri: v["verification_uri"]
            .as_str()
            .unwrap_or("https://www.microsoft.com/link")
            .to_string(),
        interval: v["interval"].as_u64().unwrap_or(5).max(1),
        expires_in: v["expires_in"].as_u64().unwrap_or(900),
    })
}

/// Satu kali polling. `Pending` berarti pengguna belum selesai di browser.
pub fn device_poll(code: &DeviceCode) -> PollOutcome {
    let (status, body) = match http::post_form(
        TOKEN_URL,
        &[
            ("client_id", MS_CLIENT_ID),
            ("device_code", &code.device_code),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
        ],
    ) {
        Ok(x) => x,
        Err(e) => return PollOutcome::Error(e),
    };
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    if let Some(err) = v["error"].as_str() {
        return match err {
            "authorization_pending" | "slow_down" => PollOutcome::Pending,
            "expired_token" => PollOutcome::Error("Kode login kedaluwarsa. Coba lagi.".into()),
            "authorization_declined" => PollOutcome::Error("Login dibatalkan.".into()),
            _ => PollOutcome::Error(
                v["error_description"]
                    .as_str()
                    .unwrap_or(err)
                    .to_string(),
            ),
        };
    }
    let Some(ms_access) = v["access_token"].as_str() else {
        return PollOutcome::Error(format!("Respons token tidak dikenal (HTTP {status})"));
    };
    let refresh = v["refresh_token"].as_str().unwrap_or("").to_string();
    match xbox_chain(ms_access, &refresh) {
        Ok(acct) => PollOutcome::Success(acct),
        Err(e) => PollOutcome::Error(e),
    }
}

/// Tukar refresh token lama jadi token Minecraft baru.
pub fn refresh(acct: &MsAccount) -> Result<MsAccount, String> {
    if acct.refresh_token.is_empty() {
        return Err("Tidak ada refresh token tersimpan".into());
    }
    let (status, body) = http::post_form(
        TOKEN_URL,
        &[
            ("client_id", MS_CLIENT_ID),
            ("refresh_token", &acct.refresh_token),
            ("grant_type", "refresh_token"),
        ],
    )?;
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let Some(ms_access) = v["access_token"].as_str() else {
        let msg = v["error_description"]
            .as_str()
            .or_else(|| v["error"].as_str())
            .unwrap_or("token Microsoft ditolak");
        return Err(format!("{msg} (HTTP {status})"));
    };
    let refresh = v["refresh_token"]
        .as_str()
        .map(|s| s.to_string())
        .unwrap_or_else(|| acct.refresh_token.clone());
    xbox_chain(ms_access, &refresh)
}

fn xsts_error(code: i64) -> String {
    match code {
        2148916233 => "Akun Microsoft ini belum punya profil Xbox. Login ke minecraft.net dulu.".into(),
        2148916238 => "Akun anak di bawah umur butuh persetujuan keluarga untuk Xbox Live.".into(),
        2148916227 => "Akun ini diblokir dari Xbox Live.".into(),
        2148916235 => "Xbox Live tidak tersedia di negara akun ini.".into(),
        _ => format!("XSTS menolak login (XErr {code})"),
    }
}

/// Microsoft access token -> Xbox Live -> XSTS -> token Minecraft -> profil.
fn xbox_chain(ms_access: &str, ms_refresh: &str) -> Result<MsAccount, String> {
    let xbl_body = serde_json::json!({
        "Properties": {
            "AuthMethod": "RPS",
            "SiteName": "user.auth.xboxlive.com",
            "RpsTicket": ms_access
        },
        "RelyingParty": "http://auth.xboxlive.com",
        "TokenType": "JWT"
    });
    let (st, body) = http::post_json(
        "https://user.auth.xboxlive.com/user/authenticate",
        None,
        &xbl_body,
    )?;
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let xbl_token = v["Token"]
        .as_str()
        .ok_or_else(|| format!("Xbox Live menolak token Microsoft (HTTP {st})"))?
        .to_string();
    let uhs = v["DisplayClaims"]["xui"][0]["uhs"]
        .as_str()
        .ok_or("Xbox Live tidak mengirim user hash")?
        .to_string();

    let xsts_body = serde_json::json!({
        "Properties": {
            "SandboxId": "RETAIL",
            "UserTokens": [xbl_token]
        },
        "RelyingParty": "rp://api.minecraftservices.com/",
        "TokenType": "JWT"
    });
    let (st, body) = http::post_json(
        "https://xsts.auth.xboxlive.com/xsts/authorize",
        None,
        &xsts_body,
    )?;
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let xsts_token = match v["Token"].as_str() {
        Some(t) => t.to_string(),
        None => {
            let err = v["XErr"].as_i64().unwrap_or(0);
            return Err(if err != 0 {
                xsts_error(err)
            } else {
                format!("XSTS gagal (HTTP {st})")
            });
        }
    };
    let xuid = v["DisplayClaims"]["xui"][0]["xid"]
        .as_str()
        .unwrap_or("")
        .to_string();

    let identity = serde_json::json!({
        "identityToken": format!("XBL3.0 x={uhs};{xsts_token}")
    });
    let mut mc_body = Value::Null;
    let mut mc_status = 0u16;
    for attempt in 0..3u64 {
        let (s, b) = http::post_json(
            "https://api.minecraftservices.com/authentication/login_with_xbox",
            None,
            &identity,
        )?;
        mc_status = s;
        mc_body = serde_json::from_str(&b).unwrap_or(Value::Null);
        if mc_body["access_token"].as_str().is_some() || !(s == 429 || s >= 500) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1200 * (attempt + 1)));
    }
    let Some(mc_token) = mc_body["access_token"].as_str() else {
        return Err(match mc_status {
            429 => "Minecraft membatasi permintaan (HTTP 429), coba lagi sebentar.".into(),
            s if s >= 500 => format!("Server Minecraft sedang gangguan (HTTP {s})."),
            s => format!("Minecraft menolak login (HTTP {s})."),
        });
    };
    let mc_token = mc_token.to_string();

    let profile = http::agent()
        .get("https://api.minecraftservices.com/minecraft/profile")
        .set("Authorization", &format!("Bearer {mc_token}"))
        .call();
    let text = match profile {
        Ok(r) => r.into_string().unwrap_or_default(),
        Err(ureq::Error::Status(404, _)) => {
            return Err("Akun ini tidak memiliki Minecraft Java Edition.".into())
        }
        Err(ureq::Error::Status(code, r)) => {
            let msg = r.into_string().unwrap_or_default();
            let v: Value = serde_json::from_str(&msg).unwrap_or(Value::Null);
            return Err(format!(
                "Profil Minecraft gagal diambil (HTTP {code}): {}",
                v["errorMessage"].as_str().unwrap_or("tanpa pesan")
            ));
        }
        Err(e) => return Err(format!("Gagal menghubungi Minecraft: {e}")),
    };
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let Some(name) = v["name"].as_str() else {
        return Err("Profil Minecraft tidak lengkap (nama tidak ada).".into());
    };
    let uuid = v["id"].as_str().unwrap_or("").to_string();
    Ok(MsAccount {
        name: name.to_string(),
        uuid,
        refresh_token: ms_refresh.to_string(),
        access_token: mc_token,
        xuid,
        obtained_at: now_secs(),
    })
}
