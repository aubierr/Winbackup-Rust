//! Fenêtres modales : confirmations, fermeture pendant une opération, analyse, renommage, « À propos ».

use super::widgets::{group_digits, open_web, paste_hint};
use super::{App, Closing, Existing, Msg, Overwrite, RenameForm, SelfUpdate, Tab};
use crate::ops::{self, SourceStat};
use crate::profiles;
use crate::style;
use crate::util::{format_size, machine_name, Level};
use eframe::egui::{self, RichText};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;

impl App {
    /// Confirmations avant une sauvegarde : mots de passe des navigateurs, puis Wi-Fi en clair.
    pub(super) fn ui_confirm_backup(&mut self, ctx: &egui::Context) {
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
                Existing::Unreadable => (style::icon::WARNING, style::ERR, "Sauvegarde abîmée ?", "La description de la sauvegarde existante est illisible"),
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
                Existing::Unreadable => format!(
                    "Il contient déjà une sauvegarde, mais {who}. Continuer en écrirait une nouvelle : les dossiers de l'ancienne ne \
                     seraient plus proposés à la restauration (l'ancien fichier serait gardé à côté). Choisissez de préférence un autre dossier."
                ),
                Existing::Foreign => "Il contient des fichiers qui ne sont pas une sauvegarde WinBackup. La sauvegarde y sera \
                     ajoutée : rien n'est supprimé, mais un fichier ou dossier de même nom (Documents, Desktop…) serait \
                     complété ou remplacé. Choisissez de préférence un dossier vide."
                    .to_string(),
            };
            let confirm = match kind {
                Existing::OtherInstall | Existing::OtherOwner => format!("Je confirme sauvegarder ce poste dans le dossier de {who}"),
                Existing::Own { .. } => "Je confirme mettre à jour cette sauvegarde".to_string(),
                Existing::Unreadable => "Je confirme remplacer la description de cette sauvegarde".to_string(),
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
                pb.req.other_install_ok = other_install || kind == Existing::Unreadable;
                let (level, msg) = match kind {
                    Existing::Own { .. } => (Level::Info, format!("Mise à jour de la sauvegarde confirmée : {dest}")),
                    Existing::Unreadable => (Level::Warn, format!("Description illisible remplacée, confirmé : {dest}")),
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
    pub(super) fn ui_confirm_restore(&mut self, ctx: &egui::Context) {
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

    /// Fermer la fenêtre pendant une sauvegarde ou une restauration la couperait net : confirmation demandée, puis arrêt
    /// propre (rapport écrit, sauvegarde marquée incomplète) avant la fermeture. Pendant cet arrêt, une nouvelle
    /// demande ferme sans attendre (partage réseau qui ne répond plus…).
    pub(super) fn watch_close(&mut self, ctx: &egui::Context) {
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

    pub(super) fn ui_closing(&mut self, ctx: &egui::Context) {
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

    /// Fenêtre de l'analyse : en cours, puis chiffres clés, détail par dossier et espace libre sur la destination.
    pub(super) fn ui_analysis(&mut self, ctx: &egui::Context) {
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
            self.start_backup(ctx);
        }
    }

    pub(super) fn open_rename(&mut self, ctx: &egui::Context) {
        // Lecture et renommage en arrière-plan : un NAS éteint ne doit pas figer la fenêtre
        let dir = PathBuf::from(self.source.trim());
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let form = match crate::meta::read(&dir) {
                Some(Ok(b)) => {
                    let machine = if b.machine.is_empty() { crate::util::file_name(&dir) } else { b.machine };
                    let old = format!("{machine} / {}", b.user);
                    Ok(Box::new(RenameForm { dir, old, machine, user: b.user, error: String::new(), busy: false }))
                }
                Some(Err(e)) => Err(e),
                None => Err(format!("Pas une sauvegarde WinBackup : {}", dir.display())),
            };
            let _ = tx.send(Msg::RenameOpened(form));
            ctx.request_repaint();
        });
    }

    /// Fin du renommage : la fenêtre se ferme, ou affiche l'erreur.
    pub(super) fn renamed(&mut self, ctx: &egui::Context, result: Result<PathBuf, String>) {
        let Some(form) = &mut self.rename else { return };
        form.busy = false;
        match result {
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

    pub(super) fn ui_rename(&mut self, ctx: &egui::Context) {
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
            if form.busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Renommage en cours…");
                });
                ui.disable();
            }
            style::dialog_buttons(ui, dark, |ui| {
                let go = style::primary_button(ui, style::icon::CHECK, "Renommer").clicked();
                let stop = style::plain_button(ui, "Annuler").clicked();
                (go, stop)
            })
        });
        let (go, stop) = modal.inner;
        if form.busy {
            // Renommage en cours : la fenêtre attend son résultat
        } else if stop || modal.should_close() {
            self.rename = None;
        } else if go {
            form.busy = true;
            form.error.clear();
            let (dir, machine, user) = (form.dir.clone(), form.machine.clone(), form.user.clone());
            let (tx, ctx) = (self.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(Msg::Renamed(ops::rename_backup(&dir, &machine, &user)));
                ctx.request_repaint();
            });
        }
    }

    pub(super) fn ui_about(&mut self, ctx: &egui::Context) {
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
}
