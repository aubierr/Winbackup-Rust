//! Moteur de copie natif (remplace robocopy).
//!
//! * un ou plusieurs « scanners » parcourent les dossiers sources et alimentent une file bornée ;
//! * un pool de threads copie les fichiers avec `CopyFileExW` (copie côté noyau, dates conservées) ;
//! * copie incrémentale : un fichier déjà identique (taille + date ; à 2 s près sur un NAS ou une clé FAT) est ignoré ;
//! * la copie ne supprime rien à destination ; le miroir (`purge`, fichiers disparus de la source retirés de la
//!   sauvegarde) est une étape séparée, appelée seulement pour la sauvegarde de sa propre installation de Windows ;
//! * la même mécanique sert à la vérification (mode `Verify`) : comparaison source ↔ destination.

use crate::storage::Plan;
use crate::util::{file_name, long_path, overlaps, wide};
use std::collections::{hash_map::Entry, HashMap, VecDeque};
use std::ffi::{c_void, OsStr, OsString};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{sync_channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows_sys::Win32::Storage::FileSystem::{
    CopyFileExW, SetFileAttributesW, FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_ENCRYPTED, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_OFFLINE,
    FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_SYSTEM,
};

const COPY_FILE_FAIL_IF_EXISTS: u32 = 0x1;
const COPY_FILE_ALLOW_DECRYPTED_DESTINATION: u32 = 0x8;
const COPY_FILE_NO_BUFFERING: u32 = 0x1000;
const ATTR_HS: u32 = FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM;
/// Fichier dont le contenu n'est pas sur ce poste (OneDrive « disponible en ligne uniquement », stockage hiérarchisé) :
/// le lire déclencherait son téléchargement. Les fichiers OneDrive déjà présents sur le poste n'ont pas ces attributs.
const ATTR_ONLINE_ONLY: u32 = FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_OFFLINE;
/// Tolérance sur les dates (NAS, clés USB exFAT/FAT32) : 2 s en unités de 100 ns.
const TIME_TOLERANCE: u64 = 20_000_000;
/// Entre volumes NTFS ou ReFS de ce poste, les dates sont conservées exactement : 1 ms.
const TIME_TOLERANCE_LOCAL: u64 = 10_000;
const NO_BUFFERING_MIN: u64 = 64 * 1024 * 1024;
/// Erreurs et écarts retenus par dossier (le nombre réel est compté à part)
const MAX_LISTED: usize = 10_000;

// ───────────────────────── Filtre ─────────────────────────

/// Exclusions appliquées à une copie (équivalent de /XA:S /XF /XD de robocopy).
#[derive(Clone, Debug, Default)]
pub struct Filter {
    /// Dossiers exclus à n'importe quelle profondeur (minuscules)
    dirs: Vec<String>,
    /// Dossiers exclus seulement à la racine de la source (composants téléchargés par les navigateurs)
    root_dirs: Vec<String>,
    /// Exclut, à la racine, les dossiers nommés comme un identifiant de composant (32 lettres a–p)
    component_ids: bool,
    names: Vec<String>,
    exts: Vec<String>,
    public_system_dirs: bool,
    /// Restauration : aucun fichier de la sauvegarde n'est écarté pour ses attributs (certains NAS présentent les
    /// fichiers en `.` comme cachés)
    keep_hidden: bool,
    /// Sous-dossiers déjà copiés par une autre tâche (Bureau redirigé dans OneDrive), sous leur forme `norm_key`
    elsewhere: Vec<String>,
}

/// Identifiant d'extension/composant Chromium : 32 lettres de `a` à `p` (casse ignorée).
fn is_component_id(name: &str) -> bool {
    name.len() == 32 && name.bytes().all(|b| (b'a'..=b'p').contains(&b.to_ascii_lowercase()))
}

/// `name` finit par `suffix` (ASCII), casse ignorée, sans allocation.
fn ends_with_ignore_case(name: &str, suffix: &str) -> bool {
    let (n, s) = (name.as_bytes(), suffix.as_bytes());
    n.len() >= s.len() && n[n.len() - s.len()..].eq_ignore_ascii_case(s)
}

impl Filter {
    /// Exclusions de base : fichiers système, verrous d'Office, desktop.ini, thumbs.db, *.tmp, *.cache ; corbeille et
    /// points de restauration à la racine d'un disque.
    pub fn standard() -> Self {
        Filter {
            names: vec!["desktop.ini".into(), "thumbs.db".into(), ".ds_store".into()],
            exts: vec![".tmp".into(), ".cache".into()],
            root_dirs: vec!["$recycle.bin".into(), "system volume information".into()],
            ..Filter::default()
        }
    }

    /// Profils navigateurs / messagerie : sans caches ni composants régénérables, `.ost`, fichiers de verrou.
    /// Les journaux `-wal` sont conservés (données récentes de SQLite si l'application a été fermée de force).
    pub fn profile() -> Self {
        let mut f = Filter::standard();
        for d in [
            "Cache",
            "Code Cache",
            "GPUCache",
            "ShaderCache",
            "GrShaderCache",
            "DawnCache",
            "DawnGraphiteCache",
            "DawnWebGPUCache",
            "GraphiteDawnCache",
            "CacheStorage",
            "ScriptCache",
            "Crashpad",
            "component_crx_cache",
            "optimization_guide_model_store",
            "Offline Address Books",
            "extensions_crx_cache",
            "adblock_cache",
            "BrowserMetrics",
            "blob_storage",
            // Firefox / Thunderbird
            "cache2",
            "startupCache",
            "shader-cache",
            "jumpListCache",
            "crashes",
            "minidumps",
        ] {
            f.dirs.push(d.to_lowercase());
        }
        for d in [
            "Safe Browsing",
            "Subresource Filter",
            "CertificateRevocation",
            "ProvenanceData",
            "WidevineCdm",
            "MediaFoundationWidevineCdm",
            "Speech Recognition",
            "EdgeLanguageDetectionModel",
            "Edge Entity Extraction",
            "Edge Shopping",
            "OptimizationHints",
            "OnDeviceHeadSuggestModel",
            "PKIMetadata",
            "ZxcvbnData",
            "hyphen-data",
            "MEIPreload",
            "ThirdPartyModuleList64",
            "FileTypePolicies",
            "TrustTokenKeyCommitments",
            "OriginTrials",
            "SSLErrorAssistant",
            "crowd_deny",
            "FirstPartySetsPreloaded",
            "AutofillStates",
            "pnacl",
            "Floc",
        ] {
            f.root_dirs.push(d.to_lowercase());
        }
        f.component_ids = true;
        for n in ["lockfile", "SingletonLock", "SingletonCookie", "SingletonSocket"] {
            f.names.push(n.to_lowercase());
        }
        for e in [".ost", ".lock", ".slt", ".sqlite-shm"] {
            f.exts.push(e.into());
        }
        f
    }

    pub fn with_public_dirs(mut self) -> Self {
        self.public_system_dirs = true;
        self
    }

    pub fn with_hidden(mut self) -> Self {
        self.keep_hidden = true;
        self
    }

    /// Exclut un nom de fichier (insensible à la casse).
    pub fn without_file(mut self, name: &str) -> Self {
        self.names.push(name.to_lowercase());
        self
    }

    /// Écarte un sous-dossier de la source, copié par une autre tâche.
    pub fn without_dir(mut self, path: &Path) -> Self {
        self.elsewhere.push(crate::util::norm_key(path));
        self
    }

    pub fn has_elsewhere(&self) -> bool {
        !self.elsewhere.is_empty()
    }

    fn is_elsewhere(&self, path: &Path) -> bool {
        !self.elsewhere.is_empty() && self.elsewhere.contains(&crate::util::norm_key(path))
    }

    /// Fichier système, ou verrou d'un document Office ouvert (`~$rapport.docx`). Un fichier seulement caché est une
    /// donnée de l'utilisateur : copié.
    fn skip_attrs(&self, name: &str, attrs: u32) -> bool {
        !self.keep_hidden && (attrs & FILE_ATTRIBUTE_SYSTEM != 0 || (attrs & FILE_ATTRIBUTE_HIDDEN != 0 && name.starts_with("~$")))
    }

    // Appelés pour chaque élément parcouru : comparaisons sans allocation (listes en ASCII minuscule)
    fn skip_dir(&self, name: &str, depth: usize) -> bool {
        let listed = |list: &[String]| list.iter().any(|d| d.eq_ignore_ascii_case(name));
        if listed(&self.dirs) {
            return true;
        }
        if depth == 0 && (listed(&self.root_dirs) || (self.component_ids && is_component_id(name))) {
            return true;
        }
        self.public_system_dirs && matches!(name.to_lowercase().as_str(), "ma musique" | "mes images" | "mes vidéos")
    }

    fn skip_file(&self, name: &str, attrs: u32) -> bool {
        self.skip_attrs(name, attrs) || self.names.iter().any(|n| n.eq_ignore_ascii_case(name)) || self.exts.iter().any(|e| ends_with_ignore_case(name, e))
    }

    /// Règle qui exclut ce dossier (journal détaillé ; mêmes tests que `skip_dir`, dans le même ordre).
    fn dir_rule(&self, name: &str, depth: usize) -> String {
        let listed = |list: &[String]| list.iter().find(|d| d.eq_ignore_ascii_case(name)).cloned();
        if let Some(d) = listed(&self.dirs) {
            return format!("dossier exclu partout : « {d} »");
        }
        if depth == 0 {
            if let Some(d) = listed(&self.root_dirs) {
                return format!("dossier exclu à la racine : « {d} »");
            }
            if self.component_ids && is_component_id(name) {
                return "composant de navigateur (identifiant de 32 lettres) à la racine".into();
            }
        }
        "ancien dossier système du profil Public (Ma musique, Mes images, Mes vidéos)".into()
    }

    /// Règle qui exclut ce fichier (journal détaillé ; mêmes tests que `skip_file`, dans le même ordre).
    fn file_rule(&self, name: &str, attrs: u32) -> String {
        if self.skip_attrs(name, attrs) {
            return if attrs & FILE_ATTRIBUTE_SYSTEM != 0 { "attribut système".into() } else { "verrou d'un document Office ouvert".into() };
        }
        if let Some(n) = self.names.iter().find(|n| n.eq_ignore_ascii_case(name)) {
            return format!("nom exclu : « {n} »");
        }
        match self.exts.iter().find(|e| ends_with_ignore_case(name, e)) {
            Some(e) => format!("extension exclue : « {e} »"),
            None => "règle inconnue".into(),
        }
    }
}

// ───────────────────────── Parcours ─────────────────────────

/// Éléments de la source laissés de côté pendant un parcours, pour le bilan : rien n'est écarté en silence.
#[derive(Default, Clone, Debug)]
pub struct Excluded {
    /// Seulement en ligne (OneDrive) : les lire les téléchargerait
    pub online_only: u64,
    pub system: u64,
    /// `*.tmp`, `*.cache`
    pub temporary: u64,
    /// Liens symboliques et jonctions non suivis (sans ceux de Windows, comme « Ma musique »)
    pub links: u64,
    pub link_names: Vec<String>,
    /// Fichiers copiés, mais chiffrés par Windows (EFS) à la source et en clair dans la copie
    pub encrypted: u64,
}

impl Excluded {
    fn file(&mut self, filter: &Filter, name: &str, attrs: u32) {
        if filter.names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            return; // desktop.ini, thumbs.db, verrous : pas des données
        }
        if attrs & FILE_ATTRIBUTE_SYSTEM != 0 && !filter.keep_hidden {
            self.system += 1;
        } else if !name.starts_with("~$") {
            self.temporary += 1;
        }
    }

    fn link(&mut self, path: &Path) {
        self.links += 1;
        if self.link_names.len() < 20 {
            self.link_names.push(path.display().to_string());
        }
    }
}

