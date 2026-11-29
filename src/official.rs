//! Sites des éditeurs : dernière version publiée et installateur officiel, en complément de winget
//! (absent de certains postes, parfois en retard sur Edge ou Brave).

use crate::appver::{compare, Installed};
use serde_json::Value;

/// curl.exe de Windows (10 1803 et plus), appelé par son chemin complet.
fn curl() -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    format!(r"{root}\System32\curl.exe")
}

/// Arguments communs : HTTPS seulement, redirections suivies, échec sur erreur HTTP.
pub fn curl_args() -> [&'static str; 6] {
    ["--silent", "--show-error", "--fail", "--location", "--proto", "=https"]
}

pub fn curl_command() -> std::process::Command {
    let mut c = std::process::Command::new(curl());
    c.args(curl_args());
    c
}

fn get(url: &str) -> Option<String> {
    let mut args: Vec<&str> = curl_args().to_vec();
    args.extend(["--max-time", "20", "--user-agent", "WinBackup", url]);
    match crate::util::run_hidden(&curl(), &args) {
        Ok((true, out)) => Some(out),
        _ => None,
    }
}

fn get_json(url: &str) -> Option<Value> {
    serde_json::from_str(&get(url)?).ok()
}

fn major(v: &str) -> u64 {
    v.split('.').next().and_then(|m| m.parse().ok()).unwrap_or(0)
}

fn is_esr(inst: &Installed) -> bool {
    inst.winget.as_deref().is_some_and(|w| w.contains(".ESR"))
}

/// Langue du paquet Mozilla (« Mozilla.Firefox.ESR.fr » → fr), en-US par défaut.
fn mozilla_lang(inst: &Installed) -> String {
    let id = inst.winget.as_deref().unwrap_or_default();
    let rest: Vec<&str> = id.split('.').skip(2).filter(|s| *s != "ESR").collect();
    rest.first().map(|s| s.to_string()).unwrap_or_else(|| "en-US".into())
}

// ───────────────────────── Dernière version ─────────────────────────

/// Dernière version publiée par l'éditeur, au format des versions installées.
pub fn latest(app: &str, inst: &Installed) -> Option<String> {
    let v = match app {
        "Firefox" => {
            let j = get_json("https://product-details.mozilla.org/1.0/firefox_versions.json")?;
            j[if is_esr(inst) { "FIREFOX_ESR" } else { "LATEST_FIREFOX_VERSION" }].as_str()?.to_string()
        }
        "Thunderbird" => {
            let j = get_json("https://product-details.mozilla.org/1.0/thunderbird_versions.json")?;
            thunderbird(&inst.version, j["LATEST_THUNDERBIRD_VERSION"].as_str()?, j["THUNDERBIRD_ESR"].as_str()?)
        }
        "Chrome" => {
            let j = get_json("https://versionhistory.googleapis.com/v1/chrome/platforms/win64/channels/stable/versions?pageSize=1")?;
            j["versions"][0]["version"].as_str()?.to_string()
        }
        "Edge" => edge_release(&get_json("https://edgeupdates.microsoft.com/api/products")?)?.0,
        "Brave" => brave_version(&get_json("https://api.github.com/repos/brave/brave-browser/releases/latest")?)?,
        "Vivaldi" => vivaldi(&get("https://update.vivaldi.com/update/1.0/public/appcast.x64.xml")?)?.0,
        "Opera" => opera(&get("https://get.geo.opera.com/pub/opera/desktop/")?)?,
        _ => return None,
    };
    let v = v.trim_end_matches("esr").to_string();
    v.starts_with(|c: char| c.is_ascii_digit()).then_some(v)
}

/// Thunderbird ne distingue pas l'ESR dans son nom : une version installée du numéro de l'ESR (ou avant) suit l'ESR.
fn thunderbird(installed: &str, release: &str, esr: &str) -> String {
    if major(installed) <= major(esr) { esr } else { release }.to_string()
}

/// Edge stable Windows x64 : (version, lien du MSI).
fn edge_release(j: &Value) -> Option<(String, String)> {
    let stable = j.as_array()?.iter().find(|p| p["Product"] == "Stable")?;
    stable["Releases"]
        .as_array()?
        .iter()
        .filter(|r| r["Platform"] == "Windows" && r["Architecture"] == "x64")
        .filter_map(|r| {
            let msi = r["Artifacts"].as_array()?.iter().find(|a| a["ArtifactName"] == "msi")?;
            Some((r["ProductVersion"].as_str()?.to_string(), msi["Location"].as_str()?.to_string()))
        })
        .max_by(|a, b| compare(&a.0, &b.0))
}

/// « Release v1.100.59 (Chromium 158.0.8127.92) » → « 158.1.100.59 », numérotation de l'installation Windows.
fn brave_version(j: &Value) -> Option<String> {
    if j["prerelease"].as_bool() != Some(false) {
        return None;
    }
    let name = j["name"].as_str()?;
    let brave = name.split_whitespace().find_map(|w| w.strip_prefix('v'))?;
    let chromium = name.split("Chromium").nth(1)?.trim_start().split('.').next()?;
    chromium.parse::<u64>().ok()?;
    Some(format!("{chromium}.{brave}"))
}

