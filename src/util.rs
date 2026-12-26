//! Petits utilitaires : formatage, chemins longs Windows, chaînes UTF-16, commandes externes.

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Gravité d'une ligne du journal affiché et du rapport.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Info,
    Warn,
    Error,
}

/// Journal d'une étape : gravité et message.
pub type SayFn<'a> = &'a dyn Fn(Level, String);

/// Délai par défaut d'une commande externe (netsh, reg, pnputil…) : au-delà, elle est arrêtée.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(180);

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

/// Tampon UTF-16 rempli par une API Win32 : texte jusqu'au premier zéro.
pub fn from_wide_nul(buf: &[u16]) -> String {
    String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())])
}

/// Chaîne UTF-16 terminée par un zéro, allouée par Windows (vide si le pointeur est nul).
///
/// # Safety
/// `p` est nul ou pointe vers une chaîne UTF-16 terminée par un zéro, valide pendant l'appel.
pub unsafe fn from_wide_ptr(p: *const u16) -> OsString {
    if p.is_null() {
        return OsString::new();
    }
    let mut n = 0;
    while *p.add(n) != 0 {
        n += 1;
    }
    OsString::from_wide(std::slice::from_raw_parts(p, n))
}

/// Nom du dernier élément d'un chemin (vide s'il n'y en a pas).
pub fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// JSON lu depuis un texte, BOM UTF-8 éventuel ignoré (fichiers écrits par le Bloc-notes ou PowerShell).
pub fn parse_json<T: serde::de::DeserializeOwned>(text: &str) -> serde_json::Result<T> {
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
}

/// Fichier JSON ; `None` s'il est absent ou illisible.
pub fn read_json<T: serde::de::DeserializeOwned>(p: &Path) -> Option<T> {
    parse_json(&std::fs::read_to_string(p).ok()?).ok()
}

/// Chemin au format « verbatim » (`\\?\`) : dépasse la limite de 260 caractères et désigne exactement le nom lu sur le
/// disque. Sans ce préfixe, Windows retire les points et espaces finaux : « Projet. » serait lu comme « Projet ».
/// Les chemins relatifs, déjà préfixés ou contenant `.`, `..` ou un `\` doublé sont laissés tels quels (le préfixe
/// désactive leur normalisation : `.` et `..` deviendraient des noms).
pub fn long_path(p: &Path) -> PathBuf {
    const SEP: u16 = b'\\' as u16;
    let mut w: Vec<u16> = p.as_os_str().encode_wide().map(|c| if c == b'/' as u16 { SEP } else { c }).collect();
    let unc = w.starts_with(&[SEP, SEP]);
    let drive = w.len() > 2 && w[1] == b':' as u16 && w[2] == SEP;
    if !(unc || drive) || (unc && matches!(w.get(2), Some(&c) if c == b'?' as u16 || c == b'.' as u16)) {
        return p.to_path_buf();
    }
    let root = if unc { 2 } else { 3 };
    // `D:\\` seul : aucun élément après la racine
    let body = w[root..].strip_suffix(&[SEP]).unwrap_or(&w[root..]);
    let odd = |c: &[u16]| c.is_empty() || matches!(c, [d] | [d, _] if *d == b'.' as u16 && c.iter().all(|x| x == d));
    if !body.is_empty() && body.split(|c| *c == SEP).any(odd) {
        return p.to_path_buf();
    }
    let prefix = if unc { r"\\?\UNC\" } else { r"\\?\" };
    let rest = w.split_off(if unc { 2 } else { 0 });
    PathBuf::from(OsString::from_wide(&prefix.encode_utf16().chain(rest).collect::<Vec<u16>>()))
}

/// Emplacement réel d'un chemin, même s'il n'existe pas encore en entier : jonctions, liens et lecteurs `subst` résolus.
pub fn real_path(p: &Path) -> PathBuf {
    let mut existing = p;
    let mut rest: Vec<OsString> = Vec::new();
    loop {
        if let Ok(c) = std::fs::canonicalize(existing) {
            return rest.iter().rev().fold(c, |acc, n| acc.join(n));
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(n)) => {
                rest.push(n.to_os_string());
                existing = parent;
            }
            _ => return p.to_path_buf(),
        }
    }
}