pub struct FileEntry {
    pub src: PathBuf,
    pub dst: Option<PathBuf>,
    pub size: u64,
    pub mtime: u64,
    pub attrs: u32,
}

/// Dossiers de destination pendant un parcours.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Dirs {
    /// Non créés (mesure, vérification)
    Leave,
    Create,
    /// Créés ; un fichier qui porte le nom d'un dossier de la source est remplacé (miroir)
    Replace,
}

/// Nom en majuscules, caractère par caractère comme Windows (« ß » reste « ß »).
fn fold_case(name: &str) -> String {
    name.chars()
        .map(|c| {
            let mut up = c.to_uppercase();
            match (up.next(), up.next()) {
                (Some(u), None) => u,
                _ => c,
            }
        })
        .collect()
}

/// Nom déjà vu dans le dossier (`seen`) et identique à `name` pour Windows. `A.txt` et `a.txt` peuvent être côte à côte
/// (dossier de WSL, NAS Linux), mais la destination n'a qu'une place pour les deux : le second écraserait le premier.
fn twin(seen: &mut HashMap<String, OsString>, name: &OsStr) -> Option<String> {
    match seen.entry(fold_case(&name.to_string_lossy())) {
        Entry::Occupied(e) => same_name(e.get(), name).then(|| e.get().to_string_lossy().into_owned()),
        Entry::Vacant(e) => {
            e.insert(name.to_os_string());
            None
        }
    }
}

fn case_clash(path: &Path, first: &str) -> String {
    format!("{} non copié : « {first} », dans le même dossier, ne diffère que par les majuscules ; en renommer un", path.display())
}

/// Même nom pour Windows ? Sa propre table fait foi : dans le doute, un fichier est copié plutôt qu'écarté.
fn same_name(a: &OsStr, b: &OsStr) -> bool {
    use std::os::windows::ffi::OsStrExt;
    let (a, b): (Vec<u16>, Vec<u16>) = (a.encode_wide().collect(), b.encode_wide().collect());
    let r = unsafe { windows_sys::Win32::Globalization::CompareStringOrdinal(a.as_ptr(), a.len() as i32, b.as_ptr(), b.len() as i32, 1) };
    r == windows_sys::Win32::Globalization::CSTR_EQUAL
}

fn create_dir(d: &Path, dirs: Dirs) -> std::io::Result<()> {
    let lp = long_path(d);
    let res = std::fs::create_dir_all(&lp);
    if res.is_err() && dirs == Dirs::Replace && std::fs::symlink_metadata(&lp).is_ok_and(|m| m.is_file()) {
        crate::trace!("  fichier devenu un dossier dans la source, remplacé : {}", d.display());
        remove_forced(d);
        return std::fs::create_dir_all(&lp);
    }
    res
}

/// Parcourt `src`. Si `dst` est fourni, crée les dossiers de destination (selon `dirs`).
/// `on_file` renvoie `false` pour arrêter le parcours. Liens symboliques et jonctions ne sont pas suivis ; les fichiers
/// seulement en ligne (OneDrive) sont écartés sans être téléchargés. Renvoie ce qui a été laissé de côté.
pub fn walk(
    src: &Path,
    dst: Option<&Path>,
    dirs: Dirs,
    filter: &Filter,
    cancel: &AtomicBool,
    on_err: &mut dyn FnMut(String),
    on_file: &mut dyn FnMut(FileEntry) -> bool,
) -> Excluded {
    let mut out = Excluded::default();
    let tr = dst.is_some() && crate::trace::enabled();
    // Source = un fichier unique
    if let Ok(md) = std::fs::metadata(long_path(src)) {
        if md.is_file() {
            let name = file_name(src);
            let attrs = md.file_attributes();
            if filter.skip_file(&name, attrs) {
                if tr {
                    crate::trace!("EXCLU ({}) {} [{}]", filter.file_rule(&name, attrs), src.display(), crate::trace::attrs(attrs));
                }
                out.file(filter, &name, attrs);
                return out;
            }
            if attrs & ATTR_ONLINE_ONLY != 0 {
                if tr {
                    crate::trace!("IGNORÉ (en ligne uniquement) {} [{}]", src.display(), crate::trace::attrs(attrs));
                }
                out.online_only = 1;
                return out;
            }
            out.encrypted = u64::from(attrs & FILE_ATTRIBUTE_ENCRYPTED != 0);
            let d = dst.map(|d| {
                if dirs != Dirs::Leave {
                    let _ = create_dir(d, dirs);
                }
                d.join(&name)
            });
            on_file(FileEntry { src: src.to_path_buf(), dst: d, size: md.len(), mtime: md.last_write_time(), attrs });
            return out;
        }
    }

    let mut stack: Vec<(PathBuf, Option<PathBuf>, usize)> = vec![(src.to_path_buf(), dst.map(|d| d.to_path_buf()), 0)];
    if dirs != Dirs::Leave {
        if let Some(d) = dst {
            if let Err(e) = create_dir(d, dirs) {
                on_err(format!("Création de {} impossible : {e}", d.display()));
            }
        }
    }
    while let Some((sdir, ddir, depth)) = stack.pop() {
        if cancel.load(Relaxed) {
            return out;
        }
        let rd = match std::fs::read_dir(long_path(&sdir)) {
            Ok(r) => r,
            Err(e) => {
                if tr {
                    crate::trace!("DOSSIER ILLISIBLE {} : {}", sdir.display(), crate::trace::err(&e));
                }
                on_err(format!("Lecture de {} impossible : {e}", sdir.display()));
                continue;
            }
        };
        if tr {
            crate::trace!("PARCOURS {}", sdir.display());
        }
        // Noms déjà vus dans ce dossier, sans distinction de casse
        let mut seen: HashMap<String, OsString> = HashMap::new();
        for entry in rd {
            // Une entrée illisible n'est pas ignorée en silence : elle manquerait à la sauvegarde sans trace
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    on_err(format!("Lecture d'un élément de {} impossible : {e}", sdir.display()));
                    continue;
                }
            };
            let ft = match entry.file_type() {
                Ok(t) => t,
                Err(e) => {
                    on_err(format!("{} : type illisible ({e})", entry.path().display()));
                    continue;
                }
            };
            let name = entry.file_name();
            let name_s = name.to_string_lossy();
            // Liens symboliques et jonctions : ni dossier ni fichier pour `std` (`is_symlink`), donc ignorés. Les autres
            // points d'analyse (dossiers et fichiers OneDrive, déduplication…) sont des données ordinaires.
            if ft.is_dir() {
                if filter.skip_dir(&name_s, depth) {
                    if tr {
                        crate::trace!("EXCLU ({}) {}", filter.dir_rule(&name_s, depth), sdir.join(&name).display());
                    }
                    continue;
                }
                let sub_s = sdir.join(&name);
                if filter.is_elsewhere(&sub_s) {
                    if tr {
                        crate::trace!("COPIÉ À PART (dossier sauvegardé séparément) {}", sub_s.display());
                    }
                    continue;
                }
                if let Some(first) = twin(&mut seen, &name) {
                    on_err(case_clash(&sdir.join(&name), &first));
                    continue;
                }
                let sub_d = ddir.as_ref().map(|d| d.join(&name));
                if dirs != Dirs::Leave {
                    if let Some(d) = &sub_d {
                        if let Err(e) = create_dir(d, dirs) {
                            if tr {
                                crate::trace!("CRÉATION DOSSIER ÉCHOUÉE {} : {}", d.display(), crate::trace::err(&e));
                            }
                            on_err(format!("Création de {} impossible : {e}", d.display()));
                            continue;
                        }
                    }
                }
                stack.push((sub_s, sub_d, depth + 1));
            } else if ft.is_file() {
                let md = match entry.metadata() {
                    Ok(m) => m,
                    Err(e) => {
                        on_err(format!("{} : attributs illisibles ({e})", entry.path().display()));
                        continue;
                    }
                };
                let attrs = md.file_attributes();
                if filter.skip_file(&name_s, attrs) {
                    if tr {
                        crate::trace!("EXCLU ({}) {} [{}]", filter.file_rule(&name_s, attrs), sdir.join(&name).display(), crate::trace::attrs(attrs));
                    }
                    out.file(filter, &name_s, attrs);
                    continue;
                }
                if attrs & ATTR_ONLINE_ONLY != 0 {
                    if tr {
                        crate::trace!("IGNORÉ (en ligne uniquement) {} [{}]", sdir.join(&name).display(), crate::trace::attrs(attrs));
                    }
                    out.online_only += 1;
                    continue;
                }
                if let Some(first) = twin(&mut seen, &name) {
                    on_err(case_clash(&sdir.join(&name), &first));
                    continue;
                }
                out.encrypted += u64::from(attrs & FILE_ATTRIBUTE_ENCRYPTED != 0);
                if tr && attrs & !0x20 != 0 {
                    // Attributs particuliers (lecture seule, chiffré, compressé, point d'analyse…) : souvent en cause
                    crate::trace!("ATTRIBUTS {} [{}]", sdir.join(&name).display(), crate::trace::attrs(attrs));
                }
                let fe = FileEntry { src: sdir.join(&name), dst: ddir.as_ref().map(|d| d.join(&name)), size: md.len(), mtime: md.last_write_time(), attrs };
                if !on_file(fe) {
                    return out;
                }
            } else {
                let link = sdir.join(&name);
                if tr {
                    crate::trace!("IGNORÉ (lien symbolique ou jonction, non suivi) {}", link.display());
                }
                // Jonctions de compatibilité de Windows (« Ma musique » dans Documents) : cachées et système
                if !entry.metadata().is_ok_and(|m| m.file_attributes() & ATTR_HS == ATTR_HS) {
                    out.link(&link);
                }
            }
        }
    }
    out
}

