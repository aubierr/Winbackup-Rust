//! Imprimantes : sauvegarde des imprimantes réseau (et de leurs pilotes) puis réinstallation.
//!
//! * imprimantes partagées (`\\serveur\imprimante`) : reconnectées, le pilote vient du serveur d'impression ;
//! * imprimantes IP directes (port TCP/IP standard) : port + imprimante recréés ; le paquet de pilote est copié
//!   depuis le magasin de pilotes de Windows à la sauvegarde puis réinstallé (`pnputil`), droits administrateur requis ;
//! * imprimantes WSD (découverte réseau) dont l'adresse IPv4 est connue : recréées en IP directe (port 9100),
//!   plus fiable qu'attendre la découverte automatique sur le nouveau poste ;
//! * USB : Windows les réinstalle tout seul au branchement ;
//! * imprimantes virtuelles (PDF, XPS, OneNote, Fax) : présentes sur tous les postes, ignorées.

use crate::util::{is_admin, ps_quote, run_hidden, run_hidden_timeout, wide, Level, SayFn};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use windows_sys::Win32::Graphics::Printing::*;

pub const PRINTERS_DIR: &str = "_Printers";
const PRINTERS_FILE: &str = "printers.json";

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "PascalCase", default)]
pub struct Printer {
    pub name: String,
    pub driver: String,
    pub port: String,
    /// Adresse IP ou nom d'hôte (port TCP/IP standard)
    pub host: String,
    pub port_number: u32,
    /// Connexion à une imprimante partagée par un serveur (`\\serveur\nom`)
    pub connection: bool,
    /// Imprimante trouvée par découverte réseau (WSD) : port d'origine non recréable, remplacé par un port IP
    pub wsd: bool,
    pub default: bool,
    /// Dossier du paquet de pilote dans la sauvegarde (`_Printers\Drivers\…`), vide si pilote Windows
    pub driver_package: String,
}

impl Printer {
    fn kind(&self) -> Kind {
        if self.connection {
            Kind::Shared
        } else if !self.host.is_empty() {
            Kind::Ip
        } else {
            Kind::Other
        }
    }
}

#[derive(PartialEq, Debug)]
enum Kind {
    Shared,
    Ip,
    Other,
}

/// Chaîne d'une structure du spouleur (pointeur dans le tampon d'énumération).
fn pwstr(p: *mut u16) -> String {
    unsafe { crate::util::from_wide_ptr(p) }.to_string_lossy().into_owned()
}

/// Appel en deux temps des API d'énumération du spouleur (taille puis données).
/// Tampon de `u64` : aligné pour les structures renvoyées (pointeurs). Si la liste grandit entre les deux appels
/// (imprimante ajoutée), on recommence avec la nouvelle taille au lieu de renvoyer une liste vide.
fn enum_buffer(call: impl Fn(*mut u8, u32, &mut u32, &mut u32) -> i32) -> (Vec<u64>, usize) {
    let (mut needed, mut returned) = (0u32, 0u32);
    call(std::ptr::null_mut(), 0, &mut needed, &mut returned);
    for _ in 0..4 {
        if needed == 0 {
            return (vec![], 0);
        }
        let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
        let size = needed;
        if call(buf.as_mut_ptr() as *mut u8, size, &mut needed, &mut returned) != 0 {
            return (buf, returned as usize);
        }
        // ERROR_INSUFFICIENT_BUFFER : `needed` contient la nouvelle taille
        if std::io::Error::last_os_error().raw_os_error() != Some(122) || needed <= size {
            break;
        }
    }
    (vec![], 0)
}

fn default_printer() -> String {
    let mut n = 0u32;
    unsafe { GetDefaultPrinterW(std::ptr::null_mut(), &mut n) };
    if n == 0 {
        return String::new();
    }
    let mut buf = vec![0u16; n as usize];
    if unsafe { GetDefaultPrinterW(buf.as_mut_ptr(), &mut n) } == 0 {
        return String::new();
    }
    crate::util::from_wide_nul(&buf)
}