/// Volume de ce poste qui conserve les dates exactement (NTFS, ReFS) ; `false` pour un NAS, FAT32 ou exFAT.
pub fn exact_times(p: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW};
    if is_remote(p) {
        return false;
    }
    let mut root = [0u16; 512];
    let mut fs = [0u16; 32];
    let ok = unsafe {
        GetVolumePathNameW(wide(p.as_os_str()).as_ptr(), root.as_mut_ptr(), root.len() as u32) != 0
            && GetVolumeInformationW(
                root.as_ptr(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs.as_mut_ptr(),
                fs.len() as u32,
            ) != 0
    };
    ok && matches!(from_wide_nul(&fs).as_str(), "NTFS" | "ReFS")
}

pub fn is_network_path(p: &Path) -> bool {
    let s = p.as_os_str().to_string_lossy();
    s.starts_with(r"\\") && !s.starts_with(r"\\?\")
}

/// Chemin réseau, y compris un lecteur réseau mappé (`Z:`).
pub fn is_remote(p: &Path) -> bool {
    if is_network_path(p) {
        return true;
    }
    let s = p.as_os_str().to_string_lossy();
    let b = s.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        let root = wide(std::ffi::OsStr::new(&format!("{}:\\", b[0] as char)));
        // DRIVE_REMOTE = 4
        return unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) } == 4;
    }
    false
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

/// `p` est `dir` ou se trouve dedans.
pub fn is_within(p: &Path, dir: &Path) -> bool {
    let (p, d) = (norm_key(p), norm_key(dir));
    !d.is_empty() && (p == d || p.starts_with(&format!("{d}\\")))
}

fn format_systemtime(st: &windows_sys::Win32::Foundation::SYSTEMTIME) -> String {
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond)
}

pub fn now_stamp() -> String {
    // Horodatage local sans dépendance externe : on passe par GetLocalTime.
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    let mut st: SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut st) };
    format_systemtime(&st)
}

pub fn machine_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}

pub fn user_name() -> String {
    std::env::var("USERNAME").unwrap_or_default()
}

/// Identifiant de cette installation de Windows (`MachineGuid`, créé à l'installation) : distingue l'ancien poste
/// du nouveau même s'ils portent le même nom. Vide s'il est illisible.
pub fn machine_id() -> String {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY};
    winreg::RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(r"SOFTWARE\Microsoft\Cryptography", KEY_READ | KEY_WOW64_64KEY)
        .and_then(|k| k.get_value::<String, _>("MachineGuid"))
        .map(|s| s.trim().to_lowercase())
        .unwrap_or_default()
}

/// Identifiant du matériel (UUID SMBIOS, retenu par Windows au démarrage). Vide s'il est illisible ou fantaisiste.
pub fn hardware_id() -> String {
    winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
        .open_subkey(r"SYSTEM\HardwareConfig")
        .and_then(|k| k.get_value::<String, _>("LastConfig"))
        .map(|s| s.trim().trim_matches(['{', '}']).to_lowercase())
        .ok()
        // Cartes mères sans numéro : que des 0 ou que des F
        .filter(|s| s.chars().filter(|c| c.is_ascii_hexdigit()).collect::<std::collections::HashSet<_>>().len() > 2)
        .unwrap_or_default()
}

/// Utilisateur de la session Windows, si WinBackup tourne sous un autre compte (« Exécuter en tant qu'administrateur » avec
/// un autre identifiant) : Bureau, Documents et profils seraient ceux de cet autre compte.
pub fn other_session_user() -> Option<String> {
    use windows_sys::Win32::System::RemoteDesktop::{WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName};
    const CURRENT_SESSION: u32 = u32::MAX;
    let mut p: *mut u16 = std::ptr::null_mut();
    let mut n = 0u32;
    let ok = unsafe { WTSQuerySessionInformationW(std::ptr::null_mut(), CURRENT_SESSION, WTSUserName, &mut p, &mut n) };
    if ok == 0 || p.is_null() {
        return None;
    }
    let session = unsafe {
        let s = from_wide_ptr(p).to_string_lossy().into_owned();
        WTSFreeMemory(p as *mut _);
        s
    };
    (!session.is_empty() && !user_name().is_empty() && !session.eq_ignore_ascii_case(&user_name())).then_some(session)
}

/// Processus lancé avec les droits administrateur ? (mémorisé : appelé à chaque image par l'interface)
pub fn is_admin() -> bool {
    static ADMIN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ADMIN.get_or_init(|| unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 })
}

