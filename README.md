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

### Interface

Lancer `winbackup.exe` : onglets Sauvegarde / Restauration / Réglages. Pas de mode console ni de raccourci clavier : une
sauvegarde ou une restauration ne se lance que par son bouton. Pilote graphique requis (OpenGL 2 ou plus).

Valeurs par défaut : tout est activé, sauf le Wi-Fi et les lecteurs réseau, activés seulement s'il y en a (sur le poste
pour la sauvegarde, dans la sauvegarde choisie pour la restauration). Les navigateurs et messageries présents sur le
poste sont cochés, sauf Edge (installé partout, souvent inutilisé). Aucun choix n'est mémorisé d'un lancement à l'autre.

### Emplacement de la sauvegarde

Par défaut : `C:\Sauv_WinBackup\<poste>`. Avec un partage réseau réglé (Réglages → Réseau (NAS), enregistré dans
`winbackup.json` à côté de l'exe) : `<partage>\Sauv_WinBackup\<poste>` s'il répond, sinon le dossier local. Aucun NAS
n'est réglé d'origine.

**Pas de date dans le chemin** : un remplacement de poste étalé sur plusieurs jours reste dans un seul dossier et la copie
incrémentale ne recopie que ce qui a changé. La restauration cherche dans tout dossier `Sauv…\<poste>` (par exemple
`Sauv_<date>\<poste>`).

### Contenu d'une sauvegarde

```
<poste>\
  backup.json                  description de la sauvegarde (seul fichier lu pour restaurer)
  backup_report.txt            rapport de la dernière sauvegarde
  restore_report_<poste>.txt   rapport de restauration, sur le poste <poste>
  Desktop\ Documents\ …        un dossier par source (nom donné dans backup.json)
  Public\Desktop\ …            dossiers publics
  Profiles\<appli>\            profils des navigateurs et de la messagerie
  Profiles\Config\             profiles.ini et installs.ini de Firefox et Thunderbird
  _DesktopSettings\            fond d'écran, icônes, résolution
  _WiFi\                       profils Wi-Fi (mots de passe en clair)
  _Printers\                   printers.json, printers.txt, pilotes
  _Taskbar\                    épinglés
  _NetworkDrives\              network_drives.json
  _Programs\                   programs.txt (liste des programmes installés)
```

`backup.json` (clés en PascalCase, comme tous les fichiers JSON de WinBackup ; dates locales `AAAA-MM-JJTHH:MM:SS`) :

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

- `Kind` : `System` (restauré dans le dossier correspondant de ce poste, OneDrive compris), `Public` (dossier public) ou
  `Custom` (dossier ajouté, restauré à son emplacement d'origine, profil utilisateur adapté).
- `Incomplete` : sauvegarde interrompue, avec des fichiers non copiés ou des écarts à la vérification.
- `Apps` : versions des applications dont le profil est sauvegardé, comparées à celles du poste à la restauration.
- `FormatVersion` : une sauvegarde d'un format plus récent n'est pas restaurée (elle serait mal interprétée). Sans
  `backup.json`, le dossier n'est pas reconnu comme une sauvegarde : les sauvegardes des versions précédentes
  (`backup_mappings.json`, `backup_manifest.json`) ne sont pas relues. Une nouvelle sauvegarde dans un tel dossier
  réutilise les fichiers déjà copiés et retire les anciens fichiers de description.

### Réglages (`winbackup.json`)

Fichier placé **à côté de l'exe** (les réglages suivent WinBackup sur une clé USB). Absent au départ : les valeurs par
défaut s'appliquent. Il est écrit par le bouton « Enregistrer les réglages » (onglet Réglages) et lors d'un changement de
thème (le thème seul, les autres modifications non enregistrées ne le sont pas). Il ne contient que des réglages : les
dossiers et options cochés ne sont jamais mémorisés.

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

| Clé | Rôle | Dans l'interface |
|---|---|---|
| `ParallelSources` | Dossiers copiés en même temps ; `0` = automatique (SSD, disque dur, réseau) | Réglages |
| `CopyThreads` | Threads de copie ; `0` = automatique | Réglages |
| `MaxRetryAttempts` | Nouvelles tentatives pour un fichier dont la copie échoue | Réglages |
| `RetryDelaySeconds` | Attente entre deux tentatives (fixe, 1 s minimum) | Fichier seulement |
| `VerifyAfterCopy` | Comparaison source ↔ destination après la copie (taille et date) | Réglages |
| `VerifyContent` | Vérification approfondie : relit le contenu de chaque fichier (bien plus lent) | Réglages |
| `DefaultNetworkPath` | Partage réseau préféré (`\\nas\partage`) ; vide = pas de NAS | Réglages |
| `DefaultLocalPath` | Dossier local, utilisé sans NAS ou si le NAS ne répond pas en 2 s | Réglages |
| `DefaultTheme` | `Dark` ou `Light` | Bouton Thème |

Une clé absente prend sa valeur par défaut (`{ "CopyThreads": 8 }` suffit) ; une clé inconnue est ignorée. Fichier
illisible (JSON invalide) : WinBackup démarre avec les valeurs par défaut, le signale dans le journal et en garde une
copie dans `winbackup.json.invalide` ; le prochain enregistrement réécrit `winbackup.json`.

## Ce qui est sauvegardé

### Dossiers utilisateur

- Exclusions : fichiers cachés/système, `desktop.ini`, `thumbs.db`, `*.tmp`, `*.cache`. Jonctions ignorées. Chemins
  longs (> 260 caractères) gérés.
- Restauration dans les dossiers actuels du poste (OneDrive, changement de nom d'utilisateur).
- **Jamais de suppression à la restauration** : un fichier plus récent ou modifié sur ce poste depuis la sauvegarde est
  conservé ; un fichier de configuration remplacé est gardé à côté (`.avant_winbackup`). Un fichier n'est remplacé
  qu'une fois la nouvelle copie complète : une copie annulée ou en échec laisse l'ancienne version en place.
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

Journaux SQLite (`-wal`, `-journal`) : rejoué sur une autre version de sa base, un journal la corrompt. À la
sauvegarde, ceux d'une sauvegarde précédente qui ne correspondent plus à leur base sont retirés ; à la restauration,
ceux de ce poste dont la base est remplacée sont mis de côté (`.avant_winbackup`).

Fermeture des applications : demande de fermeture normale d'abord (le navigateur enregistre cookies, session et bases),
arrêt forcé seulement après 6 s, dans la seule session de l'utilisateur.

#### Versions des applications

Aucune application n'est mise à jour ni installée par WinBackup : les versions sont seulement relevées et comparées.

- **Sauvegarde** : versions des navigateurs, de Thunderbird et d'Outlook notées dans `backup.json`.
- **Dernière version publiée** lue sur le site officiel de l'éditeur (Mozilla, Google, Microsoft, GitHub de Brave,
  Vivaldi, Opera) avec `curl.exe` de Windows ; l'interface signale les mises à jour disponibles, à faire soi-même.
- **Restauration** : une application plus ancienne ou absente sur ce poste est signalée dans le rapport.
- Outlook : version relevée, dernière version non consultée (mises à jour gérées par Office).

### Bureau, Wi-Fi, imprimantes, épinglés

| Élément | Sauvegarde | Restauration |
|---|---|---|
| Fond d'écran (`_DesktopSettings\`) | Image affichée (copie conservée par Windows si l'original manque, images sans extension comprises), ajustement, couleur | Copié en local puis appliqué à tous les écrans ; « Windows à la une » et diaporama repris comme image fixe ; résultat vérifié (un refus de Windows est signalé) |
| Icônes du bureau (`_DesktopSettings\`) | Positions, taille, organisation automatique, alignement sur la grille | Mêmes positions si l'écran et la grille sont identiques, sinon calées sur la grille sans chevauchement. Icônes inconnues placées après les autres |
| Résolution (`_DesktopSettings\`) | Écran principal | Appliquée si l'écran la prend en charge |
| Wi-Fi (`_WiFi\`) | Profils exportés par `netsh`, **mot de passe en clair dans la sauvegarde** (dossier à protéger) : confirmation demandée avant la sauvegarde | Réimportés pour l'utilisateur courant |
| Imprimantes (`_Printers\`) | Partagées (`\\serveur\nom`) et IP ; les WSD dont l'IPv4 est connue sont converties en IP (port 9100). Paquet de pilote du fabricant copié depuis le magasin de pilotes | Partagées : reconnectées (pilote fourni par le serveur). IP : pilote réinstallé (`pnputil`, catalogue signé exigé), port et imprimante recréés, **droits administrateur requis**. Imprimante par défaut reprise. USB : réinstallées par Windows au branchement |
| Épinglés (`_Taskbar\`) | Raccourcis épinglés de la barre des tâches, ordre (registre `Taskband`), menu Démarrer de Windows 11 (`start2.bin`) | Remis en place s'ils lancent un programme installé (raccourci vers un script, un partage réseau, un programme déposé par la restauration ou un interpréteur avec arguments : refusé et signalé), explorateur redémarré (si WinBackup est lancé en administrateur : pris en compte à la prochaine ouverture de session) |

Les imprimantes déjà présentes sur le poste (même nom) ne sont pas touchées. Celles qui n'ont pas pu être réinstallées
sont listées dans le rapport.

## Fiabilité

- **Vérification après copie** (source ↔ destination, tolérance 2 s sur les dates) ; rapport `backup_report.txt` ouvert
  automatiquement en cas de problème. Sauvegarde interrompue, avec des fichiers non copiés ou des écarts à la
  vérification : marquée « incomplète ».
- **Fichiers de description écrits en entier ou pas du tout** (`backup.json`, rapports, `winbackup.json`…) : écrits à
  côté puis renommés ; une coupure réseau ou de courant laisse l'ancienne version intacte.
- **Vérification approfondie** (Réglages, désactivée par défaut) : relit et compare le contenu de chaque fichier ; détecte
  une copie abîmée (NAS instable) au prix d'une relecture complète.
- **Progression** : pendant la copie, le volume total est mesuré en parallèle (métadonnées seules) : barre de progression,
  temps restant et alerte si la destination d'une première sauvegarde manque de place.
- **Sauvegarde non digne de confiance** : à la restauration, les chemins lus dans `backup.json` sont contrôlés
  (pas de `..`, ni dossier système, ni menu Démarrer / Démarrage), le `Taskband.reg` n'est importé que s'il ne touche que
  sa clé, les raccourcis épinglés sont contrôlés, les paquets de pilotes doivent avoir un catalogue signé valide, les
  lecteurs réseau sont vérifiés. Les fichiers restaurés eux-mêmes (raccourcis du Bureau, documents) ne sont pas
  analysés : ne restaurer que des sauvegardes de confiance.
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

## Développement

### Compiler

Prérequis : Rust (rustup) + Visual Studio Build Tools (charge de travail C++).

```
cargo test
cargo build --release      # → target\release\winbackup.exe
```

### Tests

Les tests ne sont pas dans l'exécutable. `cargo test` lance notamment 45 contrôles de sauvegarde puis restauration sur de
fausses données (dossiers avec accents, chemins > 260 caractères, lecture seule ; Chrome, Firefox, Thunderbird, Outlook).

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
  l'utilisateur choisit (dossier de sauvegarde, NAS) et aux sites officiels des éditeurs (Mozilla, Google, Microsoft,
  GitHub pour Brave, Vivaldi, Opera), en lecture seule, pour connaître la dernière version des navigateurs.

Mise en place dans la CI : secret `SIGNPATH_API_TOKEN` et variables `SIGNPATH_ORGANIZATION_ID`,
`SIGNPATH_PROJECT_SLUG`, `SIGNPATH_SIGNING_POLICY_SLUG` (fournis par SignPath une fois le projet accepté). Sans eux, la
CI publie l'exe non signé. Un certificat `.pfx` reste possible à la place (secrets `SIGN_CERT_PFX` en base64 et
`SIGN_CERT_PASSWORD`).

## Licence

[MIT](LICENSE).
