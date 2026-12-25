<p align="center">
  <img src="assets/icon.png" width="128" alt="Ikon McLight">
</p>

<h1 align="center">McLight</h1>

<p align="center">
  Launcher <b>Minecraft: Java Edition</b> yang ringan, ditulis dalam Rust + <code>eframe</code>/<code>egui</code>.<br>
  Bukan Electron: satu executable kecil, tanpa Chromium di dalamnya.
</p>

<p align="center">
  <a href="https://github.com/famgua-gif/mclight/releases/latest"><img src="https://img.shields.io/github/v/release/famgua-gif/mclight?color=58e396&label=rilis" alt="Rilis terbaru"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20Linux%20%7C%20macOS-58e396" alt="Platform">
  <img src="https://img.shields.io/badge/bahasa-Rust-58e396" alt="Rust">
</p>

## Apa ini?

**McLight** adalah launcher alternatif Minecraft Java Edition untuk pemakaian sehari-hari: pilih versi, pilih loader, tekan **PLAY**. Semua yang dibutuhkan untuk menjalankan game — Java runtime, library, aset, dan mod — disiapkan otomatis oleh launcher.

Yang membedakannya:

- **Ringan** — native Rust, bukan web app terbungkus Electron.
- **Lintas platform** — Windows (installer & portable), Linux x64, macOS universal (Intel + Apple Silicon).
- **Auto-update** — launcher mengecek rilis baru di GitHub Releases dan memperbarui dirinya sendiri.
- **Sinkronisasi mod lintas PC** — daftar mod disimpan di `config.json`; di PC lain yang memakai config sama, mod diunduh otomatis ulang (via Modrinth, tanpa API key).
- **Tetap bisa dipakai offline** — akun offline (username) atau akun Microsoft asli.

## Download

