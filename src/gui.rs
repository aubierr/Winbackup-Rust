//! Interface egui : légère (aucun thread en attente, rafraîchissement seulement pendant une opération).

use crate::appver::{self, AppState, Mark};
use crate::config::{default_backup_root, Settings};
use crate::copy::Shared;
use crate::ops::{self, BackupRequest, Options, Outcome, RestoreRequest, SourceStat};
use crate::paths::{self, SystemFolder};
use crate::profiles::{self, Profile};
use crate::style;
use crate::util::{format_duration, format_size, machine_name, Level};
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
    /// Résultat de l'analyse + espace libre sur la destination
    Stats(Vec<SourceStat>, Option<u64>),
    AppState(&'static str, AppState),
    AppsChecked,
    WifiSaved,
    /// Destination par défaut, une fois le NAS testé (jusqu'à 2 s, hors du fil de l'interface)
    DefaultDest(String),
    SourceChecked(Box<SourceCheck>),
    /// Dernière version publiée de WinBackup : (version, page), `None` si injoignable
    SelfUpdate(Option<(String, String)>),
    Done(Box<Outcome>),
}

/// Recherche d'une nouvelle version de WinBackup (fenêtre « À propos »).
#[derive(Clone, PartialEq)]
enum SelfUpdate {
    Idle,
    Checking,
    UpToDate(String),
    Available { version: String, url: String },
    Failed,
}

/// Ce qu'on sait d'un dossier de sauvegarde (lu en arrière-plan : un NAS éteint ne doit pas figer l'interface).
struct SourceCheck {
    source: String,
    info: String,
    machine: Option<String>,
    user: Option<String>,
    saved_apps: Vec<(&'static str, &'static str, Option<String>)>,
    wifi: bool,
    drives: bool,
}

fn inspect_source(source: &str) -> SourceCheck {
    let root = PathBuf::from(source.trim());
    let given = !source.trim().is_empty();
    let backup = if given { crate::meta::read(&root) } else { None };
    let info = if !given {
        String::new()
    } else if !root.is_dir() {
        "Dossier introuvable".into()
    } else {
        match &backup {
            Some(Ok(b)) => format!(
                "Sauvegarde du {} — poste {} — utilisateur {} — {} dossier(s){}",
                b.date.replace('T', " "),
                b.machine,
                b.user,
                b.folders.len(),
                if b.incomplete { " — ⚠ incomplète (interrompue ou avec des erreurs)" } else { "" }
            ),
            Some(Err(e)) => format!("⚠ {e}"),
            None => format!("⚠ Pas une sauvegarde WinBackup ({} absent)", crate::meta::BACKUP_FILE),
        }
    };
    let backup = backup.and_then(Result::ok);
    SourceCheck {
        source: source.to_string(),
        info,
        machine: backup.as_ref().map(|b| b.machine.clone()).filter(|m| !m.is_empty()),
        user: backup.as_ref().map(|b| b.user.clone()).filter(|u| !u.is_empty()),
        saved_apps: backup.as_ref().map(|b| appver::saved_apps(&root, &b.apps)).unwrap_or_default(),
        wifi: given && crate::extras::backup_has_wifi(&root),
        drives: given && !crate::extras::load_network_drives(&root).is_empty(),
    }
}

/// Renommage d'une sauvegarde (poste ou utilisateur renommé).
struct RenameForm {
    dir: PathBuf,
    old: String,
    machine: String,
    user: String,
    error: String,
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Backup,
    Restore,
    Settings,
}

/// Fermeture de la fenêtre demandée pendant une sauvegarde ou une restauration.
#[derive(PartialEq, Clone, Copy)]
enum Closing {
    No,
    /// Question posée à l'utilisateur ; l'opération continue
    Asked,
    /// Opération en cours d'arrêt : la fenêtre se ferme dès qu'elle est terminée
    Stopping,
}

/// Sauvegarde en attente : chaque confirmation encore à demander est levée quand l'utilisateur répond.
struct PendingBackup {
    req: BackupRequest,
    /// Navigateurs dont les mots de passe ne sont pas repris (vide = rien à confirmer)
    passwords: Vec<(&'static str, &'static str, &'static str)>,
    ask_wifi: bool,
    /// La destination contient la sauvegarde de quelqu'un d'autre, à confirmer
    overwrite: Option<Overwrite>,
    /// Case « je confirme » cochée
    overwrite_ack: bool,
}

/// Sauvegarde déjà présente dans la destination, qui n'est pas celle de ce poste et de cet utilisateur.
struct Overwrite {
    /// « POSTE / utilisateur » de la sauvegarde existante (vide si ce n'est pas une sauvegarde WinBackup)
    who: String,
    date: String,
    kind: Existing,
}

/// Ce que contient déjà le dossier de destination.
#[derive(Clone, Copy, PartialEq)]
enum Existing {
    /// Sauvegarde faite par une autre installation de Windows (l'ancien poste ?) : c'est sans doute une restauration
    /// qu'il faut
    OtherInstall,
    /// Sauvegarde d'un autre poste ou d'un autre utilisateur
    OtherOwner,
    /// Sa propre sauvegarde : mise à jour ; `mirror` : les fichiers supprimés du poste en seront retirés
    /// (`mixed` : jamais, d'autres fichiers que les siens s'y trouvent)
    Own { mirror: bool, mixed: bool },
    /// Des fichiers qui ne sont pas une sauvegarde WinBackup (ou une sauvegarde illisible)
    Foreign,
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
    source_user: Option<String>,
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
    /// Zone utile de l'écran (taille, origine, en points à l'échelle 1)
    screen: Option<([f32; 2], [f32; 2])>,
    /// Hauteur de la fenêtre pas encore ajustée au contenu (premières images)
    fit_pending: bool,
    /// Hauteur (points) de l'onglet le plus haut avec son titre : la fenêtre = cette hauteur + panneaux du bas
    base_h: f32,
    /// Hauteur des panneaux du bas (progression, journal) prise en compte par la taille actuelle de la fenêtre
    bottom_applied: f32,
    /// Taille intérieure donnée à la fenêtre (points de l'écran) ; une autre taille = redimensionnée à la main
    expected: Option<[f32; 2]>,
    /// Fenêtre redimensionnée à la main ou agrandie : sa taille n'est plus recalculée, seulement allongée ou
    /// raccourcie quand un panneau du bas apparaît ou disparaît
    user_sized: bool,
    /// Images depuis le dernier ajustement (on attend que la fenêtre ait pris sa nouvelle taille)
    frames: u32,
    show_log: bool,
    show_analysis: bool,
    /// Sauvegarde demandée, en attente des confirmations (mots de passe, Wi-Fi)
    pending_backup: Option<PendingBackup>,
    /// Restauration demandée, en attente de confirmation
    pending_restore: Option<RestoreRequest>,
    /// Case « je confirme » cochée (sauvegarde d'un autre poste et d'un autre utilisateur)
    restore_ack: bool,
    /// Espace libre sur la destination, mesuré avec l'analyse
    analysis_free: Option<u64>,
    restore_profiles: bool,
    log: Vec<(Level, String)>,
    stats: Vec<SourceStat>,
    /// Volume de la sélection d'après la dernière analyse (0 = inconnu) : total de la barre avant la mesure complète
    estimate: u64,
    /// Fenêtre « À propos » ouverte
    about: bool,
    closing: Closing,
    self_update: SelfUpdate,
    /// Fenêtre « Renommer la sauvegarde » ouverte
    rename: Option<RenameForm>,
    /// Consigne après l'ouverture d'une page interne de navigateur (adresse copiée, à coller)
    link_hint: Option<String>,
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
    /// Fenêtre native, pour colorer sa barre de titre
    hwnd: isize,
}

/// Onglet d'ouverture demandé en ligne de commande : `--onglet restauration` (ou `reglages`, `sauvegarde`). Pratique
/// pour un raccourci sur le nouveau poste ; un argument inconnu est ignoré.
fn start_tab(args: impl Iterator<Item = String>) -> Option<Tab> {
    let args: Vec<String> = args.collect();
    let name = args.windows(2).find(|w| w[0].eq_ignore_ascii_case("--onglet")).map(|w| w[1].to_lowercase())?;
    match name.as_str() {
        "sauvegarde" => Some(Tab::Backup),
        "restauration" => Some(Tab::Restore),
        "reglages" | "réglages" => Some(Tab::Settings),
        _ => None,
    }
}

pub fn run() {
    let (settings, settings_warning) = Settings::load_checked();
    let fit = fit_to_screen();
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size(fit.size)
        .with_min_inner_size(fit.min_size)
        .with_title(format!("WinBackup {}", env!("CARGO_PKG_VERSION")));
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
            app.screen = fit.screen;
            if let Some(tab) = start_tab(std::env::args().skip(1)) {
                app.tab = tab;
            }
            cc.egui_ctx.set_zoom_factor(fit.zoom);
            if let Some(w) = settings_warning {
                app.push_log(Level::Warn, w);
            }
            Ok(Box::new(app))
        }),
    );
    if let Err(e) = res {
        // Pas d'OpenGL (très vieux poste, pilote graphique absent ou défectueux) : sauvegarde possible en mode console
        let answer = rfd::MessageDialog::new()
            .set_title("WinBackup")
            .set_description(format!(
                "Impossible d'ouvrir l'interface graphique ({e}).\n\nInstallez le pilote de la carte graphique (OpenGL 2 ou plus) \
                 puis relancez WinBackup.\n\nLancer quand même une sauvegarde de ce poste, sans interface graphique ?"
            ))
            .set_level(rfd::MessageLevel::Error)
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        if answer == rfd::MessageDialogResult::Yes {
            std::process::exit(crate::cli::run_backup(None));
        }
    }
}

