<p align="center">
  <img src="assets/logo.png" width="128" height="128" alt="Logo WinBackup">
</p>

<h1 align="center">WinBackup</h1>

<p align="center"><a href="README.md">English</a> · <strong>Français</strong></p>

<p align="center">
  <strong>Sauvegarde et restauration d'un poste Windows lors de son remplacement.</strong><br>
  On sauvegarde l'ancien poste, on restaure sur le nouveau : l'utilisateur retrouve ses fichiers,
  ses navigateurs, sa messagerie et son bureau.
</p>

<p align="center">
  <a href="https://github.com/aubierr/Winbackup-Rust/releases/latest"><img alt="Dernière version" src="https://img.shields.io/github/v/release/aubierr/Winbackup-Rust?label=version"></a>
  <a href="https://github.com/aubierr/Winbackup-Rust/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/aubierr/Winbackup-Rust/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="Licence MIT" src="https://img.shields.io/badge/licence-MIT-blue"></a>
  <img alt="Windows 10 et 11" src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4">
</p>

<p align="center">
  <a href="https://github.com/aubierr/Winbackup-Rust/releases/latest"><strong>⬇ Télécharger WinBackup</strong></a>
  · un seul fichier <code>.exe</code> d'environ 6 Mo, rien à installer
</p>

---

<p align="center">
  <img src="assets/screenshots/sauvegarde.png" width="820" alt="Onglet Sauvegarde : dossiers, navigateurs et éléments du système à sauvegarder">
</p>

## Comment ça marche

1. **Ancien poste**, session de l'utilisateur : lancer `winbackup.exe`, onglet **Sauvegarde**, cliquer sur
   **Sauvegarder**.
2. **Nouveau poste**, même utilisateur : lancer l'exe, onglet **Restauration**. La sauvegarde est trouvée toute seule ;
   cliquer sur **Restaurer**.
3. **Lire le rapport** : il liste ce qui reste à faire à la main.

La sauvegarde va dans `C:\Sauv_WinBackup\<poste>`, ou sur le partage réseau réglé dans **Réglages**. Tout ce qui
est présent sur le poste est coché par défaut, sauf Edge ; une confirmation est demandée avant d'enregistrer les mots de
passe Wi-Fi, qui sont en clair.

Windows 10 ou 11 64 bits. Les droits administrateur ne servent qu'aux imprimantes IP.

| Restauration | Réglages |
|---|---|
| <img src="assets/screenshots/restauration.png" alt="Onglet Restauration : sauvegarde trouvée, versions des applications comparées"> | <img src="assets/screenshots/reglages.png" alt="Onglet Réglages : performance, destination par défaut, journal détaillé"> |

## Nouveautés de la 4.x

- **4.5** — **Fiabilité** : une sauvegarde existante ne perd plus de fichiers si un dossier a changé d'emplacement ou si
  une copie échoue ; à la restauration, un fichier différent est gardé à côté ; le rapport signale tout ce qui n'a pas
  été copié ou vérifié. Opera GX, versions Beta des navigateurs, plusieurs comptes OneDrive, option `--sans-question`.
  La sauvegarde de nombreux petits fichiers est plus lente, en échange de ces garanties.
- **4.4** — **Journal détaillé** pour comprendre un problème de copie : chaque fichier, exclusion et erreur (avec son
  code Windows). En 4.4.1 : une ligne par fichier copié, bilan propre à la vérification, boutons − et + dans les
  Réglages. En 4.4.2 : bibliothèques mises à jour. En 4.4.3 : dossier illisible signalé au lieu d'être ignoré, reprise
  sûre après une coupure, fichiers d'un autre utilisateur jamais retirés, confirmation avant de fermer pendant une
  opération.
- **4.3** — **Sauvegarde sans interface** (`--sauvegarder`) quand la fenêtre ne s'ouvre pas.
- **4.2** — Confirmation avant d'écrire dans un dossier déjà rempli ; bouton **Rechercher une mise à jour**.
- **4.1** — Exe signé ; sauvegarde lancée par erreur sur le nouveau poste bloquée ; bouton **Renommer…** pour un poste
  ou un utilisateur renommé.