/// Adresse d'un port TCP/IP standard (lue dans le registre, sans droits administrateur).
fn tcp_port(port: &str) -> Option<(String, u32)> {
    use winreg::enums::HKEY_LOCAL_MACHINE;
    let k = winreg::RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(format!(r"SYSTEM\CurrentControlSet\Control\Print\Monitors\Standard TCP/IP Port\Ports\{port}"))
        .ok()?;
    let host: String = k.get_value("HostName").ok().filter(|h: &String| !h.trim().is_empty()).or_else(|| k.get_value("IPAddress").ok())?;
    let number: u32 = k.get_value("PortNumber").unwrap_or(9100);
    (!host.trim().is_empty()).then(|| (host.trim().to_string(), number))
}

/// Adresse IPv4 d'une imprimante WSD : port WSD → UUID (finit par l'adresse MAC) → périphérique découvert.
fn wsd_host(port: &str) -> Option<String> {
    use winreg::enums::HKEY_LOCAL_MACHINE;
    let hklm = winreg::RegKey::predef(HKEY_LOCAL_MACHINE);
    let uuid: String =
        hklm.open_subkey(format!(r"SYSTEM\CurrentControlSet\Control\Print\Monitors\WSD Port\Ports\{port}")).ok()?.get_value("Printer UUID").ok()?;
    let mac = uuid.rsplit('-').next()?.to_lowercase();
    if mac.len() != 12 {
        return None;
    }
    let devices = hklm.open_subkey(r"SYSTEM\CurrentControlSet\Enum\SWD\DAFWSDProvider").ok()?;
    devices.enum_keys().flatten().find_map(|k| {
        let d = devices.open_subkey(&k).ok()?;
        let name: String = d.get_value("FriendlyName").ok()?;
        if !name.to_lowercase().contains(&format!("[{mac}]")) {
            return None;
        }
        ipv4_of_url(&d.get_value::<String, _>("LocationInformation").ok()?)
    })
}

/// `http://192.168.10.230:80/WebServices/Device` → `192.168.10.230` (les adresses IPv6 locales ne servent à rien ailleurs).
fn ipv4_of_url(url: &str) -> Option<String> {
    let host = url.split("://").nth(1)?.split(['/', ':']).next()?;
    host.parse::<std::net::Ipv4Addr>().ok().map(|ip| ip.to_string())
}

/// Imprimantes installées sur ce poste.
pub fn list() -> Vec<Printer> {
    let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
    let (buf, n) = enum_buffer(|b, cb, need, ret| unsafe { EnumPrintersW(flags, std::ptr::null(), 2, b, cb, need, ret) });
    if n == 0 {
        return vec![];
    }
    let infos = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const PRINTER_INFO_2W, n) };
    let def = default_printer();
    infos
        .iter()
        .map(|i| {
            let name = pwstr(i.pPrinterName);
            let port = pwstr(i.pPortName);
            let (mut host, mut port_number) = tcp_port(&port).unwrap_or_default();
            let wsd = port.starts_with("WSD-");
            let mut port = port;
            if wsd {
                if let Some(ip) = wsd_host(&port) {
                    port = format!("IP_{ip}");
                    host = ip;
                    port_number = 9100;
                }
            }
            Printer {
                wsd,
                connection: name.starts_with(r"\\"),
                default: name.eq_ignore_ascii_case(&def),
                driver: pwstr(i.pDriverName),
                name,
                port,
                host,
                port_number,
                driver_package: String::new(),
            }
        })
        .collect()
}

/// Pilotes d'impression installés : nom → chemin du .inf dans le magasin de pilotes.
fn installed_drivers() -> Vec<(String, PathBuf)> {
    let (buf, n) = enum_buffer(|b, cb, need, ret| unsafe { EnumPrinterDriversW(std::ptr::null(), std::ptr::null(), 8, b, cb, need, ret) });
    if n == 0 {
        return vec![];
    }
    let infos = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const DRIVER_INFO_8W, n) };
    infos.iter().map(|d| (pwstr(d.pName), PathBuf::from(pwstr(d.pszInfPath)))).collect()
}

/// Paquet de pilote à emporter : dossier du magasin (`FileRepository\xxx.inf_amd64_…`), sauf pilotes fournis par Windows.
fn driver_package_dir(inf: &Path) -> Option<PathBuf> {
    let file = inf.file_name()?.to_string_lossy().to_lowercase();
    if file.starts_with("ntprint") || file.starts_with("prnms") {
        return None;
    }
    let dir = inf.parent()?;
    let in_store = dir.parent().and_then(|p| p.file_name()).is_some_and(|n| n.eq_ignore_ascii_case("FileRepository"));
    in_store.then(|| dir.to_path_buf())
}