Ambil file terbaru dari halaman [**Releases**](https://github.com/famgua-gif/mclight/releases/latest):

| Platform | File | Keterangan |
|---|---|---|
| Windows (installer) | `McLight-Setup-<versi>.exe` | Install per-user ke `%LOCALAPPDATA%\Programs\McLight`, ada shortcut Start Menu (opsional Desktop), data di `%APPDATA%\mclight`. |
| Windows (portable) | `mclight-windows-x64-portable.exe` | Taruh di folder mana saja; seluruh data (config, `game\`, runtime) disimpan di folder `data\` sebelah exe. |
| Windows (reguler) | `mclight-windows-x64.exe` | Satu file exe; data di `%APPDATA%\mclight`. |
| Linux x64 | `mclight-linux-x64` | `chmod +x mclight-linux-x64`, butuh OpenGL + X11/Wayland. Data di `~/.local/share/mclight`. |
| macOS (universal) | `mclight-macos-universal` | `chmod +x mclight-macos-universal`; jalan di Intel & Apple Silicon. Data di `~/Library/Application Support/mclight`. |

> macOS belum ditandatangani/notarized. Kalau muncul peringatan Gatekeeper: `xattr -dr com.apple.quarantine mclight-macos-universal` (atau klik kanan → Open).

## Auto-update

- Setiap launcher dibuka, latar belakang mengecek rilis terbaru lewat GitHub API (`releases/latest`); kalau offline atau gagal, launcher tetap jalan normal.
- Kalau tag rilis lebih baru dari versi berjalan, launcher memilih aset yang sesuai (OS + varian reguler/portable), mengunduhnya sementara di sebelah exe, memeriksa ukurannya, lalu menukar exe saat berjalan (exe lama di-rename `.old`, dihapus otomatis saat start berikutnya).
- Kalau selesai, muncul banner **"Update vX siap — restart untuk memakai."** dengan tombol **Restart sekarang**.
- Installer Windows memasang ke folder per-user supaya folder exe bisa ditulis — syarat agar self-update berhasil. Untuk Linux/macOS, taruh exe di folder milik user (mis. `~/bin` atau `~/Applications`).

## Fitur

- Daftar versi langsung dari manifest resmi Mojang (release + toggle snapshot/versi lama), dengan pencarian.
- Tab loader di sidebar: **Vanilla**, **Fabric**, **Forge**, **OptiFine** — katalog per loader diambil async (versi stabil terbaru untuk tiap versi Minecraft).
  - **Fabric**: loader stabil terbaru dari meta.fabricmc.net, profil `inheritsFrom` diunduh otomatis.
  - **Forge**: versi terbaru dari maven.minecraftforge.net; installer resmi dijalankan sekali (`--installClient`) lalu dihapus.
  - **OptiFine**: daftar dari optifine.net/downloads (preview dilewati), jar diunduh via BMCLAPI, installer dijalankan sekali (`optifine.Installer QUIET`).
- Akun **offline** (username 1–16 karakter) atau **Microsoft** asli (device-code flow → Xbox Live → XSTS → Minecraft Services), token di-refresh otomatis.
- Unduh otomatis Java runtime yang dibutuhkan versi (Adoptium Temurin JRE, sekali saja) — Windows (`.zip`) maupun Linux/macOS (`.tar.gz`), library, client jar, logging config, dan seluruh aset.
- Ekstrak natives lama (format `natives-windows`/classifier) dan aset `virtual`/`map_to_resources` untuk versi lama.
- Sinkronisasi **mod otomatis lintas PC** untuk Fabric/Forge lewat Modrinth (tanpa API key):
  - Mod bawaan selalu ikut terpasang di semua PC: Fabric → `sodium`, `lithium`, `undead-nights`; Forge → `undead-nights`, `ly-clumps`.
  - Daftar mod pilihan user per target (`<loader>:<mc>`) disimpan di `config.json` (`mods`), jadi cukup bagikan/samakan config-nya; mod diunduh/diverifikasi SHA-1 dan dependency wajibnya di-resolve otomatis ke `game/mods` setiap kali PLAY.
  - Jar terkelola yang tidak diinginkan lagi dibersihkan otomatis; state cache di `mods_state.json` (hemat jaringan kalau daftar & versi tidak berubah).
  - Window **Mods** di sidebar: cari mod di Modrinth sesuai loader + versi MC, Pasang/Hapus, Sinkronkan manual.
- Log dipindah ke window terpisah yang tersembunyi secara default; buka lewat tombol **Lihat log** di sidebar (ada Salin & Bersihkan).
- Ikon aplikasi tertanam di exe Windows (resource PE), jendela/taskbar, dan installer.
- Slider alokasi RAM (`-Xmx`), progress bar, status game (stdout + stderr Java).
- Data aplikasi:
  - Windows reguler: `%APPDATA%\mclight` · Portable: `data\` sebelah exe · Linux: `~/.local/share/mclight` · macOS: `~/Library/Application Support/mclight`
  - `config.json` (username, RAM, pilihan versi, akun MS, daftar mod per target)
  - `mods_state.json` (cache daftar mod terkelola terakhir)
  - `game/` (folder `.minecraft`: saves, resourcepacks, options, `mods/`, dll)
  - `versions/`, `libraries/`, `assets/`, `runtimes/`, `meta/`

## Build dari source

Butuh Rust stable. Ikon exe dirakit oleh `build.rs` (COFF `.rsrc` dari `assets/icon.ico`), jadi tidak perlu `windres`/`rc.exe`.

```bash
cargo build --release                 # build reguler
cargo build --release --features portable   # data di folder `data/` sebelah exe
```

Hasil: `target/release/mclight.exe` (Windows) atau `target/release/mclight` (Linux/macOS).

### Windows (GNU toolchain)

Kalau memakai `stable-x86_64-pc-windows-gnu` tanpa MSVC `link.exe`, prepend folder `self-contained` milik rustup ke PATH supaya `as.exe`/`ld.exe` dan DLL MinGW-nya ketemu:

```powershell
$env:PATH = "$env:USERPROFILE\.rustup\toolchains\stable-x86_64-pc-windows-gnu\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained;" + $env:PATH
cargo build --release
```

`ureq` memakai `native-tls` (schannel di Windows, OpenSSL di Linux, Security.framework di macOS), bukan `rustls`/`ring`, supaya tidak perlu compiler C.

### Linux

Paket sistem yang dibutuhkan untuk build (Ubuntu/Debian):

```bash
sudo apt-get install -y libx11-dev libxcursor-dev libxrandr-dev libxi-dev \
  libgl1-mesa-dev libegl1-mesa-dev libwayland-dev libxkbcommon-dev \
  pkg-config libssl-dev
cargo build --release
```

Saat runtime butuh driver OpenGL + pustaka X11/Wayland standar (sudah umum di desktop Linux).

### macOS

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo build --release --target aarch64-apple-darwin
cargo build --release --target x86_64-apple-darwin
lipo -create target/aarch64-apple-darwin/release/mclight target/x86_64-apple-darwin/release/mclight -output mclight-macos-universal
```

### Rilis otomatis (GitHub Actions)

Push tag `v*` (mis. `v0.2.0`) menjalankan `.github/workflows/release.yml`:

1. **Windows** — build reguler + portable (`--features portable`), lalu compile installer Inno Setup (`installer/mclight.iss`) → `mclight-windows-x64.exe`, `mclight-windows-x64-portable.exe`, `McLight-Setup-<versi>.exe`.
2. **Linux** — build x64 → `mclight-linux-x64`.
3. **macOS** — build arm64 + x86_64 lalu `lipo` → `mclight-macos-universal`.
4. **Release** — semua aset diunggah ke GitHub Release tag tersebut.

Nama aset di workflow harus sama dengan yang dicari `src/update.rs::asset_name()`.

## Struktur projek

```
src/
  main.rs      UI egui, state aplikasi, mode CLI, integrasi auto-update
  update.rs    cek GitHub Releases, pilih aset, unduh, tukar exe, restart
  config.rs    config.json + lokasi data (reguler/portable)
  launch.rs    siapkan Java/library/aset, susun argumen, jalankan game
  install.rs   installer Fabric/Forge/OptiFine
  loaders.rs   katalog & profil loader
  mods.rs      pencarian & sinkronisasi mod Modrinth
  auth.rs      login Microsoft (device code)
  mojang.rs    manifest versi Mojang
  rules.rs     aturan OS/feature Mojang
  http.rs      HTTP client + unduhan file terverifikasi
assets/        icon.ico, icon.png, icon.rgba (ikon aplikasi)
build.rs       menanam ikon ke resource PE Windows
installer/     mclight.iss (Inno Setup)
.github/       workflow rilis lintas platform
```

## Pemakaian

- GUI: jalankan `mclight.exe` (atau binary sesuai OS), pilih versi, isi username (atau Login Microsoft), atur RAM, tekan **PLAY**.
- `--version`: cetak versi launcher.
- CLI tanpa GUI (offline account):

```powershell
mclight --launch 26.4.1 --user Mahi --ram 4096
mclight --launch 26.4.1 --loader fabric --user Mahi --ram 4096
mclight --launch 26.4.1 --loader forge --loader-version 68.0.2 --user Mahi --ram 4096
mclight --launch 26.3 --loader optifine --loader-version HD_U_K3 --user Mahi --ram 4096
```

- `--loader vanilla|fabric|forge|optifine` (default `vanilla`).
- `--mod <slug>` bisa diulang untuk menambah mod Modrinth di luar `config.json` (Fabric/Forge; mod bawaan tetap ikut).
- Fabric: `--loader-version` opsional, default loader stabil terbaru.
- Forge: `--loader-version` wajib (mis. `68.0.2` untuk MC `26.4.1`).
- OptiFine: `--loader-version` berupa `<type>_<patch>` (mis. `HD_U_K3`) atau patch saja (`K3` → default `HD_U`).

Versi awal yang diuji di Windows: `26.4.1` (butuh Java 25; diunduh otomatis ke `runtimes/java-25`), plus Fabric `0.20.1`, Forge `68.0.2`, dan OptiFine `HD_U_K3` (MC `26.3`).

## Catatan

- Mod hanya untuk Fabric/Forge (bukan Vanilla/OptiFine, bukan CurseForge); mod wajib yang tidak tersedia untuk versi MC target dicatat di log lalu dilewati.
- Mode offline tidak bisa join server online-mode / Realms; skin memakai default.
- Login Microsoft memakai client id publik launcher resmi (`00000000402b5328`) lewat alur device code; tidak ada password yang disimpan, hanya refresh token + token akses di `config.json` (plaintext, sama seperti launcher lain).
- Download diverifikasi SHA-1 terhadap manifest; file ditulis ke `.part` lalu di-rename.
- Forge dan OptiFine butuh Java (memakai runtime yang diunduh otomatis / `JAVA_HOME` / PATH) untuk menjalankan installer resminya sekali saat pertama kali dipilih; setelah itu game dijalankan langsung tanpa installer.
- Katalog loader dibatasi satu rilis terbaru per versi Minecraft (bukan daftar semua rilis loader).
- Build Linux & macOS diverifikasi lewat GitHub Actions; build/rilis lokal di mesin pengembang dilakukan di Windows.
- Auto-update memakai API GitHub tanpa token (batas 60 cek/jam per IP) dan hanya mengganti file exe; config dan data game tidak disentuh.

---

**English:** McLight is a lightweight Minecraft: Java Edition launcher written in Rust + egui. It auto-downloads Java/libs/assets, supports Fabric/Forge/OptiFine loaders and Microsoft/offline accounts, syncs Modrinth mods across PCs via config, and ships for Windows (installer + portable), Linux x64, and macOS universal with self-update from GitHub Releases.
