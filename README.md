# WinBackup 3.1 (Rust)

Réécriture en Rust de WinBackup : sauvegarde / restauration rapide d'un poste Windows avant son remplacement
(dossiers utilisateur, navigateurs, messagerie, bureau, lecteurs réseau, imprimantes, programmes).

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
                  [--no-wifi] [--no-printers] [--taskbar]
winbackup restore --from DOSSIER [--no-profiles] [--no-verify] [--network-drives] [--resolution]
                  [--no-wifi] [--no-printers] [--taskbar]
```

Destination par défaut : `\\192.168.0.210\Public\Sauv_Pharmagest\<poste>` si le NAS répond, sinon `C:\Sauv_Pharmagest\<poste>`
(modifiable dans `winbackup.json`, créé à côté de l'exe). **Pas de date dans le chemin** : un remplacement de poste étalé sur
plusieurs jours reste dans un seul dossier et la copie incrémentale ne recopie que ce qui a changé. La restauration retrouve
aussi les anciennes sauvegardes `Sauv_<date>\<poste>`.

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

## Wi-Fi, imprimantes, épinglés

| Élément | Sauvegarde | Restauration |
|---|---|---|
| Wi-Fi (`_WiFi\`) | Profils exportés par `netsh`, **mot de passe en clair dans la sauvegarde** (dossier à protéger) | Réimportés pour l'utilisateur courant |
| Imprimantes (`_Printers\`) | Imprimantes partagées (`\serveur\nom`) et IP ; les imprimantes WSD dont l'IPv4 est connue sont converties en IP (port 9100). Le paquet de pilote du fabricant est copié depuis le magasin de pilotes de Windows | Partagées : reconnectées (pilote fourni par le serveur). IP : pilote réinstallé (`pnputil`), port et imprimante recréés, **droits administrateur requis**. Imprimante par défaut reprise. USB : Windows les réinstalle au branchement |
| Épinglés (`_Taskbar\`, option désactivée par défaut) | Raccourcis épinglés de la barre des tâches, ordre (registre `Taskband`), menu Démarrer de Windows 11 (`start2.bin`) | Remis en place, explorateur redémarré |

Les imprimantes déjà présentes sur le poste (même nom) ne sont pas touchées. Celles qui n'ont pas pu être réinstallées
sont listées dans le rapport.

## Fiabilité

- Pendant la copie, le volume total est mesuré en parallèle (lecture des seules métadonnées) : barre de progression,
  temps restant et alerte si la destination d'une première sauvegarde n'a pas assez de place.
- Vérification approfondie (Réglages, désactivée par défaut) : relit et compare le contenu de chaque fichier ; détecte une
  copie abîmée (NAS instable) au prix d'une relecture complète.
- `winbackup.json` illisible : réglages par défaut, avertissement dans le journal et copie du fichier fautif
  (`winbackup.json.invalide`) au lieu d'un écrasement silencieux.
- Erreur interne : `crash.txt` écrit à côté de l'exe (ou dans `%LOCALAPPDATA%\WinBackup`) avec un message, au lieu d'une
  fermeture sans explication.

## Profils : ce qui est copié, ce qui est restauré

Mesuré sur de vrais profils (Brave, Edge, Thunderbird) : la compression (zlib) ne gagne que 14 à 23 % car ces
données sont déjà compressées, pour un temps de copie très supérieur : **pas de compression**. Le gain vient
des exclusions : composants téléchargés par le navigateur (Safe Browsing, Widevine, ProvenanceData, dossiers
d'identifiants de composants à la racine…), caches, `.ost`. Edge : 275 Mo → 32 Mo.

| Logiciel | Sauvegarde | Restauration |
|---|---|---|
| Chrome, Edge, Brave, Vivaldi, Opera | Profil complet sans caches ni composants ; extensions utilisateur conservées | `Local State` **fusionné** : liste des profils et préférences restaurées, mais la clé de chiffrement du poste actuel est conservée (celle de l'ancien poste rendrait le navigateur incapable de lire ses données). |
| Firefox, Thunderbird | Profils + `profiles.ini`, `installs.ini` ; journaux SQLite (`-wal`) conservés | `profiles.ini` adapté : sections `[Install…]` retirées, profil réellement utilisé de l'ancienne installation repris par défaut ; reconstruit si absent. Mots de passe (`key4.db` + `logins.json`) portables. |
| Outlook | Signatures, `RoamCache` ; `.ost` exclus (recréés) | Copie. Les `.pst` sont dans Documents. Le profil de messagerie (registre) n'est pas sauvegardé : le compte se reconfigure à l'ouverture. |

Fermeture des applications : demande de fermeture normale d'abord (le navigateur enregistre cookies, session et bases),
arrêt forcé seulement après 6 s.

Limites connues (propres à Windows et aux navigateurs, pas à WinBackup) :
- Mots de passe et cookies Chromium : chiffrés avec le compte Windows, illisibles sur un autre poste. Exportez-les avant
  (`chrome://password-manager`), ou activez la synchronisation du navigateur.
- Sur un autre poste, un navigateur Chromium peut réinitialiser certains réglages protégés ou désactiver des extensions
  installées hors du store (signature des préférences liée au poste).
- Si une application n'a pas pu être fermée, ses fichiers verrouillés en exclusivité (cookies, sessions) sont signalés
  dans le rapport comme non copiés ; les autres fichiers ouverts sont lus en partage.

## Contrôler une installation (sans alourdir le programme)

Les tests ne sont pas dans l'exécutable normal. `cargo test` lance 45 contrôles de sauvegarde puis restauration
sur de fausses données (dossiers avec accents, chemins > 260 caractères, lecture seule ; Chrome, Firefox,
Thunderbird, Outlook). Pour obtenir une version avec la commande `winbackup selftest`, utilisable
sur le poste de test :

```
cargo build --release --features selftest
```

## Compiler

Prérequis : Rust (rustup) + Visual Studio Build Tools (charge de travail C++).

```
cargo test
cargo build --release      # → target\release\winbackup.exe
```

La CI (GitHub Actions) vérifie le formatage (`cargo fmt --check`), `cargo clippy -- -D warnings` et les tests.
Publier une version : passer `version` de `Cargo.toml` à la nouvelle valeur, puis pousser le tag correspondant
(`git tag v3.1.0`, `git push origin v3.1.0`) : la release GitHub est créée avec l'exe. Si les secrets `SIGN_CERT_PFX`
(certificat .pfx en base64) et `SIGN_CERT_PASSWORD` sont définis dans le dépôt, l'exe est signé (moins d'alertes
SmartScreen / antivirus).