fn copy_dir(src: &Path, dst: &Path) -> std::io::Result<u64> {
    std::fs::create_dir_all(dst)?;
    let mut total = 0;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let to = dst.join(e.file_name());
        if e.file_type()?.is_dir() {
            total += copy_dir(&e.path(), &to)?;
        } else {
            total += std::fs::copy(e.path(), to)?;
        }
    }
    Ok(total)
}

/// Une imprimante telle qu'affichée dans `printers.txt`.
struct PrinterLine {
    name: String,
    driver: String,
    port: String,
    share: String,
}

/// Contenu de `printers.txt`.
fn printers_text(machine: &str, date: &str, printers: &[PrinterLine]) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(out, "=== IMPRIMANTES ===\n# Poste : {machine}\n# Date  : {date}\n");
    for p in printers {
        let _ = writeln!(out, "Nom     : {}", p.name);
        let _ = writeln!(out, "Pilote  : {}", p.driver);
        let _ = writeln!(out, "Port    : {}", p.port);
        if !p.share.is_empty() {
            let _ = writeln!(out, "Partage : {}", p.share);
        }
        let _ = writeln!(out, "{}", "-".repeat(60));
    }
    out.push_str("=== FIN DE LA LISTE ===\n");
    out
}

/// Liste lisible de toutes les imprimantes du poste (`printers.txt`), pour information : la réinstallation utilise `printers.json`.
pub fn export_printers(root: &Path) -> std::io::Result<usize> {
    let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
    let (buf, n) = enum_buffer(|b, cb, need, ret| unsafe { EnumPrintersW(flags, std::ptr::null(), 2, b, cb, need, ret) });
    let infos: &[PRINTER_INFO_2W] = if n == 0 { &[] } else { unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const PRINTER_INFO_2W, n) } };
    let printers: Vec<PrinterLine> = infos
        .iter()
        .map(|i| PrinterLine { name: pwstr(i.pPrinterName), driver: pwstr(i.pDriverName), port: pwstr(i.pPortName), share: pwstr(i.pShareName) })
        .collect();
    let dir = root.join(PRINTERS_DIR);
    std::fs::create_dir_all(&dir)?;
    crate::util::write_atomic(&dir.join("printers.txt"), printers_text(&crate::util::machine_name(), &crate::util::now_stamp(), &printers))?;
    Ok(printers.len())
}

/// Sauvegarde : liste (`printers.json`) + paquets de pilotes des imprimantes IP.
pub fn backup(root: &Path, log: SayFn) -> std::io::Result<usize> {
    let all = list();
    for p in all.iter().filter(|p| p.wsd && p.host.is_empty()) {
        log(Level::Warn, format!("Imprimante {} (WSD) : adresse IPv4 inconnue, à réinstaller à la main si Windows ne la retrouve pas", p.name));
    }
    let mut printers: Vec<Printer> = all.into_iter().filter(|p| p.kind() != Kind::Other).collect();
    let dir = root.join(PRINTERS_DIR);
    std::fs::create_dir_all(&dir)?;
    let drivers = installed_drivers();
    for p in printers.iter_mut().filter(|p| p.kind() == Kind::Ip) {
        let Some(pkg) = drivers.iter().find(|(n, _)| n == &p.driver).and_then(|(_, inf)| driver_package_dir(inf)) else { continue };
        let rel = format!(r"Drivers\{}", crate::util::file_name(&pkg));
        if !dir.join(&rel).is_dir() {
            match copy_dir(&pkg, &dir.join(&rel)) {
                Ok(bytes) => log(Level::Info, format!("Pilote « {} » sauvegardé ({})", p.driver, crate::util::format_size(bytes))),
                Err(e) => {
                    log(Level::Warn, format!("Pilote « {} » non sauvegardé : {e}", p.driver));
                    continue;
                }
            }
        }
        p.driver_package = rel;
    }
    crate::util::write_atomic(&dir.join(PRINTERS_FILE), serde_json::to_string_pretty(&printers).unwrap_or_default())?;
    Ok(printers.len())
}

fn load(root: &Path) -> Vec<Printer> {
    crate::util::read_json(&root.join(PRINTERS_DIR).join(PRINTERS_FILE)).unwrap_or_default()
}

