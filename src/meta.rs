//! Description d'une sauvegarde : `backup.json`, seul fichier de description, à la racine du dossier du poste.
//!
//! ```text
//! <poste>\backup.json            ce fichier
//! <poste>\backup_report.txt      rapport de la dernière sauvegarde
//! <poste>\Documents\ …           un dossier par source (nom = Folders[].Name)
//! <poste>\Profiles\<appli>\      profils des navigateurs et de la messagerie
//! <poste>\_DesktopSettings\ _WiFi\ _Printers\ _Taskbar\ _NetworkDrives\ _Programs\
//! ```

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub const BACKUP_FILE: &str = "backup.json";
/// Version du format : une sauvegarde d'un format plus récent n'est pas lue (elle serait mal interprétée).
pub const FORMAT_VERSION: u32 = 1;

/// Nature d'un dossier sauvegardé : décide où il est restauré.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderKind {
    /// Dossier de l'utilisateur (Bureau, Documents…) : restauré dans le dossier correspondant de ce poste
    System,
    /// Dossier public (`Public/Desktop`…) : restauré dans le dossier public de ce poste
    Public,
    /// Dossier ajouté : restauré à son emplacement d'origine (profil utilisateur adapté)
    Custom,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct Folder {
    /// Sous-dossier dans la sauvegarde (`Documents`, `Public/Desktop`, `Données (2)`…)
    pub name: String,
    pub source_path: String,
    pub restore_path: String,
    pub kind: FolderKind,
    /// L'emplacement de ce dossier a changé d'une sauvegarde à l'autre (redirection vers OneDrive…) : définitif, le miroir
    /// n'y retire plus rien, il effacerait les fichiers restés à l'ancien emplacement
    #[serde(default)]
    pub keep_removed: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct BackupInfo {
    pub format_version: u32,
    /// Date locale de la dernière sauvegarde, `AAAA-MM-JJTHH:MM:SS`
    pub date: String,
    pub machine: String,
    pub user: String,
    /// Installation de Windows qui a fait la sauvegarde (`MachineGuid`) : l'ancien poste et le nouveau portent souvent
    /// le même nom, cet identifiant les distingue. Vide : sauvegarde d'une version précédente de WinBackup.
    #[serde(default)]
    pub machine_id: String,
    /// Matériel du poste : distingue deux postes clonés depuis la même image, dont le `MachineGuid` est identique.
    /// Vide : sauvegarde d'une version précédente de WinBackup.
    #[serde(default)]
    pub hardware_id: String,
    /// Interrompue, avec des fichiers non copiés ou des écarts à la vérification
    pub incomplete: bool,
    /// Le dossier contenait déjà les fichiers de quelqu'un d'autre (autre utilisateur, autre installation, fichiers
    /// étrangers) : définitif, le miroir n'y retire plus rien, il effacerait ces fichiers
    #[serde(default)]
    pub mixed: bool,
    pub folders: Vec<Folder>,
    /// Versions des applications dont le profil est sauvegardé (nom → version)
    pub apps: BTreeMap<String, String>,
}

impl BackupInfo {
    pub fn new() -> Self {
        BackupInfo {
            format_version: FORMAT_VERSION,
            date: crate::util::now_stamp().replace(' ', "T"),
            machine: crate::util::machine_name(),
            user: crate::util::user_name(),
            machine_id: crate::util::machine_id(),
            hardware_id: crate::util::hardware_id(),
            incomplete: false,
            mixed: false,
            folders: Vec::new(),
            apps: BTreeMap::new(),
        }
    }

    /// Faite par une autre installation de Windows que celle-ci : l'ancien poste, souvent du même nom.
    pub fn other_install(&self) -> bool {
        let differs = |saved: &str, here: String| !saved.is_empty() && !here.is_empty() && saved != here;
        differs(&self.machine_id, crate::util::machine_id()) || differs(&self.hardware_id, crate::util::hardware_id())
    }

    /// Faite par ce poste, d'après l'identifiant le plus sûr que contient la sauvegarde.
    pub fn same_machine(&self) -> bool {
        let same_name = self.machine.eq_ignore_ascii_case(&crate::util::machine_name());
        match (self.machine_id.is_empty(), self.hardware_id.is_empty()) {
            (true, _) => same_name,
            // Sans identifiant du matériel, deux postes clonés ne se distinguent que par leur nom
            (false, true) => same_name && !self.other_install(),
            (false, false) => !self.other_install(),
        }
    }
}

/// `None` : pas de `backup.json` (ce n'est pas une sauvegarde WinBackup). `Some(Err)` : fichier présent mais illisible
/// (abîmé, verrouillé, accès refusé), ou d'un format plus récent.
pub fn read(dir: &Path) -> Option<Result<BackupInfo, String>> {
    let text = match std::fs::read_to_string(dir.join(BACKUP_FILE)) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound || !dir.is_dir() => return None,
        Err(e) => return Some(Err(format!("{BACKUP_FILE} illisible ({e})"))),
    };
    let info: BackupInfo = match crate::util::parse_json(&text) {
        Ok(i) => i,
        Err(e) => return Some(Err(format!("{BACKUP_FILE} illisible ({e})"))),
    };
    Some(match info.format_version {
        1..=FORMAT_VERSION => Ok(info),
        v => Err(format!("{BACKUP_FILE} au format {v}, non pris en charge par cette version de WinBackup (format {FORMAT_VERSION})")),
    })
}