/// Flux de mise à jour de Vivaldi : (version, lien de l'installateur complet), hors deltas.
fn vivaldi(xml: &str) -> Option<(String, String)> {
    xml.split("<enclosure ").skip(1).map(|t| t.split('>').next().unwrap_or_default()).filter(|t| !t.contains("deltaFrom")).find_map(|t| {
        let attr = |name: &str| t.split(&format!("{name}=\"")).nth(1)?.split('"').next().map(str::to_string);
        Some((attr("sparkle:version")?, attr("url")?))
    })
}

/// Liste des dossiers de versions d'Opera : la plus haute.
fn opera(html: &str) -> Option<String> {
    html.split("href=\"")
        .skip(1)
        .filter_map(|s| s.split('"').next()?.strip_suffix('/'))
        .filter(|v| v.starts_with(|c: char| c.is_ascii_digit()) && v.contains('.'))
        .max_by(|a, b| compare(a, b))
        .map(str::to_string)
}

// ───────────────────────── Installateur ─────────────────────────

/// Produit Mozilla (« firefox-153.8.0esr-ssl », « thunderbird-latest-ssl »…).
fn mozilla_product(app: &str, esr: bool, version: Option<&str>) -> String {
    let esr = if esr { "esr" } else { "" };
    match version {
        Some(v) => format!("{app}-{}{esr}-ssl", v.trim_end_matches("esr")),
        None if esr.is_empty() => format!("{app}-latest-ssl"),
        None => format!("{app}-esr-latest-ssl"),
    }
}

fn mozilla_url(product: &str, lang: &str) -> String {
    format!("https://download.mozilla.org/?product={product}&os=win64&lang={lang}")
}

/// Thunderbird : (canal ESR ?, version à installer). Sur l'ESR, la dernière ESR est demandée par son numéro.
fn thunderbird_target(installed: &str, version: Option<&str>, esr: &str) -> (bool, Option<String>) {
    let on_esr = major(version.unwrap_or(installed)) <= major(esr);
    let version = version.map(str::to_string).or_else(|| on_esr.then(|| esr.to_string()));
    (on_esr, version)
}

pub struct Installer {
    pub url: String,
    /// MSI (installé par msiexec) ou exécutable lancé avec `args`
    pub msi: bool,
    pub args: Vec<String>,
    /// Organisation attendue dans la signature Authenticode du fichier téléchargé.
    pub signer: &'static str,
    /// Version demandée précisément (Mozilla) : en cas d'échec, la dernière du même canal.
    pub exact: bool,
}

/// Applications installables depuis le site de l'éditeur (sans requête réseau).
pub fn has_installer(app: &str) -> bool {
    matches!(app, "Firefox" | "Thunderbird" | "Chrome" | "Edge" | "Brave")
}

