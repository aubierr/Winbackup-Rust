//! Onglet Réglages.

use super::App;
use crate::style;
use crate::util::Level;
use eframe::egui;

impl App {
    pub(super) fn ui_settings(&mut self, ui: &mut egui::Ui) {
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
            style::switch(ui, dark, &mut self.settings.flush_to_disk, "Forcer l'écriture sur le disque", "", true).on_hover_text(
                "Protège d'une coupure de courant ou d'une clé retirée juste après la fin ; plusieurs minutes de plus avec beaucoup de petits fichiers",
            );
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
