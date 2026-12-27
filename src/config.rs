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
    /// Attente entre deux tentatives (fixe, 1 s minimum)
    pub retry_delay_seconds: u64,
    pub verify_after_copy: bool,
    /// Vérification approfondie : relit le contenu des fichiers (plus lent, surtout sur le réseau)
    pub verify_content: bool,
    /// Force l'écriture de chaque fichier sur le disque (protège d'une coupure ou d'une clé retirée juste après la fin)
    pub flush_to_disk: bool,
    /// Partage réseau préféré (`\\nas\partage`) ; vide = aucun, sauvegarde sur le disque local
    pub default_network_path: String,
    pub default_local_path: String,
    /// "Dark" ou "Light"
    pub default_theme: String,
    /// Journal détaillé (diagnostic) : chaque fichier traité, chaque erreur avec son code Windows
    pub detailed_log: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            parallel_sources: 0,
            copy_threads: 0,
            max_retry_attempts: 1,
            retry_delay_seconds: 1,
            verify_after_copy: true,
            verify_content: false,
            flush_to_disk: false,
            // Aucun NAS supposé : sur un autre réseau, une adresse fixe pourrait désigner un appareil inconnu
            default_network_path: String::new(),
            default_local_path: format!(r"C:\{BACKUP_FOLDER}"),
            default_theme: "Dark".into(),
            detailed_log: false,
        }
    }
}

fn config_path() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("winbackup.json"))).unwrap_or_else(|| PathBuf::from("winbackup.json"))
}

impl Settings {
    /// Réglages + avertissement si `winbackup.json` est illisible (il est alors mis de côté, pas écrasé en silence).
    pub fn load_checked() -> (Self, Option<String>) {
        Self::load_from(&config_path())
    }

    fn load_from(path: &std::path::Path) -> (Self, Option<String>) {
        let Ok(text) = std::fs::read_to_string(path) else { return (Settings::default(), None) };
        match crate::util::parse_json(&text) {
            Ok(s) => (Settings::bounded(s), None),
            Err(e) => {
                let bad = path.with_extension("json.invalide");
                let kept = std::fs::copy(path, &bad).is_ok();
                let msg = format!(
                    "{} illisible ({e}) : réglages par défaut utilisés{}",
                    crate::util::file_name(path),
                    if kept { format!(", fichier d'origine conservé dans {}", bad.display()) } else { String::new() }
                );
                (Settings::default(), Some(msg))
            }
        }
    }

    /// Valeurs saisies à la main dans le fichier ramenées à des limites raisonnables (au-delà de 16 threads, la copie de
    /// petits fichiers ralentit ; des milliers feraient échouer l'opération).
    fn bounded(mut self) -> Self {
        self.copy_threads = self.copy_threads.min(64);
        self.parallel_sources = self.parallel_sources.min(16);
        self.max_retry_attempts = self.max_retry_attempts.min(10);
        self.retry_delay_seconds = self.retry_delay_seconds.min(60);
        self
    }

    /// Erreur renvoyée (exe dans un dossier protégé, clé USB en lecture seule…) plutôt qu'ignorée.
    pub fn save(&self) -> std::io::Result<()> {
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        crate::util::write_atomic(&config_path(), json)
    }

    pub fn dark(&self) -> bool {
        !self.default_theme.eq_ignore_ascii_case("light")
    }
}

/// Nom du dossier de sauvegarde, sans date.
pub const BACKUP_FOLDER: &str = "Sauv_WinBackup";

/// Partage réseau réglé, `None` s'il n'y en a pas.
pub fn network_path(s: &Settings) -> Option<PathBuf> {
    let p = s.default_network_path.trim();
    (!p.is_empty()).then(|| PathBuf::from(p))
}

/// Destination par défaut : NAS réglé s'il répond (`<NAS>\Sauv_WinBackup\<poste>`), sinon disque local
/// (`C:\Sauv_WinBackup\<poste>`). Sans date dans le chemin : un remplacement de poste réparti sur plusieurs jours reste
/// dans un seul dossier (la copie incrémentale ne recopie que ce qui a changé).
pub fn default_backup_root(s: &Settings) -> PathBuf {
    let machine = crate::util::machine_name();
    let Some(net) = network_path(s) else { return PathBuf::from(&s.default_local_path).join(machine) };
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
    fn default_root_has_no_date_and_one_folder_per_machine() {
        let s = Settings { default_network_path: r"Z:\inexistant\nas".into(), ..Settings::default() };
        assert_eq!(s.default_local_path, r"C:\Sauv_WinBackup");
        let local = default_backup_root(&s);
        assert_eq!(local, PathBuf::from(r"C:\Sauv_WinBackup").join(crate::util::machine_name()));
        assert!(Settings::default().default_network_path.is_empty(), "aucun NAS par défaut");
        assert_eq!(default_backup_root(&Settings::default()), local);
        assert!(network_path(&Settings { default_network_path: "  ".into(), ..Settings::default() }).is_none());

        let base = std::env::temp_dir().join(format!("wb_nas_{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let s = Settings { default_network_path: base.display().to_string(), ..Settings::default() };
        assert_eq!(default_backup_root(&s), base.join("Sauv_WinBackup").join(crate::util::machine_name()));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn invalid_settings_are_reported_and_kept() {
        let dir = std::env::temp_dir().join(format!("wb_cfg_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("winbackup.json");
        assert!(Settings::load_from(&p).1.is_none(), "fichier absent : pas d'alerte");
        std::fs::write(&p, "{ \"CopyThreads\": 8, }").unwrap();
        let (s, warn) = Settings::load_from(&p);
        assert_eq!(s.copy_threads, 0);
        assert!(warn.unwrap().contains("illisible"));
        assert!(dir.join("winbackup.json.invalide").exists());
        std::fs::write(&p, "{ \"CopyThreads\": 8 }").unwrap();
        let (s, warn) = Settings::load_from(&p);
        assert_eq!((s.copy_threads, s.verify_after_copy, warn), (8, true, None), "champs absents = valeurs par défaut");
        std::fs::write(&p, "{ \"RetryDelaySeconds\": 7 }").unwrap();
        assert_eq!(Settings::load_from(&p).0.retry_delay_seconds, 7);
        std::fs::write(&p, "{ \"CopyThreads\": 1000000, \"ParallelSources\": 5000, \"MaxRetryAttempts\": 99999, \"RetryDelaySeconds\": 86400 }").unwrap();
        let s = Settings::load_from(&p).0;
        assert_eq!((s.copy_threads, s.parallel_sources, s.max_retry_attempts, s.retry_delay_seconds), (64, 16, 10, 60));
        let json = serde_json::to_string(&Settings::default()).unwrap();
        assert!(json.contains("\"RetryDelaySeconds\"") && !json.contains("RetryBase"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
