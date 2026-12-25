#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod auth;
mod config;
mod http;
mod install;
mod launch;
mod loaders;
mod mods;
mod mojang;
mod rules;
mod update;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, FontFamily, FontId, Label, Margin,
    Pos2, Rect, RichText, Sense, Stroke, StrokeKind,
};

use config::{Config, MsAccount, Paths};
use launch::Event;
use loaders::{Entry, LoaderKind};
use mojang::Manifest;

// ---------------------------------------------------------------------------
// Palet
// ---------------------------------------------------------------------------

const C_BG: Color32 = Color32::from_rgb(9, 12, 18);
const C_SIDEBAR: Color32 = Color32::from_rgb(12, 16, 24);
const C_CARD: Color32 = Color32::from_rgb(17, 23, 34);
const C_CARD_HI: Color32 = Color32::from_rgb(23, 31, 46);
const C_INPUT: Color32 = Color32::from_rgb(8, 11, 17);
const C_BORDER: Color32 = Color32::from_rgb(27, 36, 52);
const C_BORDER_HI: Color32 = Color32::from_rgb(45, 59, 82);
const C_TEXT: Color32 = Color32::from_rgb(231, 238, 247);
const C_TEXT_SOFT: Color32 = Color32::from_rgb(196, 208, 224);
const C_MUTED: Color32 = Color32::from_rgb(124, 140, 162);
const C_DIM: Color32 = Color32::from_rgb(84, 98, 120);
const C_ACCENT: Color32 = Color32::from_rgb(88, 227, 150);
const C_ACCENT_SOFT: Color32 = Color32::from_rgba_premultiplied(8, 20, 13, 22);
const C_ACCENT_EDGE: Color32 = Color32::from_rgba_premultiplied(28, 71, 47, 80);
const C_BTN: Color32 = Color32::from_rgb(40, 176, 108);
const C_BTN_HI: Color32 = Color32::from_rgb(58, 205, 132);
const C_BTN_DOWN: Color32 = Color32::from_rgb(30, 140, 86);
const C_DISABLED: Color32 = Color32::from_rgb(24, 31, 44);
const C_VIOLET: Color32 = Color32::from_rgb(178, 160, 255);
const C_AMBER: Color32 = Color32::from_rgb(246, 191, 96);
const C_ERR: Color32 = Color32::from_rgb(248, 130, 130);
const C_ERR_SOFT: Color32 = Color32::from_rgba_premultiplied(18, 8, 8, 18);

fn bold_family() -> FontFamily {
    FontFamily::Name("bold".into())
}
fn bold_font(size: f32) -> FontId {
    FontId::new(size, bold_family())
}
fn ui_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}
fn mono_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()), m(a.a(), b.a()))
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

enum Msg {
    Manifest(Result<Manifest, String>),
    Catalog(LoaderKind, Result<Vec<Entry>, String>),
    Launch(Event),
    AccountRefreshed(MsAccount),
    GameExited(i32),
    Failed(String),
    MsDevice(Result<auth::DeviceCode, String>),
    MsLogin(Result<MsAccount, String>),
    ModSearch {
        key: String,
        res: Result<Vec<mods::ModHit>, String>,
    },
    ModsSynced(Result<usize, String>),
    UpdateLog(String),
    UpdateReady(Result<Option<String>, String>),
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Job {
    Idle,
    Preparing,
    Running,
}

struct MsDialog {
    stage: DialogStage,
    cancel: Arc<AtomicBool>,
}

enum DialogStage {
    Starting,
    Code { user_code: String, uri: String },
    Error(String),
}

struct App {
    paths: Paths,
    cfg: Config,
    last_saved: Config,
    manifest: Option<Manifest>,
    manifest_err: Option<String>,
    refreshing: bool,
    filter_search: String,
    filter_dirty: bool,
    filtered: Vec<Entry>,
    loader: LoaderKind,
    catalog: Vec<Entry>,
    catalog_loader: Option<LoaderKind>,
    catalog_fetch: Option<LoaderKind>,
    catalog_err: Option<String>,
    job: Job,
    progress: Option<(String, f32)>,
    status: String,
    error_banner: Option<String>,
    logs: VecDeque<String>,
    logs_open: bool,
    mods_open: bool,
    mods_query: String,
    mods_searching: Option<String>,
    mods_results_key: Option<String>,
    mods_results: Vec<mods::ModHit>,
    mods_search_err: Option<String>,
    mods_busy: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    ms_dialog: Option<MsDialog>,
    update_busy: bool,
    update_ready: Option<String>,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_fonts(&cc.egui_ctx);
        configure_style(&cc.egui_ctx);
        let paths = Paths::discover();
        let cfg = config::load_config(&paths);
        let loader = LoaderKind::from_key(&cfg.selected_loader);
        let (tx, rx) = channel();
        let manifest = mojang::read_cached_manifest(&paths.root);
        let mut app = Self {
            paths,
            last_saved: cfg.clone(),
            cfg,
            manifest,
            manifest_err: None,
            refreshing: true,
            filter_search: String::new(),
            filter_dirty: true,
            filtered: Vec::new(),
            loader,
            catalog: Vec::new(),
            catalog_loader: None,
            catalog_fetch: None,
            catalog_err: None,
            job: Job::Idle,
            progress: None,
            status: "Pilih versi lalu tekan PLAY.".to_string(),
            error_banner: None,
            logs: VecDeque::new(),
            logs_open: false,
            mods_open: false,
            mods_query: String::new(),
            mods_searching: None,
            mods_results_key: None,
            mods_results: Vec::new(),
            mods_search_err: None,
            mods_busy: false,
            tx,
            rx,
            ms_dialog: None,
            update_busy: true,
            update_ready: None,
        };
        app.push_log(format!(
            "McLight {} · data di {}",
            env!("CARGO_PKG_VERSION"),
            app.paths.root.display()
        ));
        app.ensure_selection();
        app.request_catalog();
        spawn_manifest_refresh(app.tx.clone(), app.paths.root.clone());
        let tx_update = app.tx.clone();
        std::thread::spawn(move || {
            let tx_log = tx_update.clone();
            let emit = move |s: String| {
                let _ = tx_log.send(Msg::UpdateLog(s));
            };
            let res = update::check_and_apply(&emit);
            let _ = tx_update.send(Msg::UpdateReady(res));
        });
        app
    }

    fn ensure_selection(&mut self) {
        match self.loader {
            LoaderKind::Vanilla => {
                let Some(m) = &self.manifest else { return };
                let ok = self.cfg.selected_loader == "vanilla"
                    && self
                        .cfg
                        .selected_version
                        .as_ref()
                        .map(|sel| m.versions.iter().any(|v| &v.id == sel))
                        .unwrap_or(false);
                if !ok {
                    self.cfg.selected_version = Some(m.latest.release.clone());
                    self.cfg.selected_loader = "vanilla".to_string();
                }
            }
            k => {
                if self.catalog_loader != Some(k) {
                    return;
                }
                let ok = self.cfg.selected_loader == k.key()
                    && self
                        .cfg
                        .selected_version
                        .as_ref()
                        .map(|sel| self.catalog.iter().any(|v| &v.profile_id == sel))
                        .unwrap_or(false);
                if !ok {
                    let pick = self
                        .catalog
                        .iter()
                        .find(|v| v.kind == "release")
                        .or_else(|| self.catalog.first());
                    self.cfg.selected_version = pick.map(|v| v.profile_id.clone());
                    self.cfg.selected_loader = k.key().to_string();
                }
            }
        }
    }

    fn request_catalog(&mut self) {
        if self.loader == LoaderKind::Vanilla
            || self.catalog_loader == Some(self.loader)
            || self.catalog_fetch == Some(self.loader)
        {
            return;
        }
        let Some(m) = &self.manifest else { return };
        let base = m.versions.clone();
        let kind = self.loader;
        let tx = self.tx.clone();
        self.catalog_fetch = Some(kind);
        self.catalog_err = None;
        self.catalog.clear();
        self.filter_dirty = true;
        std::thread::spawn(move || {
            let res = loaders::fetch_catalog(kind, &base);
            let _ = tx.send(Msg::Catalog(kind, res));
        });
    }

    fn selected_entry(&self) -> Option<Entry> {
        let sel = self.cfg.selected_version.as_ref()?;
        if self.loader == LoaderKind::Vanilla {
            if self.cfg.selected_loader != "vanilla" {
                return None;
            }
            self.manifest
                .as_ref()?
                .versions
                .iter()
                .find(|v| &v.id == sel)
                .map(Entry::vanilla)
        } else {
            self.catalog
                .iter()
                .find(|e| e.loader == self.loader && &e.profile_id == sel)
                .cloned()
        }
    }

    fn rebuild_filter(&mut self) {
        self.filter_dirty = false;
        let q = self.filter_search.trim().to_lowercase();
        let show_snap = self.cfg.show_snapshots;
        let list: Vec<Entry> = if self.loader == LoaderKind::Vanilla {
            self.manifest
                .as_ref()
                .map(loaders::build_vanilla)
                .unwrap_or_default()
        } else if self.catalog_loader == Some(self.loader) {
            self.catalog.clone()
        } else {
            Vec::new()
        };
        self.filtered = list
            .into_iter()
            .filter(|v| {
                (show_snap || v.kind == "release")
                    && (q.is_empty()
                        || v.mc.to_lowercase().contains(&q)
                        || v.profile_id.to_lowercase().contains(&q)
                        || v.loader_label().to_lowercase().contains(&q))
            })
            .collect();
    }

    fn push_log(&mut self, line: impl Into<String>) {
        if self.logs.len() >= 400 {
            self.logs.pop_front();
        }
        self.logs.push_back(line.into());
    }

    /// Target mod aktif: hanya untuk Fabric/Forge yang versinya sudah terpilih.
    fn mod_target(&self) -> Option<(String, Entry)> {
        let e = self.selected_entry()?;
        if !matches!(e.loader, LoaderKind::Fabric | LoaderKind::Forge) {
            return None;
        }
        let key = mods::key_of(e.loader, &e.mc);
        Some((key, e))
    }