/// Installateur officiel, vers `version` quand l'éditeur publie les anciennes versions (Mozilla), sinon la dernière.
pub fn installer(app: &str, inst: &Installed, version: Option<&str>) -> Option<Installer> {
    let exe =
        |url: String, args: &[&str], signer, exact| Some(Installer { url, msi: false, args: args.iter().map(|a| a.to_string()).collect(), signer, exact });
    match app {
        "Firefox" => {
            let url = mozilla_url(&mozilla_product("firefox", is_esr(inst), version), &mozilla_lang(inst));
            exe(url, &["/S"], "Mozilla Corporation", version.is_some())
        }
        "Thunderbird" => {
            // Canal non indiqué dans le nom : déduit du numéro de l'ESR en cours
            let j = get_json("https://product-details.mozilla.org/1.0/thunderbird_versions.json")?;
            let (esr, target) = thunderbird_target(&inst.version, version, j["THUNDERBIRD_ESR"].as_str()?);
            let url = mozilla_url(&mozilla_product("thunderbird", esr, target.as_deref()), &mozilla_lang(inst));
            exe(url, &["/S"], "Mozilla Corporation", version.is_some())
        }
        "Chrome" => Some(Installer {
            url: "https://dl.google.com/dl/chrome/install/googlechromestandaloneenterprise64.msi".into(),
            msi: true,
            args: vec![],
            signer: "Google LLC",
            exact: false,
        }),
        "Edge" => {
            let (_, url) = edge_release(&get_json("https://edgeupdates.microsoft.com/api/products")?)?;
            Some(Installer { url, msi: true, args: vec![], signer: "Microsoft Corporation", exact: false })
        }
        "Brave" => {
            let j = get_json("https://api.github.com/repos/brave/brave-browser/releases/latest")?;
            brave_version(&j)?;
            let asset = j["assets"].as_array()?.iter().find(|a| a["name"] == "BraveBrowserStandaloneSilentSetup.exe")?;
            exe(asset["browser_download_url"].as_str()?.to_string(), &[], "Brave Software", false)
        }
        // Vivaldi et Opera : winget seulement (options d'installation silencieuse non documentées)
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn inst(v: &str, id: &str) -> Installed {
        Installed { version: v.into(), winget: Some(id.into()) }
    }

    #[test]
    fn parsers() {
        let b = json!({"prerelease": false, "name": "Release v1.100.59 (Chromium 158.0.8127.92) "});
        assert_eq!(brave_version(&b).as_deref(), Some("158.1.100.59"));
        assert_eq!(brave_version(&json!({"prerelease": true, "name": "Beta v1.101.1 (Chromium 159.0.1.2)"})), None);

        let e = json!([{"Product": "Beta", "Releases": []}, {"Product": "Stable", "Releases": [
            {"Platform": "Windows", "Architecture": "x64", "ProductVersion": "158.0.4370.45", "Artifacts": [{"ArtifactName": "msi", "Location": "https://a/new.msi"}]},
            {"Platform": "Windows", "Architecture": "x64", "ProductVersion": "157.0.1.2", "Artifacts": [{"ArtifactName": "msi", "Location": "https://a/old.msi"}]},
            {"Platform": "Windows", "Architecture": "arm64", "ProductVersion": "159.0", "Artifacts": [{"ArtifactName": "msi", "Location": "https://a/arm.msi"}]}]}]);
        assert_eq!(edge_release(&e), Some(("158.0.4370.45".into(), "https://a/new.msi".into())));

        let x = r#"<enclosure url="https://d/V.1-2.x64.delta.7z.cab" sparkle:deltaFrom="1" sparkle:version="8.3.4191.47"/>
            </sparkle:deltas><enclosure url="https://d/Vivaldi.8.3.4191.47.x64.exe" sparkle:version="8.3.4191.47" length="1"/>"#;
        assert_eq!(vivaldi(x), Some(("8.3.4191.47".into(), "https://d/Vivaldi.8.3.4191.47.x64.exe".into())));

        assert_eq!(
            opera(r#"<a href="../">..</a><a href="99.0.4788.9/">x</a><a href="120.0.1.2/">x</a><a href="99.0.4788.88/">"#).as_deref(),
            Some("120.0.1.2")
        );
        assert_eq!(thunderbird("153.2.0", "161.0", "153.8.0esr"), "153.8.0esr");
        assert_eq!(thunderbird("160.0", "161.0", "153.8.0esr"), "161.0");
    }

    #[test]
    fn mozilla_installer_keeps_language_and_channel() {
        let ff = installer("Firefox", &inst("150.0", "Mozilla.Firefox.ESR.fr"), Some("153.8.0")).unwrap();
        assert_eq!(ff.url, "https://download.mozilla.org/?product=firefox-153.8.0esr-ssl&os=win64&lang=fr");
        let ff = installer("Firefox", &inst("150.0", "Mozilla.Firefox.ESR.fr"), None).unwrap();
        assert!(ff.url.contains("product=firefox-esr-latest-ssl"));
        assert!(ff.url.contains("lang=fr") && !ff.exact);

        // Thunderbird : l'ESR reste sur l'ESR, la version mensuelle sur la mensuelle
        assert_eq!(thunderbird_target("153.2.0", None, "153.8.0esr"), (true, Some("153.8.0esr".into())));
        assert_eq!(thunderbird_target("150.0", Some("153.8.0"), "153.8.0esr"), (true, Some("153.8.0".into())));
        assert_eq!(thunderbird_target("160.0", None, "153.8.0esr"), (false, None));
        assert_eq!(mozilla_product("thunderbird", true, Some("153.8.0esr")), "thunderbird-153.8.0esr-ssl");
        assert_eq!(mozilla_product("thunderbird", true, Some("153.8.0")), "thunderbird-153.8.0esr-ssl");
        assert_eq!(mozilla_product("thunderbird", false, None), "thunderbird-latest-ssl");
        assert_eq!(mozilla_url("thunderbird-latest-ssl", "en-US"), "https://download.mozilla.org/?product=thunderbird-latest-ssl&os=win64&lang=en-US");
        assert!(installer("Vivaldi", &inst("1.0", "Vivaldi.Vivaldi"), None).is_none());
    }

    /// Lecture seule, réseau : cargo test -- --ignored live_official --nocapture
    #[test]
    #[ignore]
    fn live_official() {
        for (app, id, v) in
            [("Firefox", "Mozilla.Firefox.fr", "1.0"), ("Firefox", "Mozilla.Firefox.ESR.fr", "1.0"), ("Thunderbird", "Mozilla.Thunderbird.fr", "160.0")]
                .into_iter()
                .chain([("Chrome", "x", "1.0"), ("Edge", "x", "1.0"), ("Brave", "x", "1.0"), ("Vivaldi", "x", "1.0"), ("Opera", "x", "1.0")])
        {
            let i = inst(v, id);
            let l = latest(app, &i);
            println!("{app} {id}: {l:?} {:?}", installer(app, &i, None).map(|x| x.url));
            assert!(l.is_some(), "{app}");
        }
    }
}