fn system_root() -> PathBuf {
    std::env::var_os("SystemRoot").filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

/// Chemin complet des outils Windows : appelés par leur seul nom, Windows chercherait d'abord dans le dossier
/// de winbackup.exe (un `powershell.exe` déposé à côté serait exécuté, éventuellement en administrateur).
pub fn program_path(name: &str) -> PathBuf {
    let p = Path::new(name);
    if p.is_absolute() || p.components().count() > 1 {
        return p.to_path_buf();
    }
    let lower = name.to_lowercase();
    let base = lower.strip_suffix(".exe").unwrap_or(&lower);
    let root = system_root();
    match base {
        "explorer" => root.join("explorer.exe"),
        "powershell" => root.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
        "netsh" | "reg" | "taskkill" | "pnputil" | "net" | "notepad" | "curl" | "ping" => root.join("System32").join(format!("{base}.exe")),
        _ => p.to_path_buf(),
    }
}

/// Ouvre une adresse web (navigateur par défaut) ou lance un programme avec des arguments, comme un double-clic.
/// Renvoie `false` si Windows n'a pas pu l'ouvrir.
pub fn shell_open(file: &str, params: Option<&str>) -> bool {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let verb = wide(std::ffi::OsStr::new("open"));
    let file = wide(std::ffi::OsStr::new(file));
    let params = params.map(|p| wide(std::ffi::OsStr::new(p)));
    let r = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            params.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // Plus de 32 : réussite (valeur historique de HINSTANCE)
    r as isize > 32
}

/// Met du texte dans le presse-papiers Windows (eframe est compilé sans sa gestion du presse-papiers).
pub fn copy_text(text: &str) -> bool {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    const CF_UNICODETEXT: u32 = 13;
    let w = wide(std::ffi::OsStr::new(text));
    unsafe {
        // Le presse-papiers peut être occupé un instant par un autre programme
        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(std::ptr::null_mut()) != 0 {
                opened = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if !opened {
            return false;
        }
        let mut ok = false;
        let h = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2);
        if !h.is_null() {
            let p = GlobalLock(h) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
                GlobalUnlock(h);
                EmptyClipboard();
                // Réussite : le presse-papiers devient propriétaire de la mémoire
                ok = !SetClipboardData(CF_UNICODETEXT, h).is_null();
            }
            if !ok {
                GlobalFree(h);
            }
        }
        CloseClipboard();
        ok
    }
}

/// Commande sans fenêtre, outil Windows appelé par son chemin complet.
pub fn command(program: &str) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    let path = program_path(program);
    // Lancé depuis PowerShell 7, WinBackup hérite de ses chemins de modules : Windows PowerShell 5.1 y chargerait des
    // modules incompatibles (Get-AuthenticodeSignature, PrintManagement introuvables). Sans la variable, il prend les siens.
    let powershell = path.file_stem().is_some_and(|s| s.eq_ignore_ascii_case("powershell"));
    let mut c = std::process::Command::new(path);
    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    if powershell {
        c.env_remove("PSModulePath");
    }
    c
}

/// Lance une commande sans fenêtre et renvoie (réussite, sortie standard + erreur) ; arrêtée après `COMMAND_TIMEOUT`.
pub fn run_hidden(program: &str, args: &[&str]) -> std::io::Result<(bool, String)> {
    run_hidden_timeout(program, args, COMMAND_TIMEOUT)
}

/// Comme `run_hidden`, avec un délai choisi : une commande bloquée ne fige pas la sauvegarde.
pub fn run_hidden_timeout(program: &str, args: &[&str], timeout: Duration) -> std::io::Result<(bool, String)> {
    use std::io::Read;
    use std::process::Stdio;
    let mut child = command(program).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let (tx, rx) = std::sync::mpsc::channel();
    let pipes: [Option<Box<dyn Read + Send>>; 2] =
        [child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>), child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>)];
    for (i, pipe) in pipes.into_iter().enumerate() {
        if let Some(mut pipe) = pipe {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut b = Vec::new();
                let _ = pipe.read_to_end(&mut b);
                let _ = tx.send((i, b));
            });
        }
    }
    drop(tx);
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break Some(s);
        }
        if start.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    // Un sous-processus peut garder les sorties ouvertes : on n'attend pas indéfiniment leur fermeture
    let mut out = [Vec::new(), Vec::new()];
    let deadline = Instant::now() + Duration::from_secs(2);
    while let Ok((i, b)) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        out[i] = b;
    }
    let Some(status) = status else {
        return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, format!("{program} : délai de {} s dépassé", timeout.as_secs())));
    };
    let mut text = decode_console(&out[0]);
    text.push_str(&decode_console(&out[1]));
    Ok((status.success(), text))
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

