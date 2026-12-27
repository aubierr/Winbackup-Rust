//! Actions lancées par l'interface : opérations en arrière-plan et messages qu'elles renvoient.

use super::{inspect_source, App, Existing, Msg, Overwrite, PendingBackup, SelfUpdate, MAX_LOG_LINES};
use crate::appver::{self, AppState};
use crate::config::Settings;
use crate::copy::Shared;
use crate::ops::{self, BackupRequest, Outcome, RestoreRequest};
use crate::profiles;
use crate::util::{format_duration, format_size, machine_name, Level};
use eframe::egui;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Dossier de destination déjà rempli : ce qu'il contient, à confirmer avant d'y écrire.
fn existing_content(dest: &std::path::Path) -> Option<Overwrite> {
    let unnamed = |who: String, kind| Some(Overwrite { who, date: String::new(), kind });
    match crate::meta::read(dest) {
        Some(Ok(b)) => {
            let other_name = !b.machine.eq_ignore_ascii_case(&machine_name()) || !b.user.eq_ignore_ascii_case(&crate::util::user_name());
            // Même nom ou pas : une autre installation de Windows, c'est l'ancien poste (ou un autre)
            let kind = if b.other_install() {
                Existing::OtherInstall
            } else if other_name {
                Existing::OtherOwner
            } else {
                // Même règle que la sauvegarde : miroir pour la même installation et le même utilisateur
                Existing::Own { mirror: !b.machine_id.is_empty() && b.same_machine() && !b.mixed, mixed: b.mixed }
            };
            let date = b.date.replace('T', " ");
            Some(Overwrite { who: format!("{} / {}", b.machine, b.user), date: date.get(..16).unwrap_or(&date).to_string(), kind })
        }
        Some(Err(e)) => unnamed(e, Existing::Unreadable),
        None if std::fs::read_dir(dest).is_ok_and(|mut d| d.next().is_some()) => unnamed(String::new(), Existing::Foreign),
        None => None,
    }
}

impl App {
    pub(super) fn push_log(&mut self, l: Level, m: String) {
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
    pub(super) fn open_page(&mut self, ctx: &egui::Context, app: &str, display: &str, page: profiles::Page) {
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

    pub(super) fn busy(&self) -> bool {
        self.running.is_some()
    }

    pub(super) fn selected_sources(&self) -> Vec<(String, PathBuf, bool)> {
        let mut v: Vec<(String, PathBuf, bool)> =
            self.folders.iter().filter(|f| f.selected && self.present.contains(&f.path)).map(|f| (f.display.clone(), f.path.clone(), false)).collect();
        v.extend(self.custom.iter().map(|p| (p.display().to_string(), p.clone(), false)));
        v.extend(self.profiles.iter().filter(|p| p.selected && self.present.contains(&p.path)).map(|p| (p.display.to_string(), p.path.clone(), true)));
        v
    }

    pub(super) fn begin(&mut self, what: &'static str) {
        self.running = Some(what);
        self.started = Instant::now();
        self.speed_ref = (Instant::now(), 0);
        self.speed = 0.0;
        self.shared.cancel.store(false, Relaxed);
        self.shared.reset();
        self.last_outcome = None;
        self.estimate = 0;
    }

    pub(super) fn start_analyze(&mut self, ctx: &egui::Context) {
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

    /// Relève en arrière-plan les dossiers et profils présents, au plus toutes les 3 s.
    pub(super) fn check_present(&mut self, ctx: &egui::Context) {
        if self.present_pending || self.present_checked.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) {
            return;
        }
        self.present_pending = true;
        let paths: Vec<PathBuf> = self.folders.iter().map(|f| f.path.clone()).chain(self.profiles.iter().map(|p| p.path.clone())).collect();
        let (tx, ctx, before) = (self.tx.clone(), ctx.clone(), self.present.clone());
        std::thread::spawn(move || {
            let now: std::collections::HashSet<PathBuf> = paths.into_iter().filter(|p| p.is_dir()).collect();
            let changed = now != before;
            let _ = tx.send(Msg::Present(now));
            if changed {
                ctx.request_repaint();
            }
        });
    }

    pub(super) fn start_backup(&mut self, ctx: &egui::Context) {
        if self.dest_checking {
            return;
        }
        let req = BackupRequest {
            dest: PathBuf::from(self.dest.trim()),
            folders: self.folders.iter().filter(|f| f.selected && self.present.contains(&f.path)).cloned().collect(),
            custom: self.custom.clone(),
            profiles: self.profiles.iter().filter(|p| p.selected && self.present.contains(&p.path)).cloned().collect(),
            options: self.options.clone(),
            other_install_ok: false,
        };
        if req.folders.is_empty() && req.custom.is_empty() && req.profiles.is_empty() {
            self.push_log(Level::Warn, "Rien à sauvegarder : sélectionnez au moins un dossier ou un profil".into());
            return;
        }
        // Lecture de la destination en arrière-plan : un NAS éteint ne doit pas figer la fenêtre
        self.dest_checking = true;
        self.push_log(Level::Info, format!("Contrôle de la destination {}…", req.dest.display()));
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            // Confirmations dans des fenêtres de l'application (mots de passe des navigateurs, Wi-Fi en clair)
            let passwords = profiles::password_pages(&req.profiles);
            let ask_wifi = req.options.wifi;
            let overwrite = existing_content(&req.dest);
            let _ = tx.send(Msg::DestChecked(Box::new(PendingBackup { req, passwords, ask_wifi, overwrite, overwrite_ack: false })));
            ctx.request_repaint();
        });
    }