/// Taille de la fenêtre au démarrage, en points (unités egui, mise à l'échelle Windows déjà déduite).
struct Fit {
    size: [f32; 2],
    min_size: [f32; 2],
    pos: Option<[f32; 2]>,
    /// Zone utile de l'écran (taille, origine) : la fenêtre y est recentrée une fois ajustée à son contenu
    screen: Option<([f32; 2], [f32; 2])>,
    /// Échelle de l'interface : < 1 quand l'écran est trop petit pour la mise en page normale
    zoom: f32,
}

/// Taille d'ouverture (points à l'échelle 1), avant l'ajustement de la hauteur au contenu des onglets.
/// Largeur : assez pour que chaque carte tienne sur deux colonnes (listes deux fois moins hautes).
const BASE_SIZE: [f32; 2] = [1240.0, 780.0];
/// Échelle minimale : en dessous, le texte deviendrait illisible (on fait alors défiler)
const MIN_ZOOM: f32 = 0.6;
/// Largeur du contenu (sans la barre latérale et les marges) : au-delà, il est centré
const CONTENT_W: f32 = BASE_SIZE[0] - 180.0 - 36.0;
/// Hauteur fixe du panneau de progression (la fenêtre ne change pas de taille à chaque ligne)
const PROGRESS_H: f32 = 56.0;
const MIN_SIZE: [f32; 2] = [860.0, 480.0];
/// Marge pour la barre de titre et les bords (les tailles egui sont celles de l'intérieur de la fenêtre)
const FRAME: [f32; 2] = [16.0, 40.0];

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
        return Fit { size: BASE_SIZE, min_size: MIN_SIZE, pos: None, screen: None, zoom: 1.0 };
    }
    let area = [(r.right - r.left) as f32 / scale, (r.bottom - r.top) as f32 / scale];
    // Écran moins large que la mise en page : tout est réduit d'autant (la hauteur est ajustée ensuite)
    let zoom = start_zoom(area);
    Fit { zoom, ..fit_in(area, [r.left as f32 / scale, r.top as f32 / scale], [BASE_SIZE[0] * zoom, BASE_SIZE[1] * zoom]) }
}

fn start_zoom(area: [f32; 2]) -> f32 {
    ((area[0] - FRAME[0]) / BASE_SIZE[0]).clamp(MIN_ZOOM, 1.0)
}