    fn request_mod_search(&mut self) {
        let Some((key, entry)) = self.mod_target() else { return };
        let query = self.mods_query.trim().to_string();
        self.mods_searching = Some(key.clone());
        self.mods_results_key = None;
        self.mods_search_err = None;
        self.mods_results.clear();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let res = mods::search(&query, entry.loader, &entry.mc);
            let _ = tx.send(Msg::ModSearch { key, res });
        });
    }

    fn start_mods_sync(&mut self) {
        if self.mods_busy {
            return;
        }
        let Some((key, entry)) = self.mod_target() else { return };
        let extra = self.cfg.mods.get(&key).cloned().unwrap_or_default();
        self.mods_busy = true;
        self.error_banner = None;
        self.status = "Menyinkronkan mod...".to_string();
        let root = self.paths.root.clone();
        let game_dir = self.paths.game_dir.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let tx_emit = tx.clone();
            let emit = move |ev: Event| {
                let _ = tx_emit.send(Msg::Launch(ev));
            };
            let res = mods::sync(&root, &game_dir, &entry, &extra, &emit);
            let _ = tx.send(Msg::ModsSynced(res));
        });
    }

    fn begin_ms_login(&mut self) {
        if self.ms_dialog.is_some() {
            return;
        }
        self.ms_dialog = Some(MsDialog {
            stage: DialogStage::Starting,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let res = auth::device_start();
            let _ = tx.send(Msg::MsDevice(res));
        });
    }

    fn handle_ms_device(&mut self, res: Result<auth::DeviceCode, String>) {
        let Some(dialog) = &mut self.ms_dialog else { return };
        match res {
            Err(e) => dialog.stage = DialogStage::Error(e),
            Ok(dc) => {
                dialog.stage = DialogStage::Code {
                    user_code: dc.user_code.clone(),
                    uri: dc.verification_uri.clone(),
                };
                let cancel = dialog.cancel.clone();
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    let started = Instant::now();
                    let interval = dc.interval.max(1);
                    let expires = dc.expires_in.max(30);
                    loop {
                        std::thread::sleep(Duration::from_secs(interval));
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        if started.elapsed().as_secs() > expires {
                            let _ = tx.send(Msg::MsLogin(Err("Kode login kedaluwarsa. Coba lagi.".into())));
                            break;
                        }
                        match auth::device_poll(&dc) {
                            auth::PollOutcome::Pending => continue,
                            auth::PollOutcome::Success(acct) => {
                                let _ = tx.send(Msg::MsLogin(Ok(acct)));
                                break;
                            }
                            auth::PollOutcome::Error(e) => {
                                let _ = tx.send(Msg::MsLogin(Err(e)));
                                break;
                            }
                        }
                    }
                });
            }
        }
    }

    fn drain_messages(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Manifest(Ok(m)) => {
                    self.manifest = Some(m);
                    self.manifest_err = None;
                    self.refreshing = false;
                    self.filter_dirty = true;
                    self.ensure_selection();
                    self.request_catalog();
                }
                Msg::Manifest(Err(e)) => {
                    self.refreshing = false;
                    if self.manifest.is_none() {
                        self.manifest_err = Some(e);
                    } else {
                        self.push_log(format!("Gagal memperbarui daftar versi: {e}"));
                    }
                }
                Msg::Catalog(kind, res) => {
                    if self.catalog_fetch == Some(kind) {
                        self.catalog_fetch = None;
                    }
                    if self.loader != kind {
                        continue;
                    }
                    match res {
                        Ok(list) => {
                            self.catalog = list;
                            self.catalog_loader = Some(kind);
                            self.catalog_err = None;
                            self.push_log(format!(
                                "Daftar {} dimuat ({} versi).",
                                kind.label(),
                                self.catalog.len()
                            ));
                        }
                        Err(e) => {
                            self.catalog_err = Some(e.clone());
                            self.push_log(format!("Gagal memuat daftar {}: {e}", kind.label()));
                        }
                    }
                    self.filter_dirty = true;
                    self.ensure_selection();
                }
                Msg::Launch(ev) => match ev {
                    Event::Status(s) => {
                        self.status = s.clone();
                        self.push_log(s);
                    }
                    Event::Progress { label, done, total } => {
                        let frac = if total > 0 {
                            (done as f64 / total as f64).clamp(0.0, 1.0) as f32
                        } else {
                            0.0
                        };
                        self.progress = Some((label, frac));
                    }
                    Event::Log(l) => self.push_log(l),
                    Event::Started => {
                        self.job = Job::Running;
                        self.progress = None;
                        self.status = "Game berjalan.".to_string();
                    }
                },
                Msg::AccountRefreshed(acct) => {
                    self.cfg.ms = Some(acct);
                }
                Msg::GameExited(code) => {
                    self.job = Job::Idle;
                    self.progress = None;
                    self.status = format!("Game ditutup (exit code {code}).");
                    self.push_log(format!("Game selesai dengan exit code {code}"));
                }
                Msg::Failed(e) => {
                    self.job = Job::Idle;
                    self.progress = None;
                    self.status = "Gagal memulai game.".to_string();
                    self.push_log(format!("ERROR: {e}"));
                    self.error_banner = Some(e);
                }
                Msg::MsDevice(res) => self.handle_ms_device(res),
                Msg::MsLogin(Ok(acct)) => {
                    self.push_log(format!("Login Microsoft berhasil: {} ({})", acct.name, acct.uuid));
                    self.status = format!("Login berhasil sebagai {}.", acct.name);
                    self.cfg.ms = Some(acct);
                    self.cfg.use_ms = true;
                    self.ms_dialog = None;
                }
                Msg::MsLogin(Err(e)) => {
                    if let Some(d) = &mut self.ms_dialog {
                        d.stage = DialogStage::Error(e);
                    }
                }
                Msg::ModSearch { key, res } => {
                    if self.mods_searching.as_deref() == Some(key.as_str()) {
                        self.mods_searching = None;
                    }
                    if self.mod_target().map(|(k, _)| k).as_deref() != Some(key.as_str()) {
                        continue;
                    }
                    self.mods_results_key = Some(key);
                    match res {
                        Ok(list) => {
                            self.mods_results = list;
                            self.mods_search_err = None;
                        }
                        Err(e) => {
                            self.mods_results.clear();
                            self.mods_search_err = Some(e);
                        }
                    }
                }
                Msg::ModsSynced(res) => {
                    self.mods_busy = false;
                    self.progress = None;
                    match res {
                        Ok(n) => {
                            self.status = format!("Mod tersinkron: {n} file.");
                            self.push_log(format!("Mod tersinkron: {n} file."));
                        }
                        Err(e) => {
                            self.status = "Gagal menyinkronkan mod.".to_string();
                            self.push_log(format!("ERROR: {e}"));
                            self.error_banner = Some(e);
                        }
                    }
                }
                Msg::UpdateLog(s) => self.push_log(s),
                Msg::UpdateReady(res) => {
                    self.update_busy = false;
                    match res {
                        Ok(Some(ver)) => {
                            self.push_log(format!(
                                "Update v{ver} terpasang. Restart McLight untuk memakai versi baru."
                            ));
                            self.update_ready = Some(ver);
                        }
                        Ok(None) => self.push_log("McLight sudah versi terbaru.".to_string()),
                        Err(e) => self.push_log(format!("Cek update gagal: {e}")),
                    }
                }
            }
        }
    }

    fn start_launch(&mut self) {
        if self.job != Job::Idle || self.mods_busy {
            return;
        }
        let Some(ver) = self.selected_entry() else {
            self.error_banner = Some("Pilih versi dulu.".into());
            return;
        };
        let mod_key = mods::key_of(ver.loader, &ver.mc);
        let mod_extras = self.cfg.mods.get(&mod_key).cloned().unwrap_or_default();
        let use_ms = self.cfg.use_ms && self.cfg.ms.is_some();
        let ms = self.cfg.ms.clone();
        let username = self.cfg.username.trim().to_string();
        if !use_ms && !valid_username(&username) {
            self.error_banner =
                Some("Username offline harus 1-16 karakter: huruf, angka, atau underscore.".into());
            return;
        }
        self.error_banner = None;
        self.job = Job::Preparing;
        self.progress = None;
        self.status = format!("Menyiapkan {}...", ver.profile_id);
        self.push_log(format!(
            "=== Menjalankan {} ({}) ===",
            ver.profile_id,
            ver.loader_label()
        ));

        let root = self.paths.root.clone();
        let game_dir = self.paths.game_dir.clone();
        let ram_mb = self.cfg.ram_mb.clamp(512, 65536);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let account = if use_ms {
                let mut acc = match ms {
                    Some(a) => a,
                    None => {
                        let _ = tx.send(Msg::Failed("Akun Microsoft belum login.".into()));
                        return;
                    }
                };
                let now = config::now_secs();
                let expiry = acc.obtained_at.saturating_add(86400);
                if now + 300 >= expiry {
                    match auth::refresh(&acc) {
                        Ok(new) => {
                            let _ = tx.send(Msg::AccountRefreshed(new.clone()));
                            acc = new;
                        }
                        Err(e) => {
                            if now >= expiry {
                                let _ = tx.send(Msg::Failed(format!(
                                    "Sesi Microsoft kedaluwarsa dan gagal diperpanjang: {e}"
                                )));
                                return;
                            }
                            let _ = tx.send(Msg::Launch(Event::Log(format!(
                                "Peringatan: gagal memperpanjang sesi ({e}); memakai token lama."
                            ))));
                        }
                    }
                }
                launch::Account {
                    name: acc.name.clone(),
                    uuid: launch::dashed_uuid(&acc.uuid),
                    access_token: acc.access_token.clone(),
                    user_type: "msa".to_string(),
                    xuid: acc.xuid.clone(),
                }
            } else {
                launch::Account {
                    name: username.clone(),
                    uuid: launch::offline_uuid(&username),
                    access_token: "0".to_string(),
                    user_type: "legacy".to_string(),
                    xuid: String::new(),
                }
            };

            let req = launch::LaunchRequest {
                root,
                game_dir,
                version: ver,
                account,
                ram_mb,
                mods: mod_extras,
            };
            let tx_emit = tx.clone();
            let emit = move |ev: Event| {
                let _ = tx_emit.send(Msg::Launch(ev));
            };
            match launch::run(&req, &emit) {
                Ok(code) => {
                    let _ = tx.send(Msg::GameExited(code));
                }
                Err(e) => {
                    let _ = tx.send(Msg::Failed(e));
                }
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Tampilan: sidebar kiri
// ---------------------------------------------------------------------------

impl App {
    fn show_sidebar(&mut self, ui: &mut egui::Ui) {
        // ---- brand
        let w = ui.available_width();
        let (brand, _) = ui.allocate_exact_size(vec2(w, 46.0), Sense::hover());
        {
            let p = ui.painter();
            paint_cube(p, pos2(brand.left() + 20.0, brand.center().y), 18.0);
            p.text(
                pos2(brand.left() + 48.0, brand.center().y - 9.0),
                Align2::LEFT_CENTER,
                "McLight",
                bold_font(21.0),
                C_TEXT,
            );
            p.text(
                pos2(brand.left() + 49.0, brand.center().y + 11.0),
                Align2::LEFT_CENTER,
                "Minecraft Java Edition",
                ui_font(11.0),
                C_MUTED,
            );
        }

        ui.add_space(12.0);

        // ---- tab loader
        let mut want_loader = self.loader;
        let tabs = [
            LoaderKind::Vanilla,
            LoaderKind::Fabric,
            LoaderKind::Forge,
            LoaderKind::OptiFine,
        ];
        let tab_gap = 5.0;
        let tab_w = (ui.available_width() - tab_gap * 3.0) / 4.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = tab_gap;
            for k in tabs {
                if loader_tab(ui, k.label(), want_loader == k, tab_w) {
                    want_loader = k;
                }
            }
        });
        if want_loader != self.loader {
            self.loader = want_loader;
            self.cfg.selected_loader = want_loader.key().to_string();
            self.catalog_err = None;
            self.error_banner = None;
            self.filter_dirty = true;
            self.request_catalog();
            self.ensure_selection();
        }

        ui.add_space(6.0);

        // ---- pencarian
        let mut search_changed = false;
        egui::Frame::new()
            .fill(C_INPUT)
            .stroke(Stroke::new(1.0, C_BORDER))
            .corner_radius(10)
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (ir, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                    paint_search(ui.painter(), ir.center(), C_MUTED);
                    let te = egui::TextEdit::singleline(&mut self.filter_search)
                        .frame(false)
                        .hint_text(RichText::new("Cari versi...").color(C_DIM))
                        .desired_width(f32::INFINITY)
                        .text_color(C_TEXT)
                        .font(ui_font(13.0));
                    if ui.add(te).changed() {
                        search_changed = true;
                    }
                });
            });

        ui.add_space(10.0);

        // ---- filter + jumlah
        if search_changed {
            self.filter_dirty = true;
        }
        if self.filter_dirty {
            self.rebuild_filter();
        }
        let fetching = if self.loader == LoaderKind::Vanilla {
            self.refreshing && self.manifest.is_none()
        } else {
            self.catalog_fetch == Some(self.loader)
                || (self.manifest.is_none() && self.manifest_err.is_none())
        };
        let mut want_snap = self.cfg.show_snapshots;
        ui.horizontal(|ui| {
            if pill(ui, "Release", !want_snap) {
                want_snap = false;
            }
            if pill(ui, "Semua", want_snap) {
                want_snap = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if fetching {
                    ui.add(egui::Spinner::new().size(11.0));
                } else {
                    ui.label(
                        RichText::new(format!("{} versi", self.filtered.len()))
                            .size(10.5)
                            .color(C_DIM),
                    );
                }
            });
        });
        if want_snap != self.cfg.show_snapshots {
            self.cfg.show_snapshots = want_snap;
            self.filter_dirty = true;
        }

        ui.add_space(8.0);

        // ---- daftar versi
        let footer_h = 156.0;
        let list_h = (ui.available_height() - footer_h).max(100.0);
        let loaded = if self.loader == LoaderKind::Vanilla {
            self.manifest.is_some()
        } else {
            self.catalog_loader == Some(self.loader)
        };
        let err = self
            .catalog_err
            .clone()
            .filter(|_| self.loader != LoaderKind::Vanilla)
            .or_else(|| self.manifest_err.clone());
        let loading_text = format!("Memuat daftar {}...", self.loader.label());
        let filtered = std::mem::take(&mut self.filtered);
        let selected = self.cfg.selected_version.clone();
        let mut clicked: Option<String> = None;
        egui::ScrollArea::vertical()
            .id_salt("versions")
            .max_height(list_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if !loaded {
                    match &err {
                        Some(err) => {
                            ui.add_space(6.0);
                            ui.colored_label(C_ERR, format!("Gagal memuat daftar {}.", self.loader.label()));
                            ui.add_space(2.0);
                            ui.add(
                                Label::new(RichText::new(err).size(11.0).color(C_MUTED)).wrap(),
                            );
                            ui.add_space(4.0);
                            ui.label(RichText::new("Periksa koneksi lalu tekan Muat ulang.").size(11.0).color(C_DIM));
                        }
                        None => {
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new().size(13.0));
                                ui.label(RichText::new(&loading_text).size(12.0).color(C_MUTED));
                            });
                        }
                    }
                } else if filtered.is_empty() {
                    ui.add_space(10.0);
                    ui.label(RichText::new("Tidak ada versi yang cocok.").size(12.0).color(C_MUTED));
                } else {
                    for v in &filtered {
                        let is_sel = selected.as_deref() == Some(v.profile_id.as_str());
                        if version_row(ui, v, is_sel) {
                            clicked = Some(v.profile_id.clone());
                        }
                    }
                }
            });
        self.filtered = filtered;
        if let Some(id) = clicked {
            self.cfg.selected_version = Some(id);
            self.cfg.selected_loader = self.loader.key().to_string();
            self.error_banner = None;
        }

        // ---- footer
        ui.add_space(6.0);
        ui.separator();
        ui.add_space(6.0);
        if ghost_button(ui, "Muat ulang daftar").clicked() {
            self.refreshing = true;
            self.catalog_loader = None;
            self.catalog_err = None;
            self.catalog_fetch = None;
            if self.loader != LoaderKind::Vanilla {
                self.catalog.clear();
                self.filter_dirty = true;
                self.request_catalog();
            }
            spawn_manifest_refresh(self.tx.clone(), self.paths.root.clone());
        }
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            if ghost_button(ui, "Mods").clicked() {
                self.mods_open = true;
            }
            if ghost_button(ui, "Lihat log").clicked() {
                self.logs_open = true;
            }
        });
        ui.add_space(2.0);
        if ghost_button(ui, "Folder data").clicked() {
            open_folder(&self.paths.root);
        }
        ui.add_space(2.0);
        ui.add(
            Label::new(
                RichText::new(truncate_mid(&self.paths.root.to_string_lossy(), 34))
                    .size(10.0)
                    .color(C_DIM),
            )
            .truncate(),
        );
    }
}