Le détail est dans les [notes de version](https://github.com/aubierr/Winbackup-Rust/releases).

## Ce qui est repris

| Élément | Sur le nouveau poste |
|---|---|
| **Dossiers** (Bureau, Documents, Images…, dossiers publics et ajoutés) | Remis à leur place, même redirigés vers OneDrive ou si le nom d'utilisateur a changé |
| **Chrome, Edge, Brave, Vivaldi, Opera** (et Opera GX, versions Beta, Dev, Canary) | Favoris, historique, extensions, onglets, réglages |
| **Firefox, Thunderbird** | Profils complets, mots de passe compris |
| **Outlook** | Signatures et réglages (les `.pst` sont dans Documents) |
| **Bureau** | Fond d'écran, position des icônes, résolution |
| **Épinglés** | Barre des tâches et menu Démarrer de Windows 11 |
| **Imprimantes** | Partagées reconnectées, IP recréées avec leur pilote, imprimante par défaut |
| **Wi-Fi, lecteurs réseau** | Réseaux et mots de passe, lettres de lecteurs |
| **Programmes** | Liste pour mémoire : rien n'est installé ; les versions sont comparées, avec un lien de mise à jour |

**Non repris** : mots de passe et cookies de Chrome, Edge, Brave, Vivaldi et Opera (chiffrés avec le compte Windows de
l'ancien poste). WinBackup propose un lien vers la page d'export de chaque navigateur ; sinon, activer la
synchronisation.

## Garanties

- **Rien n'est supprimé à la restauration** : dans les dossiers, un fichier plus récent sur le nouveau poste est
  conservé, un fichier différent plus ancien est gardé à côté (`.avant_winbackup`), comme les fichiers de configuration
  remplacés. Les profils de navigateurs, eux, remplacent ceux du nouveau poste (ses favoris sont gardés à côté).
- **Chaque copie est vérifiée** : présence, taille et date de chaque fichier. Le contenu n'est relu que si l'option est
  activée dans **Réglages**. Une copie interrompue ne laisse jamais de fichier à moitié écrit sous son vrai nom.
- **Rien n'est passé sous silence** : le rapport compte les fichiers exclus (système, `.tmp`, `.cache`) et nomme les
  liens et jonctions non suivis. Les fichiers cachés par l'utilisateur sont sauvegardés.
- **Sauvegarde incrémentale** : seuls les fichiers modifiés sont recopiés, un remplacement étalé sur plusieurs jours
  reste dans un seul dossier.
- **Erreurs de manipulation bloquées** : sauvegarde lancée sur le nouveau poste, sauvegarde dans le dossier d'un autre
  poste, restauration d'un autre utilisateur… demandent une confirmation.
- Navigateurs et Outlook sont fermés proprement avant la copie.

Limites : fichiers OneDrive « en ligne uniquement » non copiés, fichiers verrouillés par une application restée ouverte
signalés, réglages protégés de Chromium parfois réinitialisés (la synchronisation les ramène). Ne restaurer que des
sauvegardes de confiance.

## Options de lancement

| Option | Effet |
|---|---|
| `--onglet restauration` / `--onglet reglages` | Ouvre directement cet onglet (pratique en raccourci sur le nouveau poste) |
| `--sauvegarder [destination]` | Sauvegarde dans une console, sans interface graphique, avec les choix par défaut |
| `--sans-question` | Avec `--sauvegarder` : aucune question (tâche planifiée). Une destination à confirmer est refusée, le Wi-Fi n'est pas inclus |
| `--journal-detaille` | Écrit `winbackup_detail_….log` à côté de l'exe (et du rapport) ; combinable avec `--sauvegarder` |

Les réglages sont dans `winbackup.json`, **à côté de l'exe** : ils voyagent avec la clé USB.

## Confidentialité et signature

WinBackup n'envoie aucune donnée et ne se met jamais à jour tout seul. Il ne consulte que les sites officiels des
éditeurs (dernières versions) et GitHub (bouton **Rechercher une mise à jour**).

`winbackup.exe` est signé avec un **certificat auto-signé** : SmartScreen et les antivirus ne lui font pas confiance par
défaut, mais la signature prouve que l'exe vient de la CI de ce dépôt. En entreprise (EDR, AppLocker), importer
`winbackup.cer` (joint à chaque release) dans les magasins **Éditeurs approuvés** et **Autorités de certification
racines de confiance**, ou autoriser l'éditeur dans l'EDR.

## Développement

Rust, interface [egui](https://github.com/emilk/egui). Prérequis : [Rust](https://rustup.rs) et Visual Studio Build
Tools (C++).

```
cargo test
cargo build --release      # → target\release\winbackup.exe
```

Publier : changer `version` dans `Cargo.toml`, puis pousser le tag (`git tag v4.4.2`, `git push origin v4.4.2`). La CI
crée la release et signe l'exe si les secrets `SIGN_CERT_PFX` et `SIGN_CERT_PASSWORD` sont définis
([`scripts/new-signing-cert.ps1`](scripts/new-signing-cert.ps1)). Toutes les versions 4.x gardent le même format de
sauvegarde.

## Licence

[MIT](LICENSE) © Kévin A
