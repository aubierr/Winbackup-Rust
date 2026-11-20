//! Interface egui : légère (aucun thread en attente, rafraîchissement seulement pendant une opération).

use crate::config::{default_backup_root, Settings};
use crate::copy::Shared;
use crate::ops::{self, BackupRequest, Level, Options, Outcome, RestoreRequest, SourceStat};
use crate::paths::{self, SystemFolder};
use crate::profiles::{self, Profile};
use crate::style;
use crate::util::{format_duration, format_size};
use eframe::egui::{self, Color32, RichText};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MAX_LOG_LINES: usize = 3000;

enum Msg {
    FoundPart(Vec<ops::FoundBackup>),
    FoundDone,
    Log(Level, String),
    Stats(Vec<SourceStat>),
    Done(Box<Outcome>),
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Backup,
    Restore,
    Settings,
}

struct App {
    settings: Settings,
    tab: Tab,
    folders: Vec<SystemFolder>,
    profiles: Vec<Profile>,
    custom: Vec<PathBuf>,
    options: Options,
    dest: String,
    source: String,
    source_info: String,
    source_checked: String,
    found: Vec<ops::FoundBackup>,
    searching: bool,
    source_auto: bool,
    log_height: f32,
    restore_profiles: bool,
    log: Vec<(Level, String)>,
    stats: Vec<SourceStat>,
    shared: Arc<Shared>,
    rx: Receiver<Msg>,
    tx: Sender<Msg>,
    running: Option<&'static str>,
    started: Instant,
    speed_ref: (Instant, u64),
    speed: f64,
    last_outcome: Option<Outcome>,
    dark: bool,
    logo: Option<egui::TextureHandle>,
}

pub fn run() {
    let (settings, settings_warning) = Settings::load_checked();
    let fit = fit_to_screen();
    let mut viewport = egui::ViewportBuilder::default().with_inner_size(fit.size).with_min_inner_size(fit.min_size).with_title("WinBackup");
    if let Some(pos) = fit.pos {
        viewport = viewport.with_position(pos);
    }
    if let Some(icon) = load_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    let res = eframe::run_native(
        "WinBackup",
        options,
        Box::new(move |cc| {
            let mut app = App::new(cc, settings);
            app.log_height = fit.log_height;
            if let Some(w) = settings_warning {
                app.push_log(Level::Warn, w);
            }
            Ok(Box::new(app))
        }),
    );
    if let Err(e) = res {
        // Pas d'OpenGL (très vieux poste, pilote absent) : on propose le mode console
        rfd::MessageDialog::new()
            .set_title("WinBackup")
            .set_description(format!("Impossible d'ouvrir l'interface graphique ({e}).\n\nUtilisez le mode console : winbackup help"))
            .set_level(rfd::MessageLevel::Error)
            .show();
    }
}

/// Taille de la fenêtre au démarrage, en points (unités egui, mise à l'échelle Windows déjà déduite).
struct Fit {
    size: [f32; 2],
    min_size: [f32; 2],
    pos: Option<[f32; 2]>,
    log_height: f32,
}

const BASE_SIZE: [f32; 2] = [1020.0, 780.0];
const MIN_SIZE: [f32; 2] = [860.0, 600.0];
/// Au-delà, la mise en page ne montre rien de plus : elle ne ferait que s'étirer
const MAX_WIDTH: f32 = 1600.0;
/// Contenu de l'onglet le plus long + boutons + journal d'une dizaine de lignes : plus haut serait du vide
const MAX_HEIGHT: f32 = 960.0;

/// Fenêtre adaptée à l'écran : le plus d'information possible sans être en plein écran.
/// Zone utile = écran principal sans la barre des tâches.
fn fit_to_screen() -> Fit {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{GetDC, GetDeviceCaps, ReleaseDC, LOGPIXELSX};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWORKAREA};
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let ok = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut r as *mut _ as *mut _, 0) } != 0;
    let dpi = unsafe {
        let dc = GetDC(std::ptr::null_mut());
        let d = GetDeviceCaps(dc, LOGPIXELSX as i32);
        ReleaseDC(std::ptr::null_mut(), dc);
        d
    };
    let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
    if !ok || r.right <= r.left || r.bottom <= r.top {
        return Fit { size: BASE_SIZE, min_size: MIN_SIZE, pos: None, log_height: 100.0 };
    }
    let area = [(r.right - r.left) as f32 / scale, (r.bottom - r.top) as f32 / scale];
    fit_in(area, [r.left as f32 / scale, r.top as f32 / scale])
}

fn fit_in(area: [f32; 2], origin: [f32; 2]) -> Fit {
    // Marge pour la barre de titre et les bords (les tailles egui sont celles de l'intérieur de la fenêtre)
    const FRAME: [f32; 2] = [16.0, 40.0];
    let avail = [(area[0] - FRAME[0]).max(400.0), (area[1] - FRAME[1]).max(300.0)];
    let size = [
        (avail[0] * 0.92).clamp(BASE_SIZE[0].min(avail[0]), MAX_WIDTH.min(avail[0])),
        (avail[1] * 0.94).clamp(BASE_SIZE[1].min(avail[1]), MAX_HEIGHT.min(avail[1])),
    ];
    let min_size = [MIN_SIZE[0].min(size[0]), MIN_SIZE[1].min(size[1])];
    // Centrée dans la zone utile
    let pos = [origin[0] + (area[0] - size[0] - FRAME[0]) / 2.0, origin[1] + (area[1] - size[1] - FRAME[1]) / 2.0];
    // La hauteur gagnée profite pour moitié au journal (le reste aux listes du haut)
    let log_height = (100.0 + (size[1] - BASE_SIZE[1]) * 0.5).clamp(100.0, 420.0);
    Fit { size, min_size, pos: Some([pos[0].max(origin[0]), pos[1].max(origin[1])]), log_height }
}