/// Taille et nombre de fichiers d'une source (utilisé par « Analyser »).
pub fn measure(src: &Path, filter: &Filter, cancel: &AtomicBool) -> (u64, u64) {
    let (mut size, mut count) = (0u64, 0u64);
    walk(src, None, Dirs::Leave, filter, cancel, &mut |_| {}, &mut |f| {
        size += f.size;
        count += 1;
        true
    });
    (size, count)
}

/// La source est-elle vraiment vide ? (s'arrête au premier fichier copiable). Une source illisible, même en partie, ou
/// dont les fichiers sont seulement en ligne n'est pas vide : la copie doit la signaler, pas l'ignorer.
pub fn is_empty(src: &Path, filter: &Filter) -> bool {
    let (mut found, mut unreadable) = (false, false);
    let cancel = AtomicBool::new(false);
    let excluded = walk(src, None, Dirs::Leave, filter, &cancel, &mut |_| unreadable = true, &mut |_| {
        found = true;
        false
    });
    !found && !unreadable && excluded.online_only == 0
}

/// Base SQLite dont `name` est un journal (`History-wal` → `History`, `places.sqlite-journal` → `places.sqlite`).
fn journal_base(name: &str) -> Option<&str> {
    let l = name.to_lowercase();
    ["-wal", "-journal", "-shm"].iter().find(|s| l.ends_with(*s)).map(|s| &name[..name.len() - s.len()]).filter(|b| !b.is_empty())
}

/// Journaux SQLite de `dst` qui ne correspondront plus à leur base après la copie de `src` : la base va être
/// remplacée par celle de `src`, qui n'a pas ce journal. Rejoué sur une autre version de la base, un journal la
/// corrompt (copie incrémentale sans suppression : un `-wal` d'une sauvegarde précédente resterait à côté d'une
/// base plus récente). À appeler avant la copie.
pub fn stale_journals(src: &Path, dst: &Path, filter: &Filter) -> Vec<PathBuf> {
    let mut stale = Vec::new();
    let tolerance = time_tolerance(src, dst);
    let cancel = AtomicBool::new(false);
    walk(dst, None, Dirs::Leave, filter, &cancel, &mut |_| {}, &mut |f| {
        let name = file_name(&f.src);
        let (Some(base), Ok(rel)) = (journal_base(&name), f.src.strip_prefix(dst)) else { return true };
        let src_journal = src.join(rel);
        let src_db = src_journal.with_file_name(base);
        if !src_journal.exists() {
            if let Ok(m) = std::fs::metadata(long_path(&src_db)) {
                if m.is_file() && dst_state(&f.src.with_file_name(base), m.len(), m.last_write_time(), tolerance) != DstState::Same {
                    stale.push(f.src);
                }
            }
        }
        true
    });
    stale
}

// ───────────────────────── Miroir ─────────────────────────

/// Nombre de fichiers d'un dossier (pour le bilan d'une suppression).
fn count_files(dir: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(long_path(dir)) else { return 0 };
    rd.flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => count_files(&e.path()),
            Ok(t) if t.is_file() => 1,
            _ => 0,
        })
        .sum()
}

/// Résultat d'un passage miroir.
#[derive(Default, Debug)]
pub struct Purged {
    pub files: u64,
    pub dirs: u64,
    pub errors: Vec<String>,
}

fn remove_dir(path: &Path, why: &str, out: &mut Purged) {
    let n = count_files(path);
    crate::trace!("MIROIR : {why}, supprimé de la sauvegarde ({n} fichier(s)) {}", path.display());
    match std::fs::remove_dir_all(long_path(path)) {
        Ok(()) => {
            out.files += n;
            out.dirs += 1;
        }
        Err(err) => out.errors.push(format!("{} non supprimé : {err}", path.display())),
    }
}

/// Miroir : supprime de la sauvegarde `dst` les fichiers et dossiers qui n'existent plus dans `src`.
/// Prudent : un dossier source illisible (ou absent) n'entraîne aucune suppression dans le dossier correspondant ;
/// un élément encore présent dans la source est gardé même s'il n'est pas copié (fichier OneDrive en ligne
/// seulement, verrouillé, exclu) ; les dossiers exclus par le filtre ne sont pas parcourus.
pub fn purge(src: &Path, dst: &Path, filter: &Filter, cancel: &AtomicBool) -> Purged {
    use std::collections::HashMap;
    let mut out = Purged::default();
    if !src.is_dir() || !dst.is_dir() {
        return out;
    }
    let mut stack: Vec<(PathBuf, PathBuf, usize)> = vec![(src.to_path_buf(), dst.to_path_buf(), 0)];
    while let Some((sdir, ddir, depth)) = stack.pop() {
        if cancel.load(Relaxed) {
            return out;
        }
        // Contenu de la source : nom (minuscules) → est un dossier. Illisible : on ne touche à rien ici.
        let Ok(rd) = std::fs::read_dir(long_path(&sdir)) else {
            crate::trace!("MIROIR : source illisible, rien supprimé dans {}", ddir.display());
            continue;
        };
        let mut in_src: HashMap<String, bool> = HashMap::new();
        let mut complete = true;
        for e in rd {
            match e {
                Ok(e) => {
                    let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
                    in_src.insert(e.file_name().to_string_lossy().to_lowercase(), is_dir);
                }
                Err(_) => complete = false,
            }
        }
        if !complete {
            crate::trace!("MIROIR : source lue partiellement, rien supprimé dans {}", ddir.display());
            continue;
        }
        let Ok(rd) = std::fs::read_dir(long_path(&ddir)) else { continue };
        for e in rd.flatten() {
            let name = e.file_name();
            let name_s = name.to_string_lossy();
            let Ok(ft) = e.file_type() else { continue };
            let path = ddir.join(&name);
            match in_src.get(&name_s.to_lowercase()) {
                Some(&src_is_dir) => {
                    if ft.is_dir() && src_is_dir && filter.is_elsewhere(&sdir.join(&name)) {
                        // Copie d'une version précédente, faite en double : ce dossier a maintenant la sienne
                        remove_dir(&path, "dossier sauvegardé à part", &mut out);
                    } else if ft.is_dir() && src_is_dir && !filter.skip_dir(&name_s, depth) {
                        stack.push((sdir.join(&name), path, depth + 1));
                    }
                }
                None if ft.is_dir() => remove_dir(&path, "dossier absent de la source", &mut out),
                None => {
                    crate::trace!("MIROIR : fichier absent de la source, supprimé de la sauvegarde {}", path.display());
                    remove_forced(&path);
                    if long_path(&path).exists() {
                        out.errors.push(format!("{} non supprimé", path.display()));
                    } else {
                        out.files += 1;
                    }
                }
            }
        }
    }
    out
}

// ───────────────────────── Copie d'un fichier ─────────────────────────

struct CopyCtx<'a> {
    shared: &'a Shared,
    last: i64,
}

unsafe extern "system" fn progress_cb(
    _total: i64,
    transferred: i64,
    _stream_total: i64,
    _stream_transferred: i64,
    _stream: u32,
    _reason: u32,
    _src: windows_sys::Win32::Foundation::HANDLE,
    _dst: windows_sys::Win32::Foundation::HANDLE,
    data: *const c_void,
) -> u32 {
    let ctx = &mut *(data as *mut CopyCtx);
    let delta = transferred - ctx.last;
    if delta > 0 {
        ctx.shared.done_bytes.fetch_add(delta as u64, Relaxed);
        ctx.last = transferred;
    }
    if ctx.shared.cancel.load(Relaxed) {
        1 // PROGRESS_CANCEL
    } else {
        0 // PROGRESS_CONTINUE
    }
}

