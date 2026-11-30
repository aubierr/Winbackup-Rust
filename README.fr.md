<p align="center">
  <img src="assets/logo.png" width="128" height="128" alt="Logo WinBackup">
</p>

<h1 align="center">WinBackup</h1>

<p align="center"><a href="README.md">English</a> · <strong>Français</strong></p>

<p align="center">
  <strong>Sauvegarde et restauration d'un poste Windows lors de son remplacement.</strong><br>
  Dossiers utilisateur, navigateurs, messagerie, bureau, imprimantes, Wi-Fi, lecteurs réseau et épinglés :
  tout passe de l'ancien poste au nouveau en quelques clics.
</p>

<p align="center">
  <a href="https://github.com/aubierr/Winbackup-Rust/releases/latest"><img alt="Dernière version" src="https://img.shields.io/github/v/release/aubierr/Winbackup-Rust?label=version"></a>
  <a href="https://github.com/aubierr/Winbackup-Rust/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/aubierr/Winbackup-Rust/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="Licence MIT" src="https://img.shields.io/badge/licence-MIT-blue"></a>
  <img alt="Windows 10 et 11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4">
</p>

<p align="center">
  <a href="https://github.com/aubierr/Winbackup-Rust/releases/latest"><strong>⬇ Télécharger WinBackup</strong></a>
  · un seul fichier <code>.exe</code>, rien à installer
</p>

---

## Sommaire

