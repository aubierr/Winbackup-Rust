//! Onglet Sauvegarde.

use super::widgets::{in_columns, mark_icon, paste_hint, switches, GAP};
use super::App;
use crate::appver::{self, Mark};
use crate::profiles;
use crate::style;
use crate::util::format_size;
use eframe::egui::{self, RichText};

impl App {
    pub(super) fn ui_backup(&mut self, ui: &mut egui::Ui) {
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
                let (stats, present) = (&self.stats, &self.present);
                in_columns(ui, 2, &mut self.folders, |ui, f| {
                    let avail = present.contains(&f.path);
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
                let (stats, present) = (&self.stats, &self.present);
                let apps = &self.apps;
                in_columns(ui, 2, &mut self.profiles, |ui, p| {
                    let avail = present.contains(&p.path);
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
}