fn load_icon() -> Option<egui::IconData> {
    // logo.ico contient une image PNG 256×256 : on la décode pour l'icône de fenêtre
    let ico = include_bytes!("../assets/logo.ico");
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    let mut best: Option<(usize, usize)> = None;
    for i in 0..count {
        let e = &ico[6 + i * 16..6 + (i + 1) * 16];
        let size = u32::from_le_bytes([e[8], e[9], e[10], e[11]]) as usize;
        let off = u32::from_le_bytes([e[12], e[13], e[14], e[15]]) as usize;
        if ico.get(off..off + 4) == Some(&[0x89, b'P', b'N', b'G']) && best.is_none_or(|(_, s)| size > s) {
            best = Some((off, size));
        }
    }
    let (off, size) = best?;
    let mut reader = png::Decoder::new(std::io::Cursor::new(&ico[off..off + size])).read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    buf.truncate(info.buffer_size());
    Some(egui::IconData { rgba: buf, width: info.width, height: info.height })
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, settings: Settings) -> Self {
        let dark = settings.dark();
        crate::style::install(&cc.egui_ctx, dark);
        let logo = load_icon().map(|i| {
            cc.egui_ctx.load_texture(
                "logo",
                egui::ColorImage::from_rgba_unmultiplied([i.width as usize, i.height as usize], &i.rgba),
                egui::TextureOptions::LINEAR,
            )
        });
        let (tx, rx) = channel();
        let options = Options { verify: settings.verify_after_copy, ..Options::default() };
        let default_dest = default_backup_root(&settings).display().to_string();
        let mut app = App {
            dest: default_dest.clone(),
            settings,
            tab: Tab::Backup,
            folders: paths::default_system_folders(),
            profiles: profiles::all_profiles(),
            custom: Vec::new(),
            options,
            source: default_dest.clone(),
            source_info: String::new(),
            source_checked: String::new(),
            found: Vec::new(),
            searching: false,
            source_auto: true,
            log_height: 100.0,
            restore_profiles: true,
            log: Vec::new(),
            stats: Vec::new(),
            shared: Arc::new(Shared::default()),
            rx,
            tx,
            running: None,
            started: Instant::now(),
            speed_ref: (Instant::now(), 0),
            speed: 0.0,
            last_outcome: None,
            dark,
            logo,
        };
        app.search_backups(&cc.egui_ctx);
        app.push_log(
            Level::Info,
            format!(
                "{} dossier(s) système détecté(s), {} profil(s) disponible(s)",
                app.folders.iter().filter(|f| f.available()).count(),
                app.profiles.iter().filter(|p| p.available()).count()
            ),
        );
        app
    }

    fn push_log(&mut self, l: Level, m: String) {
        self.log.push((l, m));
        if self.log.len() > MAX_LOG_LINES {
            self.log.drain(..500);
        }
    }

    fn busy(&self) -> bool {
        self.running.is_some()
    }

    fn selected_sources(&self) -> Vec<(String, PathBuf, bool)> {
        let mut v: Vec<(String, PathBuf, bool)> =
            self.folders.iter().filter(|f| f.selected && f.available()).map(|f| (f.display.clone(), f.path.clone(), false)).collect();
        v.extend(self.custom.iter().map(|p| (p.display().to_string(), p.clone(), false)));
        v.extend(self.profiles.iter().filter(|p| p.selected && p.available()).map(|p| (p.display.to_string(), p.path.clone(), true)));
        v
    }

    fn begin(&mut self, what: &'static str) {
        self.running = Some(what);
        self.started = Instant::now();
        self.speed_ref = (Instant::now(), 0);
        self.speed = 0.0;
        self.shared.cancel.store(false, Relaxed);
        self.shared.reset();
        self.last_outcome = None;
    }

    fn start_analyze(&mut self, ctx: &egui::Context) {
        let sources = self.selected_sources();
        if sources.is_empty() {
            self.push_log(Level::Warn, "Aucun dossier sélectionné".into());
            return;
        }
        self.begin("Analyse");
        self.push_log(Level::Info, "Analyse des tailles…".into());
        let (tx, ctx, shared) = (self.tx.clone(), ctx.clone(), self.shared.clone());
        std::thread::spawn(move || {
            let stats = ops::analyze(&sources, &shared);
            let _ = tx.send(Msg::Stats(stats));
            ctx.request_repaint();
        });
    }

    fn start_backup(&mut self, ctx: &egui::Context) {
        let req = BackupRequest {
            dest: PathBuf::from(self.dest.trim()),
            folders: self.folders.iter().filter(|f| f.selected && f.available()).cloned().collect(),
            custom: self.custom.clone(),
            profiles: self.profiles.iter().filter(|p| p.selected && p.available()).cloned().collect(),
            options: self.options.clone(),
        };
        if req.folders.is_empty() && req.custom.is_empty() && req.profiles.is_empty() {
            self.push_log(Level::Warn, "Rien à sauvegarder : sélectionnez au moins un dossier ou un profil".into());
            return;
        }
        // Rappel : les mots de passe des navigateurs ne sont pas repris
        if let Some(msg) = profiles::password_reminder(&req.profiles) {
            let answer = rfd::MessageDialog::new()
                .set_title("Mots de passe des navigateurs")
                .set_description(format!(
                    "{msg}

Continuer la sauvegarde ?"
                ))
                .set_level(rfd::MessageLevel::Warning)
                .set_buttons(rfd::MessageButtons::YesNo)
                .show();
            if answer != rfd::MessageDialogResult::Yes {
                self.push_log(Level::Warn, "Sauvegarde annulée : exportez d'abord les mots de passe des navigateurs".into());
                return;
            }
        }
        self.begin("Sauvegarde");
        self.push_log(Level::Info, format!("Sauvegarde vers {}", req.dest.display()));
        let (tx, ctx, shared, settings) = (self.tx.clone(), ctx.clone(), self.shared.clone(), self.settings.clone());
        std::thread::spawn(move || {
            let (tx2, ctx2) = (tx.clone(), ctx.clone());
            let log = move |l: Level, m: String| {
                let _ = tx2.send(Msg::Log(l, m));
                ctx2.request_repaint();
            };
            let out = ops::backup(&req, &settings, &shared, &log);
            let _ = tx.send(Msg::Done(Box::new(out)));
            ctx.request_repaint();
        });
    }

    fn start_restore(&mut self, ctx: &egui::Context) {
        let req = RestoreRequest { source: PathBuf::from(self.source.trim()), options: self.options.clone(), restore_profiles: self.restore_profiles };
        self.begin("Restauration");
        self.push_log(Level::Info, format!("Restauration depuis {}", req.source.display()));
        let (tx, ctx, shared, settings) = (self.tx.clone(), ctx.clone(), self.shared.clone(), self.settings.clone());
        std::thread::spawn(move || {
            let (tx2, ctx2) = (tx.clone(), ctx.clone());
            let log = move |l: Level, m: String| {
                let _ = tx2.send(Msg::Log(l, m));
                ctx2.request_repaint();
            };
            let out = ops::restore(&req, &settings, &shared, &log);
            let _ = tx.send(Msg::Done(Box::new(out)));
            ctx.request_repaint();
        });
    }

    fn drain(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Log(l, s) => self.push_log(l, s),
                Msg::FoundPart(part) => {
                    self.found.extend(part);
                    ops::sort_found(&mut self.found);
                    if self.source_auto {
                        if let Some(first) = self.found.first() {
                            self.source = first.path.display().to_string();
                        }
                    }
                }
                Msg::FoundDone => {
                    self.searching = false;
                    if !self.found.is_empty() {
                        self.push_log(Level::Info, format!("{} sauvegarde(s) trouvée(s) aux emplacements par défaut", self.found.len()));
                    }
                }
                Msg::Stats(s) => {
                    let (size, files) = s.iter().fold((0, 0), |a, x| (a.0 + x.size, a.1 + x.files));
                    for x in &s {
                        let l = if x.available { Level::Info } else { Level::Warn };
                        self.push_log(l, format!("{:<26} {:>9} fichiers  {}", x.name, x.files, format_size(x.size)));
                    }
                    self.push_log(
                        Level::Info,
                        format!(
                            "Total : {} source(s), {}, {} fichiers (analyse en {})",
                            s.len(),
                            format_size(size),
                            files,
                            format_duration(self.started.elapsed())
                        ),
                    );
                    self.stats = s;
                    self.running = None;
                }
                Msg::Done(o) => {
                    let lvl = if o.complete() {
                        Level::Info
                    } else if o.cancelled {
                        Level::Warn
                    } else {
                        Level::Error
                    };
                    self.push_log(lvl, o.summary.clone());
                    if let Some(r) = &o.report {
                        self.push_log(Level::Info, format!("Rapport : {}", r.display()));
                        if o.has_problems() {
                            let _ = std::process::Command::new("notepad.exe").arg(r).spawn();
                        }
                    }
                    self.running = None;
                    self.last_outcome = Some(*o);
                }
            }
        }
    }

    /// Cherche les sauvegardes existantes en arrière-plan (un NAS éteint ne doit pas figer l'interface).
    fn search_backups(&mut self, ctx: &egui::Context) {
        if self.searching {
            return;
        }
        self.searching = true;
        self.found.clear();
        let (tx, ctx, settings) = (self.tx.clone(), ctx.clone(), self.settings.clone());
        std::thread::spawn(move || {
            ops::find_backups_streaming(&settings, &|batch| {
                let _ = tx.send(Msg::FoundPart(batch));
                ctx.request_repaint();
            });
            let _ = tx.send(Msg::FoundDone);
            ctx.request_repaint();
        });
    }

    fn check_source(&mut self) {
        if self.source_checked == self.source {
            return;
        }
        self.source_checked = self.source.clone();
        let root = PathBuf::from(self.source.trim());
        self.source_info = if self.source.trim().is_empty() {
            String::new()
        } else if !root.is_dir() {
            "Dossier introuvable".into()
        } else {
            match std::fs::read_to_string(root.join(ops::MANIFEST_FILE))
                .ok()
                .and_then(|s| serde_json::from_str::<ops::Manifest>(s.trim_start_matches('\u{feff}')).ok())
            {
                Some(m) => format!("Sauvegarde du {} — poste {} — utilisateur {} — {} dossier(s)", m.date, m.machine, m.user, m.folders.len()),
                None if root.join(ops::MAPPINGS_FILE).exists() => "Sauvegarde WinBackup (ancienne version, sans manifeste)".into(),
                None => "⚠ Ce dossier ne ressemble pas à une sauvegarde WinBackup".into(),
            }
        };
    }

    fn pick_folder(title: &str) -> Option<PathBuf> {
        rfd::FileDialog::new().set_title(title).pick_folder()
    }

    fn set_theme(&mut self, ctx: &egui::Context, dark: bool) {
        self.dark = dark;
        crate::style::set_dark(ctx, dark);
        self.settings.default_theme = if dark { "Dark" } else { "Light" }.into();
        self.settings.save();
    }
}

