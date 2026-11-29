# WinBackup 3.5

Sauvegarde et restauration rapides d'un poste Windows avant son remplacement : dossiers utilisateur, navigateurs,
messagerie, bureau, lecteurs réseau, imprimantes, Wi-Fi et programmes.

**Télécharger** : [`winbackup_<version>.exe`, dernière version](https://github.com/aubierr/Winbackup-Rust/releases/latest)
(un seul fichier, rien à installer).

## Sommaire

- [Points forts](#points-forts)
- [Utilisation](#utilisation)
- [Ce qui est sauvegardé](#ce-qui-est-sauvegardé)
- [Fiabilité](#fiabilité)
- [Limites connues](#limites-connues)
- [Nouveautés](#nouveautés)
- [Développement](#développement)
- [Signature du code](#signature-du-code-code-signing-policy)
- [Licence](#licence)

## Points forts

- **Un seul exe d'environ 5 Mo**, aucun runtime à installer.
- **Moteur de copie natif** (threads + `CopyFileExW`), sans processus externe.
- **Détection HDD/SSD instantanée** par IOCTL, sans droits administrateur ; parallélisme adapté au matériel
  (1 dossier à la fois sur lien 100 Mb/s, 2 sur HDD/NAS/petit CPU, 3 sur SSD ≥ 4 cœurs ; threads plafonnés à 4 par cœur).
- **Copie incrémentale** : une nouvelle sauvegarde ne recopie que ce qui a changé.

Mesuré sur un PC de test (SSD, 20 cœurs) : **133 000 fichiers / 4,7 Go sauvegardés en 20 s**, vérification complète en
0,5 s, seconde sauvegarde (incrémentale) en 1,7 s, analyse des tailles en 1,3 s.

## Utilisation

### Interface graphique

Lancer `winbackup.exe` sans argument : onglets Sauvegarde / Restauration / Réglages.

| Raccourci | Action |
|---|---|
| `Ctrl+A` | Analyser |
| `Ctrl+S` | Sauvegarder |
| `Ctrl+R` | Restaurer |
| `Ctrl+X` | Annuler |
| `Ctrl+J` | Afficher / masquer le journal |
| `Ctrl+T` | Thème clair / sombre |

Valeurs par défaut : tout est activé, sauf le Wi-Fi et les lecteurs réseau, activés seulement s'il y en a (sur le poste
pour la sauvegarde, dans la sauvegarde choisie pour la restauration). Les navigateurs et messageries à sauvegarder sont
à cocher. Aucun choix n'est mémorisé d'un lancement à l'autre.

### Mode console

Pour les scripts ou un poste sans OpenGL :

```
winbackup list
winbackup analyze [--add DOSSIER]...
winbackup backup  [--dest DOSSIER] [--add DOSSIER]... [--profiles chrome,edge,firefox|all] [--no-system] [--no-verify]
                  [--no-close] [--network-drives] [--resolution] [--wifi] [--no-printers] [--taskbar] [--no-update]
winbackup restore [--from DOSSIER] [--no-profiles] [--no-verify] [--no-close] [--network-drives] [--resolution]
                  [--no-wifi] [--no-printers] [--taskbar] [--no-update]
```

En console, la résolution, les lecteurs réseau, les épinglés et le Wi-Fi (sauvegarde) sont à demander explicitement
(`--resolution`, `--network-drives`, `--taskbar`, `--wifi`). Une option inconnue arrête la commande au lieu d'être ignorée.

### Emplacement de la sauvegarde

Par défaut : `\\192.168.0.210\Public\Sauv_WinBackup\<poste>` si le NAS répond, sinon `C:\Sauv_WinBackup\<poste>`
(modifiable dans `winbackup.json`, créé à côté de l'exe).

**Pas de date dans le chemin** : un remplacement de poste étalé sur plusieurs jours reste dans un seul dossier et la copie
incrémentale ne recopie que ce qui a changé. La restauration retrouve aussi les sauvegardes plus anciennes : tout dossier
`Sauv…\<poste>` (par exemple `Sauv_<date>\<poste>`).

Contenu : `backup_mappings.json`, `backup_manifest.json`, `Profiles\`, `Public\`, `_DesktopSettings\`, `_WiFi\`,
`_Printers\`, `_Taskbar\`, `network_drives.json`, `programs.txt`, `printers.txt`, `app_versions.json`, `backup_report.txt`.

## Ce qui est sauvegardé

### Dossiers utilisateur

- Exclusions : fichiers cachés/système, `desktop.ini`, `thumbs.db`, `*.tmp`, `*.cache`. Jonctions ignorées. Chemins
  longs (> 260 caractères) gérés.
- Restauration dans les dossiers actuels du poste (OneDrive, changement de nom d'utilisateur).
- **Jamais de suppression à la restauration** : un fichier plus récent ou modifié sur ce poste depuis la sauvegarde est
  conservé ; un fichier de configuration remplacé est gardé à côté (`.avant_winbackup`).
- Un dossier en échec n'arrête pas les autres ; noms de dossiers uniques et stables d'une sauvegarde à l'autre.

### Navigateurs et messagerie

Pas de compression : mesurée sur de vrais profils (Brave, Edge, Thunderbird), elle ne gagne que 14 à 23 % (données déjà
compressées) pour un temps de copie très supérieur. Le gain vient des exclusions : caches, composants téléchargés par le
navigateur (Safe Browsing, Widevine, ProvenanceData…), `.ost`, fichiers de verrou. Edge : 275 Mo → 32 Mo.

| Logiciel | Sauvegarde | Restauration |
|---|---|---|
| Chrome, Edge, Brave, Vivaldi, Opera | Profil complet sans caches ni composants ; extensions utilisateur conservées | `Local State` **fusionné** : liste des profils et préférences restaurées, mais la clé de chiffrement du poste actuel est conservée (celle de l'ancien poste rendrait le navigateur incapable de lire ses données). Les favoris chiffrés par l'ancien poste ne remplacent pas la version en clair |
| Firefox, Thunderbird | Profils + `profiles.ini`, `installs.ini` ; journaux SQLite (`-wal`) conservés | `profiles.ini` adapté : sections `[Install…]` retirées, profil réellement utilisé repris par défaut ; reconstruit si absent. Mots de passe (`key4.db` + `logins.json`) portables |
| Outlook | Signatures, `RoamCache` ; `.ost` exclus (recréés) | Copie. Les `.pst` sont dans Documents. Le profil de messagerie (registre) n'est pas sauvegardé : le compte se reconfigure à l'ouverture |

Fermeture des applications : demande de fermeture normale d'abord (le navigateur enregistre cookies, session et bases),
arrêt forcé seulement après 6 s, dans la seule session de l'utilisateur.

#### Versions des applications

Option « Mettre à jour les applications », activée par défaut :

- **Sauvegarde** : navigateurs et Thunderbird mis à jour par `winget`, versions notées dans `app_versions.json`.
- **Dernière version connue** par le site de l'éditeur (Mozilla, Google, Microsoft, GitHub de Brave, Vivaldi, Opera),
  winget sinon. Si winget est absent, échoue ou reste en retard, Firefox, Thunderbird, Chrome, Edge et Brave sont
  installés depuis le site de l'éditeur (`curl.exe` de Windows), après vérification de la signature Authenticode de
  l'éditeur exact.
- **Restauration** : une application plus ancienne que sur l'ancien poste est amenée à la même version si winget (ou
  Mozilla) la propose, sinon à la dernière disponible. Jamais de retour en arrière ni d'installation d'une application absente.
- Outlook : écart signalé seulement (mise à jour par Office). Application ouverte : non mise à jour, signalée.
- L'interface affiche l'état (à jour ou non ; ancien poste / ce poste) ; les écarts importants figurent dans le rapport.
- winget peut demander les droits administrateur, est parfois en retard (Edge, Brave), et l'option accepte les licences
  des logiciels mis à jour.

### Bureau, Wi-Fi, imprimantes, épinglés

| Élément | Sauvegarde | Restauration |
|---|---|---|
| Fond d'écran (`_DesktopSettings\`) | Image affichée (copie conservée par Windows si l'original manque, images sans extension comprises), ajustement, couleur | Copié en local puis appliqué à tous les écrans ; « Windows à la une » et diaporama repris comme image fixe ; résultat vérifié (un refus de Windows est signalé) |
| Icônes du bureau (`_DesktopSettings\`) | Positions, taille, organisation automatique, alignement sur la grille | Mêmes positions si l'écran et la grille sont identiques, sinon calées sur la grille sans chevauchement. Icônes inconnues placées après les autres |
| Résolution (`_DesktopSettings\`) | Écran principal | Appliquée si l'écran la prend en charge |
| Wi-Fi (`_WiFi\`) | Profils exportés par `netsh`, **mot de passe en clair dans la sauvegarde** (dossier à protéger) : confirmation dans l'interface, `--wifi` en console | Réimportés pour l'utilisateur courant |
| Imprimantes (`_Printers\`) | Partagées (`\\serveur\nom`) et IP ; les WSD dont l'IPv4 est connue sont converties en IP (port 9100). Paquet de pilote du fabricant copié depuis le magasin de pilotes | Partagées : reconnectées (pilote fourni par le serveur). IP : pilote réinstallé (`pnputil`, catalogue signé exigé), port et imprimante recréés, **droits administrateur requis**. Imprimante par défaut reprise. USB : réinstallées par Windows au branchement |
| Épinglés (`_Taskbar\`) | Raccourcis épinglés de la barre des tâches, ordre (registre `Taskband`), menu Démarrer de Windows 11 (`start2.bin`) | Remis en place, explorateur redémarré (si WinBackup est lancé en administrateur : pris en compte à la prochaine ouverture de session) |

Les imprimantes déjà présentes sur le poste (même nom) ne sont pas touchées. Celles qui n'ont pas pu être réinstallées
sont listées dans le rapport.

## Fiabilité

- **Vérification après copie** (source ↔ destination, tolérance 2 s sur les dates) ; rapport `backup_report.txt` ouvert
  automatiquement en cas de problème. Sauvegarde interrompue marquée « incomplète ».
- **Vérification approfondie** (Réglages, désactivée par défaut) : relit et compare le contenu de chaque fichier ; détecte
  une copie abîmée (NAS instable) au prix d'une relecture complète.
- **Progression** : pendant la copie, le volume total est mesuré en parallèle (métadonnées seules) : barre de progression,
  temps restant et alerte si la destination d'une première sauvegarde manque de place.
- **Sauvegarde non digne de confiance** : à la restauration, les chemins lus dans `backup_mappings.json` sont contrôlés
  (pas de `..`, ni dossier système, ni menu Démarrer / Démarrage), le `Taskband.reg` n'est importé que s'il ne touche que
  sa clé, les paquets de pilotes doivent avoir un catalogue signé valide, les lecteurs réseau sont vérifiés.
- **Droits administrateur** : l'explorateur n'est jamais relancé par WinBackup élevé (le bureau hériterait des droits).
- Commandes externes arrêtées au bout d'un délai et appelées par leur chemin complet.
- `winbackup.json` illisible : réglages par défaut, avertissement dans le journal et copie du fichier fautif
  (`winbackup.json.invalide`) au lieu d'un écrasement silencieux.
- Erreur interne : `crash.txt` écrit à côté de l'exe (ou dans `%LOCALAPPDATA%\WinBackup`) avec un message, au lieu d'une
  fermeture sans explication.

## Limites connues

Propres à Windows et aux navigateurs, pas à WinBackup :

- **Mots de passe et cookies Chromium** : chiffrés avec le compte Windows, illisibles sur un autre poste. Exportez-les
  avant (`chrome://password-manager`), ou activez la synchronisation du navigateur.
- **Favoris Chromium** : les versions récentes les chiffrent avec la clé du poste. WinBackup reprend la version en clair
  tant que le navigateur en garde une ; sinon il le signale (export HTML ou synchronisation à faire avant).
- **Réglages protégés Chromium** : sur un autre poste, le navigateur peut réinitialiser des réglages et oublier les
  extensions, y compris celles du store (signature des préférences liée au poste). La synchronisation les réinstalle.
- **Applications non fermées** : leurs fichiers verrouillés en exclusivité (cookies, sessions) sont signalés dans le
  rapport comme non copiés ; les autres fichiers ouverts sont lus en partage.

## Nouveautés

### 3.5 — interface

- **Fenêtre à la taille du contenu** : plus de plein écran ; la taille du texte est choisie à l'ouverture pour que tout
  tienne sans défilement (de 1024 × 768 à 2560 × 1440), puis ne change plus. Fenêtre agrandie : contenu centré.
- **Actions dans la ligne du titre** (Sauvegarder, Analyser, Restaurer, état, rapport) ; **journal** sur toute la largeur,
  affiché à la demande (bouton Journal ou `Ctrl+J`, ouvert automatiquement en cas d'erreur).
- **Analyse dans une fenêtre** : volume, nombre de fichiers, espace libre sur la destination, détail par dossier.
- **Fenêtres de l'application** pour À propos et les confirmations (mots de passe des navigateurs, Wi-Fi, restauration)
  au lieu des boîtes de message Windows.
- **Progression** dès le début de la copie ; carte Fiabilité sous Dossiers ; version dans la barre de titre, dans les
  propriétés de l'exe et dans son nom à la publication (`winbackup_3.5.0.exe`).

### 3.4 — sécurité et fiabilité

Détail et changements de comportement : [notes de version 3.4.0](https://github.com/aubierr/Winbackup-Rust/releases/tag/v3.4.0).

- Contrôle des sauvegardes non dignes de confiance à la restauration (chemins, `Taskband.reg`, pilotes, lecteurs réseau).
- Rien n'est écrasé sans raison : fichiers modifiés sur le poste conservés, fichiers de configuration remplacés gardés en
  `.avant_winbackup`.
- Wi-Fi : confirmation dans l'interface et `--wifi` explicite en console.
- L'explorateur n'est plus relancé par WinBackup élevé.
- Sauvegarde interrompue marquée « incomplète » ; noms de dossiers stables ; commandes externes avec délai et chemin
  complet ; applications fermées dans la seule session de l'utilisateur ; signature des installateurs vérifiée sur
  l'éditeur exact.

### 3.2

- Icônes du bureau : taille et options d'organisation reprises ; icônes absentes de la sauvegarde placées à la fin.
- Fond d'écran : images sans extension, ajustement et couleur unie restaurés, « Windows à la une » et diaporama
  désactivés ; résultat vérifié.
- Favoris Chromium : ceux chiffrés par l'ancien poste ne remplacent plus la version en clair.
- Versions des applications : mise à jour par `winget` sur les deux postes et état affiché dans l'interface.
- Options : réglages séparés pour la sauvegarde et la restauration, nouvelles valeurs par défaut.

## Développement

### Compiler

Prérequis : Rust (rustup) + Visual Studio Build Tools (charge de travail C++).

```
cargo test
cargo build --release      # → target\release\winbackup.exe
```

### Tests

Les tests ne sont pas dans l'exécutable normal. `cargo test` lance 45 contrôles de sauvegarde puis restauration sur de
fausses données (dossiers avec accents, chemins > 260 caractères, lecture seule ; Chrome, Firefox, Thunderbird, Outlook).
Pour obtenir une version avec la commande `winbackup selftest`, utilisable sur un poste de test :

```
cargo build --release --features selftest
```

### CI et publication

La CI (GitHub Actions) vérifie le formatage (`cargo fmt --check`), `cargo clippy -- -D warnings` et les tests.

Publier une version : passer `version` de `Cargo.toml` à la nouvelle valeur, puis pousser le tag correspondant
(`git tag v3.5.0`, `git push origin v3.5.0`) : la release GitHub est créée avec l'exe `winbackup_<version>.exe`, signé si
la signature est configurée (voir ci-dessous).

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
`SIGNPATH_PROJECT_SLUG`, `SIGNPATH_SIGNING_POLICY_SLUG` (fournis par SignPath une fois le projet accepté). Sans eux, la
CI publie l'exe non signé. Un certificat `.pfx` reste possible à la place (secrets `SIGN_CERT_PFX` en base64 et
`SIGN_CERT_PASSWORD`).

## Licence

[MIT](LICENSE).