// ---------------------------------------------------------------------------
// Tampilan: panel utama
// ---------------------------------------------------------------------------

impl App {
    fn show_main(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.hero(ui);
                ui.add_space(10.0);
                self.account_card(ui);
                ui.add_space(10.0);
                self.memory_card(ui);
                ui.add_space(10.0);
                self.play_area(ui);
            });
    }

    fn hero(&self, ui: &mut egui::Ui) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 104.0), Sense::hover());
        let p = ui.painter();
        let cr = CornerRadius::same(18);
        p.rect_filled(rect, cr, C_CARD);
        {
            let clip = p.with_clip_rect(rect);
            clip.circle_filled(
                pos2(rect.right() - 56.0, rect.top() + 12.0),
                130.0,
                Color32::from_rgba_unmultiplied(88, 227, 150, 18),
            );
            clip.circle_filled(
                pos2(rect.right() - 150.0, rect.bottom() + 40.0),
                100.0,
                Color32::from_rgba_unmultiplied(80, 140, 255, 10),
            );
        }
        p.rect_stroke(rect, cr, Stroke::new(1.0, C_BORDER), StrokeKind::Inside);

        let meta = self.selected_entry();

        let x = rect.left() + 22.0;
        p.text(
            pos2(x, rect.top() + 22.0),
            Align2::LEFT_CENTER,
            "VERSI TERPILIH",
            bold_font(10.0),
            C_DIM,
        );
        let title = meta
            .as_ref()
            .map(|v| v.mc.clone())
            .unwrap_or_else(|| "-".to_string());
        p.text(
            pos2(x, rect.top() + 52.0),
            Align2::LEFT_CENTER,
            &title,
            bold_font(32.0),
            C_TEXT,
        );

        if let Some(v) = &meta {
            let (kind, fg, bg) = match v.kind.as_str() {
                "release" => ("Stabil", C_ACCENT, C_ACCENT_SOFT),
                "snapshot" => ("Snapshot", C_VIOLET, Color32::from_rgba_unmultiplied(178, 160, 255, 22)),
                "old_beta" => ("Beta lama", C_AMBER, Color32::from_rgba_unmultiplied(246, 191, 96, 22)),
                "old_alpha" => ("Alpha lama", C_AMBER, Color32::from_rgba_unmultiplied(246, 191, 96, 22)),
                _ => (v.kind.as_str(), C_MUTED, C_CARD_HI),
            };
            let y = rect.top() + 84.0;
            let mut cx = x;
            if v.loader != LoaderKind::Vanilla {
                let (lfg, lbg) = match v.loader {
                    LoaderKind::Fabric => (C_ACCENT, C_ACCENT_SOFT),
                    LoaderKind::Forge => (C_AMBER, Color32::from_rgba_unmultiplied(246, 191, 96, 22)),
                    LoaderKind::OptiFine => (C_VIOLET, Color32::from_rgba_unmultiplied(178, 160, 255, 22)),
                    LoaderKind::Vanilla => (C_MUTED, C_CARD_HI),
                };
                cx += paint_chip(p, pos2(cx, y), &v.loader_label(), lfg, lbg) + 8.0;
            }
            cx += paint_chip(p, pos2(cx, y), kind, fg, bg) + 8.0;
            if let Some(date) = format_date(v.release_time.as_deref()) {
                cx += paint_chip(p, pos2(cx, y), &date, C_TEXT_SOFT, C_CARD_HI) + 8.0;
            }
            let _ = paint_chip(p, pos2(cx, y), "Java Edition", C_MUTED, C_CARD_HI);
        }

        // ilustrasi kubus di kanan
        let cube_c = pos2(rect.right() - 74.0, rect.center().y + 4.0);
        p.circle_filled(cube_c, 42.0, Color32::from_rgba_unmultiplied(88, 227, 150, 14));
        paint_cube(p, cube_c, 32.0);
    }

    fn account_card(&mut self, ui: &mut egui::Ui) {
        let ms_mode = self.cfg.use_ms && self.cfg.ms.is_some();
        card().show(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                paint_user(ui.painter(), r.center(), 8.5, C_ACCENT);
                ui.label(RichText::new("Akun").font(bold_font(15.0)).color(C_TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (txt, col) = if ms_mode {
                        ("Microsoft", C_ACCENT)
                    } else {
                        ("Offline", C_MUTED)
                    };
                    ui.label(RichText::new(txt).size(11.0).color(col));
                });
            });
            ui.add_space(8.0);

            ui.horizontal(|ui| {
                if segment(ui, "Offline", !self.cfg.use_ms || self.cfg.ms.is_none()) {
                    self.cfg.use_ms = false;
                }
                if segment(ui, "Microsoft", self.cfg.use_ms && self.cfg.ms.is_some()) {
                    if self.cfg.ms.is_some() {
                        self.cfg.use_ms = true;
                    } else {
                        self.begin_ms_login();
                    }
                }
            });
            ui.add_space(10.0);

            if self.cfg.use_ms && self.cfg.ms.is_some() {
                let ms = self.cfg.ms.clone().unwrap();
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(38.0, 38.0), Sense::hover());
                    {
                        let p = ui.painter();
                        p.circle_filled(r.center(), 19.0, C_ACCENT_SOFT);
                        p.circle_stroke(r.center(), 19.0, Stroke::new(1.0, C_ACCENT_EDGE));
                        let initial = ms.name.chars().next().unwrap_or('?').to_uppercase().to_string();
                        p.text(r.center(), Align2::CENTER_CENTER, initial, bold_font(16.0), C_ACCENT);
                    }
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&ms.name).font(bold_font(14.0)).color(C_TEXT));
                        ui.label(
                            RichText::new(format!("UUID {}", launch::dashed_uuid(&ms.uuid)))
                                .size(10.5)
                                .monospace()
                                .color(C_DIM),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ghost_button(ui, "Keluar").clicked() {
                            self.cfg.ms = None;
                            self.cfg.use_ms = false;
                        }
                    });
                });
            } else {
                let name = self.cfg.username.clone();
                let trimmed = name.trim();
                let valid = valid_username(trimmed);
                let show_err = !trimmed.is_empty() && !valid;
                let field = egui::Frame::new()
                    .fill(C_INPUT)
                    .stroke(Stroke::new(1.0, if show_err { C_ERR } else { C_BORDER }))
                    .corner_radius(10)
                    .inner_margin(Margin::symmetric(12, 8));
                field.show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let te = egui::TextEdit::singleline(&mut self.cfg.username)
                            .frame(false)
                            .hint_text(RichText::new("Nama pemain").color(C_DIM))
                            .desired_width(f32::INFINITY)
                            .char_limit(16)
                            .text_color(C_TEXT)
                            .font(ui_font(14.0));
                        ui.add(te);
                    });
                });
                ui.add_space(6.0);
                let hint = if show_err {
                    format!(
                        "Username tidak valid ({} karakter). Pakai huruf, angka, atau underscore.",
                        name.chars().count()
                    )
                } else {
                    "1-16 karakter: huruf, angka, underscore. Mode offline: skin default, tidak bisa join server online-mode.".to_string()
                };
                ui.add(
                    Label::new(
                        RichText::new(hint)
                            .size(11.0)
                            .color(if show_err { C_ERR } else { C_DIM }),
                    )
                    .wrap(),
                );
            }
        });
    }

    fn memory_card(&mut self, ui: &mut egui::Ui) {
        card().show(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
                paint_chip_icon(ui.painter(), r.center(), C_ACCENT);
                ui.label(RichText::new("Alokasi RAM").font(bold_font(15.0)).color(C_TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{:.1} GB", self.cfg.ram_mb as f32 / 1024.0))
                            .size(11.0)
                            .color(C_MUTED),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("{} MB", self.cfg.ram_mb))
                            .font(bold_font(15.0))
                            .color(C_ACCENT),
                    );
                });
            });
            ui.add_space(2.0);
            ram_slider(ui, &mut self.cfg.ram_mb);
            ui.horizontal(|ui| {
                ui.label(RichText::new("512 MB").size(10.5).color(C_DIM));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new("16 GB").size(10.5).color(C_DIM));
                });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Cepat").size(11.0).color(C_DIM));
                ui.add_space(2.0);
                for gb in [1u32, 2, 4, 6, 8, 12] {
                    let mb = gb * 1024;
                    if preset_chip(ui, &format!("{gb} GB"), self.cfg.ram_mb == mb) {
                        self.cfg.ram_mb = mb;
                    }
                }
            });
        });
    }

    fn play_area(&mut self, ui: &mut egui::Ui) {
        let ms_mode = self.cfg.use_ms && self.cfg.ms.is_some();
        let acct_ok = if ms_mode {
            true
        } else {
            valid_username(self.cfg.username.trim())
        };
        let can_play = self.job == Job::Idle
            && !self.mods_busy
            && self.selected_entry().is_some()
            && acct_ok;

        if play_button(ui, self.job, can_play) {
            self.start_launch();
        }
        ui.add_space(8.0);

        if let Some((label, frac)) = self.progress.clone() {
            progress_row(ui, &label, frac);
        } else {
            status_row(ui, &self.status, self.job, self.error_banner.is_some());
        }

        if let Some(err) = self.error_banner.clone() {
            ui.add_space(6.0);
            egui::Frame::new()
                .fill(C_ERR_SOFT)
                .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(248, 113, 113, 70)))
                .corner_radius(10)
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                        paint_warn(ui.painter(), r.center(), C_ERR);
                        ui.add(
                            Label::new(RichText::new(&err).size(12.0).color(C_ERR)).wrap(),
                        );
                    });
                });
        }

        if let Some(ver) = self.update_ready.clone() {
            ui.add_space(6.0);
            let can_restart = self.job == Job::Idle;
            let mut restart = false;
            egui::Frame::new()
                .fill(C_ACCENT_SOFT)
                .stroke(Stroke::new(1.0, C_ACCENT_EDGE))
                .corner_radius(10)
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("Update v{ver} siap — restart untuk memakai."))
                                .size(12.0)
                                .color(C_ACCENT),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if accent_small_button(ui, "Restart sekarang", can_restart) {
                                restart = true;
                            }
                        });
                    });
                });
            if restart {
                match update::restart() {
                    Ok(()) => std::process::exit(0),
                    Err(e) => {
                        self.push_log(format!("ERROR: {e}"));
                        self.error_banner = Some(e);
                    }
                }
            }
        }
    }

    fn show_log_window(&mut self, ctx: &egui::Context) {
        if !self.logs_open {
            return;
        }
        let mut open = true;
        let mut clear = false;
        let mut copy = false;
        egui::Window::new(RichText::new("Log").font(bold_font(15.0)).color(C_TEXT))
            .open(&mut open)
            .default_size([640.0, 320.0])
            .min_size([440.0, 200.0])
            .collapsible(false)
            .frame(
                egui::Frame::new()
                    .fill(C_CARD)
                    .stroke(Stroke::new(1.0, C_BORDER_HI))
                    .corner_radius(14)
                    .inner_margin(Margin::same(14)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{} baris", self.logs.len()))
                            .size(11.0)
                            .color(C_DIM),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ghost_button(ui, "Bersihkan").clicked() {
                            clear = true;
                        }
                        if ghost_button(ui, "Salin").clicked() {
                            copy = true;
                        }
                    });
                });
                ui.add_space(4.0);
                egui::Frame::new()
                    .fill(C_INPUT)
                    .stroke(Stroke::new(1.0, C_BORDER))
                    .corner_radius(10)
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("log")
                            .max_height(230.0)
                            .auto_shrink([false, false])
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                if self.logs.is_empty() {
                                    ui.label(
                                        RichText::new("Belum ada log.").size(11.5).color(C_DIM),
                                    );
                                }
                                for line in &self.logs {
                                    let color = log_color(line);
                                    ui.add(
                                        Label::new(
                                            RichText::new(line).size(11.0).monospace().color(color),
                                        )
                                        .wrap(),
                                    );
                                }
                            });
                    });
            });
        if clear {
            self.logs.clear();
        }
        if copy {
            let all = self.logs.iter().cloned().collect::<Vec<_>>().join("\n");
            ctx.copy_text(all);
        }
        if !open {
            self.logs_open = false;
        }
    }

    fn show_mods_window(&mut self, ctx: &egui::Context) {
        if !self.mods_open {
            return;
        }
        let target = self.mod_target();
        let cur_key = target.as_ref().map(|(k, _)| k.clone());
        if let Some(key) = &cur_key {
            if self.mods_results_key.as_deref() != Some(key.as_str())
                && self.mods_searching.as_deref() != Some(key.as_str())
            {
                self.request_mod_search();
            }
        }

        let extras: Vec<String> = cur_key
            .as_ref()
            .and_then(|k| self.cfg.mods.get(k))
            .cloned()
            .unwrap_or_default();
        let builtin: &[&str] = target
            .as_ref()
            .map(|(_, e)| mods::default_mods(e.loader))
            .unwrap_or(&[]);
        let desired = target
            .as_ref()
            .map(|(_, e)| mods::wanted_list(e.loader, &extras))
            .unwrap_or_default();
        let results = self.mods_results.clone();
        let results_key = self.mods_results_key.clone();
        let searching = self.mods_searching.clone();
        let search_err = self.mods_search_err.clone();
        let busy = self.mods_busy;
        let searching_cur = cur_key.is_some() && searching == cur_key;
        let results_ready = cur_key.is_some() && results_key == cur_key;
        let mut query = self.mods_query.clone();

        let mut open = true;
        let mut do_search = false;
        let mut do_sync = false;
        let mut install: Option<String> = None;
        let mut remove: Option<String> = None;
        egui::Window::new(RichText::new("Mods").font(bold_font(15.0)).color(C_TEXT))
            .open(&mut open)
            .default_size([540.0, 470.0])
            .max_width(680.0)
            .max_height(580.0)
            .min_size([460.0, 380.0])
            .collapsible(false)
            .frame(
                egui::Frame::new()
                    .fill(C_CARD)
                    .stroke(Stroke::new(1.0, C_BORDER_HI))
                    .corner_radius(14)
                    .inner_margin(Margin::same(16)),
            )
            .show(ctx, |ui| {
                let Some((_, entry)) = &target else {
                    ui.add_space(6.0);
                    ui.add(
                        Label::new(
                            RichText::new(
                                "Mod hanya tersedia untuk Fabric dan Forge. Pilih tab Fabric/Forge lalu pilih versi Minecraft dulu.",
                            )
                            .size(12.5)
                            .color(C_MUTED),
                        )
                        .wrap(),
                    );
                    return;
                };
                ui.label(
                    RichText::new(format!(
                        "Target: {} · Minecraft {}",
                        entry.loader.label(),
                        entry.mc
                    ))
                    .size(12.0)
                    .color(C_TEXT_SOFT),
                );
                ui.add(
                    Label::new(
                        RichText::new(
                            "Daftar mod disimpan di config dan disinkronkan otomatis ke folder game saat PLAY — mod bawaan ikut di semua PC.",
                        )
                        .size(10.5)
                        .color(C_DIM),
                    )
                    .wrap(),
                );

                ui.add_space(8.0);
                egui::Frame::new()
                    .fill(C_INPUT)
                    .stroke(Stroke::new(1.0, C_BORDER))
                    .corner_radius(10)
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let te_w = (ui.available_width() - 62.0).max(120.0);
                            let te = egui::TextEdit::singleline(&mut query)
                                .frame(false)
                                .hint_text(RichText::new("Cari mod (zombie, anti lag, ...)").color(C_DIM))
                                .desired_width(te_w)
                                .text_color(C_TEXT)
                                .font(ui_font(13.0));
                            let resp = ui.add(te);
                            if resp.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            {
                                do_search = true;
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Cari")
                                            .font(bold_font(11.5))
                                            .color(C_ACCENT),
                                    )
                                    .fill(C_ACCENT_SOFT)
                                    .stroke(Stroke::new(1.0, C_ACCENT_EDGE))
                                    .corner_radius(8)
                                    .min_size(vec2(52.0, 26.0)),
                                )
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                do_search = true;
                            }
                        });
                    });

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Mod tersinkron")
                            .font(bold_font(13.0))
                            .color(C_TEXT),
                    );
                    ui.label(
                        RichText::new(format!("{} mod", desired.len()))
                            .size(11.0)
                            .color(C_DIM),
                    );
                    if busy {
                        ui.add(egui::Spinner::new().size(11.0));
                    }
                });
                egui::Frame::new()
                    .fill(C_INPUT)
                    .stroke(Stroke::new(1.0, C_BORDER))
                    .corner_radius(10)
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        if desired.is_empty() {
                            ui.label(
                                RichText::new("Belum ada mod.").size(11.5).color(C_DIM),
                            );
                        }
                        for slug in &desired {
                            let is_builtin = builtin.contains(&slug.as_str());
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(slug)
                                        .size(11.5)
                                        .monospace()
                                        .color(C_TEXT_SOFT),
                                );
                                if is_builtin {
                                    ui.label(
                                        RichText::new("bawaan").size(10.0).color(C_AMBER),
                                    );
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if !is_builtin
                                            && !busy
                                            && ghost_button(ui, "Hapus").clicked()
                                        {
                                            remove = Some(slug.clone());
                                        }
                                    },
                                );
                            });
                        }
                    });

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Cari di Modrinth")
                            .font(bold_font(13.0))
                            .color(C_TEXT),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !busy && ghost_button(ui, "Sinkronkan").clicked() {
                            do_sync = true;
                        }
                    });
                });
                if searching_cur {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(12.0));
                        ui.label(
                            RichText::new("Mencari mod...").size(12.0).color(C_MUTED),
                        );
                    });
                } else if let Some(err) = &search_err {
                    ui.add(
                        Label::new(
                            RichText::new(format!("Gagal mencari mod: {err}"))
                                .size(11.5)
                                .color(C_ERR),
                        )
                        .wrap(),
                    );
                } else if results_ready {
                    if results.is_empty() {
                        ui.label(
                            RichText::new("Tidak ada mod yang cocok untuk target ini.")
                                .size(12.0)
                                .color(C_MUTED),
                        );
                    } else {
                        egui::ScrollArea::vertical()
                            .id_salt("mods_results")
                            .max_height(150.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                for hit in &results {
                                    egui::Frame::new()
                                        .fill(C_CARD_HI)
                                        .stroke(Stroke::new(1.0, C_BORDER))
                                        .corner_radius(10)
                                        .inner_margin(Margin::symmetric(10, 7))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                let text_w =
                                                    (ui.available_width() - 82.0).max(140.0);
                                                ui.allocate_ui_with_layout(
                                                    vec2(text_w, 0.0),
                                                    egui::Layout::top_down(egui::Align::LEFT),
                                                    |ui| {
                                                        ui.label(
                                                            RichText::new(&hit.title)
                                                                .font(bold_font(12.5))
                                                                .color(C_TEXT),
                                                        );
                                                        ui.add(
                                                            Label::new(
                                                                RichText::new(&hit.description)
                                                                    .size(11.0)
                                                                    .color(C_MUTED),
                                                            )
                                                            .wrap(),
                                                        );
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "{} unduhan · {}",
                                                                fmt_downloads(hit.downloads),
                                                                hit.slug
                                                            ))
                                                            .size(10.0)
                                                            .color(C_DIM),
                                                        );
                                                    },
                                                );
                                                let installed =
                                                    desired.iter().any(|s| s == &hit.slug);
                                                if installed {
                                                    ui.label(
                                                        RichText::new("Terpasang")
                                                            .size(10.5)
                                                            .color(C_ACCENT),
                                                    );
                                                } else if accent_small_button(ui, "Pasang", !busy) {
                                                    install = Some(hit.slug.clone());
                                                }
                                            });
                                        });
                                    ui.add_space(5.0);
                                }
                            });
                    }
                }
            });
        self.mods_query = query;
        if !open {
            self.mods_open = false;
        }
        if do_search {
            self.request_mod_search();
        }
        if do_sync {
            self.start_mods_sync();
        }
        if let Some(slug) = install {
            if let Some(key) = &cur_key {
                let list = self.cfg.mods.entry(key.clone()).or_default();
                if !list.iter().any(|s| s == &slug) {
                    list.push(slug);
                }
                self.start_mods_sync();
            }
        }
        if let Some(slug) = remove {
            if let Some(key) = &cur_key {
                if let Some(list) = self.cfg.mods.get_mut(key) {
                    list.retain(|s| s != &slug);
                }
                self.start_mods_sync();
            }
        }
    }

    fn show_ms_dialog(&mut self, ctx: &egui::Context) {
        if self.ms_dialog.is_none() {
            return;
        }
        let mut close = false;
        let mut retry = false;
        let mut open_url: Option<String> = None;
        let mut copy_code: Option<String> = None;
        if let Some(d) = &mut self.ms_dialog {
            egui::Window::new(RichText::new("Login Microsoft").font(bold_font(16.0)).color(C_TEXT))
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
                .frame(
                    egui::Frame::new()
                        .fill(C_CARD)
                        .stroke(Stroke::new(1.0, C_BORDER_HI))
                        .corner_radius(18)
                        .inner_margin(Margin::same(22))
                        .shadow(egui::Shadow {
                            offset: [0, 14],
                            blur: 36,
                            spread: 0,
                            color: Color32::from_black_alpha(150),
                        }),
                )
                .show(ctx, |ui| {
                    ui.set_min_width(400.0);
                    match &d.stage {
                        DialogStage::Starting => {
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new().size(16.0));
                                ui.label(
                                    RichText::new("Meminta kode login dari Microsoft...")
                                        .size(13.0)
                                        .color(C_TEXT_SOFT),
                                );
                            });
                            ui.add_space(4.0);
                        }
                        DialogStage::Code { user_code, uri } => {
                            ui.label(
                                RichText::new("1. Buka halaman berikut di browser, lalu masuk dengan akun Microsoft.")
                                    .size(12.5)
                                    .color(C_MUTED),
                            );
                            ui.add_space(6.0);
                            egui::Frame::new()
                                .fill(C_INPUT)
                                .stroke(Stroke::new(1.0, C_BORDER))
                                .corner_radius(10)
                                .inner_margin(Margin::symmetric(12, 7))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(uri.as_str()).size(12.0).color(C_TEXT_SOFT));
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if ghost_button(ui, "Buka").clicked() {
                                                open_url = Some(uri.clone());
                                            }
                                        });
                                    });
                                });
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new("2. Masukkan kode ini:")
                                    .size(12.5)
                                    .color(C_MUTED),
                            );
                            ui.add_space(6.0);
                            let spaced = user_code
                                .chars()
                                .map(|c| c.to_string())
                                .collect::<Vec<_>>()
                                .join(" ");
                            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 62.0), Sense::hover());
                            let p = ui.painter();
                            p.rect_filled(r, CornerRadius::same(12), C_INPUT);
                            p.rect_stroke(r, CornerRadius::same(12), Stroke::new(1.0, C_ACCENT_EDGE), StrokeKind::Inside);
                            let galley = p.layout_no_wrap(spaced, FontId::new(30.0, FontFamily::Monospace), C_ACCENT);
                            let gs = galley.size();
                            p.galley(pos2(r.center().x - gs.x / 2.0, r.center().y - gs.y / 2.0), galley, C_ACCENT);
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                if accent_button(ui, "Salin kode", true) {
                                    copy_code = Some(user_code.clone());
                                }
                                if ghost_button_padded(ui, "Buka browser").clicked() {
                                    open_url = Some(uri.clone());
                                }
                            });
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                paint_spinner(
                                    ui.painter(),
                                    ui.cursor().min + vec2(8.0, 9.0),
                                    7.0,
                                    2.0,
                                    C_ACCENT,
                                    ui.input(|i| i.time),
                                );
                                ui.add_space(18.0);
                                ui.label(
                                    RichText::new("Menunggu login selesai di browser...")
                                        .size(12.0)
                                        .color(C_MUTED),
                                );
                            });
                        }
                        DialogStage::Error(e) => {
                            egui::Frame::new()
                                .fill(C_ERR_SOFT)
                                .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(248, 113, 113, 70)))
                                .corner_radius(10)
                                .inner_margin(Margin::symmetric(12, 10))
                                .show(ui, |ui| {
                                    ui.add(Label::new(RichText::new(e.as_str()).size(12.5).color(C_ERR)).wrap());
                                });
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                if accent_button(ui, "Coba lagi", true) {
                                    retry = true;
                                }
                            });
                        }
                    }
                    ui.add_space(14.0);
                    ui.separator();
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ghost_button_padded(ui, "Tutup").clicked() {
                                close = true;
                            }
                        });
                    });
                });
        }
        if let Some(url) = open_url {
            open_browser(&url);
        }
        if let Some(code) = copy_code {
            ctx.copy_text(code);
        }
        if retry {
            if let Some(d) = self.ms_dialog.take() {
                d.cancel.store(true, Ordering::Relaxed);
            }
            self.begin_ms_login();
        } else if close {
            if let Some(d) = self.ms_dialog.take() {
                d.cancel.store(true, Ordering::Relaxed);
            }
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_messages();
        if self.job != Job::Idle
            || self.mods_busy
            || self.mods_searching.is_some()
            || self.ms_dialog.is_some()
            || self.refreshing
            || self.catalog_fetch.is_some()
            || self.update_busy
        {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if self.cfg != self.last_saved {
            if let Err(e) = config::save_config(&self.paths, &self.cfg) {
                self.push_log(format!("Gagal menyimpan config: {e}"));
            }
            self.last_saved = self.cfg.clone();
        }

        egui::SidePanel::left("sidebar")
            .exact_width(286.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(C_SIDEBAR)
                    .inner_margin(Margin { left: 18, right: 18, top: 18, bottom: 16 }),
            )
            .show(ctx, |ui| {
                ui.style_mut().spacing.item_spacing.y = 6.0;
                self.show_sidebar(ui);
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(C_BG)
                    .inner_margin(Margin::symmetric(22, 18)),
            )
            .show(ctx, |ui| self.show_main(ui));

        self.show_ms_dialog(ctx);
        self.show_log_window(ctx);
        self.show_mods_window(ctx);
    }
}

// ---------------------------------------------------------------------------
// Helper UI
// ---------------------------------------------------------------------------

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let dir = std::path::Path::new("C:\\Windows\\Fonts");
    let mut has_ui = false;
    if let Ok(bytes) = std::fs::read(dir.join("segoeui.ttf")) {
        fonts
            .font_data
            .insert("ui".into(), Arc::new(egui::FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "ui".into());
        has_ui = true;
    }
    if let Ok(bytes) = std::fs::read(dir.join("segoeuib.ttf")) {
        fonts
            .font_data
            .insert("ui_bold".into(), Arc::new(egui::FontData::from_owned(bytes)));
        let mut fam = vec!["ui_bold".to_string()];
        if has_ui {
            fam.push("ui".to_string());
        }
        fonts.families.insert(bold_family(), fam);
    } else if has_ui {
        fonts.families.insert(bold_family(), vec!["ui".into()]);
    }
    if let Ok(bytes) = std::fs::read(dir.join("consola.ttf")) {
        fonts
            .font_data
            .insert("mono".into(), Arc::new(egui::FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, "mono".into());
    }
    ctx.set_fonts(fonts);
}

fn configure_style(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.override_text_color = Some(C_TEXT);
    v.panel_fill = C_BG;
    v.window_fill = C_CARD;
    v.extreme_bg_color = C_INPUT;
    v.faint_bg_color = C_CARD;
    v.code_bg_color = C_INPUT;
    v.window_stroke = Stroke::new(1.0, C_BORDER_HI);
    v.selection.bg_fill = Color32::from_rgb(40, 120, 82);
    v.selection.stroke = Stroke::new(1.0_f32, Color32::from_rgb(232, 246, 237));
    v.widgets.noninteractive.bg_fill = C_CARD;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, C_BORDER);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, C_TEXT);
    v.widgets.inactive.bg_fill = C_CARD_HI;
    v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, C_BORDER);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, C_TEXT_SOFT);
    v.widgets.hovered.bg_fill = Color32::from_rgb(30, 41, 58);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(26, 35, 50);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, C_BORDER_HI);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, C_TEXT);
    v.widgets.active.bg_fill = Color32::from_rgb(38, 52, 72);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(34, 46, 64);
    v.widgets.active.bg_stroke = Stroke::new(1.0, C_ACCENT_EDGE);
    v.widgets.active.fg_stroke = Stroke::new(1.0, C_TEXT);
    v.widgets.open.bg_fill = C_CARD_HI;
    ctx.set_visuals(v);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = vec2(8.0, 6.0);
    style.spacing.button_padding = vec2(11.0, 5.0);
    style.spacing.window_margin = Margin::same(20);
    style.spacing.scroll.bar_width = 6.0;
    style.spacing.scroll.floating = true;
    style.text_styles.insert(egui::TextStyle::Body, ui_font(13.5));
    style.text_styles.insert(egui::TextStyle::Button, ui_font(13.0));
    style.text_styles.insert(egui::TextStyle::Small, ui_font(11.0));
    style.text_styles.insert(egui::TextStyle::Heading, bold_font(19.0));
    style.text_styles.insert(egui::TextStyle::Monospace, mono_font(11.5));
    ctx.set_style(style);
}