/// Espace entre deux cartes
const GAP: f32 = 8.0;
/// Hauteur d'une ligne du journal (police à chasse fixe 12 + interligne)
const LOG_LINE: f32 = 20.0;

/// Répartit une liste en `n` colonnes (lecture de haut en bas), une seule si la place manque.
fn in_columns<T>(ui: &mut egui::Ui, n: usize, items: &mut [T], mut f: impl FnMut(&mut egui::Ui, &mut T)) {
    let n = n.clamp(1, (ui.available_width() / 240.0).max(1.0) as usize);
    let per = items.len().div_ceil(n).max(1);
    if n == 1 {
        items.iter_mut().for_each(|it| f(ui, it));
        return;
    }
    ui.columns(n, |cols| {
        for (col, chunk) in cols.iter_mut().zip(items.chunks_mut(per)) {
            chunk.iter_mut().for_each(|it| f(col, it));
        }
    });
}

/// Interrupteurs simples (valeur, libellé, info-bulle) en colonnes.
fn switches(ui: &mut egui::Ui, dark: bool, n: usize, items: &mut [(&mut bool, &str, &str)]) {
    in_columns(ui, n, items, |ui, (on, label, tip)| {
        let r = style::switch(ui, dark, on, label, "", true);
        if !tip.is_empty() {
            r.on_hover_text(*tip);
        }
    });
}

