# WinBackup 3.0 (Rust)

Réécriture en Rust de WinBackup : sauvegarde / restauration rapide d'un poste Windows avant son remplacement
(dossiers utilisateur, navigateurs, messagerie, Office, bureau, lecteurs réseau, imprimantes, programmes).

| | WinBackup 2.12 (.NET/WPF) | WinBackup 3.0 (Rust) |
|---|---|---|
| Livraison | exe 77 Mo + 5 DLL | **1 seul exe ≈ 5 Mo**, aucun runtime à installer |
| Copie | processus `robocopy` + lecture de sa sortie | **moteur natif** (threads + `CopyFileExW`), pas de processus externe |
| Détection HDD/SSD | WMI (lent, lourd) | IOCTL direct (instantané, sans droits admin) |

Mesuré sur ce PC (SSD, 20 cœurs) : **133 000 fichiers / 4,7 Go sauvegardés en 20 s**, vérification complète en 0,5 s,
seconde sauvegarde (incrémentale) en 1,7 s, analyse des tailles en 1,3 s.

## Utilisation

Sans argument : interface graphique (Sauvegarde / Restauration / Réglages, thème clair/sombre `Ctrl+T`,
`Ctrl+A` analyser · `Ctrl+S` sauvegarder · `Ctrl+R` restaurer · `Ctrl+X` annuler).

Mode console (scripts, poste sans OpenGL) :

```
winbackup list
winbackup analyze [--add DOSSIER]...
winbackup backup  [--dest DOSSIER] [--add DOSSIER]... [--profiles chrome,edge,firefox|all] [--no-system] [--no-verify]
winbackup restore --from DOSSIER [--no-profiles] [--no-verify] [--network-drives] [--resolution]
```

Destination par défaut : `\\192.168.0.210\Public\Sauv_<date>\<poste>` si le NAS répond, sinon `C:\Sauv_<date>\<poste>`
(modifiable dans `winbackup.json`, créé à côté de l'exe).

## Ce qui est conservé de la version C#

- Même format de sauvegarde (`backup_mappings.json`, `backup_manifest.json`, `Profiles\`, `Public\`, `_DesktopSettings\`,
  `network_drives.json`, `programs.txt`, `printers.txt`) : **les anciennes sauvegardes se restaurent**.
- Exclusions : fichiers cachés/système, `desktop.ini`, `thumbs.db`, `*.tmp`, `*.cache` ; pour les profils, caches
  navigateurs, `.ost` Outlook, fichiers de verrou. Jonctions ignorées. Chemins longs (> 260) gérés.
- Jamais de suppression à la restauration ; un dossier en échec n'arrête pas les autres ; noms uniques dans la sauvegarde ;
  restauration dans les dossiers actuels (OneDrive, changement de nom d'utilisateur) ; `profiles.ini` Firefox/Thunderbird adapté.
- Vérification après copie (source ↔ destination, tolérance 2 s sur les dates), rapport `backup_report.txt` ouvert
  automatiquement en cas de problème.
- Parallélisme adapté au matériel : 1 dossier à la fois sur lien 100 Mb/s, 2 sur HDD/NAS/petit CPU, 3 sur SSD ≥ 4 cœurs ;
  threads plafonnés à 4 par cœur.

## Compiler

Prérequis : Rust (rustup) + Visual Studio Build Tools (charge de travail C++).

```
cargo test
cargo build --release      # → target\release\winbackup.exe
```
