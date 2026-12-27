<p align="center">
  <img src="assets/logo.png" width="128" height="128" alt="WinBackup logo">
</p>

<h1 align="center">WinBackup</h1>

<p align="center"><strong>English</strong> · <a href="README.fr.md">Français</a></p>

<p align="center">
  <strong>Back up a Windows PC and restore it on its replacement.</strong><br>
  Back up the old computer, restore on the new one: the user gets back their files,
  browsers, mail and desktop.
</p>

<p align="center">
  <a href="https://github.com/aubierr/Winbackup-Rust/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/aubierr/Winbackup-Rust?label=version"></a>
  <a href="https://github.com/aubierr/Winbackup-Rust/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/aubierr/Winbackup-Rust/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="MIT License" src="https://img.shields.io/badge/license-MIT-blue"></a>
  <img alt="Windows 10 and 11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4">
</p>

<p align="center">
  <a href="https://github.com/aubierr/Winbackup-Rust/releases/latest"><strong>⬇ Download WinBackup</strong></a>
  · a single ~6 MB <code>.exe</code> file, nothing to install
</p>

---

<p align="center">
  <img src="assets/screenshots/sauvegarde.png" width="820" alt="Backup tab: folders, browsers and system items to back up">
</p>

> The interface is in French. Button labels are given in French, followed by their meaning.

## How it works

1. **Old computer**, signed in as the user: run `winbackup.exe`, open the **Sauvegarde** (Backup) tab, click
   **Sauvegarder** (Back up).
2. **New computer**, same user: run the exe, open the **Restauration** (Restore) tab. The backup is found
   automatically; click **Restaurer** (Restore).
3. **Read the report**: it lists what is left to do by hand.

The backup goes to `C:\Sauv_WinBackup\<computer>`, or to the network share set in **Réglages** (Settings). Everything
found on the computer is checked by default, except Edge; a confirmation is asked before saving Wi-Fi passwords, which are
stored in clear text.

64-bit Windows 10 or 11. Administrator rights are only needed for IP printers.

| Restore (Restauration) | Settings (Réglages) |
|---|---|
| <img src="assets/screenshots/restauration.png" alt="Restore tab: backup found, application versions compared"> | <img src="assets/screenshots/reglages.png" alt="Settings tab: performance, default destination, detailed log"> |

## What's new in 4.x

- **4.5** — **Reliability**: an existing backup no longer loses files when a folder has moved or a copy fails; when
  restoring, a different file is kept alongside; the report lists everything that was not copied or verified. Opera GX,
  Beta browser channels, several OneDrive accounts, `--sans-question` option. Backing up many small files is slower, in
  exchange for these guarantees.
- **4.4** — **Detailed log** to investigate copy problems: every file, exclusion and error (with its Windows error
  code). In 4.4.1: one line per copied file, a separate summary for the verification, − and + buttons in Settings.
  In 4.4.2: updated libraries. In 4.4.3: an unreadable folder is reported instead of being skipped, safe resume after
  an interruption, another user's files are never removed, confirmation before closing during an operation.
- **4.3** — **Backup without a graphical interface** (`--sauvegarder`) when the window does not open.
- **4.2** — Confirmation before writing into a folder that is already filled; **Check for updates** button.
- **4.1** — Signed exe; a backup started by mistake on the new computer is blocked; **Renommer…** (Rename) button for
  a renamed computer or user.

Details are in the [release notes](https://github.com/aubierr/Winbackup-Rust/releases).

## What is carried over

| Item | On the new computer |
|---|---|
| **Folders** (Desktop, Documents, Pictures…, public and added folders) | Put back in place, even when redirected to OneDrive or when the user name changed |
| **Chrome, Edge, Brave, Vivaldi, Opera** (and Opera GX, Beta, Dev, Canary channels) | Bookmarks, history, extensions, tabs, settings |
| **Firefox, Thunderbird** | Full profiles, passwords included |
| **Outlook** | Signatures and settings (`.pst` files are in Documents) |
| **Desktop** | Wallpaper, icon positions, resolution |
| **Pinned items** | Taskbar and Windows 11 Start menu |
| **Printers** | Shared ones reconnected, IP ones recreated with their driver, default printer |
| **Wi-Fi, network drives** | Networks and passwords, drive letters |
| **Programs** | List for reference: nothing is installed; versions are compared, with an update link |

**Not carried over**: passwords and cookies of Chrome, Edge, Brave, Vivaldi and Opera (encrypted with the old
computer's Windows account). WinBackup offers a link to each browser's export page; otherwise, turn on sync.

## Guarantees

- **Nothing is deleted when restoring**: in folders, a newer file on the new computer is kept, and a different older
  one is kept alongside (`.avant_winbackup`), like replaced configuration files. Browser profiles do replace those of the
  new computer (its bookmarks are kept alongside).
- **Every copy is verified**: presence, size and date of each file. Contents are only read back if that option is turned
  on in **Réglages** (Settings). An interrupted copy never leaves a half-written file under its real name.
- **Nothing is skipped silently**: the report counts excluded files (system, `.tmp`, `.cache`) and names links and
  junctions that were not followed. Files hidden by the user are backed up.
- **Incremental backup**: only changed files are copied again, so a replacement spread over several days stays in one
  folder.
- **Mistakes are blocked**: backing up on the new computer, into another computer's folder, or restoring another
  user's backup requires a confirmation.
- Browsers and Outlook are closed cleanly before copying.

Limitations: OneDrive online-only files are not copied, files locked by an application left open are reported,
Chromium protected settings may be reset (sync brings them back). Only restore backups you trust.

## Command-line options

| Option | Effect |
|---|---|
| `--onglet restauration` / `--onglet reglages` | Opens that tab directly (handy as a shortcut on the new computer) |
| `--sauvegarder [destination]` | Backs up in a console window, without the graphical interface, with the default choices |
| `--sans-question` | With `--sauvegarder`: asks nothing (scheduled task). A destination needing confirmation is refused, Wi-Fi is not included |
| `--journal-detaille` | Writes `winbackup_detail_….log` next to the exe (and the report); works with `--sauvegarder` |

Settings live in `winbackup.json`, **next to the exe**: they travel with the USB stick.

## Privacy and signing

WinBackup sends no data and never updates itself. It only contacts vendors' official sites (latest versions) and GitHub
(**Rechercher une mise à jour** / Check for updates button).

`winbackup.exe` is signed with a **self-signed certificate**: SmartScreen and antivirus software do not trust it by
default, but the signature proves the exe comes from this repository's CI. In a company (EDR, AppLocker), import
`winbackup.cer` (attached to each release) into the **Trusted Publishers** and **Trusted Root Certification
Authorities** stores, or allow the publisher in the EDR.

## Development

Rust, [egui](https://github.com/emilk/egui) interface. Requirements: [Rust](https://rustup.rs) and Visual Studio Build
Tools (C++).

```
cargo test
cargo build --release      # → target\release\winbackup.exe
```

To release: update `version` in `Cargo.toml`, then push the tag (`git tag v4.4.2`, `git push origin v4.4.2`). CI
creates the release and signs the exe when the `SIGN_CERT_PFX` and `SIGN_CERT_PASSWORD` secrets are set
([`scripts/new-signing-cert.ps1`](scripts/new-signing-cert.ps1)). All 4.x releases keep the same backup format.

## License

[MIT](LICENSE) © Kévin A