/// Fichier temporaire d'une copie en cours, à côté de la destination (`*.tmp` : exclu des copies).
/// Nom trop long pour y ajouter le suffixe (255 caractères au plus) : remplacé par son empreinte.
fn temp_name(dst: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    const SUFFIX: &str = ".winbackup.tmp";
    let name = file_name(dst);
    if name.encode_utf16().count() + SUFFIX.len() <= 255 {
        return dst.with_file_name(format!("{name}{SUFFIX}"));
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    name.hash(&mut h);
    dst.with_file_name(format!("{:016x}{SUFFIX}", h.finish()))
}

/// Supprime un fichier, même en lecture seule (reste d'une copie interrompue).
fn remove_forced(p: &Path) {
    let lp = long_path(p);
    if std::fs::remove_file(&lp).is_err() && lp.exists() {
        let w = wide(lp.as_os_str());
        unsafe { SetFileAttributesW(w.as_ptr(), FILE_ATTRIBUTE_NORMAL) };
        let _ = std::fs::remove_file(&lp);
    }
}

/// Copie un fichier. Une destination existante n'est remplacée qu'une fois la nouvelle copie complète : `CopyFileExW`
/// efface sa destination quand la copie est annulée ou échoue, l'ancienne version serait perdue.
/// `replacing` : copie par fichier temporaire, car la destination existe (déjà connu de l'appelant, pas de nouvel accès
/// disque) ou parce qu'un fichier tronqué ne doit jamais y apparaître (restauration). Si elle est apparue
/// entre-temps, `CopyFileExW` refuse de l'écraser et la copie passe par le fichier temporaire.
/// Renvoie, si le journal détaillé est actif, la façon dont le fichier a été copié : elle complète la ligne
/// « COPIÉ » au lieu d'occuper une ligne à elle seule. Un échec, lui, est journalisé ici avec ses détails.
fn copy_file(src: &Path, dst: &Path, size: u64, replacing: bool, end: Finish, shared: &Shared) -> std::io::Result<String> {
    // Reste d'une copie interrompue : écrasé par `CopyFileExW`, ou débloqué plus bas s'il est en lecture seule
    let target = if replacing { temp_name(dst) } else { dst.to_path_buf() };
    let s = wide(long_path(src).as_os_str());
    let d = wide(long_path(&target).as_os_str());
    let flags = COPY_FILE_ALLOW_DECRYPTED_DESTINATION
        | if size >= NO_BUFFERING_MIN { COPY_FILE_NO_BUFFERING } else { 0 }
        | if replacing { 0 } else { COPY_FILE_FAIL_IF_EXISTS };
    let mut ctx = CopyCtx { shared, last: 0 };
    for attempt in 0..2 {
        ctx.last = 0;
        let mut cancel: i32 = 0;
        let ok = unsafe { CopyFileExW(s.as_ptr(), d.as_ptr(), Some(progress_cb), &mut ctx as *mut _ as *const c_void, &mut cancel, flags) };
        if ok != 0 {
            if ctx.last < size as i64 {
                shared.done_bytes.fetch_add((size as i64 - ctx.last) as u64, Relaxed);
            }
            if replacing {
                if let Err(e) = replace_file(&target, dst, end) {
                    crate::trace!("  remplacement de la destination par le fichier temporaire échoué : {}", crate::trace::err(&e));
                    remove_forced(&target);
                    shared.done_bytes.fetch_sub(size, Relaxed);
                    return Err(e);
                }
            }
            let how = if crate::trace::enabled() {
                let via = if replacing { ", via fichier temporaire" } else { "" };
                format!("CopyFileExW (options 0x{flags:X}, essai {}{via})", attempt + 1)
            } else {
                String::new()
            };
            return Ok(how);
        }
        let err = std::io::Error::last_os_error();
        crate::trace!(
            "  CopyFileExW → {} (options 0x{flags:X}, essai {}) échoué après {} octet(s) : {}",
            target.display(),
            attempt + 1,
            ctx.last,
            crate::trace::err(&err)
        );
        // Octets d'une copie partielle déjà comptés : retirés, sinon la progression dépasserait 100 %
        if ctx.last > 0 {
            shared.done_bytes.fetch_sub(ctx.last as u64, Relaxed);
        }
        if replacing {
            remove_forced(&target);
        }
        // 80 = la destination existe finalement : remplacée sans risque, via le fichier temporaire
        if !replacing && err.raw_os_error() == Some(80) {
            crate::trace!("  destination apparue entre-temps : nouvelle copie via fichier temporaire");
            return copy_file(src, dst, size, true, end, shared);
        }
        // 32/33 = fichier ouvert par une autre application : lecture en partage complet
        if matches!(err.raw_os_error(), Some(32) | Some(33)) {
            crate::trace!("  fichier verrouillé : lecture en partage complet");
            return copy_shared(src, dst, end, shared).map(|()| "lecture en partage complet".to_string()).map_err(|e2| {
                crate::trace!("  lecture en partage complet échouée : {}", crate::trace::err(&e2));
                err
            });
        }
        // 5 = accès refusé : destination en lecture seule → on retire l'attribut et on réessaie
        if attempt == 0 && err.raw_os_error() == Some(5) && long_path(&target).exists() {
            crate::trace!("  accès refusé, destination existante : attribut lecture seule retiré, nouvel essai");
            unsafe { SetFileAttributesW(d.as_ptr(), FILE_ATTRIBUTE_NORMAL) };
            continue;
        }
        return Err(err);
    }
    unreachable!()
}

/// Copie de secours pour un fichier ouvert par une autre application (cookies d'un navigateur ouvert…) :
/// lecture avec partage lecture/écriture/suppression, ce que `CopyFileExW` n'autorise pas.
/// Écrite dans un fichier temporaire puis renommée : une copie interrompue n'abîme pas la version précédente.
fn copy_shared(src: &Path, dst: &Path, end: Finish, shared: &Shared) -> std::io::Result<()> {
    let tmp = temp_name(dst);
    let mut written = 0u64;
    let res = copy_shared_to(src, &tmp, shared, &mut written).and_then(|()| replace_file(&tmp, dst, end));
    if res.is_err() {
        shared.done_bytes.fetch_sub(written, Relaxed);
        let _ = std::fs::remove_file(long_path(&tmp));
    }
    res
}

fn copy_shared_to(src: &Path, tmp: &Path, shared: &Shared, written: &mut u64) -> std::io::Result<()> {
    use std::io::{Read, Write};
    use std::os::windows::fs::OpenOptionsExt;
    let mut input = std::fs::OpenOptions::new().read(true).share_mode(7).open(long_path(src))?;
    let modified = input.metadata()?.modified().ok();
    let mut out = std::fs::File::create(long_path(tmp))?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if shared.cancelled() {
            return Err(std::io::Error::from_raw_os_error(1235));
        }
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        shared.done_bytes.fetch_add(n as u64, Relaxed);
        *written += n as u64;
    }
    // Fichier que l'application a tronqué ou allongé pendant la lecture : copie incohérente, à refaire
    let now = input.metadata()?.len();
    if now != *written {
        return Err(std::io::Error::other(format!("fichier modifié pendant la copie ({written} octets lus, {now} maintenant)")));
    }
    if let Some(m) = modified {
        out.set_times(std::fs::FileTimes::new().set_modified(m))?;
    }
    Ok(())
}

/// Fin d'une copie, quand le fichier temporaire prend son nom définitif.
#[derive(Clone, Copy, Default)]
struct Finish {
    /// La version remplacée est gardée à côté (`nom.avant_winbackup`)
    aside: bool,
    /// Voir `Task::flush`
    flush: bool,
}

fn flush_file(p: &Path) -> std::io::Result<()> {
    let sync = || std::fs::OpenOptions::new().write(true).open(long_path(p))?.sync_all();
    match std::fs::metadata(long_path(p)) {
        // Lecture seule : l'attribut, retiré le temps de l'ouverture, est remis
        Ok(m) if m.permissions().readonly() => {
            let w = wide(long_path(p).as_os_str());
            unsafe { SetFileAttributesW(w.as_ptr(), FILE_ATTRIBUTE_NORMAL) };
            let r = sync();
            unsafe { SetFileAttributesW(w.as_ptr(), m.file_attributes()) };
            r
        }
        _ => sync(),
    }
}

/// Remplace `dst` par `tmp` (destination en lecture seule : l'attribut est retiré). `aside` : l'ancienne version est
/// renommée au lieu d'être écrasée, et remise en place si le remplacement échoue.
fn replace_file(tmp: &Path, dst: &Path, end: Finish) -> std::io::Result<()> {
    if end.flush {
        flush_file(tmp)?;
    }
    if end.aside {
        let kept = crate::util::keep_aside(&long_path(dst))?;
        return std::fs::rename(long_path(tmp), long_path(dst)).inspect_err(|_| {
            if let Some(k) = kept {
                let _ = std::fs::rename(k, long_path(dst));
            }
        });
    }
    match std::fs::rename(long_path(tmp), long_path(dst)) {
        Err(e) if e.raw_os_error() == Some(5) && long_path(dst).exists() => {
            let d = wide(long_path(dst).as_os_str());
            unsafe { SetFileAttributesW(d.as_ptr(), FILE_ATTRIBUTE_NORMAL) };
            std::fs::rename(long_path(tmp), long_path(dst))
        }
        r => r,
    }
}

fn describe(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(32) | Some(33) => "fichier verrouillé par une autre application".into(),
        Some(5) => "accès refusé".into(),
        Some(112) | Some(39) => "espace disque insuffisant".into(),
        Some(223) => "trop gros pour cette destination (4 Go au plus par fichier en FAT32)".into(),
        Some(1235) => "copie annulée".into(),
        _ => e.to_string(),
    }
}

/// Taille des tampons de relecture (vérification approfondie).
const COMPARE_BUF: usize = 1 << 20;

thread_local! {
    /// Tampons de relecture d'un thread de vérification, alloués une fois (et non 2 Mo par fichier comparé).
    static COMPARE_BUFS: std::cell::RefCell<(Vec<u8>, Vec<u8>)> = const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
}

/// Contenus identiques ? `None` : source illisible (verrouillée), le contenu n'a pas pu être comparé.
fn same_content(src: &Path, dst: &Path, shared: &Shared) -> Option<bool> {
    use std::os::windows::fs::OpenOptionsExt;
    let open = |p: &Path| std::fs::OpenOptions::new().read(true).share_mode(7).open(long_path(p));
    let Ok(mut a) = open(src) else { return None };
    let Ok(mut b) = open(dst) else { return Some(false) };
    COMPARE_BUFS.with_borrow_mut(|(ba, bb)| {
        ba.resize(COMPARE_BUF, 0);
        bb.resize(COMPARE_BUF, 0);
        compare_streams(&mut a, &mut b, ba, bb, shared)
    })
}

fn compare_streams(a: &mut std::fs::File, b: &mut std::fs::File, ba: &mut [u8], bb: &mut [u8], shared: &Shared) -> Option<bool> {
    use std::io::Read;
    loop {
        if shared.cancelled() {
            return None;
        }
        let n = match read_full(a, ba) {
            Ok(n) => n,
            Err(_) => return None,
        };
        let m = match read_full(b, bb) {
            Ok(m) => m,
            Err(_) => return Some(false),
        };
        if n != m || ba[..n] != bb[..m] {
            return Some(false);
        }
        if n == 0 {
            return Some(true);
        }
    }
    fn read_full(f: &mut std::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut filled = 0;
        while filled < buf.len() {
            match f.read(&mut buf[filled..])? {
                0 => break,
                k => filled += k,
            }
        }
        Ok(filled)
    }
}

/// État de la destination par rapport à la source.
#[derive(PartialEq, Debug)]
enum DstState {
    /// Absente (une destination illisible pour une autre raison est traitée comme différente)
    Missing,
    /// Taille et date identiques (à la tolérance près)
    Same,
    /// Modifiée après la source (fichier changé sur ce poste depuis la sauvegarde)
    Newer,
    Different,
}

/// Destination telle qu'elle est sur le disque (journal détaillé).
fn describe_file(p: &Path) -> String {
    match std::fs::metadata(long_path(p)) {
        Ok(m) => format!("{} octet(s), modifié {}, [{}]", m.len(), crate::trace::filetime(m.last_write_time()), crate::trace::attrs(m.file_attributes())),
        Err(e) => format!("illisible : {}", crate::trace::err(&e)),
    }
}

/// Tolérance sur les dates entre deux emplacements.
fn time_tolerance(src: &Path, dst: &Path) -> u64 {
    if crate::util::exact_times(src) && crate::util::exact_times(dst) {
        TIME_TOLERANCE_LOCAL
    } else {
        TIME_TOLERANCE
    }
}

fn dst_state(dst: &Path, size: u64, mtime: u64, tolerance: u64) -> DstState {
    match std::fs::metadata(long_path(dst)) {
        // Un dossier à la place du fichier : ni identique, ni « plus récent »
        Ok(m) if m.is_dir() => DstState::Different,
        Ok(m) if m.len() == size && m.last_write_time().abs_diff(mtime) <= tolerance => DstState::Same,
        Ok(m) if m.last_write_time() > mtime.saturating_add(tolerance) => DstState::Newer,
        Ok(_) => DstState::Different,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => DstState::Missing,
        Err(_) => DstState::Different,
    }
}

// ───────────────────────── Pilotage ─────────────────────────

/// Compteurs partagés avec l'interface (lecture sans verrou).
#[derive(Default)]
pub struct Shared {
    pub cancel: AtomicBool,
    pub scanned_files: AtomicU64,
    pub scanned_bytes: AtomicU64,
    pub done_files: AtomicU64,
    pub done_bytes: AtomicU64,
    pub failed_files: AtomicU64,
    /// Volume total attendu (mesuré en parallèle de la copie), 0 = pas encore connu ; non remis à zéro par `reset`
    pub expected_bytes: AtomicU64,
    pub current: Mutex<String>,
    /// Arrêt décidé par WinBackup (disque plein, destination perdue), et non par l'utilisateur : la raison
    stop: Mutex<Option<String>>,
}

