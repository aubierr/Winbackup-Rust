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
    p.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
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
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    )
}

pub fn today_stamp() -> String {
    now_stamp()[..10].to_string()
}

pub fn machine_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}

pub fn user_name() -> String {
    std::env::var("USERNAME").unwrap_or_default()
}