/// Temps restant lisible, arrondi (évite un affichage qui saute à chaque image).
fn remaining(total: u64, done: u64, speed: f64) -> Option<String> {
    if total == 0 || done >= total || speed < 1.0 {
        return None;
    }
    let s = ((total - done) as f64 / speed).ceil() as u64;
    Some(if s < 60 {
        "moins d'une minute".into()
    } else if s < 3600 {
        format!("{} min", s.div_ceil(60))
    } else {
        format!("{} h {:02} min", s / 3600, (s % 3600).div_ceil(60).min(59))
    })
}

/// Rappel : la réinstallation des imprimantes IP demande les droits administrateur.
fn admin_hint(ui: &mut egui::Ui, dark: bool) {
    if crate::util::is_admin() {
        return;
    }
    ui.add_space(2.0);
    ui.label(RichText::new("Sans droits administrateur : imprimantes IP non réinstallées").size(11.5).color(style::palette(dark).weak))
        .on_hover_text("Clic droit sur winbackup.exe → Exécuter en tant qu'administrateur");
}

fn level_color(l: Level, dark: bool) -> Color32 {
    match (l, dark) {
        (Level::Info, true) => Color32::from_rgb(190, 197, 210),
        (Level::Info, false) => Color32::from_rgb(60, 66, 80),
        (Level::Warn, _) => style::WARN,
        (Level::Error, _) => style::ERR,
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.drain();

        // Raccourcis clavier
        let (a, s, r, x, t) = ctx.input(|i| {
            let c = i.modifiers.command;
            (
                c && i.key_pressed(egui::Key::A),
                c && i.key_pressed(egui::Key::S),
                c && i.key_pressed(egui::Key::R),
                c && i.key_pressed(egui::Key::X),
                c && i.key_pressed(egui::Key::T),
            )
        });
        if t {
            let d = !self.dark;
            self.set_theme(&ctx, d);
        }
        if x && self.busy() {
            self.shared.cancel.store(true, Relaxed);
        }
        if !self.busy() {
            if a {
                self.start_analyze(&ctx);
            } else if s {
                self.start_backup(&ctx);
            } else if r && !self.source.trim().is_empty() {
                self.start_restore(&ctx);
            }
        }

        if self.busy() {
            // Rafraîchissement doux uniquement pendant une opération
            ctx.request_repaint_after(Duration::from_millis(150));
            let done = self.shared.done_bytes.load(Relaxed);
            if done < self.speed_ref.1 {
                self.speed_ref = (Instant::now(), 0);
            }
            let dt = self.speed_ref.0.elapsed().as_secs_f64();
            if dt > 1.0 {
                self.speed = (done - self.speed_ref.1) as f64 / dt;
                self.speed_ref = (Instant::now(), done);
            }
        }

        let pal = style::palette(self.dark);

        // ── Barre latérale
        egui::Panel::left("nav")
            .exact_size(180.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(pal.sidebar).inner_margin(egui::Margin::symmetric(14, 18)))
            .show(ui, |ui| self.ui_sidebar(ui, &ctx));

        // ── Dock du bas : actions, progression, journal
        egui::Panel::bottom("dock")
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(pal.sidebar).inner_margin(egui::Margin::symmetric(18, 8)))
            .show(ui, |ui| self.ui_dock(ui, &ctx));

        // ── Contenu
        egui::CentralPanel::default().frame(egui::Frame::new().fill(pal.bg).inner_margin(egui::Margin::symmetric(18, 12))).show(ui, |ui| {
            let busy = self.busy();
            let (title, sub) = match self.tab {
                Tab::Backup => ("Sauvegarde", "Choisissez ce qui doit être copié, puis lancez la sauvegarde."),
                Tab::Restore => ("Restauration", "Remettez les données d'une sauvegarde sur ce poste. Rien n'est supprimé."),
                Tab::Settings => ("Réglages", "Performance et valeurs par défaut."),
            };
            // Titre et explication sur une seule ligne
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).size(22.0).strong());
                ui.add_space(8.0);
                ui.label(RichText::new(sub).color(pal.weak));
            });
            ui.add_space(6.0);
            egui::ScrollArea::vertical().id_salt("main").auto_shrink([false, false]).show(ui, |ui| {
                ui.add_enabled_ui(!busy, |ui| match self.tab {
                    Tab::Backup => self.ui_backup(ui),
                    Tab::Restore => self.ui_restore(ui, &ctx),
                    Tab::Settings => self.ui_settings(ui),
                });
            });
        });
    }
}

