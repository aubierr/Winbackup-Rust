# WinBackup 3.5 (Rust)

Réécriture en Rust de WinBackup : sauvegarde / restauration rapide d'un poste Windows avant son remplacement
(dossiers utilisateur, navigateurs, messagerie, bureau, lecteurs réseau, imprimantes, programmes).

**Télécharger** : [`winbackup_<version>.exe`, dernière version](https://github.com/aubierr/Winbackup-Rust/releases/latest)
(un seul fichier, rien à installer).

| | WinBackup 2.12 (.NET/WPF) | WinBackup 3.x (Rust) |
|---|---|---|
| Livraison | exe 77 Mo + 5 DLL | **1 seul exe ≈ 5 Mo**, aucun runtime à installer |
| Copie | processus `robocopy` + lecture de sa sortie | **moteur natif** (threads + `CopyFileExW`), pas de processus externe |
| Détection HDD/SSD | WMI (lent, lourd) | IOCTL direct (instantané, sans droits admin) |

Mesuré sur ce PC (SSD, 20 cœurs) : **133 000 fichiers / 4,7 Go sauvegardés en 20 s**, vérification complète en 0,5 s,
seconde sauvegarde (incrémentale) en 1,7 s, analyse des tailles en 1,3 s.

## Nouveautés de la 3.5 (interface)

- **Fenêtre à la taille du contenu** : plus de plein écran ; la taille du texte est choisie à l'ouverture pour que tout
  tienne sans défilement (de 1024 × 768 à 2560 × 1440), puis ne change plus. Fenêtre agrandie : contenu centré.
- **Actions dans la ligne du titre** (Sauvegarder, Analyser, Restaurer, état, rapport) ; **journal** sur toute la largeur,
  affiché à la demande (bouton Journal ou `Ctrl+J`, ouvert automatiquement en cas d'erreur).
- **Analyse dans une fenêtre** : volume, nombre de fichiers, espace libre sur la destination, détail par dossier.
- **Fenêtres de l'application** pour À propos et les confirmations (mots de passe des navigateurs, Wi-Fi, restauration)
  au lieu des boîtes de message Windows.
- **Progression** dès le début de la copie ; carte Fiabilité sous Dossiers ; version dans la barre de titre, dans les
  propriétés de l'exe et dans son nom à la publication (`winbackup_3.5.0.exe`).

## Nouveautés de la 3.4 (sécurité et fiabilité)

Détail et changements de comportement : [notes de version 3.4.0](https://github.com/aubierr/Winbackup-Rust/releases/tag/v3.4.0).

- **Sauvegarde non digne de confiance** : à la restauration, les chemins lus dans `backup_mappings.json` sont contrôlés
  (pas de `..`, ni dossier système, ni menu Démarrer / Démarrage), le `Taskband.reg` n'est importé que s'il ne touche que
  sa clé, les paquets de pilotes doivent avoir un catalogue signé valide, les lecteurs réseau sont vérifiés.
- **Rien n'est écrasé sans raison** : un fichier modifié sur ce poste depuis la sauvegarde est conservé ; `profiles.ini`,
  `installs.ini`, `Local State` et les favoris chiffrés remplacés sont gardés à côté (`.avant_winbackup`).
- **Wi-Fi** : mots de passe en clair, donc confirmation dans l'interface et `--wifi` explicite en console.
- **Droits administrateur** : l'explorateur n'est plus relancé par WinBackup élevé (le bureau aurait hérité des droits).
- Sauvegarde interrompue marquée « incomplète » ; noms des dossiers stables d'une sauvegarde à l'autre ; commandes
  externes arrêtées au bout d'un délai et appelées par leur chemin complet ; applications fermées dans la seule session
  de l'utilisateur ; signature des installateurs vérifiée sur l'éditeur exact.

## Nouveautés de la 3.2

- **Icônes du bureau** : taille (petite, moyenne, grande) et options d'organisation reprises ; les icônes absentes de la
  sauvegarde vont à la fin au lieu de décaler les autres.
- **Fond d'écran** : images sans extension reprises, ajustement et couleur unie restaurés, « Windows à la une » et diaporama
  désactivés ; résultat vérifié (un refus de Windows est signalé).
- **Favoris Chromium** : ceux chiffrés par l'ancien poste ne remplacent plus la version en clair.
- **Versions des applications** : mise à jour par `winget` sur les deux postes et état affiché dans l'interface.
- **Options** : réglages séparés pour la sauvegarde et la restauration, nouvelles valeurs par défaut.

## Utilisation

Sans argument : interface graphique (Sauvegarde / Restauration / Réglages, thème clair/sombre `Ctrl+T`,
`Ctrl+A` analyser · `Ctrl+S` sauvegarder · `Ctrl+R` restaurer · `Ctrl+X` annuler).

Valeurs par défaut de l'interface : tout est activé, sauf le Wi-Fi et les lecteurs réseau, activés seulement s'il y en a
(sur le poste pour la sauvegarde, dans la sauvegarde choisie pour la restauration). Les navigateurs et messageries à
sauvegarder sont à cocher. Aucun choix n'est mémorisé d'un lancement à l'autre. En console, la résolution, les lecteurs
réseau, les épinglés et le Wi-Fi (sauvegarde) restent à demander (`--resolution`, `--network-drives`, `--taskbar`, `--wifi`).
Une option inconnue arrête la commande au lieu d'être ignorée.

Mode console (scripts, poste sans OpenGL) :

```
winbackup list
winbackup analyze [--add DOSSIER]...
winbackup backup  [--dest DOSSIER] [--add DOSSIER]... [--profiles chrome,edge,firefox|all] [--no-system] [--no-verify]
                  [--no-close] [--network-drives] [--resolution] [--wifi] [--no-printers] [--taskbar] [--no-update]
winbackup restore [--from DOSSIER] [--no-profiles] [--no-verify] [--no-close] [--network-drives] [--resolution]
                  [--no-wifi] [--no-printers] [--taskbar] [--no-update]
```

Destination par défaut : `\\192.168.0.210\Public\Sauv_WinBackup\<poste>` si le NAS répond, sinon `C:\Sauv_WinBackup\<poste>`
(modifiable dans `winbackup.json`, créé à côté de l'exe). **Pas de date dans le chemin** : un remplacement de poste étalé sur
plusieurs jours reste dans un seul dossier et la copie incrémentale ne recopie que ce qui a changé. La restauration retrouve
aussi les sauvegardes des versions précédentes : tout dossier `Sauv…\<poste>` (par exemple `Sauv_<date>\<poste>`).

## Ce qui est conservé de la version C#

- Même format de sauvegarde (`backup_mappings.json`, `backup_manifest.json`, `Profiles\`, `Public\`, `_DesktopSettings\`,
  `network_drives.json`, `programs.txt`, `printers.txt`) : **les anciennes sauvegardes se restaurent**.
- Exclusions : fichiers cachés/système, `desktop.ini`, `thumbs.db`, `*.tmp`, `*.cache` ; pour les profils, caches
  navigateurs, `.ost` Outlook, fichiers de verrou. Jonctions ignorées. Chemins longs (> 260) gérés.
- Jamais de suppression à la restauration (un fichier plus récent sur ce poste est conservé, un fichier de configuration
  remplacé est gardé en `.avant_winbackup`) ; un dossier en échec n'arrête pas les autres ; noms uniques dans la sauvegarde ;
  restauration dans les dossiers actuels (OneDrive, changement de nom d'utilisateur) ; `profiles.ini` Firefox/Thunderbird adapté.
- Vérification après copie (source ↔ destination, tolérance 2 s sur les dates), rapport `backup_report.txt` ouvert
  automatiquement en cas de problème.
- Parallélisme adapté au matériel : 1 dossier à la fois sur lien 100 Mb/s, 2 sur HDD/NAS/petit CPU, 3 sur SSD ≥ 4 cœurs ;
  threads plafonnés à 4 par cœur.

## Bureau, Wi-Fi, imprimantes, épinglés

| Élément | Sauvegarde | Restauration |
|---|---|---|
| Fond d'écran (`_DesktopSettings\`) | Image affichée (copie conservée par Windows si l'original manque), ajustement, couleur | Copié en local puis appliqué à tous les écrans. « Windows à la une » est repris comme image fixe |
| Icônes du bureau (`_DesktopSettings\`) | Positions, taille, organisation automatique, alignement sur la grille | Mêmes positions si l'écran et la grille sont identiques, sinon calées sur la grille sans chevauchement. Icônes inconnues placées après les autres |
| Résolution (`_DesktopSettings\`) | Écran principal | Appliquée si l'écran la prend en charge |
| Wi-Fi (`_WiFi\`) | Profils exportés par `netsh`, **mot de passe en clair dans la sauvegarde** (dossier à protéger) : confirmation demandée dans l'interface, `--wifi` en console | Réimportés pour l'utilisateur courant |
| Imprimantes (`_Printers\`) | Imprimantes partagées (`\serveur\nom`) et IP ; les imprimantes WSD dont l'IPv4 est connue sont converties en IP (port 9100). Le paquet de pilote du fabricant est copié depuis le magasin de pilotes de Windows | Partagées : reconnectées (pilote fourni par le serveur). IP : pilote réinstallé (`pnputil`), port et imprimante recréés, **droits administrateur requis**. Imprimante par défaut reprise. USB : Windows les réinstalle au branchement |
| Épinglés (`_Taskbar\`, activés par défaut dans l'interface, `--taskbar` en console) | Raccourcis épinglés de la barre des tâches, ordre (registre `Taskband`), menu Démarrer de Windows 11 (`start2.bin`) | Remis en place, explorateur redémarré (WinBackup lancé en administrateur : pris en compte à la prochaine ouverture de session) |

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

Versions des applications (option « Mettre à jour les applications », activée) :
- Sauvegarde : navigateurs et Thunderbird mis à jour par `winget`, versions notées (`app_versions.json`).
- Dernière version connue par le site de l'éditeur (Mozilla, Google, Microsoft, GitHub de Brave, Vivaldi, Opera), winget
  sinon. Si winget est absent, échoue ou reste en retard, Firefox, Thunderbird, Chrome, Edge et Brave sont installés
  depuis le site de l'éditeur (`curl.exe` de Windows), après vérification de la signature Authenticode de l'éditeur.
- Restauration : une application plus ancienne que sur l'ancien poste est amenée à la même version si winget (ou Mozilla)
  la propose, sinon à la dernière disponible. Jamais de retour en arrière ni d'installation d'une application absente.
- Outlook : écart signalé seulement (mise à jour par Office). Application ouverte : non mise à jour, signalée.
- L'interface affiche l'état : à jour ou non (Sauvegarde), ancien poste / ce poste (Restauration). Les écarts importants
  figurent dans le rapport.
- winget peut demander les droits administrateur, est parfois en retard (Edge, Brave), et l'option accepte les licences des
  logiciels mis à jour.

Limites connues (propres à Windows et aux navigateurs, pas à WinBackup) :
- Mots de passe et cookies Chromium : chiffrés avec le compte Windows, illisibles sur un autre poste. Exportez-les avant
  (`chrome://password-manager`), ou activez la synchronisation du navigateur.
- Favoris Chromium : les versions récentes les chiffrent avec la clé du poste. WinBackup reprend la version en clair tant
  que le navigateur en garde une ; sinon il le signale (export HTML ou synchronisation à faire avant).
- Sur un autre poste, un navigateur Chromium peut réinitialiser des réglages protégés et oublier les extensions, y compris
  celles du store (signature des préférences liée au poste). La synchronisation les réinstalle.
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
(`git tag v3.5.0`, `git push origin v3.5.0`) : la release GitHub est créée avec l'exe `winbackup_<version>.exe`, signé si la signature est
configurée (voir ci-dessous).

## Signature du code (code signing policy)

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by
[SignPath Foundation](https://signpath.org).

- **Ce qui est signé** : uniquement `winbackup.exe`, compilé par la CI GitHub Actions de ce dépôt à partir du tag de
  version. Aucun binaire construit ailleurs n'est envoyé à la signature.
- **Rôles** : auteur, relecteur et approbateur des signatures :
  [aubierr](https://github.com/aubierr). Chaque signature d'une release est approuvée manuellement.
- **Confidentialité** : WinBackup n'envoie aucune donnée personnelle ni télémétrie. Il ne se connecte qu'à ce que
  l'utilisateur choisit (dossier de sauvegarde, NAS) et, si l'option « Mettre à jour les applications » est active, aux
  sites des éditeurs (Mozilla, Google, Microsoft, GitHub pour Brave, Vivaldi, Opera) et à `winget` pour connaître et
  installer la dernière version des navigateurs.

Mise en place dans la CI : secret `SIGNPATH_API_TOKEN` et variables `SIGNPATH_ORGANIZATION_ID`,
`SIGNPATH_PROJECT_SLUG`, `SIGNPATH_SIGNING_POLICY_SLUG` (fournis par SignPath une fois le projet accepté). Sans
eux, la CI publie l'exe non signé. Un certificat `.pfx` reste possible à la place (secrets `SIGN_CERT_PFX` en base64 et
`SIGN_CERT_PASSWORD`).

## Licence

[MIT](LICENSE).
