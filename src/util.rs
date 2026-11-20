//! Petits utilitaires : formatage, chemins longs Windows, chaînes UTF-16.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Taille lisible (même présentation que la version C# : « 1,5 Go »).
pub fn format_size(bytes: u64) -> String {
    if bytes == 0 {
        return "0 octets".into();
    }
    const UNITS: [&str; 6] = ["octets", "Ko", "Mo", "Go", "To", "Po"];
    let mut size = bytes as f64;
    let mut i = 0;
    while size >= 1024.0 && i < UNITS.len() - 1 {
        size /= 1024.0;
        i += 1;
    }
    if i == 0 {
        return format!("{} {}", bytes, UNITS[0]);
    }
    let s = format!("{:.2}", size);
    let s = s.trim_end_matches('0').trim_end_matches('.').replace('.', ",");
    format!("{s} {}", UNITS[i])
}

pub fn format_duration(d: std::time::Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{} h {:02} min {:02} s", s / 3600, (s % 3600) / 60, s % 60)
    } else if s >= 60 {
        format!("{} min {:02} s", s / 60, s % 60)
    } else {
        format!("{:.1} s", d.as_secs_f32())
    }
}

/// Chaîne UTF-16 terminée par un zéro, pour les API Win32.
pub fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// Chemin au format « verbatim » (`\\?\`) pour dépasser la limite de 260 caractères.
/// Les chemins relatifs ou déjà préfixés sont laissés tels quels.
pub fn long_path(p: &Path) -> PathBuf {
    let s = p.as_os_str().to_string_lossy();
    if s.starts_with(r"\\?\") || s.len() < 240 {
        return p.to_path_buf();
    }
    if let Some(rest) = s.strip_prefix(r"\\") {
        return PathBuf::from(format!(r"\\?\UNC\{}", rest));
    }
    let b = s.as_bytes();
    if b.len() > 2 && b[1] == b':' {
        return PathBuf::from(format!(r"\\?\{}", s));
    }
    p.to_path_buf()
}

pub fn is_network_path(p: &Path) -> bool {
    let s = p.as_os_str().to_string_lossy();
    s.starts_with(r"\\") && !s.starts_with(r"\\?\")
}

/// Normalise pour comparer : sans `\` final, en minuscules.
pub fn norm_key(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// Les deux chemins sont identiques ou l'un contient l'autre.
pub fn overlaps(a: &Path, b: &Path) -> bool {
    let a = norm_key(a);
    let b = norm_key(b);
    a == b || a.starts_with(&format!("{b}\\")) || b.starts_with(&format!("{a}\\"))
}

pub fn now_stamp() -> String {
    // Horodatage local sans dépendance externe : on passe par GetLocalTime.
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut st) };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond)
}

pub fn machine_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}

pub fn user_name() -> String {
    std::env::var("USERNAME").unwrap_or_default()
}

/// Processus lancé avec les droits administrateur ? (mémorisé : appelé à chaque image par l'interface)
pub fn is_admin() -> bool {
    static ADMIN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ADMIN.get_or_init(|| unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 })
}

/// Lance une commande sans fenêtre et renvoie (réussite, sortie standard + erreur).
pub fn run_hidden(program: &str, args: &[&str]) -> std::io::Result<(bool, String)> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new(program).args(args).creation_flags(0x0800_0000).stdin(std::process::Stdio::null()).output()?;
    let mut text = decode_console(&out.stdout);
    text.push_str(&decode_console(&out.stderr));
    Ok((out.status.success(), text))
}

/// Sortie console : UTF-8 si valide, sinon page de code OEM (850 en français) décodée au mieux.
fn decode_console(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => b.iter().map(|&c| if c < 0x80 { c as char } else { cp850(c) }).collect(),
    }
}

fn cp850(c: u8) -> char {
    // Lettres accentuées courantes de la page 850 ; le reste devient « ? »
    match c {
        0x82 => 'é',
        0x85 => 'à',
        0x87 => 'ç',
        0x88 => 'ê',
        0x8A => 'è',
        0x8B => 'ï',
        0x8C => 'î',
        0x93 => 'ô',
        0x96 => 'û',
        0x97 => 'ù',
        0x90 => 'É',
        0xFF => ' ',
        _ => '?',
    }
}

/// Espace libre (octets) du volume qui contient `p` (local ou UNC).
pub fn free_space(p: &Path) -> Option<u64> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    // Le dossier peut ne pas exister encore : on remonte jusqu'au premier parent existant
    let mut cur = Some(p);
    while let Some(c) = cur {
        if c.exists() {
            let w = wide(c.as_os_str());
            let mut free = 0u64;
            let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
            return (ok != 0).then_some(free);
        }
        cur = c.parent();
    }
    None
}

/// Chaîne entre apostrophes pour PowerShell.
pub fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Dossier temporaire propre à WinBackup (supprimé par l'appelant).
pub fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("winbackup_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::create_dir_all(&d);
    short_path(&d)
}

/// Nom court 8.3 (sans espaces) quand il existe : certains outils (netsh) découpent mal les chemins avec espaces.
pub fn short_path(p: &Path) -> PathBuf {
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
    let w = wide(p.as_os_str());
    let mut buf = vec![0u16; 1024];
    let n = unsafe { GetShortPathNameW(w.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return p.to_path_buf();
    }
    PathBuf::from(String::from_utf16_lossy(&buf[..n]))
}