fn card() -> egui::Frame {
    egui::Frame::new()
        .fill(C_CARD)
        .stroke(Stroke::new(1.0, C_BORDER))
        .corner_radius(16)
        .inner_margin(Margin::symmetric(16, 10))
}

fn valid_username(name: &str) -> bool {
    let len = name.len();
    (1..=16).contains(&len) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn format_date(iso: Option<&str>) -> Option<String> {
    let s = iso?;
    let d = s.get(0..10)?;
    if d.len() == 10 && d.as_bytes()[4] == b'-' && d.as_bytes()[7] == b'-' {
        Some(format!("Rilis {}", d))
    } else {
        None
    }
}

fn truncate_mid(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    let keep = max_chars.saturating_sub(1);
    let head = keep / 2 + keep % 2;
    let tail = keep / 2;
    let chars: Vec<char> = s.chars().collect();
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(chars[count - tail..].iter());
    out
}

fn log_color(line: &str) -> Color32 {
    if line.contains("ERROR") || line.contains("Exception") || line.contains("Caused by") || line.starts_with("ERROR:") {
        Color32::from_rgb(238, 138, 138)
    } else if line.contains("WARN") {
        Color32::from_rgb(224, 188, 120)
    } else if line.contains("/INFO") || line.starts_with("=== ") || line.starts_with("Game ") {
        Color32::from_rgb(158, 178, 200)
    } else {
        Color32::from_rgb(122, 138, 160)
    }
}

fn open_browser(url: &str) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

fn open_folder(path: &std::path::Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer").arg(path).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

fn spawn_manifest_refresh(tx: Sender<Msg>, root: std::path::PathBuf) {
    std::thread::spawn(move || {
        let res = mojang::fetch_manifest(&root);
        let _ = tx.send(Msg::Manifest(res));
    });
}

// ---------------------------------------------------------------------------
// Widget & gambar kustom
// ---------------------------------------------------------------------------

fn loader_tab(ui: &mut egui::Ui, text: &str, selected: bool, width: f32) -> bool {
    let (fill, stroke, color) = if selected {
        (C_ACCENT_SOFT, Stroke::new(1.0, C_ACCENT_EDGE), C_ACCENT)
    } else {
        (Color32::TRANSPARENT, Stroke::new(1.0, C_BORDER), C_MUTED)
    };
    ui.add_sized(
        [width, 27.0],
        egui::Button::new(RichText::new(text).font(bold_font(11.0)).color(color))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(8)
            .wrap_mode(egui::TextWrapMode::Extend),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
    .clicked()
}

fn pill(ui: &mut egui::Ui, text: &str, selected: bool) -> bool {
    let (fill, stroke, color) = if selected {
        (C_ACCENT_SOFT, Stroke::new(1.0, C_ACCENT_EDGE), C_ACCENT)
    } else {
        (Color32::TRANSPARENT, Stroke::new(1.0, C_BORDER), C_MUTED)
    };
    ui.add(
        egui::Button::new(RichText::new(text).size(12.0).color(color))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(8)
            .min_size(vec2(0.0, 26.0)),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
    .clicked()
}

fn segment(ui: &mut egui::Ui, text: &str, selected: bool) -> bool {
    let (fill, stroke, color) = if selected {
        (C_ACCENT_SOFT, Stroke::new(1.0, C_ACCENT_EDGE), C_ACCENT)
    } else {
        (Color32::TRANSPARENT, Stroke::new(1.0, C_BORDER), C_MUTED)
    };
    ui.add(
        egui::Button::new(RichText::new(text).font(bold_font(12.0)).color(color))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(9)
            .min_size(vec2(84.0, 28.0)),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
    .clicked()
}

fn preset_chip(ui: &mut egui::Ui, text: &str, selected: bool) -> bool {
    let (fill, stroke, color) = if selected {
        (C_ACCENT_SOFT, Stroke::new(1.0, C_ACCENT_EDGE), C_ACCENT)
    } else {
        (Color32::TRANSPARENT, Stroke::new(1.0, C_BORDER), C_MUTED)
    };
    ui.add(
        egui::Button::new(RichText::new(text).size(11.5).color(color))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(8)
            .min_size(vec2(0.0, 25.0)),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
    .clicked()
}

fn ghost_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).size(11.0).color(C_MUTED))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0, C_BORDER))
            .corner_radius(8)
            .min_size(vec2(0.0, 24.0)),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

fn ghost_button_padded(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).size(12.5).color(C_TEXT_SOFT))
            .fill(C_CARD_HI)
            .stroke(Stroke::new(1.0, C_BORDER))
            .corner_radius(10)
            .min_size(vec2(0.0, 34.0)),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

fn accent_small_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> bool {
    let b = egui::Button::new(
        RichText::new(text)
            .font(bold_font(11.5))
            .color(if enabled { Color32::from_rgb(7, 26, 16) } else { C_DIM }),
    )
    .fill(if enabled { C_BTN } else { C_DISABLED })
    .stroke(Stroke::NONE)
    .corner_radius(8)
    .min_size(vec2(66.0, 26.0));
    ui.add_enabled(enabled, b)
        .on_hover_cursor(CursorIcon::PointingHand)
        .clicked()
}

fn fmt_downloads(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1} jt", n as f64 / 1_000_000.0).replace('.', ",")
    } else if n >= 1_000 {
        format!("{:.0} rb", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

fn accent_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> bool {
    let b = egui::Button::new(
        RichText::new(text)
            .font(bold_font(12.5))
            .color(if enabled { Color32::from_rgb(7, 26, 16) } else { C_DIM }),
    )
    .fill(if enabled { C_BTN } else { C_DISABLED })
    .stroke(Stroke::NONE)
    .corner_radius(10)
    .min_size(vec2(0.0, 34.0));
    ui.add_enabled(enabled, b)
        .on_hover_cursor(CursorIcon::PointingHand)
        .clicked()
}

fn version_row(ui: &mut egui::Ui, v: &Entry, selected: bool) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 46.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, CornerRadius::same(10), C_ACCENT_SOFT);
        p.rect_stroke(
            rect,
            CornerRadius::same(10),
            Stroke::new(1.0, C_ACCENT_EDGE),
            StrokeKind::Inside,
        );
        let bar = Rect::from_min_max(
            pos2(rect.left() + 4.0, rect.top() + 11.0),
            pos2(rect.left() + 7.0, rect.bottom() - 11.0),
        );
        p.rect_filled(bar, CornerRadius::same(2), C_ACCENT);
    } else if hovered {
        p.rect_filled(rect, CornerRadius::same(10), C_CARD_HI);
    }
    let x = rect.left() + 16.0;
    let id_color = if selected { C_ACCENT } else { C_TEXT_SOFT };
    p.text(
        pos2(x, rect.top() + 15.0),
        Align2::LEFT_CENTER,
        &v.mc,
        bold_font(13.0),
        id_color,
    );
    let date = format_date(v.release_time.as_deref()).unwrap_or_default();
    let (label, col) = if v.loader != LoaderKind::Vanilla {
        let col = match v.loader {
            LoaderKind::Fabric => C_ACCENT,
            LoaderKind::Forge => C_AMBER,
            LoaderKind::OptiFine => C_VIOLET,
            LoaderKind::Vanilla => C_MUTED,
        };
        (v.loader_label(), col)
    } else {
        match v.kind.as_str() {
            "release" => ("release".to_string(), C_ACCENT),
            "snapshot" => ("snapshot".to_string(), C_VIOLET),
            "old_beta" => ("beta".to_string(), C_AMBER),
            "old_alpha" => ("alpha".to_string(), C_AMBER),
            other => (other.to_string(), C_MUTED),
        }
    };
    let col = if selected { col } else { blend(col, C_DIM, 0.25) };
    let galley = p.layout_no_wrap(label, ui_font(10.5), col);
    let gs = galley.size();
    let right_x = rect.right() - 14.0 - gs.x;
    if !date.is_empty() {
        p.text(
            pos2(x, rect.top() + 32.0),
            Align2::LEFT_CENTER,
            date.trim_start_matches("Rilis "),
            ui_font(10.5),
            C_DIM,
        );
    }
    p.galley(
        pos2(right_x, rect.top() + 15.0 - gs.y / 2.0),
        galley,
        col,
    );
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

