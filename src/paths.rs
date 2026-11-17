//! Dossiers connus de Windows (via SHGetKnownFolderPath : suit les redirections OneDrive),
//! dossiers système proposés à la sauvegarde et dossiers publics.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use windows_sys::core::GUID;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::*;

fn known(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let mut p: *mut u16 = std::ptr::null_mut();
        let hr = SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut p);
        if hr != 0 || p.is_null() {
            if !p.is_null() {
                CoTaskMemFree(p as *const _);
            }
            return None;
        }
        let mut len = 0;
        while *p.add(len) != 0 {
            len += 1;
        }
        let s = OsString::from_wide(std::slice::from_raw_parts(p, len));
        CoTaskMemFree(p as *const _);
        Some(PathBuf::from(s))
    }
}

fn env(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|p| !p.as_os_str().is_empty())
}

pub fn user_profile() -> PathBuf {
    known(&FOLDERID_Profile)
        .or_else(|| env("USERPROFILE"))
        .unwrap_or_else(|| PathBuf::from(r"C:\Users\Default"))
}

pub fn desktop() -> PathBuf {
    known(&FOLDERID_Desktop).unwrap_or_else(|| user_profile().join("Desktop"))
}
pub fn documents() -> PathBuf {
    known(&FOLDERID_Documents).unwrap_or_else(|| user_profile().join("Documents"))
}
pub fn pictures() -> PathBuf {
    known(&FOLDERID_Pictures).unwrap_or_else(|| user_profile().join("Pictures"))
}
pub fn music() -> PathBuf {
    known(&FOLDERID_Music).unwrap_or_else(|| user_profile().join("Music"))
}
pub fn videos() -> PathBuf {
    known(&FOLDERID_Videos).unwrap_or_else(|| user_profile().join("Videos"))
}
pub fn downloads() -> PathBuf {
    known(&FOLDERID_Downloads).unwrap_or_else(|| user_profile().join("Downloads"))
}
pub fn contacts() -> PathBuf {
    known(&FOLDERID_Contacts).unwrap_or_else(|| user_profile().join("Contacts"))
}
pub fn favorites() -> PathBuf {
    known(&FOLDERID_Favorites).unwrap_or_else(|| user_profile().join("Favorites"))
}
pub fn local_app_data() -> PathBuf {
    known(&FOLDERID_LocalAppData).unwrap_or_else(|| user_profile().join(r"AppData\Local"))
}
pub fn app_data() -> PathBuf {
    known(&FOLDERID_RoamingAppData).unwrap_or_else(|| user_profile().join(r"AppData\Roaming"))
}

