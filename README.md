<p align="center">
  <img src="assets/logo.png" width="128" height="128" alt="WinBackup logo">
</p>

<h1 align="center">WinBackup</h1>

<p align="center"><strong>English</strong> · <a href="README.fr.md">Français</a></p>

<p align="center">
  <strong>Back up a Windows PC and restore it on its replacement.</strong><br>
  User folders, browsers, mail, desktop, printers, Wi-Fi, network drives and pinned items:
  everything moves from the old computer to the new one in a few clicks.
</p>

<p align="center">
  <a href="https://github.com/aubierr/Winbackup-Rust/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/aubierr/Winbackup-Rust?label=version"></a>
  <a href="https://github.com/aubierr/Winbackup-Rust/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/aubierr/Winbackup-Rust/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="MIT License" src="https://img.shields.io/badge/license-MIT-blue"></a>
  <img alt="Windows 10 and 11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4">
</p>

<p align="center">
  <a href="https://github.com/aubierr/Winbackup-Rust/releases/latest"><strong>⬇ Download WinBackup</strong></a>
  · a single <code>.exe</code> file, nothing to install
</p>

---

> The WinBackup interface is in French. This README gives each button's French label followed by its English meaning.

## Contents

- [Why WinBackup](#why-winbackup)
- [Quick start](#quick-start)
- [What is backed up](#what-is-backed-up)
- [Backup location and content](#backup-location-and-content)
- [Settings](#settings)
- [Reliability and security](#reliability-and-security)
- [Known limitations](#known-limitations)
- [Development](#development)
- [Versioning](#versioning)
- [Code signing policy](#code-signing-policy)
- [License](#license)

## Why WinBackup

WinBackup is built for **replacing a computer**: back up the old one, restore on the new one, and the user gets back
their files, browsers, mail, wallpaper, printers and taskbar.

- **A single ~5 MB executable**, portable (USB stick, network share), no runtime or installation.
- **Fast**: native multi-threaded copy engine, parallelism tuned to the hardware (SSD, hard drive, NAS, slow network
  link), disk type detection without administrator rights.
- **Incremental**: a new backup only copies what changed; a replacement spread over several days stays in a single
  folder.
- **Careful**: nothing is ever deleted on restore, every copy is verified, and a report details anything that could not
  be done.
- **No telemetry**: no data is sent anywhere.

> Measured on a test PC (SSD, 20 cores): **133,000 files / 4.7 GB backed up in 20 s**, full verification in 0.5 s,
> second (incremental) backup in 1.7 s.

## Quick start

1. **Download** `winbackup_<version>.exe` from the
   [latest release](https://github.com/aubierr/Winbackup-Rust/releases/latest) and copy it to a USB stick or a network
   share.
2. **On the old computer**, signed in as the user: run the exe, open the **Sauvegarde** (Backup) tab, check the selected
   items, click **Sauvegarder** (Back up).
3. **On the new computer**, signed in as the same user: run the exe, open the **Restauration** (Restore) tab. The
   computer's backup is found automatically (pick the old computer name if the name changed); click **Restaurer**
   (Restore).
4. Read the **report**: it lists what is left to do by hand (applications to update, printers not reinstalled…).

By default everything is checked, except Wi-Fi and network drives, which are only offered when there are any. Installed
browsers and mail clients are checked, except Edge (installed everywhere, often unused). No selection is remembered
between runs, and a backup or restore only starts from its own button.

Requirements: 64-bit Windows 10 or 11, a graphics driver with OpenGL 2 or later. Administrator rights are only needed to
reinstall IP printers.

## What is backed up

### User folders

Desktop, Documents, Pictures, Music, Videos, Downloads, Contacts, Favorites, public folders and manually added folders.

- Restored into the computer's **current** folders: OneDrive redirection and user name changes are handled.
- Excluded: hidden/system files, `desktop.ini`, `thumbs.db`, `*.tmp`, `*.cache`. Junctions are skipped. Long paths
  (> 260 characters) are supported.
- **Never deletes anything on restore**: a file that is newer or was modified on this computer since the backup is kept;
  a replaced configuration file is kept alongside (`.avant_winbackup`). A file is only replaced once the new copy is
  complete: a cancelled or failed copy leaves the old one in place.
- A failing folder does not stop the others.

### Browsers and mail

Profiles are copied without compression (it only saves 14 to 23% on real profiles, which are already compressed, at the
cost of a much longer copy) but **without caches or downloaded components** (Safe Browsing, Widevine…), `.ost` files
and lock files. Example: a 275 MB Edge profile → 32 MB.

| Software | Backup | Restore |
|---|---|---|
| Chrome, Edge, Brave, Vivaldi, Opera | Full profile without caches or components; user extensions kept | `Local State` **merged**: profile list and preferences carried over, the new computer's encryption key kept (the old one would leave the browser unable to read its data) |
| Firefox, Thunderbird | Profiles, `profiles.ini`, `installs.ini`; SQLite journals kept | `profiles.ini` adjusted (the profile actually in use becomes the default), rebuilt if missing. Passwords (`key4.db` + `logins.json`) are portable |
| Outlook | Signatures, `RoamCache`; `.ost` excluded (recreated) | Copied. `.pst` files live in Documents. The account reconfigures itself when Outlook opens |

- **Closing applications**: a normal close is requested first (so the browser saves cookies, session and databases);
  forced termination only after 6 s, and only in the user's own session.
- **SQLite databases**: a journal (`-wal`, `-journal`) that no longer matches its database is discarded, so the
  database is never corrupted.
- **Application versions**: recorded at backup time, compared with the new computer at restore time (an older or
  missing application is reported) and with the latest version published on the vendor's official site. WinBackup
  never installs or updates any application.

### Desktop, Wi-Fi, printers, pinned items, network drives

| Item | Backup | Restore |
|---|---|---|
| Wallpaper | Displayed image (including Windows Spotlight and slideshows), fit, color | Applied to all screens, result verified |
| Desktop icons | Positions, size, arrangement, grid alignment | Same positions if the screen is identical, otherwise snapped to the grid without overlap |
| Resolution | Primary screen | Applied if the screen supports it |
| Wi-Fi | Profiles, **password in clear text in the backup** (confirmation required) | Re-imported for the user |
| Printers | Shared and IP (WSD printers are converted to IP); manufacturer driver copied | Shared printers reconnected; IP printers recreated with their driver (signed catalog required, **administrator rights**). Default printer restored. USB printers install when plugged in |
| Pinned items | Taskbar (with order) and Windows 11 Start menu | Put back if they launch an installed program |
| Network drives | Letters and paths | Reconnected after verification |
| Programs | List of installed programs | Provided for reference (nothing is installed) |

Printers already on the computer are left untouched; those that could not be reinstalled are listed in the report.

## Backup location and content

Default: `C:\Sauv_WinBackup\<computer>`. With a network share set (**Réglages** / Settings tab):
`<share>\Sauv_WinBackup\<computer>` if it answers within 2 s, otherwise the local folder.

The path contains no date: the backup of a given computer stays in the same place and the incremental copy only copies
what changed. On restore, WinBackup looks for backups in the `Sauv…\<computer>` folders of the usual locations, this
computer's first.

```
<computer>\
  backup.json                      backup description (the only file read to restore)
  backup_report.txt                report of the last backup
  restore_report_<computer>.txt    restore report, on computer <computer>
  Desktop\ Documents\ …            one folder per source
  Public\Desktop\ …                public folders
  Profiles\<app>\                  browser and mail profiles
  _DesktopSettings\                wallpaper, icons, resolution
  _WiFi\                           Wi-Fi profiles (clear-text passwords: protect this folder)
  _Printers\                       printers and drivers
  _Taskbar\                        pinned items
  _NetworkDrives\                  network drives
  _Programs\                       list of installed programs
```

<details>
<summary><code>backup.json</code> format</summary>

PascalCase keys, local dates `YYYY-MM-DDTHH:MM:SS`:

```json
{
  "FormatVersion": 1,
  "Date": "2026-11-30T10:00:00",
  "Machine": "PC-COMPTA",
  "User": "jdupont",
  "Incomplete": false,
  "Folders": [
    { "Name": "Documents", "SourcePath": "C:\\Users\\jdupont\\Documents", "RestorePath": "C:\\Users\\jdupont\\Documents", "Kind": "System" },
    { "Name": "Données", "SourcePath": "D:\\Données", "RestorePath": "D:\\Données", "Kind": "Custom" }
  ],
  "Apps": { "Chrome": "131.0.6778.86", "Firefox": "133.0" }
}
```

- `Kind`: `System` (restored into the matching folder on the computer, OneDrive included), `Public` (public folder) or
  `Custom` (added folder, restored to its original location, user profile path adjusted).
- `Incomplete`: backup interrupted, with files not copied or differences found during verification.
- `Apps`: versions of the applications whose profile is backed up.
- `FormatVersion`: a backup in a newer format than the exe knows is not restored.

</details>

## Settings

Settings are saved in `winbackup.json`, **next to the exe**: they travel with WinBackup on a USB stick. The file does not
exist at first (default values); it is written by the **Enregistrer les réglages** (Save settings) button and when the
theme changes. It only holds settings: checked items are never remembered.

```json
{
  "ParallelSources": 0,
  "CopyThreads": 0,
  "MaxRetryAttempts": 1,
  "RetryDelaySeconds": 1,
  "VerifyAfterCopy": true,
  "VerifyContent": false,
  "DefaultNetworkPath": "",
  "DefaultLocalPath": "C:\\Sauv_WinBackup",
  "DefaultTheme": "Dark"
}
```

| Key | Purpose | In the interface |
|---|---|---|
| `ParallelSources` | Folders copied at the same time; `0` = automatic | Yes |
| `CopyThreads` | Copy threads; `0` = automatic | Yes |
| `MaxRetryAttempts` | Retries for a file whose copy fails | Yes |
| `RetryDelaySeconds` | Wait between two attempts (1 s minimum) | File only |
| `VerifyAfterCopy` | Source ↔ destination comparison after copying (size and date) | Yes |
| `VerifyContent` | Deep verification: re-reads the content of every file (much slower) | Yes |
| `DefaultNetworkPath` | Preferred network share (`\\nas\share`); empty = no NAS | Yes |
| `DefaultLocalPath` | Local folder, used without a NAS or when the NAS does not answer | Yes |
| `DefaultTheme` | `Dark` or `Light` | Theme button |

A missing key takes its default value (`{ "CopyThreads": 8 }` is enough); an unknown key is ignored. An unreadable file
is not silently overwritten: WinBackup starts with default values, reports it and keeps a copy
(`winbackup.json.invalide`).

## Reliability and security

- **Verification after copy** (source ↔ destination); the report opens automatically if there is a problem. An
  interrupted backup or one with differences is marked "incomplete".
- **Deep verification** (off by default): re-reads and compares the content of every file to detect a damaged copy
  (unstable NAS).
- **Atomic writes**: `backup.json`, reports and settings are written alongside and then renamed; a network or power
  failure leaves the previous version intact.
- **Progress**: volume measured while copying; progress bar, remaining time and a warning when the destination is
  running out of space.
- **Backup checked before restore**: paths validated (no `..`, no system or startup folder), registry keys limited to
  what is expected, pinned shortcuts checked, drivers must have a valid signed catalog, network drives verified. The
  restored files themselves are not scanned: only restore backups you trust.
- **Administrator rights**: Explorer is never restarted with elevated rights.
- System commands are called by their full path and stopped after a timeout.
- Internal error: `crash.txt` is written next to the exe (or in `%LOCALAPPDATA%\WinBackup`) instead of an unexplained
  exit.

## Known limitations

Specific to Windows and browsers:

- **Chromium passwords and cookies** (Chrome, Edge, Brave…): encrypted with the Windows account, unreadable on another
  computer. Export them first (`chrome://password-manager`) or turn on browser sync.
- **Chromium bookmarks**: recent versions encrypt them with the computer's key. WinBackup carries over the clear-text
  copy as long as the browser keeps one, otherwise it reports it (export to HTML or sync beforehand).
- **Chromium protected settings**: on another computer, the browser may reset some settings and forget extensions. Sync
  reinstalls them.
- **Applications left open**: their locked files (cookies, sessions) are reported as not copied.

## Development

Written in Rust, [egui](https://github.com/emilk/egui) interface, native Win32 calls.

Prerequisites: [Rust](https://rustup.rs) and Visual Studio Build Tools (C++ workload).

```
cargo test
cargo build --release      # → target\release\winbackup.exe
```

`cargo test` notably runs more than 40 backup-then-restore checks on fake data (accented names, paths > 260 characters,
read-only files; Chrome, Firefox, Thunderbird, Outlook). Tests are not included in the executable.

CI (GitHub Actions) checks formatting (`cargo fmt --check`), `cargo clippy -- -D warnings` and the tests on every push
and pull request.

The logo is generated by [`assets/make_logo.py`](assets/make_logo.py) (Pillow).

## Versioning

WinBackup follows [semantic versioning](https://semver.org/):

- **4.x** is the stable line. **4.y.z** releases keep the same backup format: a backup made with 4.y restores with any
  later 4.y.
- **4.y.0** brings new features, **4.y.z** brings fixes.
- An incompatible change (backup format, settings) would move to 5.0.0.

Release notes for each version are on the [Releases](https://github.com/aubierr/Winbackup-Rust/releases) page.

Publishing a release: update `version` in `Cargo.toml`, then push the matching tag (`git tag v4.0.0`,
`git push origin v4.0.0`). CI creates the release with the `winbackup_<version>.exe` executable, signed when signing is
configured.

<a id="signature-du-code-code-signing-policy"></a>

## Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by
[SignPath Foundation](https://signpath.org).

- **What is signed**: only `winbackup.exe`, built by this repository's GitHub Actions CI from the version tag. No binary
  built elsewhere is submitted for signing.
- **Roles**: author, reviewer and signing approver: [aubierr](https://github.com/aubierr). Every release signature is
  approved manually.
- **Privacy**: WinBackup sends no personal data and no telemetry. It only connects to what the user chooses (backup
  folder, NAS) and to vendors' official sites (Mozilla, Google, Microsoft, GitHub for Brave, Vivaldi, Opera), read-only,
  to check the latest browser versions.

<details>
<summary>Signing configuration in CI</summary>

Secret `SIGNPATH_API_TOKEN` and variables `SIGNPATH_ORGANIZATION_ID`, `SIGNPATH_PROJECT_SLUG`,
`SIGNPATH_SIGNING_POLICY_SLUG` (provided by SignPath once the project is accepted). Without them, CI publishes the
unsigned exe. A `.pfx` certificate can be used instead (secrets `SIGN_CERT_PFX` in base64 and `SIGN_CERT_PASSWORD`).

</details>

## License

[MIT](LICENSE) © Kévin A
