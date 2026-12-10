//! Journal détaillé (diagnostic) : chaque décision du moteur de copie écrite dans un fichier texte.
//!
//! Activé par le réglage « Journal détaillé » (`DetailedLog` dans `winbackup.json`) ou l'option `--journal-detaille`.
//! Désactivé, il ne coûte qu'une lecture atomique par point de trace. Le fichier est écrit à côté de `winbackup.exe`
//! (sinon, dossier protégé ou clé en lecture seule, dans `%LOCALAPPDATA%\WinBackup\Journaux`) puis copié à côté du
//! rapport en fin d'opération, pour être joint à une demande d'aide.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Mutex;

pub const FLAG: &str = "--journal-detaille";
/// Journaux gardés dans leur dossier (les plus anciens sont supprimés)
const KEEP: usize = 20;

static ENABLED: AtomicBool = AtomicBool::new(false);
static FORCED: AtomicBool = AtomicBool::new(false);
static FILE: Mutex<Option<(File, PathBuf)>> = Mutex::new(None);

/// `--journal-detaille` sur la ligne de commande : actif quel que soit le réglage.
pub fn force_from_args(args: impl Iterator<Item = String>) {
    if args.into_iter().any(|a| a.eq_ignore_ascii_case(FLAG)) {
        FORCED.store(true, Relaxed);
    }
}

pub fn forced() -> bool {
    FORCED.load(Relaxed)
}

#[inline]
pub fn enabled() -> bool {
    ENABLED.load(Relaxed)
}

/// Dossiers essayés : celui de l'exe d'abord, le dossier local de l'utilisateur ensuite.
fn dirs() -> impl Iterator<Item = PathBuf> {
    let beside_exe = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    beside_exe.into_iter().chain(std::iter::once(crate::paths::local_app_data().join("WinBackup").join("Journaux")))
}

/// Ouvre un nouveau journal (`kind` : « sauvegarde », « restauration »). Renvoie son chemin.
pub fn start(kind: &str) -> Option<PathBuf> {
    let stamp = crate::util::now_stamp().replace([':', ' '], "-");
    let name = format!("winbackup_detail_{kind}_{}_{stamp}.log", crate::util::machine_name());
    let (mut f, path) = dirs().find_map(|dir| {
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join(&name);
        let f = File::create(&path).ok()?;
        cleanup(&dir, &path);
        Some((f, path))
    })?;
    // BOM UTF-8 : accents lisibles dans le Bloc-notes des anciens Windows 10
    let _ = f.write_all("\u{feff}".as_bytes());
    *FILE.lock().unwrap() = Some((f, path.clone()));
    ENABLED.store(true, Relaxed);
    Some(path)
}

/// Ferme le journal ; renvoie son chemin.
pub fn stop() -> Option<PathBuf> {
    ENABLED.store(false, Relaxed);
    let (mut f, p) = FILE.lock().unwrap().take()?;
    let _ = f.flush();
    Some(p)
}

/// Garde les `KEEP` journaux les plus récents (`current` compris, jamais supprimé).
fn cleanup(dir: &Path, current: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut logs: Vec<(std::time::SystemTime, PathBuf)> = rd
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("winbackup_detail_") && e.path() != current)
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if logs.len() < KEEP {
        return;
    }
    logs.sort();
    for (_, p) in &logs[..logs.len() + 1 - KEEP] {
        let _ = std::fs::remove_file(p);
    }
}

/// Écrit une ligne horodatée (ms) avec le fil d'exécution. Écrite immédiatement : un plantage ou une coupure ne
/// fait pas perdre les dernières lignes, celles qui comptent.
pub fn line(args: std::fmt::Arguments) {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut st) };
    let id = format!("{:?}", std::thread::current().id());
    let id = id.trim_start_matches("ThreadId(").trim_end_matches(')');
    let text = format!("{:02}:{:02}:{:02}.{:03} [T{id:>3}] {args}\r\n", st.wHour, st.wMinute, st.wSecond, st.wMilliseconds);
    // Verrou empoisonné (plantage d'un autre fil) : on écrit quand même
    let mut g = FILE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((f, _)) = g.as_mut() {
        let _ = f.write_all(text.as_bytes());
    }
}

/// Erreur Windows complète : code numérique + message du système (le rapport ne garde qu'un résumé).
pub fn err(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(c) => format!("code {c} ({e})"),
        None => format!("{:?} ({e})", e.kind()),
    }
}

/// Date d'un fichier (FILETIME, UTC) lisible : `2026-12-10 08:15:02.123 UTC`.
pub fn filetime(ft: u64) -> String {
    if ft == 0 {
        return "0".into();
    }
    let ms_total = ft / 10_000;
    let ms = ms_total % 1000;
    let secs = ms_total / 1000;
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Jours depuis 1601-01-01 → date civile (algorithme de H. Hinnant, jours comptés depuis le 0000-03-01)
    let z = days as i64 + 584_694;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}.{ms:03} UTC", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Attributs Windows d'un fichier, en clair (lecture seule, caché, système, chiffré EFS, compressé, en ligne…).
pub fn attrs(a: u32) -> String {
    const NAMES: [(u32, &str); 14] = [
        (0x1, "lecture-seule"),
        (0x2, "caché"),
        (0x4, "système"),
        (0x20, "archive"),
        (0x100, "temporaire"),
        (0x200, "creux"),
        (0x400, "point-d'analyse"),
        (0x800, "compressé"),
        (0x1000, "hors-ligne"),
        (0x4000, "chiffré-EFS"),
        (0x80000, "épinglé"),
        (0x100000, "non-épinglé"),
        (0x40000, "rappel-à-l'ouverture"),
        (0x400000, "rappel-à-la-lecture"),
    ];
    let names: Vec<&str> = NAMES.iter().filter(|(b, _)| a & b != 0).map(|(_, n)| *n).collect();
    if names.is_empty() {
        format!("0x{a:X}")
    } else {
        format!("0x{a:X} {}", names.join(","))
    }
}

/// Une ligne du journal détaillé (ne fait rien, sans même formater, quand il est désactivé).
#[macro_export]
macro_rules! trace {
    ($($a:tt)*) => {
        if $crate::trace::enabled() {
            $crate::trace::line(format_args!($($a)*));
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filetime_is_readable() {
        // 2000-01-01 00:00:00 UTC = 125 911 584 000 000 000 (unités de 100 ns depuis 1601)
        assert_eq!(filetime(125_911_584_000_000_000), "2000-01-01 00:00:00.000 UTC");
        // 1601-01-01
        assert_eq!(filetime(1), "1601-01-01 00:00:00.000 UTC");
        // 2024-02-29 12:34:56.789 UTC
        assert_eq!(filetime(133_536_836_967_890_000), "2024-02-29 12:34:56.789 UTC");
    }

    #[test]
    fn attributes_are_named() {
        assert_eq!(attrs(0x80), "0x80");
        assert_eq!(attrs(0x4021), "0x4021 lecture-seule,archive,chiffré-EFS");
    }

    #[test]
    fn flag_is_detected() {
        force_from_args(["--onglet".to_string(), "x".into()].into_iter());
        assert!(!forced());
    }
}