- [Pourquoi WinBackup](#pourquoi-winbackup)
- [Démarrage rapide](#démarrage-rapide)
- [Ce qui est sauvegardé](#ce-qui-est-sauvegardé)
- [Emplacement et contenu d'une sauvegarde](#emplacement-et-contenu-dune-sauvegarde)
- [Réglages](#réglages)
- [Fiabilité et sécurité](#fiabilité-et-sécurité)
- [Limites connues](#limites-connues)
- [Développement](#développement)
- [Versions](#versions)
- [Signature du code](#signature-du-code-code-signing-policy)
- [Licence](#licence)

## Pourquoi WinBackup

WinBackup est fait pour **le remplacement d'un poste** : on sauvegarde l'ancien, on restaure sur le nouveau, et
l'utilisateur retrouve ses fichiers, ses navigateurs, sa messagerie, son fond d'écran, ses imprimantes et sa barre des
tâches.

- **Un seul exe d'environ 5 Mo**, portable (clé USB, partage réseau), aucun runtime ni installation.
- **Rapide** : moteur de copie natif multi-thread, parallélisme adapté au matériel (SSD, disque dur, NAS, lien réseau
  lent), détection du type de disque sans droits administrateur.
- **Incrémental** : une nouvelle sauvegarde ne recopie que ce qui a changé ; un remplacement étalé sur plusieurs jours
  reste dans un seul dossier.
- **Prudent** : rien n'est jamais supprimé à la restauration, chaque copie est vérifiée, un rapport détaille ce qui n'a
  pas pu être fait.
- **Sans télémétrie** : aucune donnée n'est envoyée nulle part.

> Mesuré sur un PC de test (SSD, 20 cœurs) : **133 000 fichiers / 4,7 Go sauvegardés en 20 s**, vérification complète
> en 0,5 s, seconde sauvegarde (incrémentale) en 1,7 s.

## Démarrage rapide

1. **Télécharger** `winbackup_<version>.exe` depuis la
   [dernière version](https://github.com/aubierr/Winbackup-Rust/releases/latest) et le copier sur une clé USB ou un
   partage réseau.
2. **Sur l'ancien poste**, avec la session de l'utilisateur : lancer l'exe, onglet **Sauvegarde**, vérifier les éléments
   cochés, cliquer sur **Sauvegarder**.
3. **Sur le nouveau poste**, avec la session du même utilisateur : lancer l'exe, onglet **Restauration**. La sauvegarde
   du poste est retrouvée automatiquement (choisir l'ancien nom de poste si le nom a changé), cliquer sur **Restaurer**.
4. Lire le **rapport** : il liste ce qui reste à faire à la main (applications à mettre à jour, imprimantes non
   réinstallées…).

Par défaut tout est coché, sauf le Wi-Fi et les lecteurs réseau, proposés seulement s'il y en a. Les navigateurs et
messageries présents sont cochés, sauf Edge (installé partout, souvent inutilisé). Aucun choix n'est mémorisé d'un
lancement à l'autre, et une sauvegarde ou une restauration ne se lance que par son bouton.

Configuration requise : Windows 10 ou 11 64 bits, pilote graphique OpenGL 2 ou plus. Les droits administrateur ne sont
nécessaires que pour réinstaller les imprimantes IP.

## Ce qui est sauvegardé

### Dossiers utilisateur

Bureau, Documents, Images, Musique, Vidéos, Téléchargements, Contacts, Favoris, dossiers publics et dossiers ajoutés à
la main.

- Restauration dans les dossiers **actuels** du poste : redirection OneDrive et changement de nom d'utilisateur gérés.
- Exclusions : fichiers cachés/système, `desktop.ini`, `thumbs.db`, `*.tmp`, `*.cache`. Jonctions ignorées. Chemins
  longs (> 260 caractères) gérés.
- **Jamais de suppression à la restauration** : un fichier plus récent ou modifié sur ce poste depuis la sauvegarde est
  conservé ; un fichier de configuration remplacé est gardé à côté (`.avant_winbackup`). Un fichier n'est remplacé
  qu'une fois la nouvelle copie complète : une copie annulée ou en échec laisse l'ancienne en place.
- Un dossier en échec n'arrête pas les autres.

### Navigateurs et messagerie

Les profils sont copiés sans compression (elle ne gagne que 14 à 23 % sur de vrais profils, déjà compressés, pour un
temps de copie bien plus long) mais **sans caches ni composants téléchargés** (Safe Browsing, Widevine…), `.ost` et
fichiers de verrou. Exemple : profil Edge de 275 Mo → 32 Mo.

| Logiciel | Sauvegarde | Restauration |
|---|---|---|
| Chrome, Edge, Brave, Vivaldi, Opera | Profil complet sans caches ni composants ; extensions utilisateur conservées | `Local State` **fusionné** : liste des profils et préférences reprises, clé de chiffrement du nouveau poste conservée (celle de l'ancien rendrait le navigateur incapable de lire ses données) |
| Firefox, Thunderbird | Profils, `profiles.ini`, `installs.ini` ; journaux SQLite conservés | `profiles.ini` adapté (profil réellement utilisé repris par défaut), reconstruit si absent. Mots de passe (`key4.db` + `logins.json`) portables |
| Outlook | Signatures, `RoamCache` ; `.ost` exclus (recréés) | Copie. Les `.pst` sont dans Documents. Le compte se reconfigure à l'ouverture |

- **Fermeture des applications** : fermeture normale demandée d'abord (le navigateur enregistre cookies, session et
  bases), arrêt forcé seulement après 6 s, dans la seule session de l'utilisateur.
- **Bases SQLite** : un journal (`-wal`, `-journal`) qui ne correspond plus à sa base est écarté, pour ne jamais la
  corrompre.
- **Versions des applications** : relevées à la sauvegarde, comparées au nouveau poste à la restauration (une
  application plus ancienne ou absente est signalée) et à la dernière version publiée sur le site officiel de l'éditeur.
  WinBackup n'installe ni ne met à jour aucune application.

### Bureau, Wi-Fi, imprimantes, épinglés, lecteurs réseau

| Élément | Sauvegarde | Restauration |
|---|---|---|
| Fond d'écran | Image affichée (y compris « Windows à la une » et diaporama), ajustement, couleur | Appliqué à tous les écrans, résultat vérifié |
| Icônes du bureau | Positions, taille, organisation, alignement sur la grille | Mêmes positions si l'écran est identique, sinon calées sur la grille sans chevauchement |
| Résolution | Écran principal | Appliquée si l'écran la prend en charge |
| Wi-Fi | Profils, **mot de passe en clair dans la sauvegarde** (confirmation demandée) | Réimportés pour l'utilisateur |
| Imprimantes | Partagées et IP (les WSD sont converties en IP) ; pilote du fabricant copié | Partagées reconnectées ; IP recréées avec leur pilote (catalogue signé exigé, **droits administrateur**). Imprimante par défaut reprise. Les USB s'installent au branchement |
| Épinglés | Barre des tâches (avec l'ordre) et menu Démarrer de Windows 11 | Remis en place s'ils lancent un programme installé |
| Lecteurs réseau | Lettres et chemins | Reconnectés après vérification |
| Programmes | Liste des programmes installés | Fournie pour référence (rien n'est installé) |

Les imprimantes déjà présentes sur le poste ne sont pas touchées ; celles qui n'ont pas pu être réinstallées sont
listées dans le rapport.

## Emplacement et contenu d'une sauvegarde

Par défaut : `C:\Sauv_WinBackup\<poste>`. Avec un partage réseau réglé (onglet Réglages) :
`<partage>\Sauv_WinBackup\<poste>` s'il répond en 2 s, sinon le dossier local.

Le chemin ne contient pas de date : la sauvegarde d'un même poste reste au même endroit et la copie incrémentale ne
recopie que ce qui a changé. À la restauration, WinBackup cherche les sauvegardes dans les dossiers `Sauv…\<poste>` des
emplacements habituels, celles de ce poste en premier.

```
<poste>\
  backup.json                  description de la sauvegarde (seul fichier lu pour restaurer)
  backup_report.txt            rapport de la dernière sauvegarde
  restore_report_<poste>.txt   rapport de restauration, sur le poste <poste>
  Desktop\ Documents\ …        un dossier par source
  Public\Desktop\ …            dossiers publics
  Profiles\<appli>\            profils des navigateurs et de la messagerie
  _DesktopSettings\            fond d'écran, icônes, résolution
  _WiFi\                       profils Wi-Fi (mots de passe en clair : dossier à protéger)
  _Printers\                   imprimantes et pilotes
  _Taskbar\                    épinglés
  _NetworkDrives\              lecteurs réseau
  _Programs\                   liste des programmes installés
```

<details>
<summary>Format de <code>backup.json</code></summary>

Clés en PascalCase, dates locales `AAAA-MM-JJTHH:MM:SS` :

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

- `Kind` : `System` (restauré dans le dossier correspondant du poste, OneDrive compris), `Public` (dossier public) ou
  `Custom` (dossier ajouté, restauré à son emplacement d'origine, profil utilisateur adapté).
- `Incomplete` : sauvegarde interrompue, avec des fichiers non copiés ou des écarts à la vérification.
- `Apps` : versions des applications dont le profil est sauvegardé.
- `FormatVersion` : une sauvegarde d'un format plus récent que celui que connaît l'exe n'est pas restaurée.

</details>

## Réglages

Les réglages sont enregistrés dans `winbackup.json`, **à côté de l'exe** : ils suivent WinBackup sur une clé USB. Le
fichier n'existe pas au départ (valeurs par défaut) ; il est écrit par le bouton « Enregistrer les réglages » et lors
d'un changement de thème. Il ne contient que des réglages : les éléments cochés ne sont jamais mémorisés.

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
| `ParallelSources` | Dossiers copiés en même temps ; `0` = automatique | Oui |
| `CopyThreads` | Threads de copie ; `0` = automatique | Oui |
| `MaxRetryAttempts` | Nouvelles tentatives pour un fichier dont la copie échoue | Oui |
| `RetryDelaySeconds` | Attente entre deux tentatives (1 s minimum) | Fichier seulement |
| `VerifyAfterCopy` | Comparaison source ↔ destination après la copie (taille et date) | Oui |
| `VerifyContent` | Vérification approfondie : relit le contenu de chaque fichier (bien plus lent) | Oui |
| `DefaultNetworkPath` | Partage réseau préféré (`\\nas\partage`) ; vide = pas de NAS | Oui |
| `DefaultLocalPath` | Dossier local, utilisé sans NAS ou si le NAS ne répond pas | Oui |
| `DefaultTheme` | `Dark` ou `Light` | Bouton Thème |

Une clé absente prend sa valeur par défaut (`{ "CopyThreads": 8 }` suffit) ; une clé inconnue est ignorée. Un fichier
illisible n'est pas écrasé en silence : WinBackup démarre avec les valeurs par défaut, le signale et en garde une copie
(`winbackup.json.invalide`).

## Fiabilité et sécurité

- **Vérification après copie** (source ↔ destination) ; rapport ouvert automatiquement en cas de problème. Une
  sauvegarde interrompue ou avec des écarts est marquée « incomplète ».
- **Vérification approfondie** (désactivée par défaut) : relit et compare le contenu de chaque fichier pour détecter une
  copie abîmée (NAS instable).
- **Écritures atomiques** : `backup.json`, rapports et réglages sont écrits à côté puis renommés ; une coupure réseau ou
  de courant laisse l'ancienne version intacte.
- **Progression** : volume mesuré en parallèle de la copie ; barre de progression, temps restant et alerte si la
  destination manque de place.
- **Sauvegarde contrôlée avant restauration** : chemins vérifiés (pas de `..`, ni dossier système, ni dossier de
  démarrage), clés de registre limitées à ce qui est attendu, raccourcis épinglés contrôlés, pilotes à catalogue signé
  valide, lecteurs réseau vérifiés. Les fichiers restaurés eux-mêmes ne sont pas analysés : ne restaurer que des
  sauvegardes de confiance.
- **Droits administrateur** : l'explorateur n'est jamais relancé avec des droits élevés.
- Commandes système appelées par leur chemin complet et arrêtées au bout d'un délai.
- Erreur interne : `crash.txt` écrit à côté de l'exe (ou dans `%LOCALAPPDATA%\WinBackup`) au lieu d'une fermeture sans
  explication.

## Limites connues

Propres à Windows et aux navigateurs :

- **Mots de passe et cookies Chromium** (Chrome, Edge, Brave…) : chiffrés avec le compte Windows, illisibles sur un
  autre poste. Les exporter avant (`chrome://password-manager`) ou activer la synchronisation du navigateur.
- **Favoris Chromium** : les versions récentes les chiffrent avec la clé du poste. WinBackup reprend la version en clair
  tant que le navigateur en garde une, sinon il le signale (export HTML ou synchronisation à faire avant).
- **Réglages protégés Chromium** : sur un autre poste, le navigateur peut réinitialiser des réglages et oublier des
  extensions. La synchronisation les réinstalle.
- **Applications restées ouvertes** : leurs fichiers verrouillés (cookies, sessions) sont signalés comme non copiés.

## Développement

Écrit en Rust, interface [egui](https://github.com/emilk/egui), appels Win32 natifs.

Prérequis : [Rust](https://rustup.rs) et Visual Studio Build Tools (charge de travail C++).

```
cargo test
cargo build --release      # → target\release\winbackup.exe
```

`cargo test` lance notamment plus de 40 contrôles de sauvegarde puis restauration sur de fausses données (accents,
chemins > 260 caractères, lecture seule ; Chrome, Firefox, Thunderbird, Outlook). Les tests ne sont pas inclus dans
l'exécutable.

La CI (GitHub Actions) vérifie le formatage (`cargo fmt --check`), `cargo clippy -- -D warnings` et les tests à chaque
push et pull request.

Le logo est généré par [`assets/make_logo.py`](assets/make_logo.py) (Pillow).

## Versions

WinBackup suit le [versionnage sémantique](https://semver.org/lang/fr/) :

- **4.x** est la branche stable. Les versions **4.y.z** gardent le même format de sauvegarde : une sauvegarde faite
  avec une 4.y se restaure avec toute 4.y plus récente.
- **4.y.0** apporte des nouveautés, **4.y.z** des corrections.
- Un changement incompatible (format de sauvegarde, réglages) ferait passer à 5.0.0.

Les notes de chaque version sont sur la page [Releases](https://github.com/aubierr/Winbackup-Rust/releases).

Publier une version : mettre `version` de `Cargo.toml` à jour, puis pousser le tag correspondant
(`git tag v4.0.0`, `git push origin v4.0.0`). La CI crée la release avec l'exe `winbackup_<version>.exe`, signé si la
signature est configurée.

## Signature du code (code signing policy)

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by
[SignPath Foundation](https://signpath.org).

- **Ce qui est signé** : uniquement `winbackup.exe`, compilé par la CI GitHub Actions de ce dépôt à partir du tag de
  version. Aucun binaire construit ailleurs n'est envoyé à la signature.
- **Rôles** : auteur, relecteur et approbateur des signatures : [aubierr](https://github.com/aubierr). Chaque
  signature d'une release est approuvée manuellement.
- **Confidentialité** : WinBackup n'envoie aucune donnée personnelle ni télémétrie. Il ne se connecte qu'à ce que
  l'utilisateur choisit (dossier de sauvegarde, NAS) et aux sites officiels des éditeurs (Mozilla, Google, Microsoft,
  GitHub pour Brave, Vivaldi, Opera), en lecture seule, pour connaître la dernière version des navigateurs.

La version de référence de cette politique est la version anglaise :
[Code signing policy](README.md#code-signing-policy).

<details>
<summary>Configuration de la signature dans la CI</summary>

Secret `SIGNPATH_API_TOKEN` et variables `SIGNPATH_ORGANIZATION_ID`, `SIGNPATH_PROJECT_SLUG`,
`SIGNPATH_SIGNING_POLICY_SLUG` (fournis par SignPath une fois le projet accepté). Sans eux, la CI publie l'exe non
signé. Un certificat `.pfx` reste possible à la place (secrets `SIGN_CERT_PFX` en base64 et `SIGN_CERT_PASSWORD`).

</details>

## Licence

[MIT](LICENSE) © Kévin A
