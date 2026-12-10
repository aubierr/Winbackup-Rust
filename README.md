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
  · a single ~5 MB <code>.exe</code> file, nothing to install
</p>

---

<p align="center">
  <img src="assets/screenshots/sauvegarde.png" width="820" alt="Backup tab: folders, browsers and system items to back up">
</p>

> The interface is in French. Button labels are given in French, followed by their meaning.

## How it works

1. **On the old computer**, signed in as the user: run `winbackup.exe` (from a USB stick or a network share), open the
   **Sauvegarde** (Backup) tab, check the selection, click **Sauvegarder** (Back up).
2. **On the new computer**, signed in as the same user: run the exe, open the **Restauration** (Restore) tab. The
   computer's backup is found automatically (otherwise pick it from the list); click **Restaurer** (Restore).
3. **Read the report**: it lists what is left to do by hand (an application to update, a printer not reinstalled…).

The backup goes to `C:\Sauv_WinBackup\<computer>`, or to the network share set in the **Réglages** (Settings) tab
(`<share>\Sauv_WinBackup\<computer>`). Everything is checked by default, except Wi-Fi and network drives. Nothing starts
without clicking the button, and no selection is remembered between runs.

Tip: `winbackup.exe --onglet restauration` opens the Restore tab directly (handy as a shortcut on the new computer);
`--onglet reglages` opens Settings.

No graphical interface (missing or broken graphics driver, the window does not open): `winbackup.exe --sauvegarder`
backs up the computer in a console window, with the same defaults, to the usual destination or to the one given after
the option (`winbackup.exe --sauvegarder E:\Backup`). Confirmations (folder already filled, browser passwords, Wi-Fi)
are asked there. When the interface cannot open, WinBackup also offers it on its own.

To investigate copy problems: Settings > **Journal détaillé**, or the `--journal-detaille` option (can be combined with
`--sauvegarder`). Every file processed, exclusion, attempt and error (with its Windows error code) is written to
`winbackup_detail_….log`, next to `winbackup.exe` (or else in `%LOCALAPPDATA%\WinBackup\Journaux`), and copied next
to the report.

Requirements: 64-bit Windows 10 or 11. Administrator rights are only needed to reinstall IP printers.

## Screenshots

| Restore (Restauration) | Settings (Réglages) |
|---|---|
| <img src="assets/screenshots/restauration.png" alt="Restore tab: backup found, application versions compared with the old computer"> | <img src="assets/screenshots/reglages.png" alt="Settings tab: performance and default destination"> |
| The computer's backup is found automatically; application versions are compared with the old computer. | Network share, local folder and verification, saved next to the exe. |

## What is carried over

| Item | Result on the new computer |
|---|---|
| **Folders**: Desktop, Documents, Pictures, Music, Videos, Downloads, Favorites, public folders, added folders | Put back in the new computer's folders, even when redirected to OneDrive or when the user name changed |
| **Chrome, Edge, Brave, Vivaldi, Opera** | Bookmarks, history, extensions, tabs and settings (caches left out) |
| **Firefox, Thunderbird** | Full profiles, passwords included; the right profile opens by default |
| **Outlook** | Signatures and settings; the account reconfigures itself on first start (`.pst` files are in Documents) |
| **Desktop** | Wallpaper, icon positions, resolution |
| **Pinned items** | Taskbar (in order) and Windows 11 Start menu, when the program is installed |
| **Printers** | Shared printers reconnected, IP printers recreated with their driver, default printer |
| **Wi-Fi** *(opt-in)* | Networks and passwords re-imported |
| **Network drives** *(opt-in)* | Drive letters reconnected |
| **Programs** | List of the old computer's programs, for reference: nothing is installed |

**Not carried over**: passwords and cookies of Chrome, Edge, Brave, Vivaldi and Opera. They are encrypted with the old
computer's Windows account. Before backing up, WinBackup offers a link to each browser's export page; otherwise, turn
on the browser's sync.

## What the application does

### When backing up (old computer)

