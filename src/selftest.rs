//! Auto-test : sauvegarde puis restaure de fausses données (dossiers, navigateurs, messagerie) dans un dossier
//! temporaire et compare. Compilé seulement pour `cargo test` : absent de l'exécutable.

use crate::config::Settings;
use crate::copy::Shared;
use crate::ops::{self, BackupRequest, Options, RestoreRequest};
use crate::profiles::Profile;
use crate::util::{long_path, Level};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct Report {
    pub checks: Vec<(String, bool)>,
}

impl Report {
    fn check(&mut self, name: &str, ok: bool) {
        self.checks.push((name.to_string(), ok));
    }
    pub fn ok(&self) -> bool {
        self.checks.iter().all(|c| c.1)
    }
}

fn opts() -> Options {
    Options::none()
}

fn write(p: &Path, content: impl AsRef<[u8]>) {
    if let Some(d) = p.parent() {
        fs::create_dir_all(long_path(d)).unwrap();
    }
    fs::write(long_path(p), content).unwrap();
}

fn read(p: &Path) -> Option<String> {
    fs::read_to_string(long_path(p)).ok()
}

fn set_attr(p: &Path, attr: u32) {
    let w = crate::util::wide(long_path(p).as_os_str());
    unsafe { windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(w.as_ptr(), attr) };
}

fn profile(name: &'static str, path: PathBuf) -> Profile {
    Profile { name, display: name, process: "", path, selected: true }
}

fn run_backup(dest: &Path, custom: Vec<PathBuf>, profiles: Vec<Profile>) -> ops::Outcome {
    let req = BackupRequest { dest: dest.to_path_buf(), folders: vec![], custom, profiles, options: opts(), other_install_ok: false };
    ops::backup(&req, &Settings::default(), &Arc::new(Shared::default()), &|_: Level, _: String| {})
}

fn run_restore(src: &Path, known: Vec<Profile>) -> ops::Outcome {
    let req = RestoreRequest { source: src.to_path_buf(), options: opts(), restore_profiles: true };
    ops::restore_with(&req, &Settings::default(), &Arc::new(Shared::default()), &|_: Level, _: String| {}, known)
}