// ---------------------------------------------------------------------------
// Slider RAM kustom
// ---------------------------------------------------------------------------

const RAM_MIN: u32 = 512;
const RAM_MAX: u32 = 16384;
const RAM_STEP: u32 = 256;

fn ram_slider(ui: &mut egui::Ui, value: &mut u32) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click_and_drag());
    let track = Rect::from_min_max(
        pos2(rect.left() + 9.0, rect.center().y - 4.0),
        pos2(rect.right() - 9.0, rect.center().y + 4.0),
    );
    if resp.dragged() || resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let t = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0);
            let raw = RAM_MIN as f32 + t * (RAM_MAX - RAM_MIN) as f32;
            let snapped = (raw / RAM_STEP as f32).round() as u32 * RAM_STEP;
            *value = snapped.clamp(RAM_MIN, RAM_MAX);
        }
    }
    let v = (*value).clamp(RAM_MIN, RAM_MAX);
    let t = (v - RAM_MIN) as f32 / (RAM_MAX - RAM_MIN) as f32;
    let hover = resp.hovered() || resp.dragged();
    let p = ui.painter();
    let cr = CornerRadius::same(4);
    p.rect_filled(track, cr, C_INPUT);
    p.rect_stroke(track, cr, Stroke::new(1.0, C_BORDER), StrokeKind::Inside);
    let fill_w = track.width() * t;
    if fill_w > 0.5 {
        let fill = Rect::from_min_size(track.min, vec2(fill_w.max(4.0), track.height()));
        p.rect_filled(fill, cr, blend(C_BTN, C_ACCENT, 0.35));
    }
    let hx = track.left() + track.width() * t;
    let hc = pos2(hx, rect.center().y);
    let r = if resp.dragged() { 9.5 } else if hover { 9.0 } else { 8.0 };
    p.circle_filled(hc + vec2(0.0, 1.5), r + 1.5, Color32::from_rgba_unmultiplied(0, 0, 0, 90));
    p.circle_filled(hc, r, Color32::from_rgb(244, 250, 246));
    p.circle_filled(hc, r - 4.0, if hover { C_ACCENT } else { C_BTN });
    if hover {
        resp.on_hover_cursor(CursorIcon::ResizeHorizontal);
    }
}