/// Chaîne entre apostrophes pour PowerShell. PowerShell reconnaît aussi les apostrophes typographiques
/// (‘ ’ ‚ ‛) comme délimiteurs : chacune est doublée, sinon « l’accueil » terminerait la chaîne.
pub fn ps_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

/// État de la signature Authenticode d'un fichier (`Valid`, `NotSigned`, `HashMismatch`…).
pub fn authenticode(file: &Path) -> Result<String, String> {
    let script = format!("(Get-AuthenticodeSignature -LiteralPath {}).Status", ps_quote(&file.to_string_lossy()));
    let (ok, out) = run_hidden("powershell", &["-NoProfile", "-NonInteractive", "-Command", &script]).map_err(|e| e.to_string())?;
    let status = out.trim();
    // Une erreur de PowerShell n'est pas un état de signature
    if !ok || status.is_empty() || status.contains(char::is_whitespace) {
        return Err(format!("vérification de signature impossible : {}", status.lines().next().unwrap_or("PowerShell sans réponse")));
    }
    Ok(status.to_string())
}

/// Premier nom libre pour mettre un fichier de côté : `nom.avant_winbackup`, puis `nom.avant_winbackup.2`…
pub fn aside_path(p: &Path) -> PathBuf {
    let name = file_name(p);
    (1..)
        .map(|i| p.with_file_name(if i == 1 { format!("{name}.avant_winbackup") } else { format!("{name}.avant_winbackup.{i}") }))
        .find(|c| !c.exists())
        .unwrap()
}

/// Met un fichier existant de côté (renommé) au lieu de le supprimer ; rien si absent.
pub fn keep_aside(p: &Path) -> std::io::Result<Option<PathBuf>> {
    if !p.exists() {
        return Ok(None);
    }
    let to = aside_path(p);
    std::fs::rename(p, &to)?;
    Ok(Some(to))
}

/// Copie de côté d'un fichier existant avant de le réécrire ; rien si absent.
pub fn copy_aside(p: &Path) -> std::io::Result<Option<PathBuf>> {
    if !p.is_file() {
        return Ok(None);
    }
    let to = aside_path(p);
    std::fs::copy(p, &to)?;
    Ok(Some(to))
}

/// Écrit un fichier en entier ou pas du tout : le contenu est écrit à côté (`*.winbackup.tmp`), vidé sur le disque,
/// puis renommé par-dessus l'ancien. Une coupure (réseau, courant) laisse l'ancienne version intacte au lieu d'un
/// fichier tronqué.
pub fn write_atomic(path: &Path, data: impl AsRef<[u8]>) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_file_name(format!("{}.winbackup.tmp", file_name(path)));
    let res = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data.as_ref())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// Noms longs (`PROGRA~1` → `Program Files`) pour la partie du chemin qui existe.
