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
  · un seul fichier <code>.exe</code> d'environ 5 Mo, rien à installer
</p>

---

<p align="center">
  <img src="assets/screenshots/sauvegarde.png" width="820" alt="Onglet Sauvegarde : dossiers, navigateurs et éléments du système à sauvegarder">
</p>

## Comment ça marche

1. **Sur l'ancien poste**, dans la session de l'utilisateur : lancer `winbackup.exe` (depuis une clé USB ou un partage
   réseau), onglet **Sauvegarde**, vérifier ce qui est coché, cliquer sur **Sauvegarder**.
2. **Sur le nouveau poste**, dans la session du même utilisateur : lancer l'exe, onglet **Restauration**. La sauvegarde
   du poste est trouvée toute seule (sinon, la choisir dans la liste), cliquer sur **Restaurer**.
3. **Lire le rapport** : il liste ce qui reste à faire à la main (application à mettre à jour, imprimante non
   réinstallée…).

La sauvegarde va dans `C:\Sauv_WinBackup\<poste>`, ou sur le partage réseau réglé dans l'onglet **Réglages**
(`<partage>\Sauv_WinBackup\<poste>`). Tout est coché par défaut, sauf le Wi-Fi et les lecteurs réseau. Rien ne se lance
sans clic sur le bouton, et aucun choix n'est mémorisé d'une fois sur l'autre.

Astuce : `winbackup.exe --onglet restauration` ouvre directement l'onglet Restauration (pratique en raccourci sur le
nouveau poste) ; `--onglet reglages` fonctionne aussi.

Sans interface graphique (pilote graphique absent ou défectueux, l'interface ne s'ouvre pas) :
`winbackup.exe --sauvegarder` sauvegarde le poste dans une fenêtre console, avec les mêmes choix par défaut, vers la
destination habituelle ou celle donnée après l'option (`winbackup.exe --sauvegarder E:\Sauvegarde`). Les confirmations
(dossier déjà rempli, mots de passe des navigateurs, Wi-Fi) y sont posées. Si l'interface ne s'ouvre pas, WinBackup le
propose aussi de lui-même.

Problème de copie à comprendre : Réglages > **Journal détaillé**, ou l'option `--journal-detaille` (combinable avec
`--sauvegarder`). Chaque fichier traité, chaque exclusion, chaque tentative et chaque erreur (avec son code Windows) est
écrit dans `winbackup_detail_….log`, à côté de `winbackup.exe` (sinon dans `%LOCALAPPDATA%\WinBackup\Journaux`), et
copié à côté du rapport.

Configuration requise : Windows 10 ou 11 64 bits. Les droits administrateur ne servent qu'à réinstaller les imprimantes
IP.

## Aperçu

| Restauration | Réglages |
|---|---|
| <img src="assets/screenshots/restauration.png" alt="Onglet Restauration : sauvegarde trouvée, versions des applications comparées à l'ancien poste"> | <img src="assets/screenshots/reglages.png" alt="Onglet Réglages : performance et destination par défaut"> |
| La sauvegarde du poste est trouvée toute seule ; les versions des applications sont comparées à l'ancien poste. | Partage réseau, dossier local et vérification, enregistrés à côté de l'exe. |

## Ce qui est repris

| Élément | Effet sur le nouveau poste |
|---|---|
| **Dossiers** : Bureau, Documents, Images, Musique, Vidéos, Téléchargements, Favoris, dossiers publics, dossiers ajoutés | Remis dans les dossiers du nouveau poste, même s'ils sont redirigés vers OneDrive ou si le nom d'utilisateur a changé |
| **Chrome, Edge, Brave, Vivaldi, Opera** | Favoris, historique, extensions, onglets et réglages retrouvés (sans les caches) |
| **Firefox, Thunderbird** | Profils complets, mots de passe compris ; le bon profil s'ouvre par défaut |
| **Outlook** | Signatures et réglages ; le compte se reconfigure à l'ouverture (les `.pst` sont dans Documents) |
| **Bureau** | Fond d'écran, position des icônes, résolution |
| **Épinglés** | Barre des tâches (dans l'ordre) et menu Démarrer de Windows 11, si le programme est installé |
| **Imprimantes** | Imprimantes partagées reconnectées, imprimantes IP recréées avec leur pilote, imprimante par défaut |
| **Wi-Fi** *(à cocher)* | Réseaux et mots de passe réimportés |
| **Lecteurs réseau** *(à cocher)* | Lettres reconnectées |
| **Programmes** | Liste des programmes de l'ancien poste, pour référence : rien n'est installé |

**Pas repris** : les mots de passe et cookies des navigateurs Chrome, Edge, Brave, Vivaldi et Opera. Ils sont chiffrés
avec le compte Windows de l'ancien poste. Avant la sauvegarde, WinBackup propose un lien vers la page d'export de chaque
navigateur ; sinon, activer la synchronisation du navigateur.

## Ce que fait l'application

### À la sauvegarde (ancien poste)

- Les navigateurs et Outlook sont **fermés** proprement avant la copie (arrêt forcé au bout de 6 s seulement).
- Seuls les fichiers **modifiés** depuis la dernière sauvegarde sont recopiés : un remplacement étalé sur plusieurs
  jours reste dans un seul dossier.
- Les fichiers **supprimés du poste** depuis la sauvegarde précédente sont retirés de la sauvegarde (miroir), mais
  seulement si c'est bien le même Windows et le même utilisateur qui l'avaient faite.
- Chaque copie est **vérifiée**, et un rapport (`backup_report.txt`) est écrit dans la sauvegarde.
- Les versions des applications sont relevées et comparées à la dernière version publiée par l'éditeur ; un lien
  **Mettre à jour** est proposé pour celles en retard.

### À la restauration (nouveau poste)

- **Rien n'est supprimé** sur le nouveau poste. Un fichier modifié sur ce poste après la sauvegarde est conservé ; les
  fichiers de configuration remplacés sont gardés à côté (`.avant_winbackup`).
- Les applications sont fermées avant la copie, puis l'explorateur redémarre si les épinglés sont restaurés (la barre
  des tâches clignote quelques secondes).