impl Shared {
    /// Arrête l'opération : continuer ne produirait qu'une erreur par fichier restant.
    pub fn stop(&self, reason: String) {
        let mut s = self.stop.lock().unwrap();
        if s.is_none() && !self.cancelled() {
            crate::trace!("ARRÊT : {reason}");
            *s = Some(reason);
        }
        self.cancel.store(true, Relaxed);
    }
    pub fn stop_reason(&self) -> Option<String> {
        self.stop.lock().unwrap().clone()
    }
    /// Nouvelle opération : oublie l'arrêt de la précédente.
    pub fn clear_stop(&self) {
        *self.stop.lock().unwrap() = None;
    }
    pub fn reset(&self) {
        for a in [&self.scanned_files, &self.scanned_bytes, &self.done_files, &self.done_bytes, &self.failed_files] {
            a.store(0, Relaxed);
        }
        *self.current.lock().unwrap() = String::new();
    }
    pub fn set_current(&self, s: &str) {
        *self.current.lock().unwrap() = s.to_string();
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Relaxed)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Copy,
    Verify,
}

impl Mode {
    /// Préfixe des lignes du journal détaillé : la vérification ne se confond pas avec la copie
    fn trace_tag(self) -> &'static str {
        match self {
            Mode::Copy => "COPIE",
            Mode::Verify => "VÉRIFICATION",
        }
    }
}

#[derive(Clone, Default)]
pub struct Task {
    pub label: String,
    pub src: PathBuf,
    pub dst: PathBuf,
    pub filter: Arc<Filter>,
    /// Restauration de dossiers : un fichier modifié sur ce poste après la sauvegarde est conservé, pas écrasé
    pub keep_newer: bool,
    /// Miroir : un élément devenu fichier (ou dossier) dans la source remplace le dossier (ou fichier) de même nom
    pub replace_type: bool,
    /// Restauration : un fichier différent de ce poste est gardé à côté (`.avant_winbackup`) avant d'être remplacé
    pub keep_aside: bool,
    /// Chaque fichier est écrit sur le disque, pas seulement en mémoire, avant de recevoir son nom définitif
    pub flush: bool,
    /// Sauvegarde : la source est utilisée pendant la copie. La taille et la date lues dans le répertoire peuvent être en
    /// retard (fichier encore ouvert, écrit par un autre lien physique) : relues sur le fichier avant de le juger à jour
    pub live_source: bool,
}

impl Task {
    pub fn new(label: impl Into<String>, src: PathBuf, dst: PathBuf, filter: Arc<Filter>) -> Self {
        Task { label: label.into(), src, dst, filter, ..Task::default() }
    }
}

#[derive(Default, Clone, Debug)]
pub struct TaskResult {
    pub label: String,
    pub copied: u64,
    pub skipped: u64,
    /// Fichiers plus récents à destination, conservés (restauration)
    pub kept_newer: u64,
    pub failed: u64,
    pub bytes: u64,
    pub source_missing: bool,
    /// Fichiers différents de ce poste gardés à côté avant remplacement (restauration)
    pub kept_aside: u64,
    pub errors: Vec<String>,
    /// Nombre réel d'erreurs (`errors` est limitée)
    pub error_count: u64,
    /// Vérification : fichiers absents ou différents (liste tronquée)
    pub mismatches: Vec<String>,
    pub mismatch_count: u64,
    /// Vérification : fichiers dont la source n'a pas pu être relue, donc non contrôlés
    pub unverified: u64,
    pub excluded: Excluded,
    pub cancelled: bool,
}

impl TaskResult {
    pub fn ok(&self) -> bool {
        !self.source_missing && self.failed == 0 && self.mismatch_count == 0 && !self.cancelled && self.error_count == 0
    }
}

struct TaskState {
    label: String,
    keep_newer: bool,
    replace_type: bool,
    keep_aside: bool,
    flush: bool,
    live_source: bool,
    tolerance: u64,
    dst_root: PathBuf,
    pending: AtomicU64,
    copied: AtomicU64,
    skipped: AtomicU64,
    kept_newer: AtomicU64,
    kept_aside: AtomicU64,
    failed: AtomicU64,
    bytes: AtomicU64,
    missing: AtomicBool,
    mismatch_count: AtomicU64,
    unverified: AtomicU64,
    error_count: AtomicU64,
    excluded: Mutex<Excluded>,
    /// Vérification : fichiers contrôlés (pour le journal détaillé)
    checked: AtomicU64,
    errors: Mutex<Vec<String>>,
    mismatches: Mutex<Vec<String>>,
}

impl TaskState {
    fn push_error(&self, e: String) {
        self.error_count.fetch_add(1, Relaxed);
        let mut v = self.errors.lock().unwrap();
        if v.len() < MAX_LISTED {
            v.push(e);
        }
    }
}

struct Job {
    task: Arc<TaskState>,
    src: PathBuf,
    dst: PathBuf,
    size: u64,
    mtime: u64,
    attrs: u32,
}

pub struct RunOptions {
    pub plan: Plan,
    pub retries: u32,
    pub retry_delay: Duration,
    /// Vérification : relit et compare aussi le contenu (plus lent, détecte une copie corrompue)
    pub verify_content: bool,
}

/// Regroupe les tâches dont les destinations se chevauchent : elles s'exécutent l'une après l'autre.
fn group_overlapping(tasks: &[Task]) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (i, t) in tasks.iter().enumerate() {
        let hits: Vec<usize> = groups.iter().enumerate().filter(|(_, g)| g.iter().any(|&j| overlaps(&tasks[j].dst, &t.dst))).map(|(gi, _)| gi).collect();
        if hits.is_empty() {
            groups.push(vec![i]);
            continue;
        }
        let first = hits[0];
        for &gi in hits.iter().skip(1).rev() {
            let extra = groups.remove(gi);
            groups[first].extend(extra);
        }
        groups[first].push(i);
    }
    groups
}