/// Reconnexion d'une imprimante partagée ; un serveur éteint ne doit pas bloquer la restauration.
fn connect(name: &str) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    let n = name.to_string();
    std::thread::spawn(move || {
        let w = wide(std::ffi::OsStr::new(&n));
        let _ = tx.send(unsafe { AddPrinterConnectionW(w.as_ptr()) } != 0);
    });
    rx.recv_timeout(std::time::Duration::from_secs(90)).unwrap_or(false)
}

/// Script PowerShell (module PrintManagement) qui recrée pilote, port et imprimante ; une ligne OK/KO par imprimante.
fn ip_script(list: &[&Printer]) -> String {
    let mut s = String::from("$ErrorActionPreference='Stop'\n");
    // Index plutôt que nom dans la sortie : les accents passent mal par la console
    for (i, p) in list.iter().enumerate() {
        let (n, d, port) = (ps_quote(&p.name), ps_quote(&p.driver), ps_quote(&p.port));
        s.push_str(&format!(
            "try {{ if (-not (Get-PrinterDriver -Name {d} -ErrorAction SilentlyContinue)) {{ Add-PrinterDriver -Name {d} }}; \
             if (-not (Get-PrinterPort -Name {port} -ErrorAction SilentlyContinue)) {{ Add-PrinterPort -Name {port} -PrinterHostAddress {h} -PortNumber {num} }}; \
             Add-Printer -Name {n} -DriverName {d} -PortName {port}; Write-Output 'OK|{i}' }} \
             catch {{ Write-Output ('KO|{i}|' + $_.Exception.Message) }}\n",
            h = ps_quote(&p.host),
            num = if p.port_number == 0 { 9100 } else { p.port_number },
        ));
    }
    s
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn powershell(script: &str) -> std::io::Result<(bool, String)> {
    let utf16: Vec<u8> = script.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    // L'installation des pilotes peut être longue, mais pas infinie
    let args = ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &base64(&utf16)];
    run_hidden_timeout("powershell", &args, std::time::Duration::from_secs(900))
}

/// Dossier de pilote lu dans `printers.json` : `Drivers\<paquet>` exactement (pas de `..`, de lecteur ni de sous-dossier).
fn safe_driver_package(rel: &str) -> bool {
    let mut parts = rel.split(['\\', '/']);
    let (Some(first), Some(name), None) = (parts.next(), parts.next(), parts.next()) else { return false };
    first.eq_ignore_ascii_case("Drivers") && !name.is_empty() && name != "." && name != ".." && !name.contains(':')
}

/// Prépare le paquet de pilote de la sauvegarde pour `pnputil` : copié en local (le fichier installé est celui
/// qui a été contrôlé, même si le NAS change entre-temps) et catalogues signés valides exigés. Le pilote est
/// installé avec les droits administrateur : un paquet modifié dans la sauvegarde ne doit pas passer.
fn local_driver_package(pkg: &Path, tmp: &Path) -> Result<Vec<PathBuf>, String> {
    copy_dir(pkg, tmp).map_err(|e| format!("copie impossible : {e}"))?;
    let files: Vec<PathBuf> = std::fs::read_dir(tmp).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).collect();
    let ext = |p: &PathBuf, e: &str| p.extension().is_some_and(|x| x.eq_ignore_ascii_case(e));
    let cats: Vec<&PathBuf> = files.iter().filter(|f| ext(f, "cat")).collect();
    if cats.is_empty() {
        return Err("paquet sans catalogue signé".into());
    }
    for c in cats {
        match crate::util::authenticode(c)? {
            status if status == "Valid" => {}
            status => return Err(format!("signature du catalogue {} invalide ({status})", c.file_name().unwrap_or_default().to_string_lossy())),
        }
    }
    Ok(files.into_iter().filter(|f| ext(f, "inf")).collect())
}

