//! Onglet Restauration.

use super::widgets::{admin_hint, mark_icon, paste_hint, switches, GAP};
use super::App;
use crate::appver::{self, Mark};
use crate::profiles;
use crate::style;
use eframe::egui::{self, RichText};

impl App {
    pub(super) fn ui_restore(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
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
                        self.open_rename(ctx);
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
}