// ---------------------------------------------------------------------------
// Tombol PLAY kustom
// ---------------------------------------------------------------------------

fn play_button(ui: &mut egui::Ui, job: Job, can_play: bool) -> bool {
    let w = ui.available_width();
    let sense = if can_play { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 52.0), sense);
    let resp = resp.on_hover_cursor(if can_play {
        CursorIcon::PointingHand
    } else {
        CursorIcon::Default
    });
    let hover = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("play_hover"), can_play && resp.hovered(), 0.12);
    let pressed = can_play && resp.is_pointer_button_down_on();
    let p = ui.painter();
    let cr = CornerRadius::same(14);

    let (fill, stroke, ink, label): (Color32, Stroke, Color32, &str) = match job {
        Job::Idle if can_play => {
            let base = blend(C_BTN, C_BTN_HI, hover);
            let f = if pressed { C_BTN_DOWN } else { base };
            (f, Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 30)), Color32::WHITE, "PLAY")
        }
        Job::Idle => (C_DISABLED, Stroke::new(1.0, C_BORDER), C_DIM, "PLAY"),
        Job::Preparing => (
            Color32::from_rgb(18, 36, 28),
            Stroke::new(1.0, C_ACCENT_EDGE),
            C_ACCENT,
            "MENYIAPKAN...",
        ),
        Job::Running => (
            Color32::from_rgb(18, 36, 28),
            Stroke::new(1.0, C_ACCENT_EDGE),
            C_ACCENT,
            "GAME BERJALAN",
        ),
    };

    if can_play && job == Job::Idle {
        let glow_a = (26.0 + 30.0 * hover) as u8;
        let glow = Rect::from_min_max(rect.min + vec2(4.0, 4.0), rect.max + vec2(-4.0, 7.0));
        p.rect_filled(glow, cr, Color32::from_rgba_unmultiplied(46, 200, 130, glow_a));
    }
    p.rect_filled(rect, cr, fill);
    if can_play && job == Job::Idle {
        let gloss = Rect::from_min_max(
            pos2(rect.left() + 1.0, rect.top() + 1.0),
            pos2(rect.right() - 1.0, rect.center().y - 2.0),
        );
        p.rect_filled(
            gloss,
            CornerRadius::same(13),
            Color32::from_rgba_unmultiplied(255, 255, 255, (10.0 + 8.0 * hover) as u8),
        );
    }
    p.rect_stroke(rect, cr, stroke, StrokeKind::Inside);

    let time = ui.input(|i| i.time);
    let font = bold_font(19.0);
    let galley = p.layout_no_wrap(label.to_string(), font, ink);
    let gs = galley.size();
    let icon_w = 16.0;
    let gap = 10.0;
    let group_w = icon_w + gap + gs.x;
    let start_x = rect.center().x - group_w / 2.0;
    let cy = rect.center().y;
    match job {
        Job::Idle => {
            let tip = pos2(start_x + 14.0, cy);
            let tri = vec![
                pos2(start_x + 1.0, cy - 9.0),
                pos2(start_x + 16.0, cy),
                pos2(start_x + 1.0, cy + 9.0),
            ];
            p.add(egui::Shape::convex_polygon(tri, ink, Stroke::NONE));
            let _ = tip;
            p.galley(
                pos2(start_x + icon_w + gap, cy - gs.y / 2.0),
                galley,
                ink,
            );
        }
        Job::Preparing => {
            paint_spinner(p, pos2(start_x + 8.0, cy), 8.0, 2.4, ink, time);
            p.galley(
                pos2(start_x + icon_w + gap, cy - gs.y / 2.0),
                galley,
                ink,
            );
        }
        Job::Running => {
            let pulse = 0.55 + 0.45 * ((time * 3.0).sin() * 0.5 + 0.5) as f32;
            p.circle_filled(
                pos2(start_x + 8.0, cy),
                8.0,
                Color32::from_rgba_unmultiplied(88, 227, 150, (60.0 * pulse) as u8),
            );
            p.circle_filled(
                pos2(start_x + 8.0, cy),
                4.5,
                Color32::from_rgba_unmultiplied(88, 227, 150, (255.0 * pulse) as u8),
            );
            p.galley(
                pos2(start_x + icon_w + gap, cy - gs.y / 2.0),
                galley,
                ink,
            );
        }
    }
    can_play && resp.clicked()
}