- Les versions sont comparées à celles de l'ancien poste : une application absente ou plus ancienne est signalée, avec
  un lien pour l'installer ou la mettre à jour.
- Un rapport (`restore_report_<poste>.txt`) liste ce qui n'a pas pu être fait.

### Garde-fous

- **Sauvegarde lancée par erreur sur le nouveau poste** : WinBackup reconnaît que le dossier a été sauvegardé par une
  autre installation de Windows, même si les deux postes portent le même nom. La sauvegarde est bloquée et un bouton
  **Restaurer plutôt** est proposé. Pour sauvegarder quand même, il faut cocher une confirmation, et rien n'est alors
  supprimé.
- **Sauvegarde dans le dossier d'un autre poste ou d'un autre utilisateur** : confirmation à cocher.
- **Restauration d'une sauvegarde d'un autre poste et d'un autre utilisateur** : confirmation à cocher.
- **Poste ou utilisateur renommé** (POSTE3/p3 devient POSTE5/p5) : bouton **Renommer…** dans l'onglet Restauration.
  La sauvegarde est alors retrouvée automatiquement sur le nouveau poste.
- Une copie interrompue ne laisse jamais un fichier à moitié écrit : l'ancienne version reste en place.

## Limites

- **Mots de passe et cookies Chromium** : non transférables (voir plus haut).
- **Favoris Chromium récents** : parfois chiffrés pour le poste ; WinBackup le signale (export HTML ou synchronisation à
  faire avant).
- **Réglages protégés Chromium** : sur un autre poste, le navigateur peut réinitialiser certains réglages et extensions ;
  la synchronisation les remet.
- **Application restée ouverte** : ses fichiers verrouillés sont signalés comme non copiés.
- **Fichiers OneDrive « en ligne uniquement »** : non copiés (ils sont déjà dans le cloud).
- Les fichiers restaurés ne sont pas analysés : ne restaurer que des sauvegardes de confiance.

## Réglages

Les réglages sont dans `winbackup.json`, **à côté de l'exe** (ils suivent la clé USB) : partage réseau, dossier local,
vérification après copie, nombre de copies en parallèle, thème. Ils se modifient dans l'onglet **Réglages**.

## Confidentialité

WinBackup n'envoie aucune donnée ni télémétrie. Il ne se connecte qu'au dossier de sauvegarde choisi et, en lecture
seule, aux sites officiels des éditeurs pour connaître la dernière version des navigateurs. Le bouton **Rechercher une
mise à jour** (fenêtre **À propos**) consulte la dernière version de WinBackup sur GitHub et propose un lien pour la
télécharger : WinBackup ne se met jamais à jour tout seul.

## Signature du code

`winbackup.exe` est signé avec un **certificat auto-signé** de l'auteur. Ce certificat n'est pas délivré par une
autorité : SmartScreen et les antivirus ne lui font pas confiance d'office. Il prouve en revanche que l'exe a été
compilé par la CI de ce dépôt et n'a pas été modifié.

- **Vérifier** : clic droit sur l'exe > Propriétés > Signatures numériques. L'empreinte du certificat est dans les
  notes de version ; le certificat public y est joint (`winbackup.cer`).
- **En entreprise** (EDR, AppLocker) : importer `winbackup.cer` dans les magasins **Éditeurs approuvés** et
  **Autorités de certification racines de confiance** (GPO ou Intune), ou autoriser l'éditeur dans l'EDR.

## Développement

Écrit en Rust, interface [egui](https://github.com/emilk/egui). Prérequis : [Rust](https://rustup.rs) et Visual Studio
Build Tools (C++).

```
cargo test
cargo build --release      # → target\release\winbackup.exe
```

Les tests font de vraies sauvegardes et restaurations sur de fausses données. Pour publier une version : mettre à jour
`version` dans `Cargo.toml`, puis pousser le tag (`git tag v4.3.0`, `git push origin v4.3.0`). La CI crée la release
et signe l'exe si les secrets `SIGN_CERT_PFX` et `SIGN_CERT_PASSWORD` sont configurés (certificat créé avec
[`scripts/new-signing-cert.ps1`](scripts/new-signing-cert.ps1)).

Les versions 4.x gardent le même format de sauvegarde : une sauvegarde faite en 4.y se restaure avec toute 4.y plus
récente.

## Licence

[MIT](LICENSE) © Kévin A