/// Réinstalle les imprimantes de la sauvegarde. Retourne celles à réinstaller à la main.
pub fn restore(root: &Path, log: SayFn) -> Vec<String> {
    let saved = load(root);
    if saved.is_empty() {
        return vec![];
    }
    let present: Vec<String> = list().into_iter().map(|p| p.name.to_lowercase()).collect();
    let todo: Vec<&Printer> = saved.iter().filter(|p| !present.contains(&p.name.to_lowercase())).collect();
    let mut failed = Vec::new();
    let mut restored: Vec<&Printer> = Vec::new();

    for p in todo.iter().filter(|p| p.kind() == Kind::Shared) {
        if connect(&p.name) {
            log(Level::Info, format!("Imprimante {} reconnectée", p.name));
            restored.push(p);
        } else {
            log(Level::Info, format!("Imprimante {} non reconnectée (serveur injoignable ou pilote réservé aux administrateurs)", p.name));
            failed.push(p.name.clone());
        }
    }

    let ip: Vec<&Printer> = todo.iter().copied().filter(|p| p.kind() == Kind::Ip).collect();
    if !ip.is_empty() {
        if !is_admin() {
            log(
                Level::Info,
                format!(
                    "Imprimantes IP non recréées (relancer WinBackup en administrateur) : {}",
                    ip.iter().map(|p| format!("{} ({})", p.name, p.host)).collect::<Vec<_>>().join(", ")
                ),
            );
            failed.extend(ip.iter().map(|p| p.name.clone()));
        } else {
            // Paquets de pilotes absents de ce poste → magasin de pilotes
            let have: Vec<String> = installed_drivers().into_iter().map(|(n, _)| n).collect();
            let mut added = Vec::new();
            for p in &ip {
                if have.contains(&p.driver) || p.driver_package.is_empty() || added.contains(&p.driver_package) {
                    continue;
                }
                added.push(p.driver_package.clone());
                if !safe_driver_package(&p.driver_package) {
                    log(Level::Info, format!("Pilote « {} » : emplacement invalide dans la sauvegarde ({}), ignoré", p.driver, p.driver_package));
                    continue;
                }
                let pkg = root.join(PRINTERS_DIR).join(&p.driver_package);
                let tmp = crate::util::temp_dir("pilote");
                match local_driver_package(&pkg, &tmp) {
                    Ok(infs) => {
                        for inf in infs {
                            match run_hidden("pnputil", &["/add-driver", &inf.display().to_string()]) {
                                Ok((true, _)) => log(Level::Info, format!("Pilote « {} » ajouté au magasin de pilotes", p.driver)),
                                _ => log(Level::Info, format!("Pilote « {} » : ajout refusé par pnputil", p.driver)),
                            }
                        }
                    }
                    Err(e) => log(Level::Info, format!("Pilote « {} » non installé : {e}", p.driver)),
                }
                let _ = std::fs::remove_dir_all(&tmp);
            }
            match powershell(&ip_script(&ip)) {
                Ok((_, out)) if out.is_empty() => {
                    log(Level::Info, "Imprimantes IP non recréées : PowerShell n'a rien renvoyé".into());
                    failed.extend(ip.iter().map(|p| p.name.clone()));
                }
                Ok((_, out)) => {
                    for (i, p) in ip.iter().enumerate() {
                        let id = i.to_string();
                        let line = out.lines().map(str::trim).find(|l| l.split('|').nth(1) == Some(id.as_str()));
                        match line {
                            Some(l) if l.starts_with("OK|") => {
                                log(Level::Info, format!("Imprimante {} recréée ({}{})", p.name, p.host, if p.wsd { ", anciennement en WSD" } else { "" }));
                                restored.push(p);
                            }
                            other => {
                                let why = other.and_then(|l| l.splitn(3, '|').nth(2)).unwrap_or("échec").trim().to_string();
                                log(Level::Info, format!("Imprimante {} ({}) non recréée : {why}", p.name, p.host));
                                failed.push(p.name.clone());
                            }
                        }
                    }
                }
                Err(e) => {
                    log(Level::Info, format!("Imprimantes IP non recréées : PowerShell indisponible ({e})"));
                    failed.extend(ip.iter().map(|p| p.name.clone()));
                }
            }
        }
    }

    if let Some(d) = saved.iter().find(|p| p.default) {
        if restored.iter().any(|r| r.name == d.name) || present.contains(&d.name.to_lowercase()) {
            let w = wide(std::ffi::OsStr::new(&d.name));
            if unsafe { SetDefaultPrinterW(w.as_ptr()) } != 0 {
                log(Level::Info, format!("Imprimante par défaut : {}", d.name));
            }
        }
    }
    failed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_reference() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn driver_package_paths_are_checked() {
        assert!(safe_driver_package(r"Drivers\hpcu270u.inf_amd64_3"));
        assert!(!safe_driver_package(r"Drivers\..\..\x"));
        assert!(!safe_driver_package(r"C:\Windows"));
        assert!(!safe_driver_package(r"Drivers\a\b"));
        assert!(!safe_driver_package("Drivers"));
    }

    #[test]
    fn typographic_apostrophe_in_printer_name() {
        let p = Printer { name: "Imprimante de l’accueil".into(), driver: "HP".into(), port: "IP_1".into(), host: "10.0.0.5".into(), ..Default::default() };
        assert!(ip_script(&[&p]).contains("'Imprimante de l’’accueil'"));
    }

    #[test]
    fn printer_kinds() {
        let p = |name: &str, host: &str| Printer { name: name.into(), host: host.into(), connection: name.starts_with(r"\\"), ..Default::default() };
        assert_eq!(p(r"\\srv\Compta", "").kind(), Kind::Shared);
        assert_eq!(p("HP Accueil", "192.168.0.50").kind(), Kind::Ip);
        assert_eq!(p("Microsoft Print to PDF", "").kind(), Kind::Other);
    }

    #[test]
    fn wsd_location_to_ipv4() {
        assert_eq!(ipv4_of_url("http://192.168.10.230:80/WebServices/Device").as_deref(), Some("192.168.10.230"));
        assert_eq!(ipv4_of_url("http://10.0.0.7/WebServices/Device").as_deref(), Some("10.0.0.7"));
        assert_eq!(ipv4_of_url("http://[fe80::3e2a:f4ff:fe6f:9eed%14]:80/WebServices/Device"), None);
        assert_eq!(ipv4_of_url("n'importe quoi"), None);
    }

    #[test]
    fn inbox_drivers_are_not_copied() {
        let store = Path::new(r"C:\Windows\System32\DriverStore\FileRepository");
        assert!(driver_package_dir(&store.join(r"ntprint.inf_amd64_1\ntprint.inf")).is_none());
        assert!(driver_package_dir(&store.join(r"prnms009.inf_amd64_2\prnms009.inf")).is_none());
        assert_eq!(driver_package_dir(&store.join(r"hpcu270u.inf_amd64_3\hpcu270u.inf")), Some(store.join("hpcu270u.inf_amd64_3")));
        assert!(driver_package_dir(Path::new(r"C:\Windows\INF\oem12.inf")).is_none());
    }

    #[test]
    fn script_quotes_names() {
        let p = Printer { name: "L'accueil".into(), driver: "HP".into(), port: "IP_1".into(), host: "10.0.0.5".into(), ..Default::default() };
        let s = ip_script(&[&p]);
        assert!(s.contains("'L''accueil'") && s.contains("-PortNumber 9100"));
    }

    #[test]
    fn listing_does_not_crash() {
        let _ = list();
        let _ = installed_drivers();
    }

    #[test]
    fn readable_list_content() {
        let p = |name: &str, port: &str, share: &str| PrinterLine { name: name.into(), driver: "HP Universal".into(), port: port.into(), share: share.into() };
        let line = "-".repeat(60);
        assert_eq!(
            printers_text("PC-1", "2026-12-26", &[p("HP de l’accueil", "IP_10.0.0.5", ""), p("Compta", "USB001", "Compta$")]),
            format!(
                "=== IMPRIMANTES ===\n# Poste : PC-1\n# Date  : 2026-12-26\n\n\
                 Nom     : HP de l’accueil\nPilote  : HP Universal\nPort    : IP_10.0.0.5\n{line}\n\
                 Nom     : Compta\nPilote  : HP Universal\nPort    : USB001\nPartage : Compta$\n{line}\n\
                 === FIN DE LA LISTE ===\n"
            )
        );
        assert_eq!(printers_text("PC-1", "d", &[]), "=== IMPRIMANTES ===\n# Poste : PC-1\n# Date  : d\n\n=== FIN DE LA LISTE ===\n");
    }

    /// Lecture seule des imprimantes du poste (il peut n'en avoir aucune) : autant de blocs que d'imprimantes annoncées.
    #[test]
    fn readable_list_is_written() {
        let root = std::env::temp_dir().join(format!("winbackup_printers_{}", std::process::id()));
        let n = export_printers(&root).unwrap();
        let text = std::fs::read_to_string(root.join(PRINTERS_DIR).join("printers.txt")).unwrap();
        assert_eq!(text.lines().filter(|l| l.starts_with("Nom     : ")).count(), n);
        assert!(text.ends_with("=== FIN DE LA LISTE ===\n"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
