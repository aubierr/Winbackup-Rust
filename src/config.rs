//! Réglages : `winbackup.json` à côté de l'exécutable (mêmes noms que la version C# quand ils existent).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default, rename_all = "PascalCase")]
pub struct Settings {
    /// 0 = automatique, sinon nombre de dossiers copiés en même temps
    pub parallel_sources: usize,
    /// 0 = automatique, sinon nombre de threads de copie
    pub copy_threads: usize,
    /// Nouvelles tentatives par fichier en cas d'échec
    pub max_retry_attempts: u32,
    pub retry_base_delay_seconds: u64,
    pub verify_after_copy: bool,
    pub default_network_path: String,
    pub default_local_path: String,
    /// "Dark" ou "Light"
    pub default_theme: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            parallel_sources: 0,
            copy_threads: 0,
            max_retry_attempts: 1,
            retry_base_delay_seconds: 1,
            verify_after_copy: true,
            default_network_path: r"\\192.168.0.210\Public".into(),
            default_local_path: format!(r"C:\{BACKUP_FOLDER}"),
            default_theme: "Dark".into(),
        }
    }
}

fn config_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("winbackup.json")))
        .unwrap_or_else(|| PathBuf::from("winbackup.json"))
}

impl Settings {
    pub fn load() -> Self {
        std::fs::read_to_string(config_path())
            .ok()
            .and_then(|s| serde_json::from_str(s.trim_start_matches('\u{feff}')).ok())
            .map(Settings::migrate)
            .unwrap_or_default()
    }

    /// Anciennes valeurs par défaut enregistrées par les versions précédentes : remplacées par les nouvelles.
    fn migrate(mut self) -> Self {
        if self.default_local_path.trim_end_matches('\\').eq_ignore_ascii_case(r"C:\Sauv") {
            self.default_local_path = Settings::default().default_local_path;
        }
        self
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(config_path(), json);
        }
    }

    pub fn dark(&self) -> bool {
        !self.default_theme.eq_ignore_ascii_case("light")
    }
}

/// Nom du dossier de sauvegarde, sans date.
pub const BACKUP_FOLDER: &str = "Sauv_Pharmagest";

/// Destination par défaut : NAS s'il répond (`<NAS>\Sauv_Pharmagest\<poste>`), sinon disque local (`C:\Sauv_Pharmagest\<poste>`).
/// Sans date dans le chemin : un remplacement de poste réparti sur plusieurs jours reste dans un seul dossier
/// (la copie incrémentale ne recopie que ce qui a changé).
pub fn default_backup_root(s: &Settings) -> PathBuf {
    let machine = crate::util::machine_name();
    let net = PathBuf::from(&s.default_network_path);
    // Test rapide (le NAS éteint ne doit pas bloquer l'ouverture de l'application)
    let (tx, rx) = std::sync::mpsc::channel();
    let probe = net.clone();
    std::thread::spawn(move || {
        let _ = tx.send(probe.is_dir());
    });
    let reachable = rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap_or(false);
    if reachable {
        net.join(BACKUP_FOLDER).join(machine)
    } else {
        PathBuf::from(&s.default_local_path).join(machine)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_default_local_path_is_migrated() {
        let old = Settings { default_local_path: r"C:\Sauv".into(), ..Settings::default() }.migrate();
        assert_eq!(old.default_local_path, r"C:\Sauv_Pharmagest");
        let custom = Settings { default_local_path: r"D:\Mes sauvegardes".into(), ..Settings::default() }.migrate();
        assert_eq!(custom.default_local_path, r"D:\Mes sauvegardes");
    }

    #[test]
    fn default_root_has_no_date_and_one_folder_per_machine() {
        let s = Settings { default_network_path: r"Z:\inexistant
as".into(), ..Settings::default() };
        assert_eq!(s.default_local_path, r"C:\Sauv_Pharmagest");
        let local = default_backup_root(&s);
        assert_eq!(local, PathBuf::from(r"C:\Sauv_Pharmagest").join(crate::util::machine_name()));

        let base = std::env::temp_dir().join(format!("wb_nas_{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let s = Settings { default_network_path: base.display().to_string(), ..Settings::default() };
        assert_eq!(default_backup_root(&s), base.join("Sauv_Pharmagest").join(crate::util::machine_name()));
        let _ = std::fs::remove_dir_all(&base);
    }
}