pub fn expand_short_names(p: &Path) -> PathBuf {
    use windows_sys::Win32::Storage::FileSystem::GetLongPathNameW;
    let mut existing = p;
    let mut rest: Vec<OsString> = Vec::new();
    while !existing.exists() {
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(n)) => {
                rest.push(n.to_os_string());
                existing = parent;
            }
            _ => return p.to_path_buf(),
        }
    }
    let w = wide(existing.as_os_str());
    let mut buf = vec![0u16; 32768];
    let n = unsafe { GetLongPathNameW(w.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    let base = if n == 0 || n >= buf.len() { existing.to_path_buf() } else { PathBuf::from(OsString::from_wide(&buf[..n])) };
    rest.iter().rev().fold(base, |acc, n| acc.join(n))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Remplace le presse-papiers : cargo test -- --ignored copy_text_live
    #[test]
    #[ignore]
    fn copy_text_live() {
        assert!(copy_text("WinBackup chrome://password-manager/passwords é"));
    }

    #[test]
    fn powershell_quotes_typographic_apostrophes() {
        assert_eq!(ps_quote("L'accueil"), "'L''accueil'");
        assert_eq!(ps_quote("de l’accueil"), "'de l’’accueil'");
        assert_eq!(ps_quote("x‘y‚z‛"), "'x‘‘y‚‚z‛‛'");
    }

    #[test]
    fn powershell_quoting_survives_injection() {
        // Exécuté réellement : le texte doit ressortir tel quel, sans exécuter la commande glissée dedans
        let evil = "a’; Write-Output PIRATE; ’b";
        let (ok, out) = run_hidden("powershell", &["-NoProfile", "-NonInteractive", "-Command", &format!("Write-Output {}", ps_quote(evil))]).unwrap();
        assert!(ok, "{out}");
        assert_eq!(out.lines().filter(|l| l.trim() == "PIRATE").count(), 0, "{out}");
    }

    #[test]
    fn authenticode_status() {
        // powershell.exe est signé par Microsoft ; un fichier texte ne l'est pas
        assert_eq!(authenticode(&program_path("powershell")).unwrap(), "Valid");
        let f = std::env::temp_dir().join(format!("wb_sig_{}.txt", std::process::id()));
        std::fs::write(&f, "x").unwrap();
        assert_ne!(authenticode(&f).unwrap(), "Valid");
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn long_paths() {
        let long = format!(r"C:\{}", "a\\".repeat(130));
        assert!(long_path(Path::new(&long)).to_string_lossy().starts_with(r"\\?\C:\"));
        let slashes = long.replace('\\', "/");
        assert!(!long_path(Path::new(&slashes)).to_string_lossy().contains('/'));
        let dotdot = format!(r"{long}..\b");
        assert_eq!(long_path(Path::new(&dotdot)), PathBuf::from(&dotdot));
        let device = format!(r"\\.\{}", "a".repeat(260));
        assert_eq!(long_path(Path::new(&device)), PathBuf::from(&device));
        let lp = |s: &str| long_path(Path::new(s)).to_string_lossy().into_owned();
        assert_eq!(lp(r"C:\court. "), r"\\?\C:\court. ", "nom exact, même court");
        assert_eq!((lp(r"D:\"), lp(r"\\nas\p\é.txt")), (r"\\?\D:\".into(), r"\\?\UNC\nas\p\é.txt".into()));
        for same in ["relatif", r"C:", r"C:relatif", r"C:\a\.\b", r"C:\a\\b", r"\\?\C:\a", ""] {
            assert_eq!(lp(same), same);
        }
    }

    #[test]
    fn commands_time_out() {
        let t = Instant::now();
        let r = run_hidden_timeout("ping", &["-n", "30", "127.0.0.1"], Duration::from_millis(500));
        assert!(r.is_err() && t.elapsed() < Duration::from_secs(10));
        assert!(run_hidden("ping", &["-n", "1", "127.0.0.1"]).unwrap().0);
    }

    #[test]
    fn tools_by_full_path() {
        assert!(program_path("netsh").is_absolute() && program_path("netsh").ends_with(r"System32\netsh.exe"));
        assert!(program_path("powershell").is_file());
        assert_eq!(program_path(r"C:\x\y.exe"), PathBuf::from(r"C:\x\y.exe"));
    }

    #[test]
    fn atomic_write_replaces_or_keeps_the_old_file() {
        let d = std::env::temp_dir().join(format!("wb_atomic_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("backup_mappings.json");
        write_atomic(&f, "ancien").unwrap();
        write_atomic(&f, "nouveau").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "nouveau");
        assert!(!d.join("backup_mappings.json.winbackup.tmp").exists(), "pas de fichier temporaire laissé");
        // Remplacement impossible (un dossier porte ce nom) : rien d'abîmé, pas de reste
        let blocked = d.join("bloqué");
        std::fs::create_dir_all(blocked.join("dedans")).unwrap();
        assert!(write_atomic(&blocked, "x").is_err());
        assert!(blocked.join("dedans").is_dir() && !d.join("bloqué.winbackup.tmp").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn set_aside_never_overwrites() {
        let d = std::env::temp_dir().join(format!("wb_aside_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("profiles.ini");
        std::fs::write(&f, "1").unwrap();
        assert_eq!(keep_aside(&f).unwrap(), Some(d.join("profiles.ini.avant_winbackup")));
        std::fs::write(&f, "2").unwrap();
        assert_eq!(copy_aside(&f).unwrap(), Some(d.join("profiles.ini.avant_winbackup.2")));
        assert_eq!(std::fs::read_to_string(d.join("profiles.ini.avant_winbackup")).unwrap(), "1");
        assert!(f.exists() && keep_aside(&d.join("absent")).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn short_names_are_expanded() {
        // Noms 8.3 parfois désactivés (serveurs, CI) : rien à vérifier alors
        if !Path::new(r"C:\PROGRA~1").exists() {
            return;
        }
        let root = expand_short_names(Path::new(r"C:\PROGRA~1\inexistant"));
        assert!(norm_key(&root).starts_with(r"c:\program files"), "{}", root.display());
    }
}
