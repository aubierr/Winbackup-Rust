//! Sites officiels des éditeurs : dernière version publiée (lecture seule, rien n'est téléchargé ni installé).

use crate::appver::{compare, Installed};
use serde_json::Value;

/// Arguments communs : HTTPS seulement, redirections suivies, échec sur erreur HTTP.
fn curl_args() -> [&'static str; 6] {
    ["--silent", "--show-error", "--fail", "--location", "--proto", "=https"]
}

fn get(url: &str) -> Option<String> {
    let mut args: Vec<&str> = curl_args().to_vec();
    args.extend(["--max-time", "20", "--user-agent", "WinBackup", url]);
    // curl.exe de Windows (10 1803 et plus), appelé par son chemin complet
    match crate::util::run_hidden("curl", &args) {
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

/// Applications dont la dernière version est publiée par l'éditeur (Outlook : mises à jour gérées par Office).
pub fn is_tracked(app: &str) -> bool {
    matches!(app, "Firefox" | "Thunderbird" | "Chrome" | "Edge" | "Brave" | "Vivaldi" | "Opera")
}

// ───────────────────────── Dernière version ─────────────────────────

/// Dernière version publiée par l'éditeur, au format des versions installées.
pub fn latest(app: &str, inst: &Installed) -> Option<String> {
    let v = match app {
        "Firefox" => {
            let j = get_json("https://product-details.mozilla.org/1.0/firefox_versions.json")?;
            j[if inst.esr { "FIREFOX_ESR" } else { "LATEST_FIREFOX_VERSION" }].as_str()?.to_string()
        }
        "Thunderbird" => {
            let j = get_json("https://product-details.mozilla.org/1.0/thunderbird_versions.json")?;
            thunderbird(&inst.version, j["LATEST_THUNDERBIRD_VERSION"].as_str()?, j["THUNDERBIRD_ESR"].as_str()?)
        }
        "Chrome" => chrome_release(&get_json(
            "https://versionhistory.googleapis.com/v1/chrome/platforms/win64/channels/stable/versions/all/releases?filter=endtime=none",
        )?)?,
        "Edge" => edge_release(&get_json("https://edgeupdates.microsoft.com/api/products")?)?,
        "Brave" => brave_version(&get_json("https://api.github.com/repos/brave/brave-browser/releases/latest")?)?,
        "Vivaldi" => vivaldi(&get("https://update.vivaldi.com/update/1.0/public/appcast.x64.xml")?)?,
        "Opera" => opera(&get("https://get.geo.opera.com/pub/opera/desktop/")?)?,
        _ => return None,
    };
    let v = v.trim_end_matches("esr").to_string();
    v.starts_with(|c: char| c.is_ascii_digit()).then_some(v)
}

/// Page des versions de WinBackup.
pub const WINBACKUP_RELEASES: &str = "https://github.com/aubierr/Winbackup-Rust/releases/latest";

/// Dernière version publiée de WinBackup : (version, page de la release). Rien n'est téléchargé.
pub fn latest_winbackup() -> Option<(String, String)> {
    winbackup_release(&get_json("https://api.github.com/repos/aubierr/Winbackup-Rust/releases/latest")?)
}

/// Release GitHub (`releases/latest` : ni brouillon ni préversion) → (« 4.1.0 », page de la release).
fn winbackup_release(j: &Value) -> Option<(String, String)> {
    if j["draft"].as_bool() == Some(true) || j["prerelease"].as_bool() == Some(true) {
        return None;
    }
    let v = j["tag_name"].as_str()?.trim_start_matches('v').to_string();
    v.starts_with(|c: char| c.is_ascii_digit()).then_some(())?;
    let url = j["html_url"].as_str().filter(|u| u.starts_with("https://github.com/")).unwrap_or(WINBACKUP_RELEASES);
    Some((v, url.to_string()))
}

/// Thunderbird ne distingue pas l'ESR dans son nom : une version installée du numéro de l'ESR (ou avant) suit l'ESR.
fn thunderbird(installed: &str, release: &str, esr: &str) -> String {
    if major(installed) <= major(esr) { esr } else { release }.to_string()
}

/// Chrome est déployé progressivement : dans le déploiement en cours (dernier `fractionGroup`), plusieurs versions
/// sont servies chacune à une part des postes (la plus haute parfois à 0,5 % ou 0 %), et un poste qui a l'une
/// d'elles est à jour. On retient donc la plus basse version servie à des postes : aucune mise à jour n'est
/// signalée tant que Chrome lui-même n'en proposerait pas.
fn chrome_release(j: &Value) -> Option<String> {
    let served: Vec<(u64, &str)> = j["releases"]
        .as_array()?
        .iter()
        .filter(|r| r["fraction"].as_f64().unwrap_or(0.0) > 0.0)
        .filter_map(|r| Some((r["fractionGroup"].as_str().and_then(|g| g.parse().ok()).unwrap_or(0), r["version"].as_str()?)))
        .collect();
    let group = served.iter().map(|(g, _)| *g).max()?;
    served.into_iter().filter(|(g, _)| *g == group).map(|(_, v)| v).min_by(|a, b| compare(a, b)).map(str::to_string)
}

/// Edge stable Windows x64 : dernière version.
fn edge_release(j: &Value) -> Option<String> {
    let stable = j.as_array()?.iter().find(|p| p["Product"] == "Stable")?;
    stable["Releases"]
        .as_array()?
        .iter()
        .filter(|r| r["Platform"] == "Windows" && r["Architecture"] == "x64")
        .filter_map(|r| r["ProductVersion"].as_str())
        .max_by(|a, b| compare(a, b))
        .map(str::to_string)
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

/// Flux de mise à jour de Vivaldi : version de l'installateur complet (hors deltas).
fn vivaldi(xml: &str) -> Option<String> {
    xml.split("<enclosure ").skip(1).map(|t| t.split('>').next().unwrap_or_default()).filter(|t| !t.contains("deltaFrom")).find_map(|t| {
        let attr = |name: &str| t.split(&format!("{name}=\"")).nth(1)?.split('"').next().map(str::to_string);
        attr("sparkle:version")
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parsers() {
        let b = json!({"prerelease": false, "name": "Release v1.100.59 (Chromium 158.0.8127.92) "});
        assert_eq!(brave_version(&b).as_deref(), Some("158.1.100.59"));
        assert_eq!(brave_version(&json!({"prerelease": true, "name": "Beta v1.101.1 (Chromium 159.0.1.2)"})), None);

        let e = json!([{"Product": "Beta", "Releases": []}, {"Product": "Stable", "Releases": [
            {"Platform": "Windows", "Architecture": "x64", "ProductVersion": "158.0.4370.45"},
            {"Platform": "Windows", "Architecture": "x64", "ProductVersion": "157.0.1.2"},
            {"Platform": "Windows", "Architecture": "arm64", "ProductVersion": "159.0"}]}]);
        assert_eq!(edge_release(&e).as_deref(), Some("158.0.4370.45"));

        let c = json!({"releases": [
            {"version": "158.0.8127.37", "fraction": 0.495, "fractionGroup": "156"},
            {"version": "158.0.8127.88", "fraction": 0.2475, "fractionGroup": "156"},
            {"version": "159.0.8154.33", "fraction": 0.005, "fractionGroup": "156"},
            {"version": "159.0.8154.34", "fraction": 0, "fractionGroup": "156"},
            {"version": "157.0.8103.81", "fraction": 0, "fractionGroup": "156"},
            {"version": "158.0.8127.89", "fraction": 1, "fractionGroup": "155"}]});
        assert_eq!(chrome_release(&c).as_deref(), Some("158.0.8127.37"), "un poste servi par le déploiement en cours est à jour");

        let x = r#"<enclosure url="https://d/V.1-2.x64.delta.7z.cab" sparkle:deltaFrom="1" sparkle:version="8.3.4191.47"/>
            </sparkle:deltas><enclosure url="https://d/Vivaldi.8.3.4191.47.x64.exe" sparkle:version="8.3.4191.47" length="1"/>"#;
        assert_eq!(vivaldi(x).as_deref(), Some("8.3.4191.47"));

        assert_eq!(
            opera(r#"<a href="../">..</a><a href="99.0.4788.9/">x</a><a href="120.0.1.2/">x</a><a href="99.0.4788.88/">"#).as_deref(),
            Some("120.0.1.2")
        );
        assert_eq!(thunderbird("153.2.0", "161.0", "153.8.0esr"), "153.8.0esr");
        assert_eq!(thunderbird("160.0", "161.0", "153.8.0esr"), "161.0");
        assert!(is_tracked("Opera") && !is_tracked("Outlook"));

        let r = json!({"tag_name": "v4.2.0", "draft": false, "prerelease": false,
            "html_url": "https://github.com/aubierr/Winbackup-Rust/releases/tag/v4.2.0"});
        assert_eq!(winbackup_release(&r), Some(("4.2.0".into(), "https://github.com/aubierr/Winbackup-Rust/releases/tag/v4.2.0".into())));
        assert_eq!(winbackup_release(&json!({"tag_name": "v5.0.0-beta", "prerelease": true})), None);
        // Adresse inattendue : page des versions par défaut
        assert_eq!(winbackup_release(&json!({"tag_name": "4.1.1", "html_url": "https://ailleurs.example"})).unwrap().1, WINBACKUP_RELEASES);
    }

    /// Lecture seule, réseau : cargo test -- --ignored live_official --nocapture
    #[test]
    #[ignore]
    fn live_official() {
        let w = latest_winbackup();
        println!("WinBackup : {w:?}");
        assert!(w.is_some(), "WinBackup");
        for (app, esr, v) in [("Firefox", false, "1.0"), ("Firefox", true, "1.0"), ("Thunderbird", false, "160.0")]
            .into_iter()
            .chain(["Chrome", "Edge", "Brave", "Vivaldi", "Opera"].map(|a| (a, false, "1.0")))
        {
            let i = Installed { version: v.into(), tracked: true, esr };
            let l = latest(app, &i);
            println!("{app} esr={esr}: {l:?}");
            assert!(l.is_some(), "{app}");
        }
    }
}
