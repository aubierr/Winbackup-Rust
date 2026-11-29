//! Interface egui : légère (aucun thread en attente, rafraîchissement seulement pendant une opération).

use crate::appver::{self, AppState, Mark};
use crate::config::{default_backup_root, Settings};
use crate::copy::Shared;
use crate::ops::{self, BackupRequest, Level, Options, Outcome, RestoreRequest, SourceStat};
use crate::paths::{self, SystemFolder};
use crate::profiles::{self, Profile};
use crate::style;
use crate::util::{format_duration, format_size, machine_name};
use eframe::egui::{self, Color32, RichText};
use std::collections::HashMap;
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
    AppState(&'static str, AppState),
    AppsChecked,
    WifiSaved,
    /// Destination par défaut, une fois le NAS testé (jusqu'à 2 s, hors du fil de l'interface)
    DefaultDest(String),
    SourceChecked(Box<SourceCheck>),
    Done(Box<Outcome>),
}

/// Ce qu'on sait d'un dossier de sauvegarde (lu en arrière-plan : un NAS éteint ne doit pas figer l'interface).
struct SourceCheck {
    source: String,
    info: String,
    machine: Option<String>,
    saved_apps: Vec<(&'static str, &'static str, Option<String>)>,
    wifi: bool,
    drives: bool,
}