fn progress_row(ui: &mut egui::Ui, label: &str, frac: f32) {
    let frac = frac.clamp(0.0, 1.0);
    ui.horizontal(|ui| {
        ui.add(Label::new(RichText::new(label).size(12.0).color(C_TEXT_SOFT)).truncate());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(format!("{:.0}%", frac * 100.0))
                    .font(bold_font(12.0))
                    .color(C_ACCENT),
            );
        });
    });
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(4), C_INPUT);
    let fw = rect.width() * frac;
    if fw > 0.5 {
        let fill = Rect::from_min_size(rect.min, vec2(fw.max(6.0).min(rect.width()), rect.height()));
        p.rect_filled(fill, CornerRadius::same(4), C_ACCENT);
    }
}

fn status_row(ui: &mut egui::Ui, status: &str, job: Job, has_error: bool) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(16.0, 18.0), Sense::hover());
        let p = ui.painter();
        let dot = if job != Job::Idle {
            C_AMBER
        } else if has_error {
            C_ERR
        } else {
            C_ACCENT
        };
        p.circle_filled(pos2(r.center().x - 2.0, r.center().y), 6.0, Color32::from_rgba_unmultiplied(dot.r(), dot.g(), dot.b(), 36));
        p.circle_filled(pos2(r.center().x - 2.0, r.center().y), 3.0, dot);
        ui.add(Label::new(RichText::new(status).size(12.5).color(C_MUTED)).truncate());
    });
}

fn paint_spinner(
    p: &egui::Painter,
    c: Pos2,
    r: f32,
    width: f32,
    color: Color32,
    time: f64,
) {
    let start = (time * 3.2) as f32;
    let sweep = std::f32::consts::PI * 1.25;
    let mut pts = Vec::with_capacity(21);
    for i in 0..=20 {
        let a = start + sweep * (i as f32 / 20.0);
        pts.push(pos2(c.x + a.cos() * r, c.y + a.sin() * r));
    }
    p.add(egui::Shape::line(pts, Stroke::new(width, color)));
}

// ---------------------------------------------------------------------------
// Ikon vektor
// ---------------------------------------------------------------------------

fn paint_cube(p: &egui::Painter, c: Pos2, s: f32) {
    let w = s * 0.866;
    let top = vec![
        pos2(c.x, c.y - s),
        pos2(c.x + w, c.y - s * 0.5),
        pos2(c.x, c.y),
        pos2(c.x - w, c.y - s * 0.5),
    ];
    let left = vec![
        pos2(c.x - w, c.y - s * 0.5),
        pos2(c.x, c.y),
        pos2(c.x, c.y + s),
        pos2(c.x - w, c.y + s * 0.5),
    ];
    let right = vec![
        pos2(c.x + w, c.y - s * 0.5),
        pos2(c.x + w, c.y + s * 0.5),
        pos2(c.x, c.y + s),
        pos2(c.x, c.y),
    ];
    p.add(egui::Shape::convex_polygon(top, Color32::from_rgb(130, 238, 176), Stroke::NONE));
    p.add(egui::Shape::convex_polygon(left, Color32::from_rgb(48, 164, 106), Stroke::NONE));
    p.add(egui::Shape::convex_polygon(right, Color32::from_rgb(28, 112, 74), Stroke::NONE));
    // garis tepi tipis biar kubusnya terbaca
    let edge = Stroke::new((s * 0.05).max(1.0), Color32::from_rgba_unmultiplied(6, 22, 14, 110));
    p.line_segment([pos2(c.x, c.y - s), pos2(c.x, c.y + s)], edge);
    p.line_segment([pos2(c.x - w, c.y - s * 0.5), pos2(c.x, c.y)], edge);
    p.line_segment([pos2(c.x + w, c.y - s * 0.5), pos2(c.x, c.y)], edge);
    // kilau kecil di sisi kiri atas
    let hi = Stroke::new((s * 0.045).max(1.0), Color32::from_rgba_unmultiplied(255, 255, 255, 46));
    p.line_segment([pos2(c.x - w * 0.94, c.y - s * 0.46), pos2(c.x, c.y + 0.5)], hi);
}