impl App {
    fn ui_sidebar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = style::palette(self.dark);
        ui.horizontal(|ui| {
            if let Some(logo) = &self.logo {
                ui.add(egui::Image::new(logo).fit_to_exact_size(egui::vec2(34.0, 34.0)));
            }
            ui.vertical(|ui| {
                ui.add_space(-2.0);
                ui.label(RichText::new("WinBackup").size(18.0).strong());
                ui.label(RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).size(11.5).color(pal.weak));
            });
        });
        ui.add_space(18.0);
        for (tab, ic, label) in [
            (Tab::Backup, style::icon::BACKUP, "Sauvegarde"),
            (Tab::Restore, style::icon::RESTORE, "Restauration"),
            (Tab::Settings, style::icon::SETTINGS, "Réglages"),
        ] {
            let selected = self.tab == tab;
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), egui::Sense::click());
            if selected {
                ui.painter().rect_filled(rect, egui::CornerRadius::same(10), style::ACCENT.gamma_multiply(if self.dark { 0.22 } else { 0.16 }));
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(rect.left_top() + egui::vec2(0.0, 9.0), egui::vec2(3.0, 22.0)),
                    egui::CornerRadius::same(2),
                    style::ACCENT,
                );
            } else if resp.hovered() {
                ui.painter().rect_filled(rect, egui::CornerRadius::same(10), pal.card_stroke.gamma_multiply(0.5));
            }
            let col = if selected { style::ACCENT } else { pal.text };
            ui.painter().text(
                rect.left_center() + egui::vec2(14.0, 0.0),
                egui::Align2::LEFT_CENTER,
                ic.to_string(),
                egui::FontId::new(16.0, style::icons()),
                col,
            );
            ui.painter().text(rect.left_center() + egui::vec2(42.0, 0.0), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(14.5), col);
            if resp.clicked() {
                self.tab = tab;
            }
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            let (ic, txt) = if self.dark { (style::icon::SUN, "Thème clair") } else { (style::icon::MOON, "Thème sombre") };
            if style::icon_button(ui, ic, txt).on_hover_text("Ctrl+T").clicked() {
                let d = !self.dark;
                self.set_theme(ctx, d);
            }
            ui.label(RichText::new("Ctrl+A analyser · S sauvegarder\nR restaurer · X annuler").size(11.0).color(pal.weak));
        });
    }

    fn ui_dock(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = style::palette(self.dark);
        let busy = self.busy();

        // Ligne d'actions
        ui.horizontal(|ui| {
            ui.add_enabled_ui(!busy, |ui| match self.tab {
                Tab::Backup => {
                    if style::primary_button(ui, style::icon::BACKUP, "Sauvegarder").clicked() {
                        self.start_backup(ctx);
                    }
                    if style::icon_button(ui, style::icon::SEARCH, "Analyser").clicked() {
                        self.start_analyze(ctx);
                    }
                }
                Tab::Restore => {
                    ui.add_enabled_ui(!self.source.trim().is_empty(), |ui| {
                        if style::primary_button(ui, style::icon::RESTORE, "Restaurer").clicked() {
                            self.start_restore(ctx);
                        }
                    });
                }
                Tab::Settings => {}
            });
            if busy && style::icon_button(ui, style::icon::CANCEL, "Annuler").clicked() {
                self.shared.cancel.store(true, Relaxed);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if busy {
                    return;
                }
                if let Some(o) = &self.last_outcome {
                    if let Some(r) = o.report.clone() {
                        if style::icon_button(ui, style::icon::REPORT, "Rapport").clicked() {
                            let _ = std::process::Command::new("notepad.exe").arg(r).spawn();
                        }
                    }
                    if o.complete() {
                        style::chip(ui, "Terminé", style::OK);
                    } else if o.cancelled {
                        style::chip(ui, "Annulé", style::WARN);
                    } else {
                        style::chip(ui, "Terminé avec des problèmes", style::ERR);
                    }
                } else {
                    style::chip(ui, "Prêt", pal.weak);
                }
            });
        });

        // Progression
        if busy {
            ui.add_space(6.0);
            let sh = &self.shared;
            let done_b = sh.done_bytes.load(Relaxed);
            let (scanned_f, done_f, failed) = (sh.scanned_files.load(Relaxed), sh.done_files.load(Relaxed), sh.failed_files.load(Relaxed));
            let what = self.running.unwrap_or("");
            if what == "Analyse" {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Analyse des tailles en cours…");
                });
            } else {
                // Le total est mesuré en parallèle de la copie : barre et temps restant dès qu'il est connu
                // (avant, la sauvegarde n'affiche que ce qui est déjà fait : les dossiers sont copiés pendant leur parcours).
                let expected = sh.expected_bytes.load(Relaxed);
                let total = if expected > 0 { expected.max(done_b) } else { 0 };
                if total > 0 {
                    let frac = (done_b as f32 / total as f32).clamp(0.0, 1.0);
                    ui.add(egui::ProgressBar::new(frac).fill(style::ACCENT).desired_height(16.0).corner_radius(egui::CornerRadius::same(8)).show_percentage());
                }
                ui.horizontal_wrapped(|ui| {
                    if total == 0 {
                        ui.spinner();
                    }
                    ui.label(RichText::new(what).strong());
                    ui.label(RichText::new(sh.current.lock().unwrap().clone()).color(pal.weak));
                    if total > 0 {
                        ui.label(RichText::new(format!("{done_f} / {scanned_f} fichiers")).color(pal.weak));
                        ui.label(RichText::new(format!("{} / {}", format_size(done_b), format_size(total))).color(pal.weak));
                    } else {
                        ui.label(RichText::new(format!("{done_f} fichiers traités")).color(pal.weak));
                        ui.label(RichText::new(format_size(done_b)).color(pal.weak));
                    }
                    if self.speed > 0.0 {
                        ui.label(RichText::new(format!("{}/s", format_size(self.speed as u64))).color(style::ACCENT));
                        if let Some(eta) = remaining(total, done_b, self.speed) {
                            ui.label(RichText::new(format!("reste ≈ {eta}")).color(style::ACCENT));
                        }
                    }
                    if failed > 0 {
                        ui.label(RichText::new(format!("{failed} en échec")).color(style::ERR));
                    }
                });
            }
        }

        // Journal
        ui.add_space(4.0);
        let dark = self.dark;
        let max_h = (ui.ctx().content_rect().height() - 330.0).max(120.0);
        egui::CollapsingHeader::new(RichText::new("Journal").strong()).default_open(true).show(ui, |ui| {
            // Poignée : tirer vers le haut pour agrandir, vers le bas pour réduire
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 10.0), egui::Sense::drag());
            if resp.hovered() || resp.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
            }
            let resp = resp.on_hover_text("Tirer pour agrandir ou réduire le journal · double-clic : agrandir / réduire");
            if resp.dragged() {
                self.log_height -= resp.drag_delta().y;
            }
            let c = rect.center();
            ui.painter().rect_filled(
                egui::Rect::from_center_size(c, egui::vec2(48.0, 4.0)),
                egui::CornerRadius::same(2),
                if resp.hovered() || resp.dragged() { style::ACCENT } else { pal.card_stroke },
            );
            if resp.double_clicked() {
                self.log_height = if self.log_height > 150.0 { 100.0 } else { max_h };
            }
            self.log_height = self.log_height.clamp(60.0, max_h);
            // Hauteur choisie = maximum : le cadre ne montre pas de lignes vides
            let h = self.log_height.min((self.log.len().max(2) as f32 * LOG_LINE).max(40.0));
            egui::Frame::new().fill(pal.field).corner_radius(egui::CornerRadius::same(8)).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("log").max_height(h).min_scrolled_height(h).stick_to_bottom(true).auto_shrink([false, false]).show(
                    ui,
                    |ui| {
                        ui.set_width(ui.available_width());
                        for (l, m) in &self.log {
                            ui.label(RichText::new(m).color(level_color(*l, dark)).monospace());
                        }
                    },
                );
            });
        });
    }

    fn ui_backup(&mut self, ui: &mut egui::Ui) {
        let dark = self.dark;
        let pal = style::palette(dark);

        style::card_row(ui, dark, style::icon::SAVE, "Destination", |ui| {
            let w = ui.available_width() - 130.0;
            ui.add(egui::TextEdit::singleline(&mut self.dest).desired_width(w).margin(egui::Margin::symmetric(10, 6)));
            if style::icon_button(ui, style::icon::FOLDER, "Parcourir").clicked() {
                if let Some(p) = Self::pick_folder("Dossier de destination") {
                    self.dest = p.display().to_string();
                }
            }
        });
        ui.add_space(GAP);

        ui.columns(2, |cols| {
            // Colonne gauche : dossiers
            style::card(&mut cols[0], dark, Some(style::icon::FOLDER), "Dossiers", |ui| {
                let stats = &self.stats;
                in_columns(ui, 2, &mut self.folders, |ui, f| {
                    let avail = f.available();
                    let stat = stats.iter().find(|s| s.path == f.path).map(|s| format_size(s.size)).unwrap_or_default();
                    let right = if !avail { "absent".to_string() } else { stat };
                    style::switch(ui, dark, &mut f.selected, &f.display, &right, avail).on_hover_text(f.path.display().to_string());
                });
                ui.add_space(4.0);
                ui.label(RichText::new("Dossiers supplémentaires").size(12.5).color(pal.weak));
                let mut remove = None;
                for (i, p) in self.custom.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.add(egui::Button::new(style::icon_text(style::icon::REMOVE, 13.0)).small().frame(false)).on_hover_text("Retirer").clicked() {
                            remove = Some(i);
                        }
                        ui.label(p.display().to_string());
                    });
                }
                if let Some(i) = remove {
                    self.custom.remove(i);
                }
                if style::icon_button(ui, style::icon::ADD, "Ajouter un dossier").clicked() {
                    if let Some(p) = Self::pick_folder("Dossier à sauvegarder") {
                        if !self.custom.contains(&p) {
                            self.custom.push(p);
                        }
                    }
                }
            });

            // Colonne droite : applications + système + options
            let ui = &mut cols[1];
            style::card(ui, dark, Some(style::icon::APPS), "Navigateurs et messagerie", |ui| {
                let stats = &self.stats;
                in_columns(ui, 2, &mut self.profiles, |ui, p| {
                    let avail = p.available();
                    let right =
                        if !avail { "absent".to_string() } else { stats.iter().find(|s| s.path == p.path).map(|s| format_size(s.size)).unwrap_or_default() };
                    style::switch(ui, dark, &mut p.selected, p.display, &right, avail);
                });
            });
            ui.add_space(GAP);
            let o = &mut self.options;
            style::card(ui, dark, Some(style::icon::SYSTEM), "Système", |ui| {
                switches(
                    ui,
                    dark,
                    2,
                    &mut [
                        (&mut o.wallpaper, "Fond d'écran", ""),
                        (&mut o.icons, "Positions des icônes", "Positions des icônes du bureau"),
                        (&mut o.resolution, "Résolution d'écran", ""),
                        (&mut o.network_drives, "Lecteurs réseau", "Lettres et chemins, sans identifiants"),
                        (&mut o.printers, "Imprimantes et pilotes", "Liste des imprimantes + ce qu'il faut pour réinstaller les imprimantes partagées et IP"),
                        (&mut o.wifi, "Réseaux Wi-Fi", "Mots de passe inclus, en clair dans la sauvegarde (certains postes exigent les droits administrateur)"),
                        (
                            &mut o.taskbar,
                            "Épinglés (barre, Démarrer)",
                            "Raccourcis épinglés de la barre des tâches et du menu Démarrer ; l'explorateur redémarre à la restauration",
                        ),
                        (&mut o.programs, "Liste des programmes", "Liste des programmes installés (programs.txt)"),
                    ],
                );
            });
            ui.add_space(GAP);
            style::card(ui, dark, Some(style::icon::CHECK), "Fiabilité", |ui| {
                switches(
                    ui,
                    dark,
                    2,
                    &mut [
                        (&mut o.verify, "Vérifier après copie", "Compare source et copie : plus sûr, un peu plus long"),
                        (&mut o.close_apps, "Fermer les applications", "Navigateurs, Outlook… (évite les fichiers verrouillés)"),
                    ],
                );
            });
        });
        ui.add_space(GAP);
        ui.horizontal(|ui| {
            ui.label(style::icon_text(style::icon::WARNING, 13.0).color(style::WARN));
            ui.label(
                RichText::new("Les mots de passe des navigateurs ne sont pas sauvegardés : exportez-les avant (ex. chrome://password-manager).")
                    .size(12.5)
                    .color(pal.weak),
            );
        });
        ui.add_space(8.0);
    }

    fn ui_restore(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let dark = self.dark;
        let pal = style::palette(dark);
        style::card(ui, dark, Some(style::icon::FOLDER), "Sauvegarde à restaurer", |ui| {
            ui.horizontal(|ui| {
                let w = ui.available_width() - 130.0;
                if ui.add(egui::TextEdit::singleline(&mut self.source).desired_width(w).margin(egui::Margin::symmetric(10, 6))).changed() {
                    self.source_auto = false;
                }
                if style::icon_button(ui, style::icon::FOLDER, "Parcourir").clicked() {
                    if let Some(p) = Self::pick_folder("Dossier de la sauvegarde") {
                        self.source = p.display().to_string();
                        self.source_auto = false;
                    }
                }
            });
            // Sauvegardes trouvées aux emplacements par défaut
            ui.horizontal(|ui| {
                if !self.found.is_empty() {
                    let current = self
                        .found
                        .iter()
                        .find(|b| b.path.display().to_string() == self.source)
                        .map(|b| b.label())
                        .unwrap_or_else(|| "Sauvegardes trouvées…".into());
                    let mut chosen = None;
                    egui::ComboBox::from_id_salt("found").width(ui.available_width() - 160.0).selected_text(current).show_ui(ui, |ui| {
                        for b in &self.found {
                            if ui.selectable_label(b.path.display().to_string() == self.source, b.label()).clicked() {
                                chosen = Some(b.path.display().to_string());
                            }
                        }
                    });
                    if let Some(c) = chosen {
                        self.source = c;
                        self.source_auto = false;
                    }
                }
                if self.searching {
                    ui.spinner();
                    ui.label(RichText::new("Recherche…").color(pal.weak));
                } else {
                    if self.found.is_empty() {
                        ui.label(RichText::new("Aucune sauvegarde trouvée aux emplacements par défaut.").color(pal.weak));
                    }
                    if ui.small_button("Actualiser").clicked() {
                        self.source_auto = true;
                        self.search_backups(ctx);
                    }
                }
            });
            self.check_source();
            if !self.source_info.is_empty() {
                let warn = self.source_info.starts_with('⚠') || self.source_info.starts_with("Dossier introuvable");
                ui.label(RichText::new(&self.source_info).color(if warn { style::WARN } else { pal.weak }));
            }
        });
        ui.add_space(GAP);
        let o = &mut self.options;
        style::card(ui, dark, Some(style::icon::SETTINGS), "Éléments à restaurer", |ui| {
            switches(
                ui,
                dark,
                3,
                &mut [
                    (&mut self.restore_profiles, "Profils (navigateurs, messagerie)", ""),
                    (&mut o.wallpaper, "Fond d'écran", ""),
                    (&mut o.icons, "Positions des icônes", "Positions des icônes du bureau"),
                    (&mut o.resolution, "Résolution d'écran", ""),
                    (&mut o.network_drives, "Remapper les lecteurs réseau", ""),
                    (&mut o.printers, "Réinstaller les imprimantes", "Imprimantes partagées et IP, avec leurs pilotes"),
                    (&mut o.wifi, "Réseaux Wi-Fi", ""),
                    (&mut o.taskbar, "Épinglés (barre, Démarrer)", "Redémarre l'explorateur (la barre des tâches clignote quelques secondes)"),
                    (&mut o.verify, "Vérifier après copie", ""),
                    (&mut o.close_apps, "Fermer les applications", "Navigateurs, Outlook… (évite les fichiers verrouillés)"),
                ],
            );
            admin_hint(ui, dark);
        });
        ui.add_space(GAP);
        ui.horizontal(|ui| {
            ui.label(style::icon_text(style::icon::CHECK, 13.0).color(style::OK));
            ui.label(RichText::new("Aucune suppression sur ce poste : les fichiers existants sont conservés.").size(12.5).color(pal.weak));
        });
    }

    fn ui_settings(&mut self, ui: &mut egui::Ui) {
        let dark = self.dark;
        style::card(ui, dark, Some(style::icon::SYSTEM), "Performance", |ui| {
            egui::Grid::new("perf").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
                ui.label("Dossiers copiés en parallèle (0 = auto)");
                ui.add(egui::DragValue::new(&mut self.settings.parallel_sources).range(0..=8));
                ui.end_row();
                ui.label("Threads de copie (0 = auto)");
                ui.add(egui::DragValue::new(&mut self.settings.copy_threads).range(0..=64));
                ui.end_row();
                ui.label("Nouvelles tentatives par fichier");
                ui.add(egui::DragValue::new(&mut self.settings.max_retry_attempts).range(0..=10));
                ui.end_row();
            });
        });
        ui.add_space(10.0);
        style::card(ui, dark, Some(style::icon::FOLDER), "Destination par défaut", |ui| {
            egui::Grid::new("dest").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
                ui.label("Réseau (NAS)");
                ui.add(egui::TextEdit::singleline(&mut self.settings.default_network_path).desired_width(360.0));
                ui.end_row();
                ui.label("Local (secours)");
                ui.add(egui::TextEdit::singleline(&mut self.settings.default_local_path).desired_width(360.0));
                ui.end_row();
            });
            ui.add_space(4.0);
            style::switch(ui, dark, &mut self.settings.verify_after_copy, "Vérifier après copie par défaut", "", true);
            style::switch(ui, dark, &mut self.settings.verify_content, "Vérification approfondie (relit le contenu)", "", true)
                .on_hover_text("Détecte une copie abîmée (NAS instable, disque fatigué) ; relit tout : nettement plus long");
        });
        ui.add_space(12.0);
        if style::primary_button(ui, style::icon::SAVE, "Enregistrer les réglages").clicked() {
            self.settings.save();
            self.push_log(Level::Info, "Réglages enregistrés (winbackup.json)".into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{fit_in, remaining};

    #[test]
    fn window_fits_the_screen() {
        // Portable 1366×768 (barre des tâches 40 px) : on ne dépasse pas la zone utile
        let f = fit_in([1366.0, 728.0], [0.0, 0.0]);
        assert!(f.size[0] <= 1350.0 && f.size[1] <= 688.0, "{:?}", f.size);
        assert!(f.min_size[1] <= f.size[1]);
        assert_eq!(f.log_height, 100.0);
        // Écran 1920×1080 : plus grand que l'ancienne taille fixe, centré
        let f = fit_in([1920.0, 1040.0], [0.0, 0.0]);
        assert!(f.size[0] > 1020.0 && f.size[1] > 780.0, "{:?}", f.size);
        assert!(f.log_height > 100.0);
        let p = f.pos.unwrap();
        assert!((p[0] - (1920.0 - 16.0 - f.size[0]) / 2.0).abs() < 1.0);
        // Écran très large : largeur plafonnée
        assert_eq!(fit_in([3440.0, 1400.0], [0.0, 0.0]).size[0], 1600.0);
        // Second écran à gauche (coordonnées négatives)
        let f = fit_in([1920.0, 1040.0], [-1920.0, 0.0]);
        assert!(f.pos.unwrap()[0] < 0.0);
    }

    #[test]
    fn remaining_time_text() {
        assert_eq!(remaining(0, 0, 100.0), None);
        assert_eq!(remaining(1000, 1000, 100.0), None);
        assert_eq!(remaining(1000, 0, 100.0).as_deref(), Some("moins d'une minute"));
        assert_eq!(remaining(100 * 90, 0, 100.0).as_deref(), Some("2 min"));
        assert_eq!(remaining(100 * 3700, 0, 100.0).as_deref(), Some("1 h 02 min"));
    }
}
