//! Dossiers connus de Windows (via SHGetKnownFolderPath : suit les redirections OneDrive),
//! dossiers système proposés à la sauvegarde et dossiers publics.

use std::path::PathBuf;
use windows_sys::core::GUID;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::*;

fn known(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let mut p: *mut u16 = std::ptr::null_mut();
        let hr = SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut p);
        // Chaîne à libérer même en cas d'échec
        let path = (hr == 0 && !p.is_null()).then(|| PathBuf::from(crate::util::from_wide_ptr(p)));
        if !p.is_null() {
            CoTaskMemFree(p as *const _);
        }
        path
    }
}

fn env(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|p| !p.as_os_str().is_empty())
}

pub fn user_profile() -> PathBuf {
    known(&FOLDERID_Profile).or_else(|| env("USERPROFILE")).unwrap_or_else(|| PathBuf::from(r"C:\Users\Default"))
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

/// Dossiers OneDrive de ce poste : compte personnel et comptes professionnels, sans doublon.
pub fn one_drives() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = ["OneDrive", "OneDriveCommercial", "OneDriveConsumer"].iter().filter_map(|v| env(v)).collect();
    // Un compte de plus que les variables d'environnement n'en décrivent (plusieurs organisations)
    if let Ok(k) = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).open_subkey(r"Software\Microsoft\OneDrive\Accounts") {
        found.extend(k.enum_keys().flatten().filter_map(|a| k.open_subkey(a).ok()?.get_value::<String, _>("UserFolder").ok()).map(PathBuf::from));
    }
    found.push(user_profile().join("OneDrive"));
    let mut v: Vec<PathBuf> = Vec::new();
    for p in found {
        if p.is_dir() && !v.iter().any(|x| crate::util::norm_key(x) == crate::util::norm_key(&p)) {
            v.push(p);
        }
    }
    v
}

/// Nom de chaque dossier OneDrive dans la sauvegarde : « OneDrive » pour le premier, puis le nom du dossier.
fn one_drive_names(dirs: Vec<PathBuf>) -> Vec<(String, PathBuf)> {
    let mut v: Vec<(String, PathBuf)> = Vec::new();
    for p in dirs {
        let leaf = crate::util::file_name(&p);
        let base = if v.is_empty() { "OneDrive".to_string() } else { leaf };
        let taken = |n: &str| v.iter().any(|(x, _)| x.eq_ignore_ascii_case(n));
        let name = (1..).map(|i| if i == 1 { base.clone() } else { format!("{base} ({i})") }).find(|n| !taken(n)).unwrap_or(base.clone());
        v.push((name, p));
    }
    v
}

/// Dossiers publics existants (Bureau public, Documents publics…).
pub fn public_folders() -> Vec<PathBuf> {
    [&FOLDERID_PublicDocuments, &FOLDERID_PublicDesktop, &FOLDERID_PublicPictures, &FOLDERID_PublicMusic, &FOLDERID_PublicVideos, &FOLDERID_PublicDownloads]
        .iter()
        .filter_map(|id| known(id))
        .filter(|p| p.is_dir())
        .collect()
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
        v.push(SystemFolder { name: name.into(), display: display.into(), path, selected: true, is_public: public });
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
    for (name, p) in one_drive_names(one_drives()) {
        add(&name, &name, p, false);
    }
    // Toujours affiché, même s'il n'existe pas
    add("LocalBackup", "Dossier Backup", PathBuf::from(r"C:\Backup"), false);

    for p in public_folders() {
        let leaf = crate::util::file_name(&p);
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

/// Dossier public de ce poste correspondant à un nom de sauvegarde `Public/<dossier>`.
pub fn current_public_for(backup_name: &str) -> Option<PathBuf> {
    let leaf = backup_name.strip_prefix("Public/")?;
    public_folders().into_iter().find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(leaf)))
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

/// Renommage d'une sauvegarde : chemin `X:\Users\<qui que ce soit>\...` réécrit en `X:\Users\<new>\...`, comme le
/// fait la restauration (profils Public et Default, et chemins hors profil, gardés tels quels).
pub fn rename_profile_user(path: &str, new: &str) -> String {
    let norm = path.replace('/', "\\");
    let b = norm.as_bytes();
    if b.len() < 10 || b[1] != b':' || b[2] != b'\\' || !norm[3..].to_lowercase().starts_with("users\\") {
        return path.to_string();
    }
    rebase_user_profile(&norm, &format!("{}{new}", &norm[..9]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_one_drive_gets_its_own_name() {
        let n = one_drive_names([r"C:\U\OneDrive - Contoso", r"C:\U\OneDrive", r"D:\OneDrive"].map(PathBuf::from).to_vec());
        assert_eq!(n.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["OneDrive", "OneDrive (2)", "OneDrive (3)"]);
        let n = one_drive_names([r"C:\U\OneDrive", r"C:\U\OneDrive - Contoso"].map(PathBuf::from).to_vec());
        assert_eq!(n[1].0, "OneDrive - Contoso");
    }

    #[test]
    fn rename_user_in_paths() {
        assert_eq!(rename_profile_user(r"C:\Users\Kévin\Documents", "p5"), r"C:\Users\p5\Documents");
        assert_eq!(rename_profile_user(r"C:\Users\Kévin", "p5"), r"C:\Users\p5");
        assert_eq!(rename_profile_user(r"C:\Users\Public\Desktop", "p5"), r"C:\Users\Public\Desktop");
        assert_eq!(rename_profile_user(r"D:\Kévin\X", "p5"), r"D:\Kévin\X");
        assert_eq!(rename_profile_user(r"C:\Users\p5\Docs", "p5"), r"C:\Users\p5\Docs");
    }

    #[test]
    fn rebase_changes_user() {
        assert_eq!(rebase_user_profile(r"C:\Users\Ancien\Documents\X", r"C:\Users\Nouveau"), r"C:\Users\Nouveau\Documents\X");
    }

    #[test]
    fn rebase_keeps_public_and_same_user() {
        assert_eq!(rebase_user_profile(r"C:\Users\Public\Desktop", r"C:\Users\Nouveau"), r"C:\Users\Public\Desktop");
        assert_eq!(rebase_user_profile(r"C:\Users\Moi\Docs", r"C:\Users\Moi"), r"C:\Users\Moi\Docs");
        assert_eq!(rebase_user_profile(r"D:\Data\X", r"C:\Users\Moi"), r"D:\Data\X");
    }
}