pub fn one_drive() -> Option<PathBuf> {
    let up = user_profile();
    for v in ["OneDrive", "OneDriveCommercial", "OneDriveConsumer"] {
        if let Some(p) = env(v) {
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    let p = up.join("OneDrive");
    p.is_dir().then_some(p)
}

pub fn public_root() -> PathBuf {
    known(&FOLDERID_Public).unwrap_or_else(|| PathBuf::from(r"C:\Users\Public"))
}

/// Dossiers publics existants (Bureau public, Documents publics…).
pub fn public_folders() -> Vec<PathBuf> {
    [
        &FOLDERID_PublicDocuments,
        &FOLDERID_PublicDesktop,
        &FOLDERID_PublicPictures,
        &FOLDERID_PublicMusic,
        &FOLDERID_PublicVideos,
        &FOLDERID_PublicDownloads,
    ]
    .iter()
    .filter_map(|id| known(id))
    .filter(|p| p.is_dir())
    .collect()
}

pub fn is_public_path(p: &Path) -> bool {
    let root = crate::util::norm_key(&public_root());
    let k = crate::util::norm_key(p);
    k == root || k.starts_with(&format!("{root}\\"))
}

/// Un dossier proposé à la sauvegarde.
#[derive(Clone, Debug)]
pub struct SystemFolder {
    /// Nom canonique dans la sauvegarde (Desktop, Documents, `Public/Desktop`…).
    pub name: String,
    pub display: String,
    pub path: PathBuf,
    pub selected: bool,
    pub is_public: bool,
}

impl SystemFolder {
    pub fn available(&self) -> bool {
        self.path.is_dir()
    }
}

/// Dossiers système détectés sur ce poste (même liste que la version C#).
pub fn default_system_folders() -> Vec<SystemFolder> {
    let mut v = Vec::new();
    let mut add = |name: &str, display: &str, path: PathBuf, public: bool| {
        v.push(SystemFolder {
            name: name.into(),
            display: display.into(),
            path,
            selected: true,
            is_public: public,
        });
    };
    let cands: [(&str, &str, PathBuf); 8] = [
        ("Desktop", "Bureau", desktop()),
        ("Documents", "Documents", documents()),
        ("Pictures", "Images", pictures()),
        ("Music", "Musique", music()),
        ("Downloads", "Téléchargements", downloads()),
        ("Videos", "Vidéos", videos()),
        ("Contacts", "Contacts", contacts()),
        ("Favorites", "Favoris", favorites()),
    ];
    for (n, d, p) in cands {
        if p.is_dir() {
            add(n, d, p, false);
        }
    }
    if let Some(p) = one_drive() {
        add("OneDrive", "OneDrive", p, false);
    }
    // Toujours affiché, même s'il n'existe pas
    add("LocalBackup", "Dossier Backup", PathBuf::from(r"C:\Backup"), false);

    for p in public_folders() {
        let leaf = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        add(&format!("Public/{leaf}"), &format!("Public - {leaf}"), p, true);
    }
    v
}

/// Nom du dossier système correspondant à un nom de sauvegarde, pour retrouver
/// l'emplacement actuel à la restauration (même si OneDrive redirige le dossier).
pub fn current_location_for(backup_name: &str) -> Option<PathBuf> {
    Some(match backup_name {
        "Desktop" => desktop(),
        "Documents" => documents(),
        "Pictures" => pictures(),
        "Music" => music(),
        "Downloads" => downloads(),
        "Videos" => videos(),
        "Contacts" => contacts(),
        "Favorites" => favorites(),
        _ => return None,
    })
}

/// Ramène un chemin `C:\Users\Ancien\...` dans le profil de l'utilisateur actuel.
pub fn rebase_user_profile(path: &str, current_profile: &str) -> String {
    let norm = path.replace('/', "\\");
    let lower = norm.to_lowercase();
    // Forme attendue : X:\Users\<nom>[\reste]
    let b = norm.as_bytes();
    if b.len() < 10 || b[1] != b':' || b[2] != b'\\' || !lower[3..].starts_with("users\\") {
        return path.to_string();
    }
    let after = &norm[9..];
    let (user, rest) = match after.find('\\') {
        Some(i) => (&after[..i], &after[i..]),
        None => (after, ""),
    };
    if ["public", "default", "default user", "all users"].contains(&user.to_lowercase().as_str()) {
        return path.to_string();
    }
    let cur = current_profile.trim_end_matches('\\');
    if norm[..9 + user.len()].eq_ignore_ascii_case(cur) {
        return path.to_string();
    }
    format!("{cur}{rest}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rebase_changes_user() {
        assert_eq!(
            rebase_user_profile(r"C:\Users\Ancien\Documents\X", r"C:\Users\Nouveau"),
            r"C:\Users\Nouveau\Documents\X"
        );
    }

    #[test]
    fn rebase_keeps_public_and_same_user() {
        assert_eq!(rebase_user_profile(r"C:\Users\Public\Desktop", r"C:\Users\Nouveau"), r"C:\Users\Public\Desktop");
        assert_eq!(rebase_user_profile(r"C:\Users\Moi\Docs", r"C:\Users\Moi"), r"C:\Users\Moi\Docs");
        assert_eq!(rebase_user_profile(r"D:\Data\X", r"C:\Users\Moi"), r"D:\Data\X");
    }
}
