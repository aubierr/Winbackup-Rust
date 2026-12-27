# Audit technique de WinBackup-Rust 4.4.3

Audit du 26 décembre 2026, branche `main` (`a29a770`).

> **Les corrections ont été faites le même jour**, après l'audit : voir la section 0. Les sections 1 à 14 décrivent l'état **avant** correction ; leurs numéros de ligne renvoient au commit `a29a770`.

Voir aussi [PERFORMANCE.md](PERFORMANCE.md), [TEST_PLAN.md](TEST_PLAN.md) et [ROADMAP.md](ROADMAP.md).

## 0. État après corrections

Les 19 problèmes confirmés sont corrigés. Leurs 21 tests, qui échouaient, réussissent et font maintenant partie de la suite normale.

| ID | Ce qui a changé |
|---|---|
| WB-001 | Dossier dont l'emplacement a changé : plus aucun fichier n'est retiré de sa copie, ni cette fois ni les suivantes (`KeepRemoved` dans `backup.json`), et un avertissement le dit |
| WB-002 | Taille et date réelles relues avant de juger un fichier « à jour » |
| WB-003 | Miroir après la vérification, et seulement pour un dossier entièrement copié |
| WB-004 | Préfixe `\\?\` systématique : noms finissant par un point ou une espace sauvegardés |
| WB-005 | Chemins résolus avant comparaison, à la sauvegarde et à la restauration |
| WB-006 | `backup.json` illisible : refus sans confirmation ; sinon l'ancien fichier est gardé à côté |
| WB-007 | Dossiers et Outlook : version locale différente gardée en `.avant_winbackup` et comptée. Navigateurs : favoris seulement |
| WB-008 | Exclusions comptées, liens et jonctions nommés, fichiers EFS signalés. Les fichiers cachés non système sont désormais copiés |
| WB-009 à WB-011 | « Vérification interrompue » et « non vérifié » distincts d'« aucun écart » ; `backup.json` et bilan calculés sur les mêmes éléments |
| WB-012 | Fichiers en ligne dans le résumé et la pastille |
| WB-013 | Dossier déjà sauvegardé à part exclu de la copie d'OneDrive |
| WB-014 | Nombre réel d'erreurs, liste complète dans `backup_errors.txt` (10 000 lignes par dossier au plus) |
| WB-015 | Tolérance de 1 ms entre volumes NTFS locaux, 2 s ailleurs |
| WB-016 | `$RECYCLE.BIN` et `System Volume Information` exclus à la racine |
| WB-017 | Chemin de Vivaldi corrigé |
| WB-018 | Verrou dans la destination : la seconde sauvegarde est refusée clairement |
| WB-020 | Toute copie passe par un fichier temporaire. **Coût mesuré** : voir PERFORMANCE.md |

**Constats de lecture** : CL-01 à CL-04 et CL-06 à CL-14 traités. CL-06 l'est par un repli automatique dans le profil de l'utilisateur, sans choix de l'emplacement. CL-03 l'est par la documentation et le texte du rapport : la relecture du contenu reste une option. CL-05 l'est pour le lancement d'une sauvegarde, l'affichage des dossiers et la fenêtre « Renommer ».

**Risques non reproduits** : protections ajoutées pour RQ-01 (identifiant du matériel dans `backup.json`), RQ-02 (avertissement si le compte n'est pas celui de la session), RQ-03 (arrêt dès que la destination est perdue), RQ-05 (message FAT32), RQ-07 et RQ-08 (avertissements). **Aucune n'a pu être essayée en conditions réelles**, pour les mêmes raisons qu'à la section 5.

**Ajoutés ensuite**

| Sujet | Ce qui a changé |
|---|---|
| RQ-04, écriture forcée sur le disque | Option « Forcer l'écriture sur le disque », désactivée par défaut : environ 16 fois plus lente sur 100 000 petits fichiers (PERFORMANCE.md) |
| RQ-06, noms ne différant que par la casse | Le second n'écrase plus le premier : il est signalé comme non copié. La comparaison des noms est testée ; un vrai dossier sensible à la casse n'a pas pu être créé ici |
| Opera GX, Chrome et Edge Beta/Dev/Canary, Brave Beta/Nightly | Proposés quand ils sont présents. Chemins non essayés sur de vraies installations |
| Firefox du Microsoft Store | Utilisé quand Firefox classique est absent, et restaurable dans l'un ou l'autre ; avertissement si les deux existent. Non essayé sur une vraie installation |

**Laissés tels quels, volontairement**

| Sujet | Raison |
|---|---|
| Droits NTFS, clichés VSS | Limites assumées (LD-03, LD-04) |

Les notes de la section 1 n'ont pas été réévaluées : ce serait à faire après les essais sur machine virtuelle de TEST_PLAN.md.

## 1. Conclusion

Le moteur est rapide, sobre et bien écrit, et le cycle normal « sauvegarder puis restaurer » conserve contenu, dates, attribut lecture seule et flux alternatifs. **Mais la sauvegarde peut annoncer un succès alors que des données manquent ou sont périmées.** 19 problèmes sont confirmés par un test qui échoue, dont un critique : le miroir peut vider la sauvegarde d'un dossier dont l'emplacement a changé (WB-001).

À corriger avant toute optimisation : WB-001, 002, 003, 006, 007, 008, 012, 017 et 020.

| Critère | Note /100 | Éléments concrets |
|---|---:|---|
| Intégrité des données | 55 | Cycle normal vérifié par test. Mais fichiers périmés dits « à jour » (WB-002), purge à tort (WB-001, WB-003), fichier partiel sous son nom définitif (WB-020) |
| Fiabilité des sauvegardes | 57 | 100 000 fichiers sans échec ni écart. Mais exclusions muettes (WB-008), Vivaldi jamais trouvé (WB-017), `backup.json` écrasé s'il est illisible (WB-006) |
| Fiabilité des restaurations | 66 | Fichier temporaire systématique, relance sans recopie, fichiers plus récents gardés. Mais fichier local plus ancien écrasé sans copie (WB-007), pas de choix par dossier |
| Performances | 86 | Comparable à Robocopy sur les petits et moyens fichiers, 11 à 14 Mo de RAM. Restauration de petits fichiers deux fois plus lente que la copie directe (PF-01) |
| Robustesse | 65 | Destination retirée : signalée en 0,1 s. Mais aucun verrou (WB-018), vérification coupée déclarée bonne (WB-009, WB-010) |
| Compatibilité Windows | 62 | Chemins longs, Unicode, flux et OneDrive en ligne gérés. Lacunes sur les éditions et emplacements d'applications ; SMB, FAT, HDD et Windows 10 non testés ici |
| Qualité du code | 82 | `fmt` et `clippy -D warnings` sans remarque, écritures atomiques, COM libéré par RAII, erreurs commentées |
| Couverture des tests | 68 | 101 tests existants réussis, mais aucun des 19 problèmes n'était couvert ; pas de mesure de couverture disponible |
| Maintenabilité | 78 | 8 dépendances directes, modules cohérents ; `ops.rs` (1 921 lignes) et `copy.rs` (1 642) concentrent la logique |

Les notes sont un jugement d'expert appuyé sur ces éléments, pas le résultat d'un calcul.

## 2. Méthode et niveaux de preuve

| Catégorie | Identifiant | Sens |
|---|---|---|
| Bug confirmé | `WB-` | Un test affirme le comportement attendu et échoue sur la 4.4.3 |
| Constat de lecture | `CL-` | Le code l'établit, mais le scénario n'a pas été exécuté |
| Risque non reproduit | `RQ-` | Plausible, dépend d'un environnement absent ici |
| Limitation délibérée | `LD-` | Choix de conception ou limite imposée par Windows |
| Piste d'optimisation | `PF-` | Voir PERFORMANCE.md |
| Amélioration facultative | `AM-` | Utile, sans défaut constaté |

Reproduire :

```powershell
cargo test audit::
```

```powershell
cargo test audit:: -- --ignored
```

Sur la version auditée, la première commande vérifiait les garanties tenues et la seconde échouait 21 fois (19 problèmes, dont WB-002 et WB-010 en deux variantes). Depuis les corrections, la première les contient tous ; la seconde ne lance plus que les mesures.

`%TEMP%` est virtualisé quand les tests partent d'une application empaquetée (MSIX) : WB-005 y passe à tort. Les résultats ci-dessous viennent d'un dossier temporaire sur `D:`, hors d'AppData. L'ensemble a été rejoué deux fois avec le même résultat.

**Machine** : Windows 11 build 26300, Core Ultra 7 265KF (20 cœurs), 32 Go de RAM, deux SSD NVMe NTFS, Defender actif, compte non administrateur.

### Vérifications impossibles ici

Partage SMB, NAS, disque dur, clé USB, FAT32/exFAT, ReFS, BitLocker, coupure de courant réelle, disque plein réel, Windows 10, compte de domaine, élévation avec un autre compte, machine virtuelle, Vivaldi, Outlook, OneDrive synchronisé réel, restauration complète sur un poste neuf. L'interface a été lue et son démarrage chronométré, mais ses parcours n'ont pas été joués. Le profil utilisateur réel n'a pas été sauvegardé, pour ne pas manipuler de données personnelles.

## 3. Bugs confirmés

| ID | Gravité | Problème |
|---|---|---|
| WB-001 | **Critique** | Le miroir efface la sauvegarde d'un dossier dont l'emplacement a changé |
| WB-002 | Haute | Fichier modifié mais jugé « à jour » (ouvert, ou lien physique) |
| WB-003 | Haute | Le miroir s'exécute même quand la copie a échoué |
| WB-006 | Haute | `backup.json` illisible écrasé |
| WB-007 | Haute | Restauration : fichier local plus ancien écrasé sans copie |
| WB-008 | Haute | Fichiers exclus jamais comptés dans le rapport |
| WB-012 | Haute | Fichiers OneDrive en ligne : bilan annoncé « terminé » |
| WB-017 | Haute | Vivaldi cherché au mauvais endroit |
| WB-020 | Haute | Première copie écrite directement sous le nom définitif |
| WB-004 | Moyenne | Dossier « Nom. » confondu avec « Nom » |
| WB-005 | Moyenne | Destination dans la source non détectée à travers une jonction |
| WB-009 | Moyenne | Vérification annulée déclarée « aucun écart » |
| WB-010 | Moyenne | Source illisible ou absente comptée comme identique |
| WB-011 | Moyenne | `backup.json` « complet » alors que le bilan est « incomplet » |
| WB-018 | Moyenne | Deux instances simultanées se gênent |
| WB-013 | Faible | Bureau situé dans OneDrive copié deux fois |
| WB-014 | Faible | Nombre d'erreurs du rapport faux au-delà de 200 |
| WB-015 | Faible | Changement de même taille à moins de 2 s ignoré |
| WB-016 | Faible | Corbeille copiée avec la racine d'un disque |

Le test de chaque fiche se trouve dans [src/audit.rs](src/audit.rs) et porte son numéro (`wb001_…`). Il sert maintenant de test de non-régression.

### WB-001 — Le miroir efface la sauvegarde d'un dossier déplacé (critique)

- **Code** : `src/ops.rs:811-835` et `945-968`, `src/copy.rs:474-541`. **Fonction** : sauvegarde répétée.
- **Description** : le miroir retire de `Documents` tout ce qui manque dans la source actuelle, sans vérifier qu'il s'agit du même dossier que la fois précédente.
- **Cause** : l'ancien `source_path` n'est comparé que pour les dossiers vidés, pas avant `purge`.
- **Conditions** : même poste, même utilisateur, deux sauvegardes, et « Documents » redirigé entre-temps (OneDrive, stratégie de groupe, déplacement manuel).
- **Impact** : perte des fichiers restés à l'ancien emplacement, avec un bilan de réussite.
- **Preuve** : 20 fichiers sauvegardés, 0 restant ; bilan « Sauvegarde terminée : 1 copié(s) ».
- **Correction** : ne purger que si l'ancien et le nouveau `source_path` normalisés sont égaux ; sinon conserver et avertir.

### WB-002 — Fichier modifié jugé « à jour » (haute)

- **Code** : `src/copy.rs:358-383` (`walk`), `814-824` (`dst_state`). **Fonction** : sauvegarde incrémentale et vérification.
- **Description** : taille et date viennent de l'entrée de répertoire NTFS, qui peut être en retard sur le fichier.
- **Cause** : NTFS ne met à jour cette entrée qu'à la fermeture du fichier, et seulement pour le lien utilisé ([Microsoft](https://devblogs.microsoft.com/oldnewthing/20111226-00/?p=8813)).
- **Conditions** : fichier encore ouvert par l'application qui vient d'y écrire, ou modifié par un autre lien physique. Dans l'essai, la variante « ouvert » ne se produit plus si l'application force l'écriture (`FlushFileBuffers`).
- **Impact** : ancienne version gardée. La vérification par défaut relit la même information et ne voit rien.
- **Preuve** : deux tests ; « 0 copié(s), 1 déjà à jour » alors que le contenu a changé.
- **Correction** : pour un fichier que l'on s'apprête à juger « à jour », lire les métadonnées par un handle. Coût à mesurer, surtout en SMB ; commencer par les fichiers ayant plusieurs liens ou modifiés récemment ne suffit pas, car la date lue est justement fausse.

### WB-003 — Miroir après une copie en échec (haute)

- **Code** : `src/ops.rs:949-952`. **Fonction** : miroir.
- **Cause** : la boucle ignore `source_missing` mais pas `!r.ok()`, et passe avant la vérification.
- **Conditions** : fichier renommé puis verrouillé pendant la sauvegarde.
- **Impact** : l'ancienne copie est supprimée, la nouvelle n'existe pas. Le bilan indique bien « incomplète », mais la sauvegarde ne contient plus aucune version.
- **Preuve** : « plus aucune copie dans la sauvegarde ».
- **Correction** : ne pas purger un dossier dont la copie a eu un échec ; purger après la vérification.

### WB-004 — Dossier « Projet. » confondu avec « Projet » (moyenne)

- **Code** : `src/util.rs:93-110` (`long_path`). **Fonction** : tous les parcours.
- **Cause** : le préfixe `\\?\` n'est ajouté qu'à partir de 240 octets ; en dessous, Win32 retire le point final.
- **Conditions** : dossier créé par WSL, un NAS ou une archive, à côté d'un dossier de même nom sans point.
- **Impact** : son contenu n'est ni sauvegardé ni signalé. Avec une espace finale, l'échec est signalé (test `trailing_space_folder_is_saved`).
- **Preuve** : « Sauvegarde terminée : 2 copié(s) », fichier absent.
- **Correction** : toujours utiliser `\\?\` pour les accès aux fichiers.

### WB-005 — Destination dans la source à travers une jonction (moyenne)

- **Code** : `src/ops.rs:819`, `src/util.rs:138`. **Fonction** : contrôle avant copie.
- **Cause** : comparaison textuelle des chemins, sans résolution des jonctions, `subst` ou alias UNC. Seule la jonction a été testée.
- **Impact** : la sauvegarde se copie elle-même et remplit la destination.
- **Preuve** : 662 à 680 fichiers copiés pour 2 fichiers sources.
- **Correction** : comparer les chemins résolus (`GetFinalPathNameByHandleW`).

### WB-006 — `backup.json` illisible écrasé (haute)

- **Code** : `src/meta.rs:81-91`, `src/ops.rs:757-764`. **Fonction** : reprise d'une sauvegarde existante.
- **Cause** : l'erreur est journalisée, puis la sauvegarde continue. Une erreur de lecture (verrou, réseau) renvoie `None`, comme si le dossier n'était pas une sauvegarde.
- **Conditions** : fichier tronqué, verrouillé ou de format plus récent. L'interface et la console demandent une confirmation dans certains cas ; le moteur, non.
- **Impact** : la correspondance des dossiers de l'ancien poste est perdue ; ses fichiers existent encore mais ne sont plus restaurables par l'outil.
- **Preuve** : ancien fichier remplacé, « Sauvegarde terminée ».
- **Correction** : distinguer « absent » d'« illisible », refuser dans le second cas, garder l'ancien fichier en `backup.json.bak`.

### WB-007 — Fichier local plus ancien écrasé à la restauration (haute)

- **Code** : `src/copy.rs:1200-1212`. **Fonction** : restauration.
- **Cause** : seul un fichier local plus récent est conservé.
- **Conditions** : même nom, contenu différent, date locale antérieure.
- **Impact** : contenu du nouveau poste perdu. Le README annonce « Rien n'est supprimé à la restauration ».
- **Preuve** : contenu introuvable après une « Restauration terminée ».
- **Correction** : renommer la version locale en `.avant_winbackup`, comme les fichiers de configuration, et la compter au rapport.

### WB-008 — Exclusions muettes (haute)

- **Code** : `src/copy.rs:175-179` et `387-389`. **Fonction** : filtre et rapport.
- **Description** : fichiers cachés ou système, `.tmp`, `.cache`, liens symboliques et jonctions sont écartés sans autre trace que le journal détaillé, désactivé par défaut.
- **Impact** : des données masquées par l'utilisateur ou placées derrière une jonction disparaissent au changement de poste, alors que le rapport affirme « tous les fichiers sont présents et identiques ».
- **Preuve** : 1 fichier copié sur 4, aucune mention au rapport.
- **Correction** : compter les exclusions par motif et nommer les jonctions non suivies ; envisager de copier les fichiers cachés non système.

### WB-009 — Vérification annulée déclarée bonne (moyenne)

- **Code** : `src/ops.rs:618`, `997`, `1012-1021`, `1361-1374`. **Cause** : l'état « incomplet » est calculé avant la vérification et n'est revu que s'il y a des écarts.
- **Conditions** : clic sur Annuler pendant la vérification.
- **Impact** : le rapport écrit « Aucun écart » et `backup.json` dit « complète ».
- **Preuve** : `incomplete = false` après annulation.
- **Correction** : ajouter un état « vérification non terminée » au rapport et à `backup.json`.

### WB-010 — Source illisible comptée comme identique (moyenne)

- **Code** : `src/copy.rs:749-792` (`same_content` renvoie `true`), `src/ops.rs:618`. **Fonction** : vérification.
- **Conditions** : source verrouillée ou débranchée entre la copie et la vérification.
- **Impact** : contrôle non effectué, mais annoncé réussi.
- **Preuve** : deux tests, rapport « Aucun écart ».
- **Correction** : compter à part les fichiers « non vérifiés » et les erreurs de parcours.

### WB-011 — `backup.json` contredit le bilan (moyenne)

- **Code** : `src/ops.rs:820`, `997`. **Cause** : seuls les résultats de copie sont pris en compte, pas les erreurs du déroulement.
- **Conditions** : dossier refusé parce que la destination s'y trouve.
- **Impact** : à la restauration, aucun avertissement qu'un dossier demandé manque.
- **Preuve** : bilan « incomplète », fichier « complète ».
- **Correction** : dériver `Incomplete` du même état que le bilan.

### WB-012 — Fichiers OneDrive en ligne : bilan « terminé » (haute)

- **Code** : `src/ops.rs:516`, `557`, `src/gui/mod.rs:677`. **Fonction** : bilan.
- **Description** : ne pas copier ces fichiers est une limite documentée (LD-01). Le défaut est le bilan : un avertissement existe, mais le résumé et la pastille restent ceux d'une réussite.
- **Impact** : fichiers manquants découverts après le remplacement du poste si le nouveau n'utilise pas le même OneDrive.
- **Preuve** : 5 fichiers sur 6 non copiés, « Sauvegarde terminée : 1 copié(s) ». Attribut simulé, OneDrive réel non testé.
- **Correction** : afficher « Terminée, N fichiers en ligne non copiés » dans le résumé et la pastille.

### WB-013 — Bureau dans OneDrive copié deux fois (faible)

- **Code** : `src/ops.rs` (`build_mappings`). **Cause** : les sources imbriquées ne sont pas détectées.
- **Conditions** : Bureau ou Documents redirigé dans OneDrive, les deux cochés.
- **Impact** : temps et espace doublés pour ces fichiers. **Preuve** : 3 copies pour 2 fichiers.
- **Correction** : exclure du dossier parent la source déjà sauvegardée, en gardant la correspondance pour la restauration.

### WB-014 — Nombre d'erreurs faux au-delà de 200 (faible)

- **Code** : `src/copy.rs:936-941`. **Cause** : le total vient de la liste limitée.
- **Conditions** : plus de 200 échecs dans un dossier.
- **Impact** : gravité sous-estimée, et aucune liste complète hors journal détaillé. **Preuve** : « et 180 autre(s) » pour 300 erreurs.
- **Correction** : utiliser le compteur `failed` et écrire la liste complète dans un fichier séparé.

### WB-015 — Changement à moins de 2 s ignoré (faible)

- **Code** : `src/copy.rs:814-824`. **Cause** : tolérance prévue pour FAT, appliquée partout.
- **Conditions** : même taille et date décalée de moins de 2 s.
- **Impact** : ancienne version gardée. **Preuve** : `mode=1` au lieu de `mode=2`.
- **Correction** : tolérance selon le système de fichiers de destination, à valider sur un NAS.

### WB-016 — Corbeille copiée (faible)

- **Code** : `src/copy.rs:164-173`. **Cause** : `$RECYCLE.BIN` n'est pas exclu ; `System Volume Information` ne l'est pas non plus.
- **Conditions** : racine d'un disque ajoutée comme dossier.
- **Impact** : fichiers supprimés sauvegardés. Il est probable, mais non testé, que `System Volume Information` rende la sauvegarde toujours « incomplète ».
- **Preuve** : dossier présent dans la sauvegarde. **Correction** : exclure ces deux noms à la racine d'un volume.

### WB-017 — Vivaldi cherché au mauvais endroit (haute)

- **Code** : `src/profiles.rs:40`. **Cause** : chemin sous `AppData\Roaming` ; Vivaldi utilise `AppData\Local` ([aide de Vivaldi](https://help.vivaldi.com/article/full-reset-of-vivaldi/)).
- **Conditions** : tout poste avec une installation standard de Vivaldi.
- **Impact** : profil jamais proposé, alors que le README l'annonce pris en charge.
- **Preuve** : chemin comparé par test ; Vivaldi non installé ici. **Correction** : une ligne, `la.join(r"Vivaldi\User Data")`.

### WB-018 — Deux instances simultanées (moyenne)

- **Code** : aucun verrou dans le projet ; nom de fichier temporaire déterministe dans `src/copy.rs`.
- **Conditions** : deux sauvegardes vers le même dossier.
- **Impact** : une instance signale une sauvegarde incomplète. Aucun contenu abîmé n'a été observé, mais le test ne le recherche pas.
- **Preuve** : échec dans la plupart des passages (résultat variable). **Correction** : fichier verrou ouvert sans partage dans la destination.

### WB-020 — Fichier partiel sous son nom définitif (haute)

- **Code** : `src/copy.rs:1200-1205` (`via_temp = keep_newer || state != Missing`). **Fonction** : première sauvegarde.
- **Conditions** : processus tué ou poste éteint pendant la première copie d'un fichier.
- **Impact** : il reste un fichier de la bonne **taille** mais au contenu incomplet. La sauvegarde suivante le recopie, car sa date diffère. En revanche, si l'ancien poste n'est plus disponible, la restauration le reprend avec un simple avertissement général. Le README affirme qu'une copie interrompue ne laisse jamais de fichier à moitié écrit.
- **Preuve** : processus tué après 2 s ; trois fichiers de 2 Go à la taille exacte, identiques à la source sur les 490 premiers Mo environ seulement.
- **Correction** : passer par un fichier temporaire. **Ce choix a un coût** : sur 100 000 petits fichiers, la restauration (qui le fait déjà) prend 39 s contre 20 s en copie directe. Piste : fichier temporaire au-dessus d'un seuil, et journal des copies en cours pour les petits.

`WB-019` n'est pas attribué : l'hypothèse (essais interminables quand la destination disparaît) a été **infirmée** sur un lecteur `subst`, arrêt signalé en 0,1 s. Le cas SMB reste ouvert (RQ-03).

## 4. Constats établis par lecture, non exécutés

| ID | Gravité | Constat | Code | Correction proposée |
|---|---|---|---|---|
| CL-01 | Haute | Échecs d'export (imprimantes, Wi-Fi, réglages) journalisés au niveau Info : absents des problèmes du rapport | `src/ops.rs:1028-1064`, `src/extras.rs:181-229`, `686-719` | Niveau Avertissement |
| CL-02 | Haute | Un seul OneDrive proposé même si un compte personnel et un compte professionnel existent | `src/paths.rs:61-72` | Proposer chaque compte |
| CL-03 | Haute | Vérification par défaut limitée à la taille et à la date ; le README dit « chaque copie est vérifiée » | `src/copy.rs:1160` | Le préciser, proposer la relecture |
| CL-04 | Moyenne | Espace insuffisant : signalé, mais la copie continue jusqu'à remplir le disque (`C:` par défaut) | `src/ops.rs:913-934` | S'arrêter ou demander |
| CL-05 | Moyenne | Lectures de disque dans le fil de l'interface : gel probable si le NAS ne répond pas | `src/gui/actions.rs:114-115`, `src/gui/tab_backup.rs:38` | Fil séparé |
| CL-06 | Moyenne | Dossier personnalisé sur un lecteur absent du nouveau poste : pas de réaffectation possible | `src/ops.rs:113-125` | Choix du dossier à la restauration |
| CL-07 | Moyenne | Profils Firefox et Thunderbird hors du dossier `Profiles` non sauvegardés | `src/profiles.rs` | Lire `profiles.ini` et avertir |
| CL-08 | Moyenne | Application encore ouverte après la fermeture forcée : non signalée | `src/profiles.rs:98-123` | Revérifier et avertir |
| CL-09 | Moyenne | Menu Démarrer et barre des tâches remplacés sans copie de l'état précédent | `src/extras.rs` (`restore_taskbar`) | Garder l'ancien à côté |
| CL-10 | Faible | Copie de secours d'un fichier verrouillé : date non garantie, flux alternatifs perdus | `src/copy.rs:693-716` | Contrôler la taille, signaler |
| CL-11 | Faible | Nombre de threads et d'essais lus sans borne dans `winbackup.json` | `src/config.rs` | Borner |
| CL-12 | Faible | Mode console interactif : pas de restauration ni d'usage planifié | `src/cli.rs` | Option sans question |
| CL-13 | Faible | CI : toolchain `stable` mobile, pas de `--locked`, actions non figées par empreinte | `.github/workflows/ci.yml` | Figer |
| CL-14 | Faible | README : « ~5 Mo » pour 6,3 Mo ; valeurs cochées par défaut inexactes pour Edge, Wi-Fi et lecteurs | `README.fr.md:24`, `41-42` | Corriger |

## 5. Risques identifiés, non reproduits

| ID | Risque | Pourquoi il n'est pas confirmé |
|---|---|---|
| RQ-01 | Postes clonés sans Sysprep : même `MachineGuid`, donc nouveau poste pris pour l'ancien et miroir appliqué à sa sauvegarde. Potentiellement critique | Exige deux postes clonés |
| RQ-02 | Élévation avec un autre compte : le profil de l'administrateur est traité à la place de celui de l'utilisateur | Exige un second compte administrateur |
| RQ-03 | Partage SMB coupé en pleine copie : délais répétés fichier par fichier | Aucun partage disponible |
| RQ-04 | Coupure de courant ou retrait de clé juste après la fin : pas de `FlushFileBuffers`, donc contenu peut-être absent malgré une taille et une date justes | Exige une coupure réelle |
| RQ-05 | FAT32 : fichiers de plus de 4 Go refusés sans message dédié, décalage d'une heure possible | Aucun volume FAT |
| RQ-06 | Noms ne différant que par la casse : l'un remplace l'autre | Dossier sensible à la casse non créé |
| RQ-07 | Fichiers EFS stockés en clair à destination, sans avertissement (`COPY_FILE_ALLOW_DECRYPTED_DESTINATION`) | Non exécuté |
| RQ-08 | Dossier « OneDrive » restauré alors que OneDrive n'est pas configuré ou utilise un autre nom | Aucun poste neuf |

## 6. Limitations délibérées

| ID | Limitation |
|---|---|
| LD-01 | Fichiers OneDrive en ligne non téléchargés (documenté) |
| LD-02 | Mots de passe et cookies Chromium non repris : protégés par Windows, à ne pas contourner |
| LD-03 | Droits NTFS, dates des dossiers, compression et fichiers creux non conservés |
| LD-04 | Pas de cliché VSS : un fichier verrouillé en exclusif est signalé, pas copié |
| LD-05 | Une seule version conservée, sans historique |
| LD-06 | Liens symboliques et jonctions non suivis (leur silence est le défaut WB-008) |
| LD-07 | Programmes listés, pas réinstallés |

## 7. Cas particuliers du système de fichiers

| Cas | Résultat | Preuve |
|---|---|---|
| Unicode, emoji, fichier vide, lecture seule, date ancienne, flux alternatif | Conservé | Test |
| Chemins d'environ 400 caractères | Conservés (1 000 fichiers) | Mesure |
| Fichier verrouillé en exclusif | Signalé | Test |
| Fichier ouvert en partage | Copié, mais peut être jugé « à jour » à tort | WB-002 |
| Fichier caché, système, `.tmp`, `.cache` | Ignoré sans mention | WB-008 |
| Lien symbolique, jonction | Ignoré sans mention | WB-008 |
| Lien physique | Copié comme fichier indépendant | WB-002 |
| Nom finissant par une espace | Échec signalé | Test |
| Nom finissant par un point | Perdu en silence s'il a un homonyme | WB-004 |
| Fichier OneDrive en ligne | Ignoré avec avertissement | WB-012 |
| Fichier creux, compressé, EFS | Contenu copié, attribut perdu | Lecture |
| FAT32, exFAT, ReFS, SMB | Inconnu | Non testé |

## 8. Situations dégradées

| Situation | Comportement | Preuve |
|---|---|---|
| Destination retirée | Signalée en 0,1 s, sauvegarde incomplète | Test |
| Annulation pendant la copie | Marquée incomplète | Tests existants |
| Annulation pendant la vérification | Déclarée réussie | WB-009 |
| Processus tué | `backup.json` reste « incomplet », mais fichier partiel de taille exacte | WB-020 |
| `backup.json` abîmé | Écrasé | WB-006 |
| Fichier modifié pendant l'opération | Signalé | Test |
| Disque plein | Copie poursuivie jusqu'à l'échec | Lecture (CL-04) |
| Coupure réseau ou de courant | Inconnu | RQ-03, RQ-04 |

## 9. Navigateurs et messagerie

Constats de lecture, sauf mention contraire. Aucun profil réel n'a été copié.

| Application | État | Lacune |
|---|---|---|
| Chrome, Edge, Brave | Pris en charge | Canaux Beta, Dev et Canary absents ; Edge décoché par défaut |
| Opera | Pris en charge | Opera GX absent |
| Vivaldi | **Non fonctionnel** | WB-017 |
| Firefox | Pris en charge | Version Microsoft Store et profils personnalisés absents |
| Thunderbird | Pris en charge | Profils personnalisés absents (CL-07) |
| Outlook classique | Signatures et fichiers locaux ; `.ost` exclu à raison | Comptes et PST placés ailleurs non repris ni signalés |
| Nouvel Outlook | Non couvert | À mentionner dans le rapport |

## 10. Fonctions Windows

| Fonction | Avis (lecture) |
|---|---|
| Imprimantes, lecteurs réseau | Logique soignée ; échecs trop discrets (CL-01) |
| Wi-Fi | Clés exportables seulement avec des droits administrateur ; simple information sinon |
| Fond d'écran, icônes, affichage | Pris en charge |
| Barre des tâches, menu Démarrer | Format non documenté par Microsoft ; remplacement sans copie (CL-09) |
| Programmes | Liste et versions |
| Compte standard | Fonctionnement normal ; élévation avec un autre compte risquée (RQ-02) |
| Windows 10, comptes Microsoft ou de domaine | Non testés |

## 11. Interface, rapports et journaux

- **Bien** : confirmation avant fermeture, analyse préalable, interface inactive au repos (0 ms de processeur mesuré), 80 Mo de RAM.
- **À revoir** : bilan vert malgré des fichiers manquants (WB-012), rapport trop affirmatif (WB-008 à WB-010), gel possible (CL-05), pas de choix par dossier à la restauration.
- **Journal détaillé** : complet et peu coûteux (PERFORMANCE.md). Aucune raison de le réduire. Il est désactivé par défaut, donc le rapport doit se suffire à lui-même.

## 12. Rust, compilation et distribution

- `cargo fmt --check` et `cargo clippy --all-targets -- -D warnings` : aucune remarque.
- Tests avant ajout : 101 réussis, 0 échec, 4 ignorés (en debug et en Release).
- `unwrap` surtout dans les tests ; aucun plantage provoqué pendant l'audit. Le code `unsafe` se limite aux appels Windows ; il a été relu sans défaut trouvé, mais pas soumis à un outil dédié.
- 8 dépendances directes, 119 crates au total. `cargo audit` et l'outil de couverture ne sont pas installés : **vulnérabilités connues et taux de couverture non vérifiés**.
- Exécutable portable de 6 336 512 octets, sans installation. Les 5 dernières CI ont réussi. La 4.4.3 n'est pas publiée (dernière version : 4.4.2).

## 13. Comparaison avec d'autres outils

Seul Robocopy a été mesuré. Le reste vient de la connaissance générale de ces outils.

| Outil | Ce qu'il fait mieux | Ce que WinBackup fait mieux |
|---|---|---|
| Robocopy | Droits NTFS, reprise de gros fichiers, exclusions décomptées, automatisation | Profils, réglages Windows, restauration guidée, rapport lisible |
| FreeFileSync | Versions conservées, règles visibles, comparaison avant action | Changement de poste, navigateurs, imprimantes |
| FastCopy, TeraCopy | Vérification par empreinte | Gestion d'un poste entier |
| USMT | Migration de comptes et de droits, règles étendues | Aucun déploiement, usage sans administrateur |

Trois idées à reprendre : le décompte des exclusions de Robocopy, la conservation des fichiers remplacés de FreeFileSync, la vérification par empreinte de TeraCopy.

## 14. Améliorations facultatives

| ID | Amélioration |
|---|---|
| AM-01 | Restauration dossier par dossier, avec choix de l'emplacement |
| AM-02 | Empreintes enregistrées, pour contrôler une sauvegarde sans l'ancien poste |
| AM-03 | Écran « ce qui ne sera pas sauvegardé » avant de lancer |
| AM-04 | Mode console sans question, avec restauration |
| AM-05 | Reconstruction d'un `backup.json` perdu |