- Browsers and Outlook are **closed** cleanly before copying (forced only after 6 s).
- Only files **changed** since the last backup are copied again: a replacement spread over several days stays in a
  single folder.
- Files **deleted from the computer** since the previous backup are removed from the backup (mirror), but only when the
  same Windows installation and the same user made it.
- Every copy is **verified**, and a report (`backup_report.txt`) is written in the backup.
- Application versions are recorded and compared with the vendor's latest release; an update link is offered for
  outdated ones.

### When restoring (new computer)

- **Nothing is deleted** on the new computer. A file changed on this computer after the backup is kept; replaced
  configuration files are kept alongside (`.avant_winbackup`).
- Applications are closed before copying, then Explorer restarts if pinned items are restored (the taskbar flickers for
  a few seconds).
- Versions are compared with the old computer: a missing or older application is reported, with a link to install or
  update it.
- A report (`restore_report_<computer>.txt`) lists anything that could not be done.

### Safeguards

- **Backup started by mistake on the new computer**: WinBackup recognizes that the folder was backed up by another
  Windows installation, even when both computers have the same name. The backup is blocked and a **Restaurer plutôt**
  (Restore instead) button is offered. Backing up anyway requires ticking a confirmation, and then nothing is deleted.
- **Backing up into another computer's or user's folder**: a confirmation must be ticked.
- **Restoring a backup from another computer and another user**: a confirmation must be ticked.
- **Computer or user renamed** (POSTE3/p3 becomes POSTE5/p5): **Renommer…** (Rename) button in the Restore tab. The
  backup is then found automatically on the new computer.
- An interrupted copy never leaves a half-written file: the previous version stays in place.

## Limitations

- **Chromium passwords and cookies**: not transferable (see above).
- **Recent Chromium bookmarks**: sometimes encrypted for the computer; WinBackup reports it (HTML export or sync needed
  beforehand).
- **Chromium protected settings**: on another computer, the browser may reset some settings and extensions; sync brings
  them back.
- **Application left open**: its locked files are reported as not copied.
- **OneDrive online-only files**: not copied (they are already in the cloud).
- Restored files are not scanned: only restore backups you trust.

## Settings

Settings live in `winbackup.json`, **next to the exe** (they travel with the USB stick): network share, local folder,
verification after copy, parallel copies, theme. They are changed in the **Réglages** (Settings) tab.

## Privacy

WinBackup sends no data and no telemetry. It only connects to the chosen backup folder and, read-only, to vendors'
official sites to check the latest browser versions. The **Rechercher une mise à jour** (Check for updates) button in
the **À propos** (About) window checks the latest WinBackup release on GitHub and offers a download link: WinBackup
never updates itself.

## Code signing

`winbackup.exe` is signed with the author's **self-signed certificate**. It is not issued by a certificate authority:
SmartScreen and antivirus software do not trust it by default. It does prove that the exe was built by this repository's
CI and has not been modified.

- **Check it**: right-click the exe > Properties > Digital Signatures. The certificate thumbprint is in the release
  notes, and the public certificate is attached to each release (`winbackup.cer`).
- **In a company** (EDR, AppLocker): import `winbackup.cer` into the **Trusted Publishers** and **Trusted Root
  Certification Authorities** stores (GPO or Intune), or allow the publisher in the EDR.

## Development

Written in Rust, [egui](https://github.com/emilk/egui) interface. Requirements: [Rust](https://rustup.rs) and Visual
Studio Build Tools (C++).

```
cargo test
cargo build --release      # → target\release\winbackup.exe
```

Tests run real backups and restores on fake data. To publish a release: update `version` in `Cargo.toml`, then push the
tag (`git tag v4.3.0`, `git push origin v4.3.0`). CI creates the release and signs the exe when the `SIGN_CERT_PFX` and
`SIGN_CERT_PASSWORD` secrets are set (certificate created with
[`scripts/new-signing-cert.ps1`](scripts/new-signing-cert.ps1)).

4.x releases keep the same backup format: a backup made with 4.y restores with any later 4.y.

## License

[MIT](LICENSE) © Kévin A