    pub(super) fn run_backup(&mut self, ctx: &egui::Context, req: BackupRequest) {
        let estimate = self.selected_sources().iter().map(|(_, p, _)| self.stats.iter().find(|s| &s.path == p).map_or(0, |s| s.size)).sum();
        self.begin("Sauvegarde");
        self.estimate = estimate;
        self.push_log(Level::Info, format!("Sauvegarde vers {}", req.dest.display()));
        self.spawn_operation(ctx, move |settings, shared, log| ops::backup(&req, settings, shared, log));
    }

    /// Exécute une sauvegarde ou une restauration hors du fil de l'interface ; journal et bilan reviennent par messages.
    pub(super) fn spawn_operation(&self, ctx: &egui::Context, op: impl FnOnce(&Settings, &Arc<Shared>, ops::LogFn) -> Outcome + Send + 'static) {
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
    pub(super) fn restore_ready(&self) -> bool {
        !self.source.trim().is_empty() && self.source_checked == self.source && !self.source_pending
    }

    pub(super) fn start_restore(&mut self) {
        if !self.restore_ready() {
            self.push_log(Level::Warn, "Sauvegarde en cours de vérification : relancez la restauration dans un instant".into());
            return;
        }
        // Restaurer remplace des fichiers de ce poste : toujours confirmé, avec la sauvegarde concernée
        self.restore_ack = false;
        self.pending_restore =
            Some(RestoreRequest { source: PathBuf::from(self.source.trim()), options: self.restore_options.clone(), restore_profiles: self.restore_profiles });
    }

    pub(super) fn run_restore(&mut self, ctx: &egui::Context, req: RestoreRequest) {
        self.begin("Restauration");
        self.push_log(Level::Info, format!("Restauration depuis {}", req.source.display()));
        self.spawn_operation(ctx, move |settings, shared, log| ops::restore(&req, settings, shared, log));
    }

    /// Versions installées et dernières publiées (sites officiels des éditeurs), en arrière-plan. Rien n'est installé.
    pub(super) fn check_apps(&mut self, ctx: &egui::Context) {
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

    pub(super) fn drain(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Log(l, s) => self.push_log(l, s),
                Msg::DestChecked(p) => {
                    self.dest_checking = false;
                    if !self.busy() {
                        self.pending_backup = Some(*p);
                    }
                }
                Msg::RenameOpened(Ok(form)) => self.rename = Some(*form),
                Msg::RenameOpened(Err(e)) => self.push_log(Level::Error, e),
                Msg::Renamed(r) => self.renamed(ctx, r),
                Msg::Present(p) => {
                    self.present = p;
                    self.present_checked = Some(Instant::now());
                    self.present_pending = false;
                }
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
    pub(super) fn search_backups(&mut self, ctx: &egui::Context) {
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
    pub(super) fn check_source(&mut self, ctx: &egui::Context) {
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

    pub(super) fn source_changed(&mut self, typed: bool) {
        self.source_auto = false;
        self.source_edited = typed.then(Instant::now);
    }

    pub(super) fn pick_folder(title: &str) -> Option<PathBuf> {
        rfd::FileDialog::new().set_title(title).pick_folder()
    }

    pub(super) fn set_theme(&mut self, ctx: &egui::Context, dark: bool) {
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

    /// Dernière version de WinBackup, en arrière-plan (réseau lent ou absent : l'interface ne se fige pas).
    pub(super) fn check_self_update(&mut self, ctx: &egui::Context) {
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
}