fn paint_search(p: &egui::Painter, c: Pos2, col: Color32) {
    p.circle_stroke(pos2(c.x - 1.5, c.y - 1.5), 5.0, Stroke::new(1.6, col));
    p.line_segment(
        [pos2(c.x + 2.4, c.y + 2.4), pos2(c.x + 6.2, c.y + 6.2)],
        Stroke::new(1.8, col),
    );
}

fn paint_user(p: &egui::Painter, c: Pos2, r: f32, col: Color32) {
    p.circle_stroke(c, r, Stroke::new(1.5, col));
    p.circle_filled(pos2(c.x, c.y - r * 0.28), r * 0.3, col);
    let mut pts = Vec::new();
    let base = c + vec2(0.0, r * 0.72);
    let rr = r * 0.56;
    for i in 0..=12 {
        let a = std::f32::consts::PI + std::f32::consts::PI * (i as f32 / 12.0);
        pts.push(pos2(base.x + a.cos() * rr, base.y + a.sin() * rr));
    }
    p.add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
}

fn paint_chip_icon(p: &egui::Painter, c: Pos2, col: Color32) {
    let body = Rect::from_center_size(c, vec2(11.0, 11.0));
    p.rect_stroke(body, CornerRadius::same(2), Stroke::new(1.5, col), StrokeKind::Inside);
    p.rect_filled(Rect::from_center_size(c, vec2(3.5, 3.5)), CornerRadius::same(1), col);
    let st = Stroke::new(1.4, col);
    for d in [-4.0_f32, 0.0, 4.0] {
        p.line_segment([pos2(c.x + d, c.y - 8.2), pos2(c.x + d, c.y - 5.5)], st);
        p.line_segment([pos2(c.x + d, c.y + 5.5), pos2(c.x + d, c.y + 8.2)], st);
        p.line_segment([pos2(c.x - 8.2, c.y + d), pos2(c.x - 5.5, c.y + d)], st);
        p.line_segment([pos2(c.x + 5.5, c.y + d), pos2(c.x + 8.2, c.y + d)], st);
    }
}

fn paint_warn(p: &egui::Painter, c: Pos2, col: Color32) {
    let tri = vec![
        pos2(c.x, c.y - 7.0),
        pos2(c.x + 7.5, c.y + 6.0),
        pos2(c.x - 7.5, c.y + 6.0),
    ];
    let st = Stroke::new(1.4, col);
    p.add(egui::Shape::closed_line(tri, st));
    p.line_segment([pos2(c.x, c.y - 2.0), pos2(c.x, c.y + 2.0)], Stroke::new(1.6, col));
    p.circle_filled(pos2(c.x, c.y + 4.2), 0.9, col);
}

fn paint_chip(
    p: &egui::Painter,
    left_center: Pos2,
    text: &str,
    fg: Color32,
    bg: Color32,
) -> f32 {
    let galley = p.layout_no_wrap(text.to_string(), bold_font(10.5), fg);
    let gs = galley.size();
    let w = gs.x + 20.0;
    let h = 22.0;
    let rect = Rect::from_min_size(pos2(left_center.x, left_center.y - h / 2.0), vec2(w, h));
    p.rect_filled(rect, CornerRadius::same(7), bg);
    p.galley(
        pos2(rect.left() + 10.0, rect.center().y - gs.y / 2.0),
        galley,
        fg,
    );
    w
}

// ---------------------------------------------------------------------------
// Mode CLI (tanpa GUI)
// ---------------------------------------------------------------------------

/// Mode CLI tanpa GUI:
/// `mclight --launch <versi> [--loader vanilla|fabric|forge|optifine] [--loader-version <v>] [--user <nama>] [--ram <MB>] [--mod <slug>]...`.
fn run_cli(args: &[String]) -> Option<i32> {
    const USAGE: &str = "Pakai: mclight --launch <versi> [--loader vanilla|fabric|forge|optifine] [--loader-version <v>] [--user <nama>] [--ram <MB>] [--mod <slug>]...";
    if args.get(1).map(String::as_str) != Some("--launch") {
        return None;
    }
    let fail = |msg: String| {
        eprintln!("ERROR: {msg}");
        1
    };
    let Some(version_id) = args.get(2).cloned() else {
        return Some(fail(USAGE.into()));
    };
    let flag = |name: &str| -> Option<String> {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let paths = Paths::discover();
    let cfg = config::load_config(&paths);
    let mut manifest = mojang::read_cached_manifest(&paths.root);
    if manifest.is_none() {
        manifest = match mojang::fetch_manifest(&paths.root) {
            Ok(m) => Some(m),
            Err(e) => return Some(fail(format!("Gagal memuat daftar versi: {e}"))),
        };
    }
    let Some(base) = manifest.and_then(|m| m.versions.into_iter().find(|v| v.id == version_id)) else {
        return Some(fail(format!("Versi {version_id} tidak ada di manifest")));
    };
    let loader = LoaderKind::from_key(flag("--loader").as_deref().unwrap_or("vanilla"));
    let ver = match loader {
        LoaderKind::Vanilla => Entry::vanilla(&base),
        LoaderKind::Fabric => {
            let lv = match flag("--loader-version") {
                Some(v) => v,
                None => match loaders::latest_fabric_loader() {
                    Ok(v) => v,
                    Err(e) => return Some(fail(format!("Gagal mengambil versi loader Fabric: {e}"))),
                },
            };
            Entry {
                profile_id: format!("fabric-loader-{lv}-{}", base.id),
                mc: base.id.clone(),
                kind: base.kind.clone(),
                release_time: base.release_time.clone(),
                loader,
                loader_version: lv,
                optifine: None,
                url: base.url.clone(),
                sha1: base.sha1.clone(),
            }
        }
        LoaderKind::Forge => {
            let Some(lv) = flag("--loader-version") else {
                return Some(fail("Forge butuh --loader-version <versi forge, mis. 68.0.2>".into()));
            };
            Entry {
                profile_id: format!("{}-forge-{lv}", base.id),
                mc: base.id.clone(),
                kind: base.kind.clone(),
                release_time: base.release_time.clone(),
                loader,
                loader_version: lv,
                optifine: None,
                url: base.url.clone(),
                sha1: base.sha1.clone(),
            }
        }
        LoaderKind::OptiFine => {
            let Some(lv) = flag("--loader-version") else {
                return Some(fail("OptiFine butuh --loader-version <tipe_patch, mis. HD_U_K3>".into()));
            };
            let (ty, patch) = match lv.rsplit_once('_') {
                Some((t, p)) => (t.to_string(), p.to_string()),
                None => ("HD_U".to_string(), lv.clone()),
            };
            let full = format!("{ty}_{patch}");
            Entry {
                profile_id: format!("{}-OptiFine_{ty}_{patch}", base.id),
                mc: base.id.clone(),
                kind: base.kind.clone(),
                release_time: base.release_time.clone(),
                loader,
                loader_version: full.clone(),
                optifine: Some(loaders::OptiFineSpec {
                    filename: format!("OptiFine_{}_{ty}_{patch}.jar", base.id),
                    type_: ty,
                    patch,
                }),
                url: base.url.clone(),
                sha1: base.sha1.clone(),
            }
        }
    };
    let username = flag("--user").unwrap_or_else(|| cfg.username.clone());
    if !valid_username(&username) {
        return Some(fail("Username offline harus 1-16 karakter: huruf, angka, atau underscore.".into()));
    }
    let ram_mb = flag("--ram")
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(cfg.ram_mb)
        .clamp(512, 65536);
    let mut cli_mods: Vec<String> = Vec::new();
    for pair in args.windows(2) {
        if pair[0] == "--mod" {
            cli_mods.push(pair[1].clone());
        }
    }
    let mut extra_mods = cfg
        .mods
        .get(&mods::key_of(ver.loader, &ver.mc))
        .cloned()
        .unwrap_or_default();
    extra_mods.extend(cli_mods);
    println!("[status] Target: {} ({})", ver.profile_id, ver.loader_label());
    let req = launch::LaunchRequest {
        root: paths.root,
        game_dir: paths.game_dir,
        version: ver,
        account: launch::Account {
            name: username.clone(),
            uuid: launch::offline_uuid(&username),
            access_token: "0".to_string(),
            user_type: "legacy".to_string(),
            xuid: String::new(),
        },
        ram_mb,
        mods: extra_mods,
    };
    let last_pct = std::sync::atomic::AtomicU32::new(u32::MAX);
    let emit = |ev: Event| match ev {
        Event::Status(s) => println!("[status] {s}"),
        Event::Progress { label, done, total } => {
            let pct = if total > 0 { (done.min(total) * 100 / total) as u32 } else { 100 };
            if last_pct.swap(pct, Ordering::Relaxed) != pct {
                println!("[progress] {label}: {pct}% ({done}/{total})");
            }
        }
        Event::Log(l) => println!("[game] {l}"),
        Event::Started => println!("[status] Game berjalan."),
    };
    match launch::run(&req, &emit) {
        Ok(code) => {
            println!("[status] Game ditutup (exit code {code}).");
            Some(code)
        }
        Err(e) => Some(fail(e)),
    }
}

fn app_icon() -> egui::IconData {
    egui::IconData {
        rgba: include_bytes!("../assets/icon.rgba").to_vec(),
        width: 64,
        height: 64,
    }
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args
        .iter()
        .skip(1)
        .any(|a| a == "--version" || a == "-V")
    {
        println!("McLight {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if let Some(code) = run_cli(&args) {
        std::process::exit(code);
    }
    update::cleanup_old();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([960.0, 712.0])
            .with_min_inner_size([820.0, 660.0])
            .with_title("McLight")
            .with_icon(Arc::new(app_icon())),
        ..Default::default()
    };
    eframe::run_native(
        "McLight",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)) as Box<dyn eframe::App>)),
    )
}