pub fn run() -> Report {
    let base = std::env::temp_dir().join(format!("winbackup_selftest_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let mut r = Report { checks: Vec::new() };
    files(&base.join("files"), &mut r);
    chromium(&base.join("chromium"), &mut r);
    firefox(&base.join("firefox"), &mut r);
    thunderbird(&base.join("thunderbird"), &mut r);
    office(&base.join("office"), &mut r);
    let _ = fs::remove_dir_all(long_path(&base));
    r
}

/// Dossiers utilisateur : accents, chemin très long, fichier en lecture seule, dossier vide, exclusions, pas de suppression.
fn files(base: &Path, r: &mut Report) {
    let src = base.join("données");
    let long: PathBuf = (0..14).fold(src.clone(), |p, i| p.join(format!("niveau_{i:02}_abcdefghij")));
    assert!(long.as_os_str().len() > 270);
    write(&src.join("a.txt"), "alpha");
    write(&src.join("été 日本.txt"), "unicode");
    write(&src.join("sous/gros.bin"), vec![42u8; 3_000_000]);
    write(&long.join("profond.txt"), "profond");
    write(&src.join("ro.txt"), "original");
    write(&src.join("cache.cache"), "x");
    write(&src.join("desktop.ini"), "x");
    write(&src.join("cache.hid"), "x");
    fs::create_dir_all(src.join("vide")).unwrap();
    set_attr(&src.join("cache.hid"), 0x2); // caché

    let dest = base.join("sauv");
    let out = run_backup(&dest, vec![src.clone()], vec![]);
    r.check("fichiers : sauvegarde complète", out.complete());
    r.check("fichiers : 6 fichiers copiés (ini/cache exclus)", out.copied_files == 6);
    r.check("fichiers : rapport écrit", dest.join("backup_report.txt").is_file());
    let name = ops::build_mappings(&[], std::slice::from_ref(&src), &[])[0].name.clone();
    r.check("fichiers : élément caché sauvegardé", dest.join(&name).join("cache.hid").exists());

    // Nouveau poste : l'ancien contenu a disparu, un fichier propre au nouveau poste existe, un fichier en lecture seule diffère
    fs::remove_dir_all(long_path(&src)).unwrap();
    write(&src.join("garde.txt"), "propre au nouveau poste");
    write(&src.join("ro.txt"), "autre");
    // Plus ancien que la sauvegarde : un fichier plus récent serait gardé
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    fs::File::options().write(true).open(src.join("ro.txt")).unwrap().set_modified(old).unwrap();
    set_attr(&src.join("ro.txt"), 0x1); // lecture seule
    let out = run_restore(&dest, vec![]);
    r.check("fichiers : restauration complète", out.complete());
    r.check("fichiers : contenu identique", read(&src.join("a.txt")).as_deref() == Some("alpha"));
    r.check("fichiers : accents et caractères unicode", read(&src.join("été 日本.txt")).as_deref() == Some("unicode"));
    r.check("fichiers : fichier de 3 Mo", fs::metadata(src.join("sous/gros.bin")).map(|m| m.len()).unwrap_or(0) == 3_000_000);
    r.check("fichiers : chemin de plus de 260 caractères", read(&long.join("profond.txt")).as_deref() == Some("profond"));
    r.check("fichiers : dossier vide recréé", src.join("vide").is_dir());
    r.check("fichiers : lecture seule remplacée", read(&src.join("ro.txt")).as_deref() == Some("original"));
    r.check("fichiers : aucune suppression", read(&src.join("garde.txt")).is_some());
    set_attr(&src.join("ro.txt"), 0x80);
}

const ID: &str = "abcdefghijklmnopabcdefghijklmnop";

/// Chrome / Edge / Brave : profil, extensions conservées, caches et composants exclus, Local State fusionné.
fn chromium(base: &Path, r: &mut Report) {
    let ud = base.join("Chrome/User Data");
    write(
        &ud.join("Local State"),
        r#"{"os_crypt":{"encrypted_key":"ANCIEN_POSTE"},"profile":{"last_used":"Profile 1","info_cache":{"Profile 1":{"name":"Travail"}}}}"#,
    );
    write(&ud.join("Default/Preferences"), "prefs-origine");
    write(&ud.join("Default/Bookmarks"), "favoris-origine");
    write(&ud.join("Default/EncryptedBookmarks2"), "favoris-chiffres-ancien-poste");
    write(&ud.join("Default/History"), "historique");
    write(&ud.join("Default/History-wal"), "journal-recent");
    write(&ud.join("Profile 1/Preferences"), "prefs-profil1");
    write(&ud.join(format!("Default/Extensions/{ID}/1.0/manifest.json")), "{}");
    write(&ud.join("Default/Cache/data_0"), "cache");
    write(&ud.join("Default/Code Cache/js/x"), "cache");
    write(&ud.join(ID).join("composant.bin"), "composant");
    write(&ud.join("Safe Browsing/liste"), "sb");
    write(&ud.join("Default/SingletonLock"), "x");
    let p = profile("Chrome", ud.clone());

    let dest = base.join("sauv");
    let out = run_backup(&dest, vec![], vec![p.clone()]);
    r.check("chromium : sauvegarde complète", out.complete());
    let b = dest.join("Profiles/Chrome");
    r.check("chromium : caches exclus", !b.join("Default/Cache").exists() && !b.join("Default/Code Cache").exists());
    r.check("chromium : composants exclus", !b.join(ID).exists() && !b.join("Safe Browsing").exists());
    r.check("chromium : extension utilisateur conservée", b.join(format!("Default/Extensions/{ID}/1.0/manifest.json")).is_file());
    r.check("chromium : journal -wal conservé", b.join("Default/History-wal").is_file());

    // Nouveau poste : navigateur déjà lancé une fois (clé de chiffrement propre, profil Default vierge)
    fs::remove_dir_all(&ud).unwrap();
    write(&ud.join("Local State"), r#"{"os_crypt":{"encrypted_key":"NOUVEAU_POSTE"}}"#);
    write(&ud.join("Default/Preferences"), "prefs-vierges-du-nouveau-poste");
    write(&ud.join("Default/EncryptedBookmarks2"), "favoris-vides-du-nouveau-poste");
    let out = run_restore(&dest, vec![p]);
    r.check("chromium : restauration complète (vérification comprise)", out.complete());
    r.check("chromium : préférences restaurées", read(&ud.join("Default/Preferences")).as_deref() == Some("prefs-origine"));
    r.check("chromium : favoris restaurés", read(&ud.join("Default/Bookmarks")).as_deref() == Some("favoris-origine"));
    r.check("chromium : favoris chiffrés d'un autre poste écartés", !ud.join("Default/EncryptedBookmarks2").exists());
    r.check("chromium : second profil restauré", read(&ud.join("Profile 1/Preferences")).as_deref() == Some("prefs-profil1"));
    let ls: serde_json::Value = serde_json::from_str(&read(&ud.join("Local State")).unwrap_or_default()).unwrap_or_default();
    r.check("chromium : clé de chiffrement du nouveau poste conservée", ls["os_crypt"]["encrypted_key"] == "NOUVEAU_POSTE");
    r.check("chromium : liste des profils restaurée", ls["profile"]["info_cache"]["Profile 1"]["name"] == "Travail");
}

const FF_INI: &str = "[Install4F96D1932A9F858E]\r\nDefault=Profiles/abc123.default-release\r\nLocked=1\r\n\r\n[Profile1]\r\nName=default\r\nIsRelative=1\r\nPath=Profiles/zzz999.default\r\nDefault=1\r\n\r\n[Profile0]\r\nName=default-release\r\nIsRelative=1\r\nPath=Profiles/abc123.default-release\r\n\r\n[General]\r\nStartWithLastProfile=1\r\nVersion=2\r\n";

/// Firefox : profiles.ini adapté, journal SQLite conservé, verrou exclu.
fn firefox(base: &Path, r: &mut Report) {
    let root = base.join("Mozilla/Firefox");
    let profiles = root.join("Profiles");
    write(&root.join("profiles.ini"), FF_INI);
    write(&root.join("installs.ini"), "[4F96D1932A9F858E]\r\nDefault=Profiles/abc123.default-release\r\n");
    write(&profiles.join("abc123.default-release/places.sqlite"), "places");
    write(&profiles.join("abc123.default-release/places.sqlite-wal"), "wal-recent");
    write(&profiles.join("abc123.default-release/key4.db"), "cles");
    write(&profiles.join("abc123.default-release/logins.json"), "logins");
    write(&profiles.join("abc123.default-release/parent.lock"), "verrou");
    write(&profiles.join("abc123.default-release/cache2/entries/x"), "cache");
    write(&profiles.join("zzz999.default/prefs.js"), "prefs");
    let p = profile("Firefox", profiles.clone());

    let dest = base.join("sauv");
    let out = run_backup(&dest, vec![], vec![p.clone()]);
    r.check("firefox : sauvegarde complète", out.complete());
    r.check(
        "firefox : mots de passe (key4.db, logins.json) sauvegardés",
        dest.join("Profiles/Firefox/abc123.default-release/key4.db").is_file() && dest.join("Profiles/Firefox/abc123.default-release/logins.json").is_file(),
    );
    r.check(
        "firefox : verrou et cache exclus",
        !dest.join("Profiles/Firefox/abc123.default-release/parent.lock").exists() && !dest.join("Profiles/Firefox/abc123.default-release/cache2").exists(),
    );
    r.check("firefox : profiles.ini sauvegardé", dest.join("Profiles/Config/Firefox_profiles.ini").is_file());

    fs::remove_dir_all(&root).unwrap();
    write(&root.join("installs.ini"), "[NOUVELLE_INSTALL]\r\nDefault=Profiles/vierge.default-release\r\n");
    let out = run_restore(&dest, vec![p]);
    r.check("firefox : restauration complète", out.complete());
    let ini = read(&root.join("profiles.ini")).unwrap_or_default();
    r.check("firefox : sections [Install…] retirées", !ini.contains("[Install"));
    r.check("firefox : installs.ini du nouveau poste retiré", !root.join("installs.ini").exists());
    r.check("firefox : profil réellement utilisé = défaut", ini.contains("Path=Profiles/abc123.default-release\r\nDefault=1"));
    r.check("firefox : ancien profil non défaut", !ini.contains("Path=Profiles/zzz999.default\r\nDefault=1"));
    r.check("firefox : données restaurées (WAL compris)", read(&profiles.join("abc123.default-release/places.sqlite-wal")).as_deref() == Some("wal-recent"));
}

/// Thunderbird : profiles.ini absent de la sauvegarde → reconstruit à partir des dossiers.
fn thunderbird(base: &Path, r: &mut Report) {
    let root = base.join("Thunderbird");
    let profiles = root.join("Profiles");
    write(&profiles.join("qqq111.default-release/prefs.js"), "prefs");
    write(&profiles.join("qqq111.default-release/ImapMail/serveur/INBOX"), "courriel");
    write(&profiles.join("qqq111.default-release/Mail/Local Folders/Archives"), "archives");
    write(&profiles.join("rrr222.default/prefs.js"), "autre");
    let p = profile("Thunderbird", profiles.clone());
    let dest = base.join("sauv");
    let out = run_backup(&dest, vec![], vec![p.clone()]);
    r.check("thunderbird : sauvegarde complète", out.complete());
    r.check(
        "thunderbird : courriers locaux et IMAP sauvegardés",
        dest.join("Profiles/Thunderbird/qqq111.default-release/Mail/Local Folders/Archives").is_file()
            && dest.join("Profiles/Thunderbird/qqq111.default-release/ImapMail/serveur/INBOX").is_file(),
    );
    fs::remove_dir_all(&root).unwrap();
    let out = run_restore(&dest, vec![p]);
    r.check("thunderbird : restauration complète", out.complete());
    let ini = read(&root.join("profiles.ini")).unwrap_or_default();
    r.check("thunderbird : profiles.ini reconstruit", ini.contains("Path=Profiles/qqq111.default-release\r\nDefault=1"));
    r.check("thunderbird : courriers restaurés", read(&profiles.join("qqq111.default-release/Mail/Local Folders/Archives")).as_deref() == Some("archives"));
}

/// Outlook : signatures, RoamCache, .ost exclus.
fn office(base: &Path, r: &mut Report) {
    let sig = base.join("Signatures");
    write(&sig.join("Ma signature.htm"), "<p>Cordialement</p>");
    write(&sig.join("Ma signature_files/logo.png"), "png");
    let outlook = base.join("Outlook");
    write(&outlook.join("RoamCache/Stream_Autocomplete.dat"), "auto");
    write(&outlook.join("compte@exemple.ost"), vec![1u8; 1000]);
    write(&outlook.join("Offline Address Books/x/oab.bin"), "oab");
    let ps = vec![profile("OutlookSignatures", sig.clone()), profile("Outlook", outlook.clone())];
    let dest = base.join("sauv");
    let out = run_backup(&dest, vec![], ps.clone());
    r.check("office : sauvegarde complète", out.complete());
    r.check(
        "office : .ost et carnets hors connexion exclus",
        !dest.join("Profiles/Outlook/compte@exemple.ost").exists() && !dest.join("Profiles/Outlook/Offline Address Books").exists(),
    );
    for d in [&sig, &outlook] {
        fs::remove_dir_all(d).unwrap();
    }
    let out = run_restore(&dest, ps);
    r.check("office : restauration complète", out.complete());
    r.check("office : signature restaurée", read(&sig.join("Ma signature.htm")).as_deref() == Some("<p>Cordialement</p>"));
    r.check("office : images de signature restaurées", sig.join("Ma signature_files/logo.png").is_file());
    r.check("office : RoamCache Outlook restauré", outlook.join("RoamCache/Stream_Autocomplete.dat").is_file());
}

#[cfg(test)]
mod tests {
    #[test]
    fn full_selftest_passes() {
        let r = super::run();
        let failed: Vec<_> = r.checks.iter().filter(|c| !c.1).map(|c| c.0.clone()).collect();
        assert!(r.ok() && failed.is_empty(), "échecs : {failed:#?}");
        assert!(r.checks.len() > 40);
    }
}