/// Fenêtre de la taille voulue (le contenu), réduite si l'écran est plus petit, centrée dans la zone utile.
fn fit_in(area: [f32; 2], origin: [f32; 2], want: [f32; 2]) -> Fit {
    let avail = [(area[0] - FRAME[0]).max(400.0), (area[1] - FRAME[1]).max(300.0)];
    let size = [want[0].min(avail[0]), want[1].min(avail[1])];
    let min_size = [MIN_SIZE[0].min(size[0]), MIN_SIZE[1].min(size[1])];
    let pos = [origin[0] + (area[0] - size[0] - FRAME[0]) / 2.0, origin[1] + (area[1] - size[1] - FRAME[1]) / 2.0];
    Fit { size, min_size, pos: Some([pos[0].max(origin[0]), pos[1].max(origin[1])]), screen: Some((area, origin)), zoom: 1.0 }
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
        // Taille du texte fixée à l'ouverture : pas de zoom au clavier (Ctrl+plus / Ctrl+moins)
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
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
            source_user: None,
            rename: None,
            link_hint: None,
            source_pending: false,
            source_edited: None,
            settings,
            tab: Tab::Backup,
            folders: paths::default_system_folders(),
            // Profils présents sur ce poste : cochés par défaut, sauf Edge (installé partout, souvent inutilisé)
            profiles: profiles::all_profiles()
                .into_iter()
                .map(|mut p| {
                    p.selected = p.available() && p.name != "Edge";
                    p
                })
                .collect(),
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
            screen: None,
            fit_pending: true,
            base_h: 0.0,
            bottom_applied: 0.0,
            expected: None,
            user_sized: false,
            frames: 0,
            show_log: false,
            show_analysis: false,
            pending_backup: None,
            pending_restore: None,
            restore_ack: false,
            analysis_free: None,
            restore_profiles: true,
            log: Vec::new(),
            stats: Vec::new(),
            estimate: 0,
            about: false,
            closing: Closing::No,
            self_update: SelfUpdate::Idle,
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
            hwnd: style::window_handle(cc),
        };
        // Avant le premier affichage : la barre de titre apparaît directement aux bonnes couleurs
        style::paint_title_bar(app.hwnd, dark);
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
        if l == Level::Error {
            self.show_log = true;
        }
        self.log.push((l, m));
        if self.log.len() > MAX_LOG_LINES {
            self.log.drain(..500);
        }
    }

    /// Ouvre la page d'une application (page interne dans le navigateur concerné, sinon site de l'éditeur). Si
    /// le navigateur est introuvable, son site de téléchargement est ouvert ; en dernier recours, l'adresse est copiée.
    fn open_page(&mut self, ctx: &egui::Context, app: &str, display: &str, page: profiles::Page) {
        // Page interne : le navigateur ne l'ouvre pas lui-même, l'adresse est copiée (avant son ouverture) pour être collée
        let copied = matches!(page, profiles::Page::InApp(_)) && crate::util::copy_text(page.url());
        if profiles::open_page(app, page) {
            if let profiles::Page::InApp(url) = page {
                let hint = if copied {
                    format!("{display} ouvert, adresse copiée : dans {display}, Ctrl+L puis Ctrl+V et Entrée")
                } else {
                    format!("{display} ouvert : tapez {url} dans la barre d'adresse")
                };
                self.push_log(Level::Info, format!("{hint} ({url})"));
                self.link_hint = Some(hint);
            }
            return;
        }
        let fallback = matches!(page, profiles::Page::InApp(_)).then(|| profiles::download_page(app, false)).flatten();
        if let Some(web) = fallback.filter(|w| crate::util::shell_open(w, None)) {
            self.push_log(Level::Warn, format!("{display} introuvable sur ce poste : site de l'éditeur ouvert ({web})"));
            return;
        }
        ctx.copy_text(page.url().to_string());
        self.push_log(Level::Warn, format!("Ouverture impossible : adresse copiée, à coller dans {display} ({})", page.url()));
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
        self.estimate = 0;
    }

    fn start_analyze(&mut self, ctx: &egui::Context) {
        let sources = self.selected_sources();
        if sources.is_empty() {
            self.push_log(Level::Warn, "Aucun dossier sélectionné".into());
            return;
        }
        self.begin("Analyse");
        self.show_analysis = true;
        self.push_log(Level::Info, "Analyse des tailles…".into());
        let (tx, ctx, shared) = (self.tx.clone(), ctx.clone(), self.shared.clone());
        let dest = PathBuf::from(self.dest.trim());
        std::thread::spawn(move || {
            let stats = ops::analyze(&sources, &shared);
            let free = crate::util::free_space(&dest);
            let _ = tx.send(Msg::Stats(stats, free));
            ctx.request_repaint();
        });
    }

    fn start_backup(&mut self) {
        let req = BackupRequest {
            dest: PathBuf::from(self.dest.trim()),
            folders: self.folders.iter().filter(|f| f.selected && f.available()).cloned().collect(),
            custom: self.custom.clone(),
            profiles: self.profiles.iter().filter(|p| p.selected && p.available()).cloned().collect(),
            options: self.options.clone(),
            other_install_ok: false,
        };
        if req.folders.is_empty() && req.custom.is_empty() && req.profiles.is_empty() {
            self.push_log(Level::Warn, "Rien à sauvegarder : sélectionnez au moins un dossier ou un profil".into());
            return;
        }
        // Confirmations dans des fenêtres de l'application (mots de passe des navigateurs, Wi-Fi en clair)
        let passwords = profiles::password_pages(&req.profiles);
        let ask_wifi = req.options.wifi;
        let (me, me_user) = (machine_name(), crate::util::user_name());
        let my_id = crate::util::machine_id();
        // Dossier de destination déjà rempli : toujours confirmé, avec ce qu'il contient
        let has_files = std::fs::read_dir(&req.dest).is_ok_and(|mut d| d.next().is_some());
        let overwrite = match crate::meta::read(&req.dest) {
            Some(Ok(b)) => {
                // Même nom ou pas : une autre installation de Windows, c'est l'ancien poste (ou un autre)
                let other_install = !b.machine_id.is_empty() && !my_id.is_empty() && b.machine_id != my_id;
                let other_name = !b.machine.eq_ignore_ascii_case(&me) || !b.user.eq_ignore_ascii_case(&me_user);
                let kind = if other_install {
                    Existing::OtherInstall
                } else if other_name {
                    Existing::OtherOwner
                } else {
                    // Même règle que la sauvegarde : miroir pour la même installation et le même utilisateur
                    Existing::Own { mirror: !b.machine_id.is_empty() && b.machine_id == my_id && !b.mixed, mixed: b.mixed }
                };
                let date = b.date.replace('T', " ");
                Some(Overwrite { who: format!("{} / {}", b.machine, b.user), date: date.get(..16).unwrap_or(&date).to_string(), kind })
            }
            Some(Err(_)) => Some(Overwrite { who: String::new(), date: String::new(), kind: Existing::Foreign }),
            None if has_files => Some(Overwrite { who: String::new(), date: String::new(), kind: Existing::Foreign }),
            None => None,
        };
        self.pending_backup = Some(PendingBackup { req, passwords, ask_wifi, overwrite, overwrite_ack: false });
    }

    fn run_backup(&mut self, ctx: &egui::Context, req: BackupRequest) {
        let estimate = self.selected_sources().iter().map(|(_, p, _)| self.stats.iter().find(|s| &s.path == p).map_or(0, |s| s.size)).sum();
        self.begin("Sauvegarde");
        self.estimate = estimate;
        self.push_log(Level::Info, format!("Sauvegarde vers {}", req.dest.display()));
        self.spawn_operation(ctx, move |settings, shared, log| ops::backup(&req, settings, shared, log));
    }

    /// Exécute une sauvegarde ou une restauration hors du fil de l'interface ; journal et bilan reviennent par messages.
    fn spawn_operation(&self, ctx: &egui::Context, op: impl FnOnce(&Settings, &Arc<Shared>, ops::LogFn) -> Outcome + Send + 'static) {
        let (tx, ctx, shared, settings) = (self.tx.clone(), ctx.clone(), self.shared.clone(), self.settings.clone());
        std::thread::spawn(move || {
            let (tx2, ctx2) = (tx.clone(), ctx.clone());
            let log = move |l: Level, m: String| {
                let _ = tx2.send(Msg::Log(l, m));
                ctx2.request_repaint();
            };
            let out = op(&settings, &shared, &log);
            let _ = tx.send(Msg::Done(Box::new(out)));
            ctx.request_repaint();
        });
    }

    /// Sauvegarde choisie contrôlée (valeurs par défaut appliquées) : la restauration peut être lancée.
    fn restore_ready(&self) -> bool {
        !self.source.trim().is_empty() && self.source_checked == self.source && !self.source_pending
    }

    fn start_restore(&mut self) {
        if !self.restore_ready() {
            self.push_log(Level::Warn, "Sauvegarde en cours de vérification : relancez la restauration dans un instant".into());
            return;
        }
        // Restaurer remplace des fichiers de ce poste : toujours confirmé, avec la sauvegarde concernée
        self.restore_ack = false;
        self.pending_restore =
            Some(RestoreRequest { source: PathBuf::from(self.source.trim()), options: self.restore_options.clone(), restore_profiles: self.restore_profiles });
    }

    fn run_restore(&mut self, ctx: &egui::Context, req: RestoreRequest) {
        self.begin("Restauration");
        self.push_log(Level::Info, format!("Restauration depuis {}", req.source.display()));
        self.spawn_operation(ctx, move |settings, shared, log| ops::restore(&req, settings, shared, log));
    }

    /// Versions installées et dernières publiées (sites officiels des éditeurs), en arrière-plan. Rien n'est installé.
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
            let found: Vec<_> = names.iter().copied().zip(appver::installed_all(&names)).collect();
            // Outlook : mise à jour gérée par Office, pas de version publiée à consulter
            let checked = |i: &Option<appver::Installed>| i.as_ref().filter(|i| i.tracked).cloned();
            for (n, i) in &found {
                send(n, AppState { installed: i.clone(), latest: None, checking: checked(i).is_some() });
            }
            // Un site lent ne retarde pas les autres : chaque réponse est affichée dès qu'elle arrive
            std::thread::scope(|s| {
                for (n, i) in &found {
                    if let Some(inst) = checked(i) {
                        let send = &send;
                        s.spawn(move || send(n, AppState { installed: i.clone(), latest: crate::official::latest(n, &inst), checking: false }));
                    }
                }
            });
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
                        self.source_user = c.user;
                        self.saved_apps = c.saved_apps;
                    }
                }
                Msg::AppsChecked => self.apps_checking = false,
                Msg::SelfUpdate(r) => {
                    let current = env!("CARGO_PKG_VERSION");
                    self.self_update = match r {
                        None => SelfUpdate::Failed,
                        Some((v, url)) if appver::compare(&v, current) == std::cmp::Ordering::Greater => {
                            self.push_log(Level::Info, format!("WinBackup {v} est disponible (version actuelle {current}) : {url}"));
                            SelfUpdate::Available { version: v, url }
                        }
                        Some((v, _)) => SelfUpdate::UpToDate(v),
                    };
                }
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
                Msg::Stats(s, free) => {
                    self.analysis_free = free;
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
        crate::style::paint_title_bar(self.hwnd, dark);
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
/// Hauteur du journal (lignes visibles)
const LOG_HEIGHT: f32 = 7.0 * LOG_LINE;

/// Répartit une liste en `n` colonnes (lecture de haut en bas), une seule si la place manque.
fn in_columns<T>(ui: &mut egui::Ui, n: usize, items: &mut [T], mut f: impl FnMut(&mut egui::Ui, &mut T)) {
    let n = n.clamp(1, (ui.available_width() / 220.0).max(1.0) as usize);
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

/// Nombre avec séparateur de milliers (espace fine insécable) : 153 262.
fn group_digits(n: u64) -> String {
    let d = n.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push('\u{202F}');
        }
        out.push(c);
    }
    out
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

/// Consigne affichée après l'ouverture d'une page interne de navigateur.
fn paste_hint(ui: &mut egui::Ui, dark: bool, hint: &Option<String>) {
    if let Some(h) = hint {
        ui.add_space(6.0);
        style::notice(ui, dark, style::icon::INFO, style::ACCENT, h.as_str());
    }
}

/// Ouvre une page web dans le navigateur par défaut ; à défaut, copie son adresse.
fn open_web(ctx: &egui::Context, url: &str) {
    if !crate::util::shell_open(url, None) {
        ctx.copy_text(url.to_string());
    }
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
    /// Appelée avant chaque image, et seule appelée quand la fenêtre est réduite : une fermeture depuis la barre des
    /// tâches doit y être vue.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain(ctx);
        self.watch_close(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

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

        // ── Panneaux du bas, sur toute la largeur : journal (sur demande) et progression (pendant une opération)
        let mut bottom_h = 0.0;
        if self.show_log {
            bottom_h += egui::Panel::bottom("journal")
                .resizable(false)
                .show_separator_line(false)
                .frame(egui::Frame::new().fill(pal.sidebar).inner_margin(egui::Margin::symmetric(18, 8)))
                .show(ui, |ui| self.ui_journal(ui))
                .response
                .rect
                .height();
        }
        if self.busy() && self.running != Some("Analyse") {
            bottom_h += egui::Panel::bottom("progress")
                .resizable(false)
                .show_separator_line(false)
                .frame(egui::Frame::new().fill(pal.sidebar).inner_margin(egui::Margin::symmetric(18, 8)))
                .show(ui, |ui| self.ui_progress(ui))
                .response
                .rect
                .height();
        }

        // ── Barre latérale
        egui::Panel::left("nav")
            .exact_size(180.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(pal.sidebar).inner_margin(egui::Margin::symmetric(14, 18)))
            .show(ui, |ui| self.ui_sidebar(ui, &ctx));

        // ── Contenu
        let central_h = egui::CentralPanel::default().frame(egui::Frame::new().fill(pal.bg).inner_margin(egui::Margin::symmetric(18, 12))).show(ui, |ui| {
            // Fenêtre agrandie : le contenu garde sa largeur normale, centré (pas de colonnes étirées)
            let full = ui.available_rect_before_wrap();
            let w = full.width().min(CONTENT_W);
            let rect = egui::Rect::from_min_size(egui::pos2(full.center().x - w / 2.0, full.min.y), egui::vec2(w, full.height()));
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| self.ui_content(ui, &ctx)).inner
        });
        let (central_need, tab_need, tab_avail) = central_h.inner;
        self.frames += 1;
        if self.frames == 2 {
            // Après la synchronisation du thème par egui (qui redessine la barre de titre à sa façon)
            style::paint_title_bar(self.hwnd, self.dark);
        }
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        // Taille différente de celle donnée par le programme : redimensionnée à la main (ou en cours)
        let zoom = ctx.zoom_factor();
        let actual = ctx.input(|i| i.viewport().inner_rect).map(|r| [r.width() * zoom, r.height() * zoom]);
        let moved = maximized
            || match (self.expected, actual) {
                (Some(e), Some(a)) => (e[0] - a[0]).abs() > 4.0 || (e[1] - a[1]).abs() > 4.0,
                _ => true,
            };
        if !self.fit_pending && self.frames >= 6 {
            self.user_sized |= moved;
        }
        if self.fit_pending {
            // Au démarrage, une fois la mise en page stable : fenêtre = onglet le plus haut, centrée
            if self.frames >= 3 {
                self.fit_pending = false;
                self.base_h = central_need.ceil();
                self.apply_layout(&ctx, bottom_h, true);
            }
        } else if self.frames >= 2 && (bottom_h - self.bottom_applied).abs() > 1.0 {
            // Journal ouvert ou fermé, progression affichée ou retirée : la fenêtre grandit ou rapetisse d'autant
            self.apply_layout(&ctx, bottom_h, false);
        } else if !self.user_sized && !moved && self.frames >= 6 && tab_need > tab_avail + 2.0 && self.can_grow(&ctx, bottom_h) {
            // Un onglet a grandi (versions des applications d'une sauvegarde…) : fenêtre plus haute, tant que
            // l'écran le permet (sinon l'onglet défile ; la taille du texte ne change pas)
            self.base_h += (tab_need - tab_avail).ceil();
            self.apply_layout(&ctx, bottom_h, false);
        }

        if self.show_analysis {
            self.ui_analysis(&ctx);
        }
        if self.pending_backup.is_some() {
            self.ui_confirm_backup(&ctx);
        }
        if self.pending_restore.is_some() {
            self.ui_confirm_restore(&ctx);
        }
        if self.about {
            self.ui_about(&ctx);
        }
        self.ui_closing(&ctx);
        if self.rename.is_some() {
            self.ui_rename(&ctx);
        }
        // eframe est compilé sans presse-papiers ni ouverture de liens (fonctions `clipboard` et `links`, qui
        // alourdiraient l'exe) : ces demandes d'egui (Ctrl+C dans un champ, copier, lien) sont faites ici par Windows.
        let commands = ctx.output_mut(|o| std::mem::take(&mut o.commands));
        for c in commands {
            match c {
                egui::OutputCommand::CopyText(t) => {
                    crate::util::copy_text(&t);
                }
                egui::OutputCommand::OpenUrl(u) => {
                    crate::util::shell_open(&u.url, None);
                }
                _ => {}
            }
        }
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
            if style::icon_button_full(ui, style::icon::INFO, "À propos").clicked() {
                self.about = true;
            }
            let hint = if self.show_log { "Masquer le journal" } else { "Afficher le journal" };
            if style::icon_button_full(ui, style::icon::REPORT, "Journal").on_hover_text(hint).clicked() {
                self.show_log = !self.show_log;
            }
            let (ic, txt) = if self.dark { (style::icon::SUN, "Thème clair") } else { (style::icon::MOON, "Thème sombre") };
            if style::icon_button_full(ui, ic, txt).clicked() {
                let d = !self.dark;
                self.set_theme(ctx, d);
            }
        });
    }

    /// Contenu d'un onglet ; renvoie sa hauteur.
    fn ui_tab(&mut self, tab: Tab, ui: &mut egui::Ui, ctx: &egui::Context, busy: bool) -> f32 {
        ui.add_enabled_ui(!busy, |ui| match tab {
            Tab::Backup => self.ui_backup(ui),
            Tab::Restore => self.ui_restore(ui, ctx),
            Tab::Settings => self.ui_settings(ui),
        })
        .response
        .rect
        .height()
    }

    fn open_rename(&mut self) {
        let dir = PathBuf::from(self.source.trim());
        match crate::meta::read(&dir) {
            Some(Ok(b)) => {
                let machine = if b.machine.is_empty() { crate::util::file_name(&dir) } else { b.machine };
                let old = format!("{machine} / {}", b.user);
                self.rename = Some(RenameForm { dir, old, machine, user: b.user, error: String::new() });
            }
            Some(Err(e)) => self.push_log(Level::Error, e),
            None => self.push_log(Level::Error, format!("Pas une sauvegarde WinBackup : {}", dir.display())),
        }
    }

    fn ui_rename(&mut self, ctx: &egui::Context) {
        let (dark, pal) = (self.dark, style::palette(self.dark));
        let Some(form) = &mut self.rename else { return };
        let subtitle = format!("Actuellement : {}", form.old);
        let head = style::DialogHead { icon: style::icon::FOLDER, tone: style::ACCENT, title: "Renommer la sauvegarde", subtitle: &subtitle };
        let (me, me_user) = (machine_name(), crate::util::user_name());
        let modal = style::dialog(ctx, "rename_backup", dark, head, 460.0, |ui| {
            ui.add(
                egui::Label::new(
                    "Nouveau nom du poste et de l'utilisateur. Le dossier de la sauvegarde prend le nom du poste s'il portait l'ancien ; son contenu n'est pas modifié.",
                )
                .wrap(),
            );
            ui.add_space(10.0);
            egui::Grid::new("rename_grid").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                ui.label("Poste");
                ui.add(egui::TextEdit::singleline(&mut form.machine).desired_width(220.0).margin(egui::Margin::symmetric(8, 4)));
                ui.end_row();
                ui.label("Utilisateur");
                ui.add(egui::TextEdit::singleline(&mut form.user).desired_width(220.0).margin(egui::Margin::symmetric(8, 4)));
                ui.end_row();
            });
            if ui.small_button(format!("Utiliser ce poste ({me} / {me_user})")).clicked() {
                form.machine = me.clone();
                form.user = me_user.clone();
            }
            if !form.error.is_empty() {
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(&form.error).color(style::ERR)).wrap());
            }
            ui.add_space(4.0);
            ui.label(RichText::new(form.dir.display().to_string()).size(12.0).monospace().color(pal.weak));
            style::dialog_buttons(ui, dark, |ui| {
                let go = style::primary_button(ui, style::icon::CHECK, "Renommer").clicked();
                let stop = style::plain_button(ui, "Annuler").clicked();
                (go, stop)
            })
        });
        let (go, stop) = modal.inner;
        if stop || modal.should_close() {
            self.rename = None;
        } else if go {
            let Some(form) = &mut self.rename else { return };
            match ops::rename_backup(&form.dir, &form.machine, &form.user) {
                Ok(new_dir) => {
                    let msg = format!("Sauvegarde renommée : {} → {} / {} ({})", form.old, form.machine.trim(), form.user.trim(), new_dir.display());
                    self.rename = None;
                    self.push_log(Level::Info, msg);
                    self.source = new_dir.display().to_string();
                    self.source_changed(false);
                    // Contrôle refait même si le dossier n'a pas bougé (seul backup.json a changé)
                    self.source_checked.clear();
                    // Liste des sauvegardes trouvées à jour (nouveau nom, nouveau dossier)
                    self.search_backups(ctx);
                }
                Err(e) => form.error = e,
            }
        }
    }

    /// Dernière version de WinBackup, en arrière-plan (réseau lent ou absent : l'interface ne se fige pas).
    fn check_self_update(&mut self, ctx: &egui::Context) {
        if self.self_update == SelfUpdate::Checking {
            return;
        }
        self.self_update = SelfUpdate::Checking;
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::SelfUpdate(crate::official::latest_winbackup()));
            ctx.request_repaint();
        });
    }

    /// Fermer la fenêtre pendant une sauvegarde ou une restauration la couperait net : confirmation demandée, puis arrêt
    /// propre (rapport écrit, sauvegarde marquée incomplète) avant la fermeture. Pendant cet arrêt, une nouvelle
    /// demande ferme sans attendre (partage réseau qui ne répond plus…).
    fn watch_close(&mut self, ctx: &egui::Context) {
        let working = self.busy() && self.running != Some("Analyse");
        if !working {
            if self.closing == Closing::Stopping {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            // Terminée pendant la question : la fenêtre reste ouverte sur le résultat
            self.closing = Closing::No;
            return;
        }
        if self.closing != Closing::Stopping && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            // Fermeture depuis la barre des tâches, fenêtre réduite : la question doit être visible
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.closing = Closing::Asked;
        }
    }

    fn ui_closing(&mut self, ctx: &egui::Context) {
        if self.closing == Closing::No {
            return;
        }
        let dark = self.dark;
        let what = self.running.unwrap_or_default().to_lowercase();
        if self.closing == Closing::Stopping {
            let head = style::DialogHead { icon: style::icon::INFO, tone: style::ACCENT, title: "Arrêt en cours…", subtitle: "" };
            style::dialog(ctx, "closing", dark, head, 420.0, |ui| {
                ui.add(egui::Label::new(format!("WinBackup se fermera dès que la {what} sera arrêtée proprement.")).wrap());
            });
            return;
        }
        let title = format!("Interrompre la {what} ?");
        let head = style::DialogHead { icon: style::icon::WARNING, tone: style::WARN, title: &title, subtitle: "Une opération est en cours" };
        let text = format!("La {what} n'est pas terminée. Si vous fermez maintenant, elle restera incomplète ; vous pourrez la relancer plus tard, elle reprendra où elle en était.");
        let modal = style::dialog(ctx, "closing", dark, head, 460.0, |ui| {
            ui.add(egui::Label::new(text).wrap());
            style::dialog_buttons(ui, dark, |ui| {
                let stay = style::primary_button(ui, style::icon::CHECK, "Continuer").clicked();
                let quit = style::plain_button(ui, "Interrompre et fermer").clicked();
                (stay, quit)
            })
        });
        let (stay, quit) = modal.inner;
        if quit {
            self.shared.cancel.store(true, Relaxed);
            self.closing = Closing::Stopping;
        } else if stay || modal.should_close() {
            self.closing = Closing::No;
        }
    }

    fn ui_about(&mut self, ctx: &egui::Context) {
        let (dark, pal) = (self.dark, style::palette(self.dark));
        let version = format!("Version {}", env!("CARGO_PKG_VERSION"));
        let head = style::DialogHead { icon: style::icon::INFO, tone: style::ACCENT, title: "À propos de WinBackup", subtitle: &version };
        let mut check_update = false;
        let modal = style::dialog(ctx, "about", dark, head, 400.0, |ui| {
            ui.horizontal(|ui| {
                if let Some(logo) = &self.logo {
                    ui.add(egui::Image::new(logo).fit_to_exact_size(egui::vec2(56.0, 56.0)));
                }
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new("WinBackup").size(20.0).strong());
                    ui.add(egui::Label::new(RichText::new(env!("CARGO_PKG_DESCRIPTION")).color(pal.weak)).wrap());
                });
            });
            ui.add_space(12.0);
            style::field_frame(ui, dark, egui::Margin::symmetric(14, 10), |ui| {
                egui::Grid::new("about_grid").num_columns(2).spacing([18.0, 6.0]).show(ui, |ui| {
                    for (k, v) in [("Version", env!("CARGO_PKG_VERSION")), ("Auteur", env!("CARGO_PKG_AUTHORS")), ("Licence", env!("CARGO_PKG_LICENSE"))] {
                        ui.label(RichText::new(k).color(pal.weak));
                        ui.label(RichText::new(v).strong());
                        ui.end_row();
                    }
                });
            });
            ui.add_space(10.0);
            let url = "https://github.com/aubierr/Winbackup-Rust/releases";
            if ui.link(RichText::new("Code source et versions sur GitHub").color(style::ACCENT)).on_hover_text(url).clicked() {
                open_web(ui.ctx(), url);
            }
            ui.add_space(8.0);
            // Mise à jour de WinBackup : rien n'est téléchargé ni remplacé, un lien mène à la nouvelle version
            ui.horizontal_wrapped(|ui| match &self.self_update {
                SelfUpdate::Checking => {
                    ui.spinner();
                    ui.label(RichText::new("Recherche d'une mise à jour…").color(pal.weak));
                }
                SelfUpdate::Idle => {
                    if style::icon_button(ui, style::icon::UPDATE, "Rechercher une mise à jour").clicked() {
                        check_update = true;
                    }
                }
                SelfUpdate::UpToDate(v) => {
                    ui.label(style::icon_text(style::icon::CHECK, 13.0).color(style::OK));
                    ui.label(RichText::new(format!("WinBackup est à jour (dernière version : {v})")).color(style::OK));
                    check_update = ui.small_button("Revérifier").clicked();
                }
                SelfUpdate::Available { version, url } => {
                    ui.label(style::icon_text(style::icon::UPDATE, 13.0).color(style::WARN));
                    ui.label(RichText::new(format!("Version {version} disponible")).color(style::WARN));
                    if ui.link(RichText::new("Télécharger").strong()).on_hover_text(url.as_str()).clicked() {
                        open_web(ui.ctx(), url);
                    }
                }
                SelfUpdate::Failed => {
                    ui.label(style::icon_text(style::icon::WARNING, 13.0).color(style::WARN));
                    ui.label(RichText::new("Recherche impossible (hors ligne ?)").color(style::WARN));
                    check_update = ui.small_button("Réessayer").clicked();
                }
            });
            style::dialog_buttons(ui, dark, |ui| style::plain_button(ui, "Fermer").clicked())
        });
        if check_update {
            self.check_self_update(ctx);
        }
        if modal.inner || modal.should_close() {
            self.about = false;
        }
    }

    /// Confirmations avant une sauvegarde : mots de passe des navigateurs, puis Wi-Fi en clair.
    fn ui_confirm_backup(&mut self, ctx: &egui::Context) {
        let dark = self.dark;
        // D'abord : la destination est-elle déjà remplie (sauvegarde existante ou autres fichiers) ?
        if let Some(pb) = self.pending_backup.as_mut().filter(|pb| pb.overwrite.is_some()) {
            let Some(Overwrite { who, date, kind }) = &pb.overwrite else { return };
            let (who, date, kind) = (who.clone(), date.clone(), *kind);
            let other_install = kind == Existing::OtherInstall;
            let me = format!("{} / {}", machine_name(), crate::util::user_name());
            let dest = pb.req.dest.display().to_string();
            let (icon, tone, title, subtitle) = match kind {
                Existing::OtherInstall => {
                    (style::icon::WARNING, style::ERR, "Sauvegarde de l'ancien poste ?", "Ce dossier a été sauvegardé depuis une autre installation de Windows")
                }
                Existing::OtherOwner => {
                    (style::icon::WARNING, style::ERR, "Sauvegarde existante", "Ce dossier contient la sauvegarde d'un autre poste ou utilisateur")
                }
                Existing::Own { .. } => (style::icon::BACKUP, style::ACCENT, "Mettre à jour la sauvegarde", "Ce dossier contient déjà votre sauvegarde"),
                Existing::Foreign => (style::icon::WARNING, style::WARN, "Dossier déjà rempli", "Ce dossier contient déjà des fichiers"),
            };
            let head = style::DialogHead { icon, tone, title, subtitle };
            let text = match kind {
                Existing::OtherInstall => format!(
                    "Il contient la sauvegarde de {who} du {date}, faite depuis un autre Windows que celui-ci : sans doute \
                     l'ancien poste. Sur le nouveau poste, c'est une restauration qu'il faut lancer. Sauvegarder ici \
                     remplacerait ses fichiers et ses profils de navigateurs par ceux de ce poste ({me})."
                ),
                Existing::OtherOwner => format!(
                    "Il contient la sauvegarde de {who} du {date}. Vos fichiers ({me}) y seront ajoutés et remplaceront \
                     les siens : les deux sauvegardes seront mélangées. Pour les garder séparées, choisissez un autre dossier."
                ),
                Existing::Own { mirror: true, .. } => format!(
                    "Votre sauvegarde du {date} sera mise à jour : les fichiers modifiés depuis seront recopiés, et les \
                     fichiers supprimés de ce poste depuis seront retirés de la sauvegarde."
                ),
                Existing::Own { mixed: true, .. } => format!(
                    "Votre sauvegarde du {date} sera mise à jour : les fichiers modifiés depuis seront recopiés. Ce dossier \
                     contient aussi des fichiers qui ne sont pas les vôtres : rien n'en sera retiré."
                ),
                Existing::Own { mirror: false, .. } => format!(
                    "Votre sauvegarde du {date} sera mise à jour : les fichiers modifiés depuis seront recopiés. Elle a été \
                     faite par une version précédente de WinBackup : rien n'en sera retiré cette fois."
                ),
                Existing::Foreign => "Il contient des fichiers qui ne sont pas une sauvegarde WinBackup. La sauvegarde y sera \
                     ajoutée : rien n'est supprimé, mais un fichier ou dossier de même nom (Documents, Desktop…) serait \
                     complété ou remplacé. Choisissez de préférence un dossier vide."
                    .to_string(),
            };
            let confirm = match kind {
                Existing::OtherInstall | Existing::OtherOwner => format!("Je confirme sauvegarder ce poste dans le dossier de {who}"),
                Existing::Own { .. } => "Je confirme mettre à jour cette sauvegarde".to_string(),
                Existing::Foreign => "Je confirme sauvegarder dans ce dossier déjà rempli".to_string(),
            };
            let notice_icon = if matches!(kind, Existing::Own { .. }) { style::icon::INFO } else { style::icon::WARNING };
            let ack = &mut pb.overwrite_ack;
            let modal = style::dialog(ctx, "confirm_overwrite", dark, head, 500.0, |ui| {
                style::field_frame(ui, dark, egui::Margin::symmetric(12, 8), |ui| {
                    ui.add(egui::Label::new(RichText::new(&dest).monospace()).wrap());
                });
                ui.add_space(10.0);
                style::notice(ui, dark, notice_icon, tone, text);
                ui.add_space(6.0);
                ui.checkbox(ack, confirm);
                let allowed = *ack;
                style::dialog_buttons(ui, dark, |ui| {
                    let (go, restore) = if other_install {
                        let restore = style::primary_button(ui, style::icon::RESTORE, "Restaurer plutôt").clicked();
                        (ui.add_enabled_ui(allowed, |ui| style::plain_button(ui, "Sauvegarder quand même")).inner.clicked(), restore)
                    } else {
                        (ui.add_enabled_ui(allowed, |ui| style::primary_button(ui, style::icon::BACKUP, "Continuer")).inner.clicked(), false)
                    };
                    let stop = style::plain_button(ui, "Annuler").clicked();
                    (go && allowed, restore, stop)
                })
            });
            let (go, restore, stop) = modal.inner;
            if restore {
                // Vers l'onglet Restauration, avec cette sauvegarde choisie
                self.pending_backup = None;
                self.tab = Tab::Restore;
                self.source = dest.clone();
                self.source_changed(false);
                self.source_checked.clear();
                self.push_log(Level::Info, format!("Sauvegarde annulée : restauration de {dest} proposée à la place"));
            } else if stop || modal.should_close() {
                self.pending_backup = None;
                self.push_log(Level::Info, format!("Sauvegarde annulée ({dest} déjà rempli)"));
            } else if go {
                pb.overwrite = None;
                pb.req.other_install_ok = other_install;
                let (level, msg) = match kind {
                    Existing::Own { .. } => (Level::Info, format!("Mise à jour de la sauvegarde confirmée : {dest}")),
                    Existing::Foreign => (Level::Warn, format!("Sauvegarde dans un dossier déjà rempli confirmée : {dest}")),
                    _ => (Level::Warn, format!("Sauvegarde dans le dossier de {who} confirmée : {dest}")),
                };
                self.push_log(level, msg);
            }
            return;
        }
        let Some(pb) = &self.pending_backup else { return };
        enum Answer {
            None,
            Cancel,
            Continue,
            NoWifi,
        }
        let mut answer = Answer::None;
        let mut opened = None;
        if !pb.passwords.is_empty() {
            let head = style::DialogHead {
                icon: style::icon::WARNING,
                tone: style::WARN,
                title: "Mots de passe des navigateurs",
                subtitle: "Ils ne seront pas repris sur le nouveau poste",
            };
            let modal = style::dialog(ctx, "confirm_passwords", dark, head, 470.0, |ui| {
                ui.add(
                    egui::Label::new(
                        "Ils sont chiffrés avec votre compte Windows. Exportez-les avant de continuer \
                         (gestionnaire de mots de passe du navigateur > Exporter), ou activez la synchronisation du navigateur.",
                    )
                    .wrap(),
                );
                ui.add_space(10.0);
                style::field_frame(ui, dark, egui::Margin::symmetric(12, 8), |ui| {
                    for (app, name, url) in &pb.passwords {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(*name).strong());
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let link = ui
                                    .link(RichText::new(*url).monospace())
                                    .on_hover_text(format!("Ouvre {name} et copie l'adresse, à coller dans la barre d'adresse"));
                                if link.clicked() {
                                    opened = Some((*app, *name, *url));
                                }
                            });
                        });
                    }
                });
                paste_hint(ui, dark, &self.link_hint);
                style::dialog_buttons(ui, dark, |ui| {
                    let go = style::primary_button(ui, style::icon::BACKUP, "Continuer").clicked();
                    let stop = style::plain_button(ui, "Annuler").clicked();
                    (go, stop)
                })
            });
            if let Some((app, name, url)) = opened {
                self.open_page(ctx, app, name, profiles::Page::InApp(url));
            }
            let (go, stop) = modal.inner;
            if stop || modal.should_close() {
                answer = Answer::Cancel;
            } else if go {
                answer = Answer::Continue;
            }
            if !matches!(answer, Answer::None) {
                self.link_hint = None;
            }
            match answer {
                Answer::Cancel => {
                    self.pending_backup = None;
                    self.push_log(Level::Warn, "Sauvegarde annulée : exportez d'abord les mots de passe des navigateurs".into());
                }
                Answer::Continue => {
                    if let Some(pb) = &mut self.pending_backup {
                        pb.passwords.clear();
                    }
                }
                _ => {}
            }
            return;
        }
        if pb.ask_wifi {
            let remote = crate::util::is_remote(&pb.req.dest);
            let dest = pb.req.dest.display().to_string();
            let head = style::DialogHead {
                icon: style::icon::WARNING,
                tone: style::WARN,
                title: "Réseaux Wi-Fi",
                subtitle: "Les mots de passe Wi-Fi sont enregistrés en clair",
            };
            let modal = style::dialog(ctx, "confirm_wifi", dark, head, 470.0, |ui| {
                ui.label("Ils seront écrits, lisibles, dans :");
                ui.add_space(4.0);
                style::field_frame(ui, dark, egui::Margin::symmetric(12, 8), |ui| {
                    ui.horizontal(|ui| {
                        ui.label(style::icon_text(style::icon::FOLDER, 14.0).color(style::ACCENT));
                        ui.add(egui::Label::new(RichText::new(&dest).monospace()).wrap());
                    });
                });
                ui.add_space(10.0);
                let warn = if remote {
                    "Dossier réseau : toute personne qui a accès à ce partage pourra les lire. Vérifiez qui peut y accéder."
                } else {
                    "Toute personne qui a accès à ce dossier pourra les lire."
                };
                style::notice(ui, dark, style::icon::WARNING, style::WARN, warn);
                style::dialog_buttons(ui, dark, |ui| {
                    let with = style::primary_button(ui, style::icon::CHECK, "Inclure le Wi-Fi").clicked();
                    let without = style::plain_button(ui, "Sans le Wi-Fi").clicked();
                    let stop = style::plain_button(ui, "Annuler").clicked();
                    (with, without, stop)
                })
            });
            let (with, without, stop) = modal.inner;
            if stop || modal.should_close() {
                answer = Answer::Cancel;
            } else if without {
                answer = Answer::NoWifi;
            } else if with {
                answer = Answer::Continue;
            }
            match answer {
                Answer::Cancel => {
                    self.pending_backup = None;
                    self.push_log(Level::Warn, "Sauvegarde annulée".into());
                }
                Answer::NoWifi => {
                    if let Some(pb) = &mut self.pending_backup {
                        pb.req.options.wifi = false;
                        pb.ask_wifi = false;
                    }
                    self.push_log(Level::Info, "Réseaux Wi-Fi exclus de cette sauvegarde".into());
                }
                Answer::Continue => {
                    if let Some(pb) = &mut self.pending_backup {
                        pb.ask_wifi = false;
                    }
                }
                Answer::None => {}
            }
            return;
        }
        // Tout est confirmé
        if let Some(pb) = self.pending_backup.take() {
            self.run_backup(ctx, pb.req);
        }
    }

    /// Confirmation avant une restauration (remplace des fichiers de ce poste).
    fn ui_confirm_restore(&mut self, ctx: &egui::Context) {
        let (dark, pal) = (self.dark, style::palette(self.dark));
        let me = machine_name();
        let other = self.source_machine.clone().filter(|m| !m.eq_ignore_ascii_case(&me));
        // Autre poste et autre utilisateur : sans doute pas la bonne sauvegarde, confirmation explicite exigée
        let me_user = crate::util::user_name();
        let stranger = match (&other, &self.source_user) {
            (Some(m), Some(u)) if !u.eq_ignore_ascii_case(&me_user) => Some(format!("{m} / {u}")),
            _ => None,
        };
        let ack = &mut self.restore_ack;
        let subtitle = format!("Sur ce poste : {me}");
        let head = style::DialogHead { icon: style::icon::RESTORE, tone: style::ACCENT, title: "Restaurer la sauvegarde", subtitle: &subtitle };
        let (source, info) = (self.source.trim().to_string(), self.source_info.clone());
        let modal = style::dialog(ctx, "confirm_restore", dark, head, 480.0, |ui| {
            style::field_frame(ui, dark, egui::Margin::symmetric(12, 8), |ui| {
                ui.horizontal(|ui| {
                    ui.label(style::icon_text(style::icon::FOLDER, 14.0).color(style::ACCENT));
                    ui.add(egui::Label::new(RichText::new(&source).monospace()).wrap());
                });
                if !info.is_empty() {
                    ui.add(egui::Label::new(RichText::new(&info).size(12.5).color(pal.weak)).wrap());
                }
            });
            ui.add_space(10.0);
            if let Some(who) = &stranger {
                style::notice(
                    ui,
                    dark,
                    style::icon::WARNING,
                    style::ERR,
                    format!(
                        "Cette sauvegarde vient d'un autre poste et d'un autre utilisateur ({who}). Ses fichiers, navigateurs et réglages remplaceront les vôtres ({me} / {me_user})."
                    ),
                );
                ui.add_space(6.0);
                ui.checkbox(ack, format!("Je confirme restaurer la sauvegarde de {who}"));
                ui.add_space(8.0);
            } else if let Some(m) = &other {
                style::notice(ui, dark, style::icon::WARNING, style::WARN, format!("Cette sauvegarde vient d'un autre poste ({m})."));
                ui.add_space(8.0);
            }
            style::notice(
                ui,
                dark,
                style::icon::CHECK,
                style::OK,
                "Les fichiers modifiés sur ce poste depuis la sauvegarde sont conservés ; les autres sont remplacés par ceux de la sauvegarde.",
            );
            let allowed = stranger.is_none() || *ack;
            style::dialog_buttons(ui, dark, |ui| {
                let go = ui.add_enabled_ui(allowed, |ui| style::primary_button(ui, style::icon::RESTORE, "Restaurer")).inner.clicked();
                let stop = style::plain_button(ui, "Annuler").clicked();
                (go && allowed, stop)
            })
        });
        let (go, stop) = modal.inner;
        if stop || modal.should_close() {
            self.pending_restore = None;
            self.push_log(Level::Info, "Restauration annulée".into());
        } else if go {
            if let Some(req) = self.pending_restore.take() {
                self.run_restore(ctx, req);
            }
        }
    }

    /// Fenêtre = mise en page (largeur fixe en points, hauteur `base_h` + panneaux du bas) à l'échelle choisie à
    /// l'ouverture. `center` : premier ajustement (choix de l'échelle, fenêtre centrée) ; sinon le haut reste en
    /// place (remontée seulement si le bas sortirait de l'écran).
    fn apply_layout(&mut self, ctx: &egui::Context, bottom_h: f32, center: bool) {
        let delta = bottom_h - self.bottom_applied;
        self.bottom_applied = bottom_h;
        self.frames = 0;
        let Some((area, origin)) = self.screen else { return };
        if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
            return;
        }
        let avail = [area[0] - FRAME[0], area[1] - FRAME[1]];
        // Points de l'écran (échelle 1) = points de l'interface × zoom
        let old = ctx.zoom_factor();
        // Taille du texte (zoom) choisie une seule fois, à l'ouverture : la mise en page + la bande de progression
        // doivent tenir dans la zone utile. Ensuite elle ne change plus.
        let z = if center { (avail[0] / BASE_SIZE[0]).min(avail[1] / (self.base_h + PROGRESS_H + bottom_h)).clamp(MIN_ZOOM, 1.0) } else { old };
        // Hauteur minimale = tout le contenu (la fenêtre ne peut pas être plus petite que ce qu'elle affiche)
        let min = [(BASE_SIZE[0] * z).min(avail[0]), ((self.base_h + bottom_h) * z).min(avail[1])];
        let size = if self.user_sized {
            // Taille choisie par l'utilisateur : seulement allongée ou raccourcie de la hauteur du panneau
            let Some(cur) = ctx.input(|i| i.viewport().inner_rect) else { return };
            [(cur.width() * old).max(min[0]), (cur.height() * old + delta * old).clamp(min[1], avail[1])]
        } else {
            min
        };
        self.expected = (!self.user_sized).then_some(size);
        let pos = if center {
            fit_in(area, origin, size).pos
        } else {
            ctx.input(|i| i.viewport().outer_rect).map(|r| {
                let (left, top) = (r.min.x * old, r.min.y * old);
                let limit = origin[1] + area[1];
                [left, if top + FRAME[1] + size[1] > limit { (limit - FRAME[1] - size[1]).max(origin[1]) } else { top }]
            })
        };
        if (z - old).abs() > 1e-4 {
            ctx.set_zoom_factor(z);
        }
        // Les commandes de fenêtre sont en points zoomés, convertis avec le zoom actuel (le nouveau ne s'applique
        // qu'à l'image suivante)
        let pts = |v: [f32; 2]| egui::vec2(v[0] / old, v[1] / old);
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(pts(min)));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(pts(size)));
        if let Some(p) = pos {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pts(p).to_pos2()));
        }
    }

    /// Titre, actions et onglet courant ; renvoie (hauteur nécessaire, hauteur de l'onglet, hauteur disponible).
    fn ui_content(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> (f32, f32, f32) {
        let ctx = ctx.clone();
        let top = ui.cursor().min.y;
        let busy = self.busy();
        self.ui_header(ui, &ctx);
        ui.add_space(6.0);
        let tab = self.tab;
        let out = egui::ScrollArea::vertical().id_salt("main").auto_shrink([false, false]).show(ui, |ui| self.ui_tab(tab, ui, &ctx, busy));
        let mut need = out.inner;
        // Ajustement de la fenêtre : les autres onglets sont mesurés aussi (dessinés invisibles)
        if self.fit_pending {
            for t in [Tab::Backup, Tab::Restore, Tab::Settings] {
                if t != tab {
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(out.inner_rect).invisible());
                    need = need.max(self.ui_tab(t, &mut child, &ctx, busy));
                }
            }
        }
        // Hauteur nécessaire (titre + contenu complet + marge du bas), hauteur disponible pour le contenu
        (out.inner_rect.min.y - top + need + 14.0, out.inner, out.inner_rect.height())
    }

    /// La fenêtre peut-elle encore grandir (sans dépasser l'écran) ?
    fn can_grow(&self, ctx: &egui::Context, bottom_h: f32) -> bool {
        self.screen.is_some_and(|(area, _)| (self.base_h + bottom_h) * ctx.zoom_factor() < area[1] - FRAME[1])
    }

    /// Titre de l'onglet, explication, actions et état, sur une ligne.
    fn ui_header(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = style::palette(self.dark);
        let busy = self.busy();
        let (title, sub) = match self.tab {
            Tab::Backup => ("Sauvegarde", "Choisissez ce qui doit être copié, puis lancez la sauvegarde."),
            Tab::Restore => ("Restauration", "Remettez les données d'une sauvegarde sur ce poste. Rien n'est supprimé."),
            Tab::Settings => ("Réglages", "Performance et valeurs par défaut."),
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).size(22.0).strong());
            ui.add_space(8.0);
            // L'explication cède la place aux boutons si la fenêtre est étroite
            let buttons_w = match self.tab {
                Tab::Backup => 400.0,
                Tab::Restore => 330.0,
                Tab::Settings => 160.0,
            };
            let w = (ui.available_width() - buttons_w).max(0.0);
            ui.allocate_ui_with_layout(egui::vec2(w, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(sub).color(pal.weak)).truncate());
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if busy {
                    if style::icon_button(ui, style::icon::CANCEL, "Annuler").clicked() {
                        self.shared.cancel.store(true, Relaxed);
                    }
                } else if let Some(o) = &self.last_outcome {
                    if o.complete() {
                        style::chip(ui, "Terminé", style::OK);
                    } else if o.cancelled {
                        style::chip(ui, "Annulé", style::WARN);
                    } else {
                        style::chip(ui, "Problèmes", style::ERR);
                    }
                    if let Some(r) = o.report.clone() {
                        if style::icon_button(ui, style::icon::REPORT, "Rapport").clicked() {
                            let _ = std::process::Command::new(crate::util::program_path("notepad")).arg(r).spawn();
                        }
                    }
                } else {
                    style::chip(ui, "Prêt", pal.weak);
                }
                ui.add_enabled_ui(!busy, |ui| match self.tab {
                    Tab::Backup => {
                        if style::icon_button(ui, style::icon::SEARCH, "Analyser").clicked() {
                            self.start_analyze(ctx);
                        }
                        if style::primary_button(ui, style::icon::BACKUP, "Sauvegarder").clicked() {
                            self.start_backup();
                        }
                    }
                    Tab::Restore => {
                        ui.add_enabled_ui(self.restore_ready(), |ui| {
                            if style::primary_button(ui, style::icon::RESTORE, "Restaurer").clicked() {
                                self.start_restore();
                            }
                        });
                    }
                    Tab::Settings => {}
                });
            });
        });
    }

    /// Progression de la sauvegarde ou de la restauration (hauteur fixe).
    fn ui_progress(&mut self, ui: &mut egui::Ui) {
        let pal = style::palette(self.dark);
        ui.set_height(PROGRESS_H - 16.0);
        let sh = &self.shared;
        let done_b = sh.done_bytes.load(Relaxed);
        let (scanned_f, done_f, failed) = (sh.scanned_files.load(Relaxed), sh.done_files.load(Relaxed), sh.failed_files.load(Relaxed));
        let what = self.running.unwrap_or("");
        // Total de la barre : mesure complète (en parallèle de la copie) dès qu'elle est connue ;
        // avant, la dernière analyse, sinon le volume des fichiers déjà trouvés (premier chiffre disponible).
        let expected = sh.expected_bytes.load(Relaxed);
        let found_b = sh.scanned_bytes.load(Relaxed);
        let base = if expected > 0 {
            expected
        } else if self.estimate > 0 {
            self.estimate
        } else {
            found_b
        };
        let total = if base > 0 { base.max(found_b).max(done_b) } else { 0 };
        // Barre toujours présente (animée tant que le total n'est pas connu) : hauteur constante
        let frac = if total > 0 { (done_b as f32 / total as f32).clamp(0.0, 1.0) } else { 0.0 };
        let bar = egui::ProgressBar::new(frac).fill(style::ACCENT).desired_height(14.0).corner_radius(egui::CornerRadius::same(7));
        ui.add(if total > 0 { bar.show_percentage() } else { bar.animate(true) });
        ui.horizontal(|ui| {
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
                // Temps restant seulement sur un total fiable (mesure complète ou analyse)
                if let Some(eta) = remaining(if expected > 0 || self.estimate > 0 { total } else { 0 }, done_b, self.speed) {
                    ui.label(RichText::new(format!("reste ≈ {eta}")).color(style::ACCENT));
                }
            }
            if failed > 0 {
                ui.label(RichText::new(format!("{failed} en échec")).color(style::ERR));
            }
        });
    }

    /// Journal, sur toute la largeur de la fenêtre (bouton Journal).
    fn ui_journal(&mut self, ui: &mut egui::Ui) {
        let pal = style::palette(self.dark);
        let dark = self.dark;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Journal").strong());
            ui.label(RichText::new(format!("{} ligne(s)", self.log.len())).size(12.0).color(pal.weak));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(egui::Button::new(style::icon_text(style::icon::CANCEL, 12.0)).small().frame(false)).on_hover_text("Masquer").clicked() {
                    self.show_log = false;
                }
            });
        });
        egui::Frame::new().fill(pal.field).corner_radius(egui::CornerRadius::same(8)).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
            let row_h = ui.text_style_height(&egui::TextStyle::Monospace);
            egui::ScrollArea::vertical()
                .id_salt("log")
                .max_height(LOG_HEIGHT)
                .min_scrolled_height(LOG_HEIGHT)
                .stick_to_bottom(true)
                .auto_shrink([false, false])
                .show_rows(ui, row_h, self.log.len(), |ui, rows| {
                    ui.set_width(ui.available_width());
                    // Une ligne par entrée (hauteur fixe) : texte trop long tronqué, complet au survol
                    for (l, m) in &self.log[rows] {
                        ui.add(egui::Label::new(RichText::new(m).color(level_color(*l, dark)).monospace()).truncate());
                    }
                });
        });
    }

    /// Fenêtre de l'analyse : en cours, puis chiffres clés, détail par dossier et espace libre sur la destination.
    fn ui_analysis(&mut self, ctx: &egui::Context) {
        let (dark, pal) = (self.dark, style::palette(self.dark));
        let running = self.running == Some("Analyse");
        let (size, files) = self.stats.iter().fold((0, 0), |a, x| (a.0 + x.size, a.1 + x.files));
        let subtitle = if running { "Mesure des dossiers sélectionnés…".to_string() } else { format!("{} source(s) mesurée(s)", self.stats.len()) };
        let head = style::DialogHead { icon: style::icon::SEARCH, tone: style::ACCENT, title: "Analyse", subtitle: &subtitle };
        let (mut close, mut backup) = (false, false);
        let modal = style::dialog(ctx, "analysis", dark, head, 520.0, |ui| {
            if running {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Parcours des dossiers en cours…");
                });
                ui.label(RichText::new("Les fichiers sont seulement comptés : rien n'est copié.").size(12.5).color(pal.weak));
                close = style::dialog_buttons(ui, dark, |ui| style::plain_button(ui, "Annuler").clicked());
                if close {
                    self.shared.cancel.store(true, Relaxed);
                }
                return;
            }
            // Chiffres clés
            let free = self.analysis_free;
            ui.columns(3, |c| {
                style::stat_tile(&mut c[0], dark, "Volume à copier", &format_size(size), pal.text);
                style::stat_tile(&mut c[1], dark, "Fichiers", &group_digits(files), pal.text);
                match free {
                    Some(f) => style::stat_tile(&mut c[2], dark, "Libre sur la destination", &format_size(f), if f > size { style::OK } else { style::ERR }),
                    None => style::stat_tile(&mut c[2], dark, "Libre sur la destination", "inconnu", pal.weak),
                }
            });
            if let Some(f) = free {
                ui.add_space(10.0);
                let frac = if f > 0 { size as f32 / f as f32 } else { 1.0 };
                let color = if frac > 1.0 {
                    style::ERR
                } else if frac > 0.8 {
                    style::WARN
                } else {
                    style::ACCENT
                };
                let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 8.0), egui::Sense::hover());
                style::thin_bar(ui, dark, rect, frac, color);
                let txt = if frac > 1.0 {
                    "Espace insuffisant sur la destination".to_string()
                } else {
                    format!("La sauvegarde occupera {:.0} % de l'espace libre", (frac * 100.0).max(1.0))
                };
                ui.label(RichText::new(txt).size(12.5).color(if frac > 1.0 { style::ERR } else { pal.weak }));
            }
            // Détail par dossier, du plus gros au plus petit
            ui.add_space(12.0);
            ui.label(RichText::new("Détail").size(12.5).strong().color(pal.weak));
            ui.add_space(2.0);
            let mut rows: Vec<&SourceStat> = self.stats.iter().collect();
            rows.sort_by(|a, b| b.available.cmp(&a.available).then(b.size.cmp(&a.size)));
            let max = rows.iter().map(|r| r.size).max().unwrap_or(0).max(1);
            let list_h = (ctx.content_rect().height() - 380.0).clamp(110.0, 300.0);
            style::field_frame(ui, dark, egui::Margin::symmetric(12, 6), |ui| {
                egui::ScrollArea::vertical().max_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
                    for x in rows {
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), egui::Sense::hover());
                        let y = rect.center().y;
                        let w = rect.width();
                        let empty = !x.available || x.size == 0;
                        let col = if empty { pal.weak } else { pal.text };
                        let p = ui.painter();
                        p.text(egui::pos2(rect.left(), y), egui::Align2::LEFT_CENTER, &x.name, egui::FontId::proportional(13.5), col);
                        if x.available {
                            let bar = egui::Rect::from_min_size(egui::pos2(rect.left() + w * 0.40, y - 3.0), egui::vec2(w * 0.28, 6.0));
                            style::thin_bar(ui, dark, bar, x.size as f32 / max as f32, style::ACCENT);
                            let p = ui.painter();
                            p.text(
                                egui::pos2(rect.left() + w * 0.83, y),
                                egui::Align2::RIGHT_CENTER,
                                format!("{} fich.", group_digits(x.files)),
                                egui::FontId::proportional(12.0),
                                pal.weak,
                            );
                            p.text(egui::pos2(rect.right() - 4.0, y), egui::Align2::RIGHT_CENTER, format_size(x.size), egui::FontId::proportional(13.5), col);
                        } else {
                            p.text(egui::pos2(rect.right() - 4.0, y), egui::Align2::RIGHT_CENTER, "absent", egui::FontId::proportional(12.5), style::WARN);
                        }
                    }
                });
            });
            (close, backup) = style::dialog_buttons(ui, dark, |ui| {
                let b = style::primary_button(ui, style::icon::BACKUP, "Sauvegarder").clicked();
                let c = style::plain_button(ui, "Fermer").clicked();
                (c, b)
            });
        });
        // Fermer pendant la mesure l'arrête
        let dismissed = modal.should_close();
        if dismissed && running {
            self.shared.cancel.store(true, Relaxed);
        }
        if close || backup || dismissed {
            self.show_analysis = false;
        }
        if backup {
            self.start_backup();
        }
    }

    fn ui_backup(&mut self, ui: &mut egui::Ui) {
        let dark = self.dark;
        let mut recheck = false;
        let mut update = None;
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
            cols[0].add_space(GAP);
            let o = &mut self.options;
            style::card(&mut cols[0], dark, Some(style::icon::CHECK), "Fiabilité", |ui| {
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
                    let unknown = apps.values().any(|s| s.installed.as_ref().is_some_and(|i| i.tracked) && s.latest.is_none());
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
                // Lien vers la mise à jour de chaque application en retard
                let outdated: Vec<(&'static str, &'static str, profiles::Page)> = self
                    .profiles
                    .iter()
                    .filter_map(|p| {
                        let s = apps.get(p.name).filter(|s| appver::update_mark(s).0 == Mark::Update)?;
                        let esr = s.installed.as_ref().is_some_and(|i| i.esr);
                        Some((p.name, p.display, profiles::update_page(p.name, esr)?))
                    })
                    .collect();
                if !self.apps_checking && !outdated.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(style::icon_text(style::icon::UPDATE, 13.0).color(style::WARN));
                        ui.label(RichText::new("Mettre à jour :").size(12.5).color(pal.weak));
                        for (app, display, page) in outdated {
                            let tip = match page {
                                profiles::Page::InApp(u) => format!("Ouvre {display} et copie {u}, à coller dans la barre d'adresse (la mise à jour démarre)"),
                                profiles::Page::Web(u) => format!("Télécharger la dernière version : {u}"),
                            };
                            if ui.link(RichText::new(display).size(12.5)).on_hover_text(tip).clicked() {
                                update = Some((app, display, page));
                            }
                        }
                    });
                    paste_hint(ui, dark, &self.link_hint);
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(style::icon_text(style::icon::WARNING, 13.0).color(style::WARN));
                    ui.label(
                        RichText::new("Mots de passe des navigateurs non sauvegardés : exportez-les avant (ex. chrome://password-manager).")
                            .size(12.5)
                            .color(pal.weak),
                    );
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
        });
        if self.options.wifi != wifi_before {
            self.wifi_auto = false;
        }
        if recheck {
            let ctx = ui.ctx().clone();
            self.check_apps(&ctx);
        }
        if let Some((app, display, page)) = update {
            let ctx = ui.ctx().clone();
            self.open_page(&ctx, app, display, page);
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
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&self.source_info).color(if warn { style::WARN } else { pal.weak }));
                    if !warn
                        && ui.small_button("Renommer…").on_hover_text("Le poste ou l'utilisateur a changé de nom (ex. POSTE3/p3 devient POSTE5/p5)").clicked()
                    {
                        self.open_rename();
                    }
                });
            }
        });
        ui.add_space(GAP);
        let mut open = None;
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
                        let esr = state.and_then(|s| s.installed.as_ref()).is_some_and(|i| i.esr);
                        // Application à mettre à jour ou à installer : l'état mène à la bonne page
                        let page = match mark {
                            Mark::Update => profiles::update_page(name, esr),
                            Mark::Missing => profiles::download_page(name, esr).map(profiles::Page::Web),
                            _ => None,
                        };
                        ui.horizontal(|ui| {
                            let (c, color) = mark_icon(mark, dark);
                            ui.label(style::icon_text(c, 13.0).color(color));
                            match page {
                                Some(page) => {
                                    let tip = if mark == Mark::Missing { "Télécharger l'application" } else { "Mettre à jour l'application" };
                                    if ui.link(RichText::new(text).color(color)).on_hover_text(format!("{tip} : {}", page.url())).clicked() {
                                        open = Some((*name, *display, page));
                                    }
                                }
                                None => {
                                    ui.label(RichText::new(text).color(color));
                                }
                            }
                        });
                        ui.end_row();
                    }
                });
                paste_hint(ui, dark, &self.link_hint);
            });
            ui.add_space(GAP);
        }
        if let Some((app, display, page)) = open {
            self.open_page(ctx, app, display, page);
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
            const PARALLEL: &str = "Dossiers copiés en parallèle (0 = auto)";
            const THREADS: &str = "Threads de copie (0 = auto)";
            const RETRIES: &str = "Nouvelles tentatives par fichier";
            let w = style::label_width(ui, &[PARALLEL, THREADS, RETRIES]);
            let st = &mut self.settings;
            style::label_row(ui, w, PARALLEL, |ui| style::stepper(ui, &mut st.parallel_sources, 0..=8));
            ui.add_space(4.0);
            style::label_row(ui, w, THREADS, |ui| style::stepper(ui, &mut st.copy_threads, 0..=64));
            ui.add_space(4.0);
            style::label_row(ui, w, RETRIES, |ui| style::stepper(ui, &mut st.max_retry_attempts, 0..=10));
        });
        ui.add_space(10.0);
        style::card(ui, dark, Some(style::icon::FOLDER), "Destination par défaut", |ui| {
            egui::Grid::new("dest").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
                ui.label("Réseau (NAS)");
                ui.add(egui::TextEdit::singleline(&mut self.settings.default_network_path).hint_text(r"\\nas\partage (facultatif)").desired_width(360.0));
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
        ui.add_space(10.0);
        style::card(ui, dark, Some(style::icon::SYSTEM), "Diagnostic", |ui| {
            style::switch(ui, dark, &mut self.settings.detailed_log, "Journal détaillé (chaque fichier, chaque erreur)", "", true).on_hover_text(
                "Pour comprendre un problème de copie : un fichier winbackup_detail_….log est écrit à côté de winbackup.exe \
                 (et copié à côté du rapport). Volumineux et un peu plus lent : à n'activer qu'au besoin.",
            );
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
    use super::{fit_in, load_icon, remaining, start_tab, start_zoom, Tab};

    #[test]
    fn start_tab_from_command_line() {
        let t = |a: &[&str]| start_tab(a.iter().map(|s| s.to_string()));
        assert!(t(&["--onglet", "Restauration"]) == Some(Tab::Restore));
        assert!(t(&["x", "--ONGLET", "réglages"]) == Some(Tab::Settings));
        assert!(t(&["--onglet", "inconnu"]).is_none() && t(&["--onglet"]).is_none() && t(&[]).is_none());
    }

    #[test]
    fn window_icon_decodes() {
        let i = load_icon().expect("icône 256 px en PNG RGBA dans logo.ico");
        assert_eq!((i.width, i.height, i.rgba.len()), (256, 256, 256 * 256 * 4));
    }

    #[test]
    fn window_fits_the_screen() {
        // Portable 1366×768 (barre des tâches 40 px) : on ne dépasse pas la zone utile
        let f = fit_in([1366.0, 728.0], [0.0, 0.0], [1020.0, 900.0]);
        assert!(f.size[0] <= 1350.0 && f.size[1] <= 688.0, "{:?}", f.size);
        assert!(f.min_size[1] <= f.size[1]);
        // Grand écran : taille du contenu, pas plus, centrée
        let f = fit_in([1920.0, 1040.0], [0.0, 0.0], [1020.0, 700.0]);
        assert_eq!(f.size, [1020.0, 700.0]);
        let p = f.pos.unwrap();
        assert!((p[0] - (1920.0 - 16.0 - 1020.0) / 2.0).abs() < 1.0);
        // Écran étroit (1024×768) : interface réduite pour garder la mise en page sur deux colonnes
        assert!((start_zoom([1024.0, 728.0]) - 1008.0 / 1240.0).abs() < 0.001);
        assert_eq!(start_zoom([1920.0, 1040.0]), 1.0);
        assert_eq!(start_zoom([400.0, 300.0]), super::MIN_ZOOM);
        // Second écran à gauche (coordonnées négatives)
        let f = fit_in([1920.0, 1040.0], [-1920.0, 0.0], [1020.0, 700.0]);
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
