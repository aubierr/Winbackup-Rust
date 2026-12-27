//! Interface egui : légère (aucun thread en attente, rafraîchissement seulement pendant une opération).

mod actions;
mod dialogs;
mod panels;
mod tab_backup;
mod tab_restore;
mod tab_settings;
mod widgets;
mod window;

use crate::appver::{self, AppState};
use crate::config::{default_backup_root, Settings};
use crate::copy::Shared;
use crate::ops::{self, BackupRequest, Options, Outcome, RestoreRequest, SourceStat};
use crate::paths::{self, SystemFolder};
use crate::profiles::{self, Profile};
use crate::style;
use crate::util::{machine_name, Level};
use eframe::egui::{self, RichText};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use window::{fit_to_screen, load_icon, CONTENT_W};

const MAX_LOG_LINES: usize = 3000;

enum Msg {
    FoundPart(Vec<ops::FoundBackup>),
    FoundDone,
    Log(Level, String),
    /// Résultat de l'analyse + espace libre sur la destination
    Stats(Vec<SourceStat>, Option<u64>),
    AppState(&'static str, AppState),
    /// Destination contrôlée : confirmations à demander avant la sauvegarde
    DestChecked(Box<PendingBackup>),
    /// Sauvegarde à renommer, lue
    RenameOpened(Result<Box<RenameForm>, String>),
    /// Renommage terminé : nouveau dossier
    Renamed(Result<PathBuf, String>),
    /// Dossiers et profils présents sur ce poste
    Present(std::collections::HashSet<PathBuf>),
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
    /// Renommage en cours, en arrière-plan
    busy: bool,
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
    /// Une sauvegarde dont la description ne peut pas être lue (abîmée, verrouillée, format plus récent)
    Unreadable,
    /// Des fichiers qui ne sont pas une sauvegarde WinBackup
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
    /// Contrôle de la destination en cours, en arrière-plan
    dest_checking: bool,
    /// Dossiers et profils présents, relevés en arrière-plan (un dossier redirigé vers un serveur éteint fige l'appel)
    present: std::collections::HashSet<PathBuf>,
    present_checked: Option<Instant>,
    present_pending: bool,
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
            std::process::exit(crate::cli::run_backup(None, false));
        }
    }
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
                // Versions Beta, Opera GX… : montrées seulement là où elles existent
                .filter(|p| p.available() || !profiles::is_extra(p.name))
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
            dest_checking: false,
            present: Default::default(),
            present_checked: None,
            present_pending: false,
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
        app.present = app.folders.iter().filter(|f| f.available()).map(|f| f.path.clone()).collect();
        app.present.extend(app.profiles.iter().filter(|p| p.available()).map(|p| p.path.clone()));
        app.present_checked = Some(Instant::now());
        if let Some(u) = crate::util::other_session_user() {
            let me = crate::util::user_name();
            app.push_log(Level::Error, format!("WinBackup tourne sous le compte {me}, mais la session est celle de {u} : les dossiers et profils affichés sont ceux de {me}. Relancez-le sans « Exécuter en tant qu'administrateur »."));
        }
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
}

impl eframe::App for App {
    /// Appelée avant chaque image, et seule appelée quand la fenêtre est réduite : une fermeture depuis la barre des
    /// tâches doit y être vue.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain(ctx);
        self.check_present(ctx);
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
                    if o.complete() && o.online_only > 0 {
                        style::chip(ui, &format!("Terminé, {} en ligne non copié(s)", o.online_only), style::WARN);
                    } else if o.complete() {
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
                            self.start_backup(ctx);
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
}

#[cfg(test)]
mod tests {
    use super::{start_tab, Tab};

    #[test]
    fn start_tab_from_command_line() {
        let t = |a: &[&str]| start_tab(a.iter().map(|s| s.to_string()));
        assert!(t(&["--onglet", "Restauration"]) == Some(Tab::Restore));
        assert!(t(&["x", "--ONGLET", "réglages"]) == Some(Tab::Settings));
        assert!(t(&["--onglet", "inconnu"]).is_none() && t(&["--onglet"]).is_none() && t(&[]).is_none());
    }
}