fn inspect_source(source: &str) -> SourceCheck {
    let root = PathBuf::from(source.trim());
    let given = !source.trim().is_empty();
    let manifest =
        std::fs::read_to_string(root.join(ops::MANIFEST_FILE)).ok().and_then(|s| serde_json::from_str::<ops::Manifest>(s.trim_start_matches('\u{feff}')).ok());
    let info = if !given {
        String::new()
    } else if !root.is_dir() {
        "Dossier introuvable".into()
    } else {
        match &manifest {
            Some(m) => format!(
                "Sauvegarde du {} — poste {} — utilisateur {} — {} dossier(s){}",
                m.date,
                m.machine,
                m.user,
                m.folders.len(),
                if m.incomplete { " — ⚠ incomplète (interrompue ou avec des erreurs)" } else { "" }
            ),
            None if root.join(ops::MAPPINGS_FILE).exists() => "Sauvegarde WinBackup (ancienne version, sans manifeste)".into(),
            None => "⚠ Ce dossier ne ressemble pas à une sauvegarde WinBackup".into(),
        }
    };
    SourceCheck {
        source: source.to_string(),
        info,
        machine: manifest.map(|m| m.machine).filter(|m| !m.is_empty()),
        saved_apps: if given { appver::saved_apps(&root) } else { Vec::new() },
        wifi: given && crate::extras::backup_has_wifi(&root),
        drives: given && !crate::extras::load_network_drives(&root).is_empty(),
    }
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
    /// Sauvegarde
    options: Options,
    restore_options: Options,
    dest: String,
    /// Destination pas encore modifiée par l'utilisateur : remplacée par celle du NAS s'il répond
    dest_auto: bool,
    /// Wi-Fi pas encore touché par l'utilisateur : activé si le poste a des réseaux enregistrés
    wifi_auto: bool,
    source: String,
    source_info: String,
    source_machine: Option<String>,
    source_checked: String,
    /// Contrôle de la sauvegarde choisie en cours (arrière-plan)
    source_pending: bool,
    /// Dernière saisie du chemin : le contrôle attend la fin de la frappe
    source_edited: Option<Instant>,
    /// Sauvegarde dont les valeurs par défaut sont appliquées
    source_defaults: String,
    apps: HashMap<&'static str, AppState>,
    apps_checking: bool,
    saved_apps: Vec<(&'static str, &'static str, Option<String>)>,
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
        let restore_options = Options { verify: settings.verify_after_copy, wifi: false, resolution: true, taskbar: true, ..Options::default() };
        // Wi-Fi : activé plus tard si le poste en a d'enregistrés (netsh, en arrière-plan)
        let options = Options { network_drives: !crate::extras::read_network_drives().is_empty(), ..restore_options.clone() };
        // Destination locale d'abord ; celle du NAS la remplace dès qu'il a répondu (test en arrière-plan)
        let default_dest = PathBuf::from(&settings.default_local_path).join(machine_name()).display().to_string();
        let mut app = App {
            dest: default_dest.clone(),
            dest_auto: true,
            wifi_auto: true,
            source_machine: None,
            source_pending: false,
            source_edited: None,
            settings,
            tab: Tab::Backup,
            folders: paths::default_system_folders(),
            profiles: profiles::all_profiles(),
            custom: Vec::new(),
            options,
            restore_options,
            source: default_dest.clone(),
            source_info: String::new(),
            source_checked: String::new(),
            source_defaults: String::new(),
            apps: HashMap::new(),
            apps_checking: false,
            saved_apps: Vec::new(),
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
        app.check_apps(&cc.egui_ctx);
        let (tx, ctx, settings) = (app.tx.clone(), cc.egui_ctx.clone(), app.settings.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::DefaultDest(default_backup_root(&settings).display().to_string()));
            ctx.request_repaint();
        });
        let (tx, ctx) = (app.tx.clone(), cc.egui_ctx.clone());
        std::thread::spawn(move || {
            if crate::extras::has_wifi_profiles() {
                let _ = tx.send(Msg::WifiSaved);
                ctx.request_repaint();
            }
        });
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
        let mut req = BackupRequest {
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
                .set_description(format!("{msg}\n\nContinuer la sauvegarde ?"))
                .set_level(rfd::MessageLevel::Warning)
                .set_buttons(rfd::MessageButtons::YesNo)
                .show();
            if answer != rfd::MessageDialogResult::Yes {
                self.push_log(Level::Warn, "Sauvegarde annulée : exportez d'abord les mots de passe des navigateurs".into());
                return;
            }
        }
        // Les mots de passe Wi-Fi sont écrits en clair : à confirmer, la destination est souvent un partage
        if req.options.wifi {
            let shared_dir = if crate::util::is_remote(&req.dest) { " (dossier réseau : vérifiez qui peut y accéder)" } else { "" };
            let answer = rfd::MessageDialog::new()
                .set_title("Réseaux Wi-Fi")
                .set_description(format!(
                    "Les mots de passe Wi-Fi seront enregistrés EN CLAIR dans :\n{}{shared_dir}\n\n\
                     Toute personne qui a accès à ce dossier pourra les lire.\n\n\
                     Oui : inclure les réseaux Wi-Fi\nNon : sauvegarder sans le Wi-Fi\nAnnuler : ne rien sauvegarder",
                    req.dest.display()
                ))
                .set_level(rfd::MessageLevel::Warning)
                .set_buttons(rfd::MessageButtons::YesNoCancel)
                .show();
            match answer {
                rfd::MessageDialogResult::Yes => {}
                rfd::MessageDialogResult::No => {
                    req.options.wifi = false;
                    self.push_log(Level::Info, "Réseaux Wi-Fi exclus de cette sauvegarde".into());
                }
                _ => {
                    self.push_log(Level::Warn, "Sauvegarde annulée".into());
                    return;
                }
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

    /// Sauvegarde choisie contrôlée (valeurs par défaut appliquées) : la restauration peut être lancée.
    fn restore_ready(&self) -> bool {
        !self.source.trim().is_empty() && self.source_checked == self.source && !self.source_pending
    }

    fn start_restore(&mut self, ctx: &egui::Context) {
        if !self.restore_ready() {
            self.push_log(Level::Warn, "Sauvegarde en cours de vérification : relancez la restauration dans un instant".into());
            return;
        }
        // Restaurer remplace des fichiers de ce poste : toujours confirmé, avec la sauvegarde concernée
        let me = machine_name();
        let other = self.source_machine.as_ref().filter(|m| !m.eq_ignore_ascii_case(&me));
        let answer = rfd::MessageDialog::new()
            .set_title("Restauration")
            .set_description(format!(
                "Restaurer sur ce poste ({me}) :\n{}\n{}\n\n{}\
                 Les fichiers modifiés sur ce poste depuis la sauvegarde sont conservés ; les autres sont remplacés \
                 par ceux de la sauvegarde.\n\nContinuer ?",
                self.source.trim(),
                self.source_info,
                other.map(|m| format!("⚠ Cette sauvegarde vient d'un autre poste ({m}).\n\n")).unwrap_or_default()
            ))
            .set_level(if other.is_some() { rfd::MessageLevel::Warning } else { rfd::MessageLevel::Info })
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        if answer != rfd::MessageDialogResult::Yes {
            self.push_log(Level::Info, "Restauration annulée".into());
            return;
        }
        let req = RestoreRequest { source: PathBuf::from(self.source.trim()), options: self.restore_options.clone(), restore_profiles: self.restore_profiles };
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

    /// Versions installées et disponibles, en arrière-plan (sites des éditeurs, winget sinon).
    fn check_apps(&mut self, ctx: &egui::Context) {
        if self.apps_checking {
            return;
        }
        self.apps_checking = true;
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        let names: Vec<&'static str> = self.profiles.iter().filter(|p| !p.process.is_empty()).map(|p| p.name).collect();
        std::thread::spawn(move || {
            let send = |n, s| {
                let _ = tx.send(Msg::AppState(n, s));
                ctx.request_repaint();
            };
            let found: Vec<_> = names.iter().map(|n| (*n, appver::installed(n))).collect();
            // Sans identifiant winget (Outlook) : mise à jour gérée par l'application
            let checked = |i: &Option<appver::Installed>| i.as_ref().filter(|i| i.winget.is_some()).cloned();
            for (n, i) in &found {
                send(n, AppState { installed: i.clone(), latest: None, checking: checked(i).is_some() });
            }
            for (n, i) in &found {
                if let Some(inst) = checked(i) {
                    send(n, AppState { installed: i.clone(), latest: appver::latest(n, &inst), checking: false });
                }
            }
            let _ = tx.send(Msg::AppsChecked);
            ctx.request_repaint();
        });
    }

    fn drain(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Log(l, s) => self.push_log(l, s),
                Msg::AppState(n, s) => {
                    self.apps.insert(n, s);
                }
                Msg::WifiSaved => {
                    if self.wifi_auto {
                        self.options.wifi = true;
                    }
                }
                Msg::DefaultDest(d) => {
                    if self.dest_auto {
                        self.dest = d.clone();
                    }
                    if self.source_auto && self.found.is_empty() {
                        self.source = d;
                    }
                }
                Msg::SourceChecked(c) => {
                    self.source_pending = false;
                    // Résultat d'un chemin déjà modifié : ignoré, le nouveau sera contrôlé
                    if c.source == self.source {
                        if self.source_defaults != c.source {
                            // Nouvelle sauvegarde choisie : Wi-Fi et lecteurs réseau actifs si elle en contient
                            self.source_defaults = c.source.clone();
                            self.restore_options.wifi = c.wifi;
                            self.restore_options.network_drives = c.drives;
                        }
                        self.source_checked = c.source;
                        self.source_info = c.info;
                        self.source_machine = c.machine;
                        self.saved_apps = c.saved_apps;
                    }
                }
                Msg::AppsChecked => self.apps_checking = false,
                Msg::FoundPart(part) => {
                    self.found.extend(part);
                    ops::sort_found(&mut self.found);
                    // Choix automatique seulement pour une sauvegarde de ce poste (celle d'un autre se choisit à la main)
                    if self.source_auto {
                        let me = machine_name();
                        if let Some(first) = self.found.first().filter(|b| b.machine.eq_ignore_ascii_case(&me)) {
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
                            let _ = std::process::Command::new(crate::util::program_path("notepad")).arg(r).spawn();
                        }
                    }
                    self.running = None;
                    self.last_outcome = Some(*o);
                    // Les versions ont pu changer
                    self.source_checked.clear();
                    self.check_apps(ctx);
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

    /// Contrôle en arrière-plan la sauvegarde choisie, une fois la saisie terminée.
    fn check_source(&mut self, ctx: &egui::Context) {
        if self.source_checked == self.source || self.source_pending {
            return;
        }
        if let Some(t) = self.source_edited {
            let wait = Duration::from_millis(400);
            if t.elapsed() < wait {
                ctx.request_repaint_after(wait - t.elapsed());
                return;
            }
        }
        self.source_pending = true;
        let (tx, ctx, source) = (self.tx.clone(), ctx.clone(), self.source.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::SourceChecked(Box::new(inspect_source(&source))));
            ctx.request_repaint();
        });
    }

    fn source_changed(&mut self, typed: bool) {
        self.source_auto = false;
        self.source_edited = typed.then(Instant::now);
    }

    fn pick_folder(title: &str) -> Option<PathBuf> {
        rfd::FileDialog::new().set_title(title).pick_folder()
    }

    fn set_theme(&mut self, ctx: &egui::Context, dark: bool) {
        self.dark = dark;
        crate::style::set_dark(ctx, dark);
        let theme = if dark { "Dark" } else { "Light" };
        self.settings.default_theme = theme.into();
        // Seul le thème est enregistré : les réglages modifiés mais pas encore validés ne le sont pas
        let (mut saved, _) = Settings::load_checked();
        saved.default_theme = theme.into();
        if let Err(e) = saved.save() {
            self.push_log(Level::Warn, format!("Thème non enregistré : {e}"));
        }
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

/// Icône et couleur d'un état de version.
fn mark_icon(m: Mark, dark: bool) -> (char, Color32) {
    match m {
        Mark::Good => (style::icon::CHECK, style::OK),
        Mark::Update => (style::icon::UPDATE, style::WARN),
        Mark::Newer => (style::icon::WARNING, style::WARN),
        Mark::Missing => (style::icon::WARNING, style::ERR),
        Mark::Unknown => (style::icon::INFO, style::palette(dark).weak),
        Mark::Checking => (style::icon::SYNC, style::palette(dark).weak),
    }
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
        self.drain(&ctx);

        // Raccourcis clavier (pas pendant la saisie : Ctrl+A sélectionne le texte d'un champ)
        let typing = ctx.egui_wants_keyboard_input();
        let (a, s, r, x, t) = if typing {
            (false, false, false, false, false)
        } else {
            ctx.input(|i| {
                let c = i.modifiers.command;
                (
                    c && i.key_pressed(egui::Key::A),
                    c && i.key_pressed(egui::Key::S),
                    c && i.key_pressed(egui::Key::R),
                    c && i.key_pressed(egui::Key::X),
                    c && i.key_pressed(egui::Key::T),
                )
            })
        };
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
            } else if r && self.tab == Tab::Restore && self.restore_ready() {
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
                    ui.add_enabled_ui(self.restore_ready(), |ui| {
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
                            let _ = std::process::Command::new(crate::util::program_path("notepad")).arg(r).spawn();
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
        let mut recheck = false;
        let pal = style::palette(dark);

        style::card_row(ui, dark, style::icon::SAVE, "Destination", |ui| {
            let w = ui.available_width() - 130.0;
            if ui.add(egui::TextEdit::singleline(&mut self.dest).desired_width(w).margin(egui::Margin::symmetric(10, 6))).changed() {
                self.dest_auto = false;
            }
            if style::icon_button(ui, style::icon::FOLDER, "Parcourir").clicked() {
                if let Some(p) = Self::pick_folder("Dossier de destination") {
                    self.dest = p.display().to_string();
                    self.dest_auto = false;
                }
            }
        });
        ui.add_space(GAP);

        let wifi_before = self.options.wifi;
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
                let apps = &self.apps;
                in_columns(ui, 2, &mut self.profiles, |ui, p| {
                    let avail = p.available();
                    let right =
                        if !avail { "absent".to_string() } else { stats.iter().find(|s| s.path == p.path).map(|s| format_size(s.size)).unwrap_or_default() };
                    // Version et état de mise à jour (la taille, une fois analysée, remplace la version)
                    let state = apps.get(p.name).filter(|s| avail && s.installed.is_some());
                    let (mut right, mut mark, mut tip) = (right, None, String::new());
                    if let Some(s) = state {
                        let (m, t) = appver::update_mark(s);
                        if right.is_empty() {
                            right = s.installed.as_ref().map(|i| i.version.clone()).unwrap_or_default();
                        }
                        mark = Some(mark_icon(m, dark));
                        tip = t;
                    }
                    let r = style::switch_marked(ui, dark, &mut p.selected, p.display, &right, mark, avail);
                    if !tip.is_empty() {
                        r.on_hover_text(tip);
                    }
                });
                ui.horizontal(|ui| {
                    let n = apps.values().filter(|s| appver::update_mark(s).0 == Mark::Update).count();
                    let unknown = apps.values().any(|s| s.installed.as_ref().is_some_and(|i| i.winget.is_some()) && s.latest.is_none());
                    if self.apps_checking {
                        ui.spinner();
                        ui.label(RichText::new("Recherche des mises à jour…").size(12.5).color(pal.weak));
                    } else {
                        match n {
                            0 if unknown => style::chip(ui, "Mises à jour : état inconnu", pal.weak),
                            0 => style::chip(ui, "Applications à jour", style::OK),
                            1 => style::chip(ui, "1 mise à jour disponible", style::WARN),
                            n => style::chip(ui, &format!("{n} mises à jour disponibles"), style::WARN),
                        }
                        recheck = ui.small_button("Vérifier").clicked();
                    }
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
                        (&mut o.icons, "Icônes du bureau", "Positions et taille des icônes du bureau"),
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
                        (
                            &mut o.update_apps,
                            "Mettre à jour les applications",
                            "Même version sur les deux postes (navigateurs, Thunderbird ; Outlook : écart signalé)",
                        ),
                    ],
                );
            });
        });
        if self.options.wifi != wifi_before {
            self.wifi_auto = false;
        }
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
        if recheck {
            let ctx = ui.ctx().clone();
            self.check_apps(&ctx);
        }
    }

    fn ui_restore(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let dark = self.dark;
        let pal = style::palette(dark);
        style::card(ui, dark, Some(style::icon::FOLDER), "Sauvegarde à restaurer", |ui| {
            ui.horizontal(|ui| {
                let w = ui.available_width() - 130.0;
                if ui.add(egui::TextEdit::singleline(&mut self.source).desired_width(w).margin(egui::Margin::symmetric(10, 6))).changed() {
                    self.source_changed(true);
                }
                if style::icon_button(ui, style::icon::FOLDER, "Parcourir").clicked() {
                    if let Some(p) = Self::pick_folder("Dossier de la sauvegarde") {
                        self.source = p.display().to_string();
                        self.source_changed(false);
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
                        self.source_changed(false);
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
            self.check_source(ctx);
            if self.source_pending || self.source_checked != self.source {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Vérification de la sauvegarde…").color(pal.weak));
                });
            } else if !self.source_info.is_empty() {
                let warn = self.source_info.starts_with('⚠') || self.source_info.starts_with("Dossier introuvable");
                ui.label(RichText::new(&self.source_info).color(if warn { style::WARN } else { pal.weak }));
            }
        });
        ui.add_space(GAP);
        if !self.saved_apps.is_empty() {
            style::card(ui, dark, Some(style::icon::APPS), "Versions des applications", |ui| {
                egui::Grid::new("versions").num_columns(4).spacing([28.0, 4.0]).show(ui, |ui| {
                    for h in ["Application", "Ancien poste", "Ce poste", "État"] {
                        ui.label(RichText::new(h).size(12.5).color(pal.weak));
                    }
                    ui.end_row();
                    for (name, display, old) in &self.saved_apps {
                        let state = self.apps.get(name);
                        let now = state.and_then(|s| s.installed.as_ref()).map(|i| i.version.as_str());
                        let (mark, text) = match state {
                            None => (Mark::Checking, "…"),
                            Some(_) => appver::match_mark(old.as_deref(), now),
                        };
                        ui.label(*display);
                        ui.label(old.as_deref().unwrap_or("inconnue"));
                        ui.label(now.unwrap_or("—"));
                        ui.horizontal(|ui| {
                            let (c, color) = mark_icon(mark, dark);
                            ui.label(style::icon_text(c, 13.0).color(color));
                            ui.label(RichText::new(text).color(color));
                        });
                        ui.end_row();
                    }
                });
            });
            ui.add_space(GAP);
        }
        let o = &mut self.restore_options;
        style::card(ui, dark, Some(style::icon::SETTINGS), "Éléments à restaurer", |ui| {
            switches(
                ui,
                dark,
                3,
                &mut [
                    (&mut self.restore_profiles, "Profils (navigateurs, messagerie)", ""),
                    (&mut o.wallpaper, "Fond d'écran", ""),
                    (&mut o.icons, "Icônes du bureau", "Positions et taille des icônes du bureau"),
                    (&mut o.resolution, "Résolution d'écran", ""),
                    (&mut o.network_drives, "Remapper les lecteurs réseau", ""),
                    (&mut o.printers, "Réinstaller les imprimantes", "Imprimantes partagées et IP, avec leurs pilotes"),
                    (&mut o.wifi, "Réseaux Wi-Fi", ""),
                    (&mut o.taskbar, "Épinglés (barre, Démarrer)", "Redémarre l'explorateur (la barre des tâches clignote quelques secondes)"),
                    (&mut o.verify, "Vérifier après copie", ""),
                    (&mut o.close_apps, "Fermer les applications", "Navigateurs, Outlook… (évite les fichiers verrouillés)"),
                    (
                        &mut o.update_apps,
                        "Mettre à jour les applications",
                        "Même version sur les deux postes (navigateurs, Thunderbird ; Outlook : écart signalé)",
                    ),
                ],
            );
            admin_hint(ui, dark);
        });
        ui.add_space(GAP);
        ui.horizontal(|ui| {
            ui.label(style::icon_text(style::icon::CHECK, 13.0).color(style::OK));
            ui.label(
                RichText::new(
                    "Rien n'est supprimé : un fichier modifié sur ce poste depuis la sauvegarde est conservé, \
                     les fichiers de configuration remplacés sont gardés à côté (.avant_winbackup).",
                )
                .size(12.5)
                .color(pal.weak),
            );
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
            match self.settings.save() {
                Ok(()) => self.push_log(Level::Info, "Réglages enregistrés (winbackup.json)".into()),
                Err(e) => self.push_log(Level::Error, format!("Réglages non enregistrés : {e}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{fit_in, load_icon, remaining};

    #[test]
    fn window_icon_decodes() {
        let i = load_icon().expect("icône 256 px en PNG RGBA dans logo.ico");
        assert_eq!((i.width, i.height, i.rgba.len()), (256, 256, 256 * 256 * 4));
    }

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