pub fn write(dir: &Path, info: &BackupInfo) -> std::io::Result<()> {
    let json = serde_json::to_string_pretty(info).map_err(std::io::Error::other)?;
    crate::util::write_atomic(&dir.join(BACKUP_FILE), json)
}

/// Fichiers de description des versions précédentes de WinBackup, retirés à la sauvegarde suivante
/// (remplacés par `backup.json` et les dossiers `_…`).
pub const LEGACY_FILES: [&str; 6] =
    ["backup_mappings.json", "backup_manifest.json", "app_versions.json", "network_drives.json", "programs.txt", "printers.txt"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_checks() {
        let d = std::env::temp_dir().join(format!("wb_meta_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert!(read(&d).is_none(), "pas de backup.json : pas une sauvegarde");

        let mut info = BackupInfo::new();
        info.folders.push(Folder {
            name: "Documents".into(),
            source_path: r"C:\U\Documents".into(),
            restore_path: r"C:\U\Documents".into(),
            kind: FolderKind::System,
            keep_removed: false,
        });
        info.apps.insert("Chrome".into(), "131.0.1".into());
        write(&d, &info).unwrap();
        assert_eq!(read(&d).unwrap().unwrap(), info);
        assert!(info.date.contains('T') && info.date.len() == 19, "{}", info.date);

        let json = std::fs::read_to_string(d.join(BACKUP_FILE)).unwrap();
        for key in ["\"FormatVersion\": 1", "\"SourcePath\"", "\"Kind\": \"System\"", "\"Apps\"", "\"MachineId\""] {
            assert!(json.contains(key), "{key} absent de {json}");
        }

        // Sauvegarde d'une version précédente (sans MachineId) : toujours lisible
        let mut old: serde_json::Value = serde_json::from_str(&json).unwrap();
        old.as_object_mut().unwrap().remove("MachineId");
        std::fs::write(d.join(BACKUP_FILE), old.to_string()).unwrap();
        assert_eq!(read(&d).unwrap().unwrap().machine_id, "");

        std::fs::write(d.join(BACKUP_FILE), json.replace("\"FormatVersion\": 1", "\"FormatVersion\": 99")).unwrap();
        assert!(read(&d).unwrap().unwrap_err().contains("99"));
        std::fs::write(d.join(BACKUP_FILE), "{ cassé").unwrap();
        assert!(read(&d).unwrap().unwrap_err().contains("illisible"));
        std::fs::write(d.join(BACKUP_FILE), "{}").unwrap();
        assert!(read(&d).unwrap().is_err(), "champs obligatoires");
        let _ = std::fs::remove_dir_all(&d);
    }
}