/// Exécute les tâches (copie ou vérification). Retourne un résultat par tâche, dans l'ordre.
pub fn run(tasks: &[Task], mode: Mode, opts: &RunOptions, shared: &Arc<Shared>) -> Vec<TaskResult> {
    let states: Vec<Arc<TaskState>> = tasks
        .iter()
        .map(|t| {
            Arc::new(TaskState {
                label: t.label.clone(),
                keep_newer: t.keep_newer,
                replace_type: t.replace_type,
                keep_aside: t.keep_aside,
                flush: t.flush,
                live_source: t.live_source,
                tolerance: time_tolerance(&t.src, &t.dst),
                dst_root: t.dst.clone(),
                pending: AtomicU64::new(0),
                copied: AtomicU64::new(0),
                skipped: AtomicU64::new(0),
                kept_newer: AtomicU64::new(0),
                kept_aside: AtomicU64::new(0),
                failed: AtomicU64::new(0),
                bytes: AtomicU64::new(0),
                missing: AtomicBool::new(false),
                mismatch_count: AtomicU64::new(0),
                unverified: AtomicU64::new(0),
                error_count: AtomicU64::new(0),
                excluded: Mutex::new(Excluded::default()),
                checked: AtomicU64::new(0),
                errors: Mutex::new(Vec::new()),
                mismatches: Mutex::new(Vec::new()),
            })
        })
        .collect();

    if crate::trace::enabled() {
        crate::trace!(
            "=== {} : {} tâche(s), {} dossier(s) en parallèle, {} threads, {} nouvel(s) essai(s) espacés de {:?}, vérification du contenu : {} ===",
            mode.trace_tag(),
            tasks.len(),
            opts.plan.parallel_sources,
            opts.plan.threads,
            opts.retries,
            opts.retry_delay,
            opts.verify_content
        );
        for t in tasks {
            crate::trace!(
                "TÂCHE « {} » : {} → {} (plus récents conservés : {}) filtre {:?}",
                t.label,
                t.src.display(),
                t.dst.display(),
                t.keep_newer,
                t.filter
            );
        }
    }
    let groups = group_overlapping(tasks);
    let queue: Mutex<VecDeque<Vec<usize>>> = Mutex::new(groups.into_iter().collect());
    let (tx, rx) = sync_channel::<Job>(2048);
    let rx: Mutex<Receiver<Job>> = Mutex::new(rx);
    let n_scanners = opts.plan.parallel_sources.max(1).min(tasks.len().max(1));
    let n_workers = opts.plan.threads.max(1);

    std::thread::scope(|scope| {
        for _ in 0..n_workers {
            scope.spawn(|| loop {
                let job = { rx.lock().unwrap().recv() };
                let Ok(job) = job else { break };
                process_job(job, mode, opts, shared);
            });
        }
        let mut scanners = Vec::new();
        for _ in 0..n_scanners {
            let tx = tx.clone();
            let queue = &queue;
            let states = &states;
            scanners.push(scope.spawn(move || loop {
                let group = queue.lock().unwrap().pop_front();
                let Some(group) = group else { break };
                let last = group.len() - 1;
                for (pos, &i) in group.iter().enumerate() {
                    if shared.cancelled() {
                        break;
                    }
                    scan_task(&tasks[i], &states[i], mode, &tx, shared);
                    if pos != last {
                        // La tâche suivante écrit peut-être au même endroit : on attend la fin de celle-ci.
                        while states[i].pending.load(Relaxed) > 0 && !shared.cancelled() {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                    }
                }
            }));
        }
        drop(tx);
        for s in scanners {
            let _ = s.join();
        }
    });

    let cancelled = shared.cancelled();
    for s in &states {
        if mode == Mode::Verify {
            let checked = s.checked.load(Relaxed);
            let mismatches = s.mismatch_count.load(Relaxed);
            crate::trace!(
                "BILAN VÉRIFICATION « {} » : contrôlés {}, conformes {}, écarts {}, en ligne uniquement {}, source absente {}",
                s.label,
                checked,
                checked.saturating_sub(mismatches),
                mismatches,
                s.excluded.lock().unwrap().online_only,
                s.missing.load(Relaxed)
            );
            continue;
        }
        crate::trace!(
            "BILAN COPIE « {} » : copiés {}, à jour {}, plus récents conservés {}, échecs {}, écarts {}, en ligne uniquement {}, source absente {}",
            s.label,
            s.copied.load(Relaxed),
            s.skipped.load(Relaxed),
            s.kept_newer.load(Relaxed),
            s.failed.load(Relaxed),
            s.mismatch_count.load(Relaxed),
            s.excluded.lock().unwrap().online_only,
            s.missing.load(Relaxed)
        );
    }
    states
        .iter()
        .map(|s| TaskResult {
            label: s.label.clone(),
            copied: s.copied.load(Relaxed),
            skipped: s.skipped.load(Relaxed),
            kept_newer: s.kept_newer.load(Relaxed),
            kept_aside: s.kept_aside.load(Relaxed),
            failed: s.failed.load(Relaxed),
            bytes: s.bytes.load(Relaxed),
            source_missing: s.missing.load(Relaxed),
            errors: s.errors.lock().unwrap().clone(),
            error_count: s.error_count.load(Relaxed),
            mismatches: s.mismatches.lock().unwrap().clone(),
            mismatch_count: s.mismatch_count.load(Relaxed),
            unverified: s.unverified.load(Relaxed),
            excluded: s.excluded.lock().unwrap().clone(),
            cancelled,
        })
        .collect()
}

fn scan_task(task: &Task, st: &Arc<TaskState>, mode: Mode, tx: &std::sync::mpsc::SyncSender<Job>, shared: &Arc<Shared>) {
    shared.set_current(&task.label);
    crate::trace!("DÉBUT {} « {} »", mode.trace_tag(), task.label);
    if !task.src.exists() {
        crate::trace!("SOURCE INTROUVABLE « {} » : {}", task.label, task.src.display());
        st.missing.store(true, Relaxed);
        st.push_error(format!("Source introuvable : {}", task.src.display()));
        return;
    }
    let dirs = match mode {
        Mode::Verify => Dirs::Leave,
        Mode::Copy if task.replace_type => Dirs::Replace,
        Mode::Copy => Dirs::Create,
    };
    let mut errors: Vec<String> = Vec::new();
    let excluded = walk(&task.src, Some(&task.dst), dirs, &task.filter, &shared.cancel, &mut |e| errors.push(e), &mut |f| {
        shared.scanned_files.fetch_add(1, Relaxed);
        shared.scanned_bytes.fetch_add(f.size, Relaxed);
        st.pending.fetch_add(1, Relaxed);
        let job = Job { task: st.clone(), src: f.src, dst: f.dst.unwrap(), size: f.size, mtime: f.mtime, attrs: f.attrs };
        if tx.send(job).is_err() {
            return false;
        }
        !shared.cancelled()
    });
    crate::trace!(
        "PARCOURS TERMINÉ {} « {} » : {} erreur(s) de parcours, {} en ligne uniquement",
        mode.trace_tag(),
        task.label,
        errors.len(),
        excluded.online_only
    );
    *st.excluded.lock().unwrap() = excluded;
    for e in errors {
        crate::trace!("ERREUR PARCOURS « {} » : {e}", task.label);
        st.push_error(e);
    }
}

/// Relit la taille et la date sur le fichier lui-même. Renvoie `true` si le répertoire était en retard.
fn refresh(job: &mut Job) -> std::io::Result<bool> {
    let m = std::fs::metadata(long_path(&job.src))?;
    let (size, mtime) = (m.len(), m.last_write_time());
    if (size, mtime) == (job.size, job.mtime) {
        return Ok(false);
    }
    crate::trace!(
        "RÉPERTOIRE EN RETARD {} : {} octet(s) modifié {} annoncé, {size} octet(s) modifié {} en réalité",
        job.src.display(),
        job.size,
        crate::trace::filetime(job.mtime),
        crate::trace::filetime(mtime)
    );
    (job.size, job.mtime) = (size, mtime);
    Ok(true)
}

/// Attente avant un nouvel essai, interrompue par une annulation.
fn wait_retry(delay: Duration, shared: &Shared) {
    let start = std::time::Instant::now();
    while start.elapsed() < delay && !shared.cancelled() {
        std::thread::sleep(Duration::from_millis(50).min(delay));
    }
}

/// Échec qui condamne aussi les fichiers suivants : disque plein, ou dossier de destination devenu inaccessible (partage
/// coupé, clé retirée). Renvoie la raison d'arrêter.
fn fatal_for_all(e: &std::io::Error, st: &TaskState) -> Option<String> {
    match e.raw_os_error()? {
        39 | 112 => Some(format!("Disque de destination plein ({})", st.dst_root.display())),
        // Chemin introuvable, lecteur ou support absent, erreurs du réseau
        3 | 15 | 21 | 53 | 55 | 59 | 64 | 67 | 121 | 433 | 1117 | 1167 | 1231 | 1232 if std::fs::metadata(long_path(&st.dst_root)).is_err() => {
            Some(format!("Destination devenue inaccessible ({}) : {e}", st.dst_root.display()))
        }
        _ => None,
    }
}

fn process_job(mut job: Job, mode: Mode, opts: &RunOptions, shared: &Arc<Shared>) {
    let st = &job.task.clone();
    if shared.cancelled() {
        st.pending.fetch_sub(1, Relaxed);
        return;
    }
    match mode {
        Mode::Verify => {
            st.checked.fetch_add(1, Relaxed);
            let mut state = dst_state(&job.dst, job.size, job.mtime, st.tolerance);
            let mut unread = false;
            if st.live_source && state != DstState::Missing {
                match refresh(&mut job) {
                    Ok(false) => {}
                    Ok(true) => state = dst_state(&job.dst, job.size, job.mtime, st.tolerance),
                    Err(_) => unread = true,
                }
            }
            // Fichier plus récent conservé volontairement : pas un écart
            let kept = st.keep_newer && state == DstState::Newer;
            let same = if !kept && state == DstState::Same && opts.verify_content { same_content(&job.src, &job.dst, shared) } else { Some(true) };
            let content_differs = same == Some(false);
            if (unread || same.is_none()) && !shared.cancelled() {
                crate::trace!("NON VÉRIFIÉ (source illisible) {}", job.src.display());
                st.unverified.fetch_add(1, Relaxed);
            }
            if !kept && (state != DstState::Same || content_differs) {
                if crate::trace::enabled() {
                    let why = if content_differs { "contenu différent".to_string() } else { format!("{state:?}") };
                    crate::trace!(
                        "ÉCART ({why}) {} : source {} octet(s) modifié {} ; destination {} : {}",
                        job.src.display(),
                        job.size,
                        crate::trace::filetime(job.mtime),
                        job.dst.display(),
                        describe_file(&job.dst)
                    );
                }
                st.mismatch_count.fetch_add(1, Relaxed);
                let mut v = st.mismatches.lock().unwrap();
                if v.len() < MAX_LISTED {
                    v.push(job.src.display().to_string());
                }
            }
            shared.done_files.fetch_add(1, Relaxed);
            shared.done_bytes.fetch_add(job.size, Relaxed);
        }
        Mode::Copy => {
            let mut state = dst_state(&job.dst, job.size, job.mtime, st.tolerance);
            if st.live_source && state == DstState::Same && refresh(&mut job).unwrap_or(false) {
                state = dst_state(&job.dst, job.size, job.mtime, st.tolerance);
            }
            let tr = crate::trace::enabled();
            if tr {
                crate::trace!("FICHIER {} ({} octet(s), modifié {}) → destination {:?}", job.src.display(), job.size, crate::trace::filetime(job.mtime), state);
                if state == DstState::Different || state == DstState::Newer {
                    crate::trace!("  destination actuelle : {}", describe_file(&job.dst));
                }
            }
            // Dossier devenu un fichier dans la source : écarté, et supprimé seulement une fois le fichier copié
            let mut old_dir = None;
            if st.replace_type && state == DstState::Different && std::fs::symlink_metadata(long_path(&job.dst)).is_ok_and(|m| m.is_dir()) {
                crate::trace!("  dossier devenu un fichier dans la source, remplacé");
                if let Ok(Some(to)) = crate::util::keep_aside(&long_path(&job.dst)) {
                    old_dir = Some(to);
                    state = DstState::Missing;
                }
            }
            // Fichier de ce poste au contenu différent : gardé à côté. Même contenu, date différente : rien à garder
            let aside = st.keep_aside
                && state != DstState::Missing
                && state != DstState::Same
                && std::fs::metadata(long_path(&job.dst))
                    .is_ok_and(|m| m.is_file() && (m.len() != job.size || same_content(&job.src, &job.dst, shared) != Some(true)));
            if state == DstState::Same {
                st.skipped.fetch_add(1, Relaxed);
                shared.done_bytes.fetch_add(job.size, Relaxed);
            } else if st.keep_newer && state == DstState::Newer {
                st.kept_newer.fetch_add(1, Relaxed);
                shared.done_bytes.fetch_add(job.size, Relaxed);
            } else {
                let mut last_err = None;
                let mut how = String::new();
                let started = std::time::Instant::now();
                // Toujours par fichier temporaire. `CopyFileExW` donne dès le début sa taille finale au fichier : coupée en
                // pleine copie, elle laisserait un fichier au contenu incomplet que rien ne distingue d'un bon
                for attempt in 0..=opts.retries {
                    match copy_file(&job.src, &job.dst, job.size, true, Finish { aside, flush: st.flush }, shared) {
                        Ok(h) => {
                            how = h;
                            last_err = None;
                            break;
                        }
                        Err(e) => {
                            let fatal = shared.cancelled() || matches!(e.raw_os_error(), Some(2) | Some(3) | Some(39) | Some(112) | Some(223));
                            crate::trace!(
                                "  tentative {}/{} échouée : {}{}",
                                attempt + 1,
                                opts.retries + 1,
                                crate::trace::err(&e),
                                if fatal { " (définitif, pas de nouvel essai)" } else { "" }
                            );
                            last_err = Some(e);
                            if fatal || attempt == opts.retries {
                                break;
                            }
                            wait_retry(opts.retry_delay, shared);
                        }
                    }
                }
                if let Some(dir) = old_dir {
                    if last_err.is_none() {
                        let _ = std::fs::remove_dir_all(&dir);
                    } else {
                        let _ = std::fs::rename(&dir, long_path(&job.dst));
                    }
                }
                match last_err {
                    None => {
                        st.kept_aside.fetch_add(u64::from(aside), Relaxed);
                        // Fichier en `.` que le NAS présente comme caché (voir `Filter::with_hidden`)
                        if job.attrs & ATTR_HS != 0 && file_name(&job.src).starts_with('.') {
                            let d = wide(long_path(&job.dst).as_os_str());
                            unsafe { SetFileAttributesW(d.as_ptr(), (job.attrs & FILE_ATTRIBUTE_READONLY) | FILE_ATTRIBUTE_ARCHIVE) };
                        }
                        st.copied.fetch_add(1, Relaxed);
                        st.bytes.fetch_add(job.size, Relaxed);
                        if tr {
                            // Date ou taille différente juste après la copie : le fichier sera recopié à chaque
                            // sauvegarde et signalé à la vérification (horloge du NAS, système de fichiers FAT…)
                            let after = dst_state(&job.dst, job.size, job.mtime, st.tolerance);
                            let warn = if after == DstState::Same { "" } else { " ⚠ DESTINATION DIFFÉRENTE APRÈS COPIE" };
                            crate::trace!(
                                "  COPIÉ {} en {} ms par {how} : {}{warn}",
                                job.dst.display(),
                                started.elapsed().as_millis(),
                                describe_file(&job.dst)
                            );
                        }
                    }
                    Some(e) => {
                        crate::trace!("  ÉCHEC {} : {}", job.src.display(), crate::trace::err(&e));
                        if !shared.cancelled() {
                            st.failed.fetch_add(1, Relaxed);
                            shared.failed_files.fetch_add(1, Relaxed);
                            st.push_error(format!("{} : {}", job.src.display(), describe(&e)));
                            if let Some(reason) = fatal_for_all(&e, st) {
                                shared.stop(reason);
                            }
                        }
                    }
                }
            }
            shared.done_files.fetch_add(1, Relaxed);
        }
    }
    st.pending.fetch_sub(1, Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tmp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("winbackup_test_{}_{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn opts() -> RunOptions {
        RunOptions { plan: Plan { parallel_sources: 2, threads: 4 }, retries: 0, retry_delay: Duration::from_millis(1), verify_content: false }
    }

    fn make_src(root: &Path) {
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::create_dir_all(root.join("Cache")).unwrap();
        fs::create_dir_all(root.join("vide")).unwrap();
        fs::write(root.join("x.txt"), "hello").unwrap();
        fs::write(root.join("a/y.bin"), vec![7u8; 100_000]).unwrap();
        fs::write(root.join("a/b/z.txt"), "z").unwrap();
        fs::write(root.join("desktop.ini"), "x").unwrap();
        fs::write(root.join("junk.tmp"), "x").unwrap();
        fs::write(root.join("Cache/c.dat"), "x").unwrap();
        fs::write(root.join("mail.ost"), "x").unwrap();
    }

    #[test]
    fn purge_removes_only_what_left_the_source() {
        let base = tmp("purge");
        let (src, dst) = (base.join("src"), base.join("dst"));
        make_src(&src);
        let cancel = AtomicBool::new(false);
        run(&[Task::new("t", src.clone(), dst.clone(), Arc::new(Filter::standard()))], Mode::Copy, &opts(), &Arc::new(Shared::default()));
        // Disparus de la source : un fichier, un dossier entier (2 fichiers) ; casse différente : gardé
        fs::remove_file(src.join("x.txt")).unwrap();
        fs::remove_dir_all(src.join("a/b")).unwrap();
        fs::write(dst.join("a/b/autre.txt"), "w").unwrap();
        fs::rename(src.join("a/y.bin"), src.join("a/Y.BIN")).unwrap();
        // Reste d'une copie interrompue : supprimé aussi
        fs::write(dst.join("a/y.bin.winbackup.tmp"), "t").unwrap();
        let p = purge(&src, &dst, &Filter::standard(), &cancel);
        assert_eq!((p.files, p.dirs), (4, 1), "{p:?}");
        assert!(p.errors.is_empty(), "{:?}", p.errors);
        assert!(!dst.join("x.txt").exists() && !dst.join("a/b").exists() && !dst.join("a/y.bin.winbackup.tmp").exists());
        assert!(dst.join("a/y.bin").is_file(), "même nom à la casse près : gardé");
        // Source absente : rien n'est supprimé
        let p = purge(&base.join("absente"), &dst, &Filter::standard(), &cancel);
        assert_eq!(p.files, 0);
        assert!(dst.join("a/y.bin").is_file());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn exclusion_rules_are_named() {
        let f = Filter::profile();
        for (name, attrs) in
            [("x.txt", FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM), ("~$lettre.docx", FILE_ATTRIBUTE_HIDDEN), ("Thumbs.db", 0), ("a.TMP", 0)]
        {
            assert!(f.skip_file(name, attrs), "{name}");
        }
        assert!(!f.skip_file("x.txt", FILE_ATTRIBUTE_HIDDEN), "caché par l'utilisateur : ses données, copiées");
        assert_eq!(f.file_rule("x.txt", FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM), "attribut système");
        assert_eq!(f.file_rule("Thumbs.db", 0), "nom exclu : « thumbs.db »");
        assert_eq!(f.file_rule("a.TMP", 0), "extension exclue : « .tmp »");
        let d = f.dirs[0].to_uppercase();
        assert!(f.skip_dir(&d, 3));
        assert_eq!(f.dir_rule(&d, 3), format!("dossier exclu partout : « {} »", f.dirs[0]));
    }

    #[test]
    fn detailed_log_traces_each_file() {
        let base = tmp("trace");
        let (src, dst) = (base.join("src"), base.join("dst"));
        make_src(&src);
        let shared = Arc::new(Shared::default());
        let task = Task::new("t", src.clone(), dst.clone(), Arc::new(Filter::standard()));
        let path = crate::trace::start("test").expect("journal créé");
        run(std::slice::from_ref(&task), Mode::Copy, &opts(), &shared);
        // Destination en écart : taille différente
        fs::write(dst.join("x.txt"), "abîmé").unwrap();
        run(&[task], Mode::Verify, &opts(), &shared);
        assert_eq!(crate::trace::stop(), Some(path.clone()));
        let text = fs::read_to_string(&path).unwrap();
        let _ = fs::remove_file(&path);
        let _ = fs::remove_dir_all(&base);
        // Journal commun à tout le processus : les autres tests, lancés en parallèle, y écrivent aussi (échecs provoqués
        // compris). Ce qui ne doit pas y figurer n'est donc cherché que dans les lignes des fichiers de ce test.
        let mine = base.display().to_string();
        let own = text.lines().filter(|l| l.contains(&mine)).collect::<Vec<_>>().join("\n");
        assert!(own.contains("COPIÉ "), "{text}");
        assert!(text.contains("TÂCHE « t »"), "{text}");
        assert!(text.contains(&format!("FICHIER {}", src.join("a").join("y.bin").display())), "{text}");
        assert!(text.contains(&format!("COPIÉ {} en ", dst.join("a").join("y.bin").display())), "{text}");
        assert!(text.contains(" ms par CopyFileExW (options 0x"), "{text}");
        // Une copie réussie tient sur la ligne « COPIÉ » : plus de ligne « CopyFileExW → » à part
        assert!(!own.contains("CopyFileExW →"), "{own}");
        assert!(text.contains(&format!("EXCLU (nom exclu : « desktop.ini ») {}", src.join("desktop.ini").display())), "{text}");
        assert!(text.contains(&format!("EXCLU (extension exclue : « .tmp ») {}", src.join("junk.tmp").display())), "{text}");
        assert!((text.contains("ÉCART (Different)") || text.contains("ÉCART (Newer)")) && text.contains("BILAN COPIE « t » : copiés"), "{text}");
        assert!(text.contains("DÉBUT VÉRIFICATION « t »") && text.contains("BILAN VÉRIFICATION « t » : contrôlés"), "{text}");
        assert!(text.contains("=== COPIE : ") && text.contains("=== VÉRIFICATION : "), "{text}");
        assert!(!own.contains("DESTINATION DIFFÉRENTE APRÈS COPIE"), "{own}");
    }

    #[test]
    fn round_trip_standard() {
        let base = tmp("rt");
        let (src, dst, back) = (base.join("src"), base.join("dst"), base.join("back"));
        make_src(&src);
        let shared = Arc::new(Shared::default());
        let f = Arc::new(Filter::standard());
        let mk = |s: &Path, d: &Path| Task { label: "t".into(), src: s.into(), dst: d.into(), filter: f.clone(), ..Task::default() };

        let r = run(&[mk(&src, &dst)], Mode::Copy, &opts(), &shared);
        assert!(r[0].ok(), "{:?}", r[0].errors);
        // desktop.ini et *.tmp exclus ; Cache et .ost copiés avec le filtre standard
        assert_eq!(r[0].copied, 5);
        assert!(!dst.join("desktop.ini").exists());
        assert!(dst.join("vide").is_dir(), "les dossiers vides sont recréés");
        assert_eq!(fs::read(dst.join("a/y.bin")).unwrap().len(), 100_000);

        // Deuxième passe : tout est ignoré (incrémental)
        let r = run(&[mk(&src, &dst)], Mode::Copy, &opts(), &shared);
        assert_eq!((r[0].copied, r[0].skipped), (0, 5));

        let v = run(&[mk(&src, &dst)], Mode::Verify, &opts(), &shared);
        assert!(v[0].ok());

        // Restauration puis comparaison
        let r = run(&[mk(&dst, &back)], Mode::Copy, &opts(), &shared);
        assert!(r[0].ok());
        assert_eq!(fs::read_to_string(back.join("a/b/z.txt")).unwrap(), "z");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn profile_filter_skips_caches() {
        let base = tmp("prof");
        let (src, dst) = (base.join("src"), base.join("dst"));
        make_src(&src);
        let shared = Arc::new(Shared::default());
        let t = Task { label: "p".into(), src: src.clone(), dst: dst.clone(), filter: Arc::new(Filter::profile()), ..Task::default() };
        let r = run(&[t], Mode::Copy, &opts(), &shared);
        assert_eq!(r[0].copied, 3);
        assert!(!dst.join("Cache").exists());
        assert!(!dst.join("mail.ost").exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn verify_detects_missing_and_changed() {
        let base = tmp("ver");
        let (src, dst) = (base.join("src"), base.join("dst"));
        make_src(&src);
        let shared = Arc::new(Shared::default());
        let f = Arc::new(Filter::standard());
        let mk = |m| (vec![Task { label: "t".into(), src: src.clone(), dst: dst.clone(), filter: f.clone(), ..Task::default() }], m);
        let (t, m) = mk(Mode::Copy);
        run(&t, m, &opts(), &shared);
        fs::remove_file(dst.join("x.txt")).unwrap();
        fs::write(dst.join("a/b/z.txt"), "changé et plus long").unwrap();
        let (t, m) = mk(Mode::Verify);
        let r = run(&t, m, &opts(), &shared);
        assert_eq!(r[0].mismatch_count, 2);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn content_verification_detects_silent_corruption() {
        let base = tmp("content");
        let (src, dst) = (base.join("src"), base.join("dst"));
        make_src(&src);
        let shared = Arc::new(Shared::default());
        let f = Arc::new(Filter::standard());
        let task = || vec![Task { label: "t".into(), src: src.clone(), dst: dst.clone(), filter: f.clone(), ..Task::default() }];
        run(&task(), Mode::Copy, &opts(), &shared);
        // Même taille, même date, contenu différent : invisible sans relecture
        let target = dst.join("a/y.bin");
        let mtime = fs::metadata(&target).unwrap().modified().unwrap();
        let mut data = fs::read(&target).unwrap();
        data[50_000] ^= 0xFF;
        fs::write(&target, &data).unwrap();
        fs::File::options().write(true).open(&target).unwrap().set_modified(mtime).unwrap();
        assert_eq!(run(&task(), Mode::Verify, &opts(), &shared)[0].mismatch_count, 0);
        let deep = RunOptions { verify_content: true, ..opts() };
        assert_eq!(run(&task(), Mode::Verify, &deep, &shared)[0].mismatch_count, 1);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn restore_keeps_files_changed_on_this_pc() {
        let base = tmp("newer");
        let (src, dst) = (base.join("src"), base.join("dst"));
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&dst).unwrap();
        fs::write(src.join("doc.txt"), "sauvegarde").unwrap();
        fs::write(src.join("vieux.txt"), "sauvegarde").unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(3600);
        fs::File::options().write(true).open(src.join("doc.txt")).unwrap().set_modified(old).unwrap();
        // Modifié sur ce poste après la sauvegarde : conservé ; plus ancien que la sauvegarde : remplacé
        fs::write(dst.join("doc.txt"), "modifié ici").unwrap();
        fs::write(dst.join("vieux.txt"), "ancien").unwrap();
        fs::File::options().write(true).open(dst.join("vieux.txt")).unwrap().set_modified(old - Duration::from_secs(3600)).unwrap();
        let shared = Arc::new(Shared::default());
        let task = || vec![Task { keep_newer: true, ..Task::new("r", src.clone(), dst.clone(), Arc::new(Filter::standard())) }];
        let r = run(&task(), Mode::Copy, &opts(), &shared);
        assert_eq!((r[0].copied, r[0].kept_newer), (1, 1));
        assert_eq!(fs::read_to_string(dst.join("doc.txt")).unwrap(), "modifié ici");
        assert_eq!(fs::read_to_string(dst.join("vieux.txt")).unwrap(), "sauvegarde");
        assert_eq!(run(&task(), Mode::Verify, &opts(), &shared)[0].mismatch_count, 0, "fichier conservé : pas un écart");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn online_only_files_and_junctions_are_skipped() {
        let base = tmp("cloud");
        let (src, dst) = (base.join("src"), base.join("dst"));
        fs::create_dir_all(src.join("dossier")).unwrap();
        fs::write(src.join("local.txt"), "ici").unwrap();
        fs::write(src.join("dossier/en_ligne.docx"), "x").unwrap();
        // Contenu absent du poste (attribut posé comme le ferait un stockage hiérarchisé)
        let w = wide(src.join("dossier/en_ligne.docx").as_os_str());
        assert!(unsafe { SetFileAttributesW(w.as_ptr(), FILE_ATTRIBUTE_OFFLINE) } != 0);
        // Jonction vers la source elle-même : la suivre ferait boucler le parcours
        let ok = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(src.join("boucle"))
            .arg(&src)
            .stdout(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        let shared = Arc::new(Shared::default());
        let r = run(&[Task::new("c", src.clone(), dst.clone(), Arc::new(Filter::standard()))], Mode::Copy, &opts(), &shared);
        assert!(r[0].ok(), "{:?}", r[0].errors);
        assert_eq!((r[0].copied, r[0].excluded.online_only), (1, 1));
        assert!(dst.join("dossier").is_dir() && !dst.join("dossier/en_ligne.docx").exists());
        if ok {
            assert!(!dst.join("boucle").exists(), "jonction non suivie");
            let _ = fs::remove_dir(src.join("boucle"));
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn missing_source_is_reported() {
        let base = tmp("miss");
        let shared = Arc::new(Shared::default());
        let t = Task { label: "m".into(), src: base.join("nope"), dst: base.join("d"), filter: Arc::new(Filter::standard()), ..Task::default() };
        let r = run(&[t], Mode::Copy, &opts(), &shared);
        assert!(r[0].source_missing && !r[0].ok());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn overlapping_destinations_are_grouped() {
        let f = Arc::new(Filter::standard());
        let mk = |d: &str| Task { label: d.into(), src: "C:\\s".into(), dst: d.into(), filter: f.clone(), ..Task::default() };
        let tasks = vec![mk(r"C:\a"), mk(r"C:\b"), mk(r"C:\a\sub"), mk(r"C:\c")];
        let g = group_overlapping(&tasks);
        assert_eq!(g.len(), 3);
        assert!(g.iter().any(|x| x == &vec![0, 2]));
    }

    #[test]
    fn profile_filter_root_only_components() {
        let base = tmp("comp");
        let (src, dst) = (base.join("src"), base.join("dst"));
        let id = "a".repeat(32);
        for d in [id.to_string(), "Default/Extensions".to_string(), format!("Default/Extensions/{id}"), "Safe Browsing".into(), "Default/Safe Browsing".into()]
        {
            fs::create_dir_all(src.join(&d)).unwrap();
            fs::write(src.join(&d).join("f.dat"), "x").unwrap();
        }
        fs::write(src.join("Default/History-wal"), "x").unwrap();
        fs::write(src.join("Default/History.sqlite-wal"), "x").unwrap();
        fs::write(src.join("Default/History.sqlite-shm"), "x").unwrap();
        fs::write(src.join("Default/lockfile"), "x").unwrap();
        let shared = Arc::new(Shared::default());
        let t = Task { label: "c".into(), src: src.clone(), dst: dst.clone(), filter: Arc::new(Filter::profile()), ..Task::default() };
        let r = run(&[t], Mode::Copy, &opts(), &shared);
        assert!(r[0].ok());
        assert!(!dst.join(&id).exists(), "composant à la racine exclu");
        assert!(!dst.join("Safe Browsing").exists());
        assert!(dst.join(format!("Default/Extensions/{id}/f.dat")).exists(), "extension utilisateur conservée");
        assert!(dst.join("Default/Safe Browsing/f.dat").exists(), "exclusion racine seulement");
        assert!(dst.join("Default/History.sqlite-wal").exists(), "WAL conservé");
        assert!(!dst.join("Default/History.sqlite-shm").exists());
        assert!(!dst.join("Default/lockfile").exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn cancelled_copy_keeps_previous_version() {
        let base = tmp("cancel");
        let (s, d) = (base.join("nouveau.txt"), base.join("ancien.txt"));
        fs::write(&s, "nouvelle version").unwrap();
        fs::write(&d, "ancienne version").unwrap();
        let shared = Shared::default();
        shared.cancel.store(true, Relaxed);
        assert!(copy_file(&s, &d, 16, true, Finish::default(), &shared).is_err());
        assert_eq!(fs::read_to_string(&d).unwrap(), "ancienne version", "annulée : l'ancienne version reste en place");
        assert!(!temp_name(&d).exists());
        shared.cancel.store(false, Relaxed);
        copy_file(&s, &d, 16, true, Finish::default(), &shared).unwrap();
        assert_eq!(fs::read_to_string(&d).unwrap(), "nouvelle version");
        assert!(!temp_name(&d).exists());
        // Destination apparue après le relevé (crue absente) : jamais écrasée en place, remplacée via le temporaire
        fs::write(&s, "troisième version").unwrap();
        copy_file(&s, &d, 17, false, Finish::default(), &shared).unwrap();
        assert_eq!(fs::read_to_string(&d).unwrap(), "troisième version");
        assert!(!temp_name(&d).exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn stale_sqlite_journals_are_found() {
        let base = tmp("journal");
        let (src, dst) = (base.join("src"), base.join("dst"));
        for d in [&src, &dst] {
            fs::create_dir_all(d.join("Default")).unwrap();
        }
        // Base modifiée depuis la copie précédente, journal disparu de la source : celui de la destination est périmé
        fs::write(src.join("Default/History"), "base récente").unwrap();
        fs::write(dst.join("Default/History"), "ancienne").unwrap();
        fs::write(dst.join("Default/History-wal"), "x").unwrap();
        // Journal encore présent à la source : remplacé par la copie
        fs::write(src.join("places.sqlite"), "b").unwrap();
        fs::write(src.join("places.sqlite-wal"), "w").unwrap();
        fs::write(dst.join("places.sqlite-wal"), "x").unwrap();
        // Base inchangée : son journal est laissé tel quel
        fs::write(src.join("Cookies"), "c").unwrap();
        let shared = Arc::new(Shared::default());
        let f = Arc::new(Filter::profile());
        run(&[Task::new("c", src.join("Cookies"), dst.clone(), f.clone())], Mode::Copy, &opts(), &shared);
        fs::write(dst.join("Cookies-journal"), "x").unwrap();
        // Journal sans base à la source : ignoré
        fs::write(dst.join("Orphelin-wal"), "x").unwrap();
        assert_eq!(stale_journals(&src, &dst, &f), vec![dst.join("Default").join("History-wal")]);
        assert_eq!(journal_base("History-journal"), Some("History"));
        assert_eq!(journal_base("-wal"), None);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn copies_file_held_open_by_another_process() {
        use std::io::Write;
        let base = tmp("locked");
        fs::create_dir_all(&base).unwrap();
        let (s, d) = (base.join("Cookies"), base.join("out"));
        fs::write(&s, vec![9u8; 3000]).unwrap();
        let mut holder = fs::OpenOptions::new().write(true).open(&s).unwrap(); // ouvert en écriture, partage par défaut
        holder.write_all(b"").unwrap();
        let shared = Shared::default();
        copy_file(&s, &d, 3000, false, Finish::default(), &shared).expect("copie de secours");
        assert_eq!(fs::read(&d).unwrap().len(), 3000);
        assert_eq!(shared.done_bytes.load(Relaxed), 3000, "octets comptés une seule fois");
        assert!(!base.join("out.winbackup.tmp").exists());
        drop(holder);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn names_that_only_differ_by_case() {
        let same = |a: &str, b: &str| fold_case(a) == fold_case(b) && same_name(OsStr::new(a), OsStr::new(b));
        assert!(same("Été.TXT", "été.txt") && same("ÇA", "ça"));
        let mut seen = HashMap::new();
        assert_eq!(["A.txt", "b.txt", "a.TXT"].map(|n| twin(&mut seen, OsStr::new(n))), [None, None, Some("A.txt".into())]);
        assert!(!same("strasse", "straße") && !same("a.txt", "b.txt") && !same("K", "\u{212a}"));
    }

    #[test]
    fn flushed_copy_keeps_content_date_and_read_only() {
        let base = tmp("flush");
        let (src, dst) = (base.join("src"), base.join("dst"));
        make_src(&src);
        let mut ro = fs::metadata(src.join("x.txt")).unwrap().permissions();
        ro.set_readonly(true);
        fs::set_permissions(src.join("x.txt"), ro).unwrap();
        let task = [Task { flush: true, ..Task::new("t", src.clone(), dst.clone(), Arc::new(Filter::standard())) }];
        let shared = Arc::new(Shared::default());
        assert!(run(&task, Mode::Copy, &opts(), &shared)[0].ok());
        let checked = RunOptions { verify_content: true, ..opts() };
        assert!(run(&task, Mode::Verify, &checked, &shared)[0].ok());
        assert!(fs::metadata(dst.join("x.txt")).unwrap().permissions().readonly());
        for d in [&src, &dst] {
            let w = wide(d.join("x.txt").as_os_str());
            unsafe { SetFileAttributesW(w.as_ptr(), FILE_ATTRIBUTE_NORMAL) };
        }
        let _ = fs::remove_dir_all(&base);
    }
}
