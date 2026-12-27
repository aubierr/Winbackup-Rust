# Plan de test de WinBackup-Rust

Règle générale : données synthétiques uniquement, dans un dossier temporaire ou une machine virtuelle isolée.

## 1. Niveaux

| Niveau | Quand | Contenu |
|---|---|---|
| A. Automatique | À chaque modification | Format, clippy, tests unitaires, garanties de l'audit |
| B. Reproduction | À chaque nouveau bug | Test qui échoue avant la correction et réussit après |
| C. Machine virtuelle | Avant chaque version | Restauration sur poste neuf, coupures, comptes |
| D. Matériel | Avant une version qui touche au moteur | SMB, disque dur, USB, FAT |

## 2. Commandes

```powershell
cargo fmt --all -- --check
```

```powershell
cargo clippy --all-targets -- -D warnings
```

```powershell
cargo test --release
```

```powershell
cargo test audit:: -- --ignored
```

La dernière ne lance plus que les mesures : les tests `wb0xx`, corrigés, font partie de la suite normale et de la CI.

Lancés depuis une application empaquetée, pointer `TEMP` et `TMP` hors d'AppData (voir AUDIT.md, section 2).

## 3. Tests ajoutés par l'audit

| Test (`src/audit.rs`) | Rôle | État sur 4.4.3 |
|---|---|---|
| `round_trip_keeps_content_dates_streams_and_is_idempotent` | Cycle complet | Réussi |
| `file_changed_after_the_copy_is_reported` | Écart détecté | Réussi |
| `trailing_space_folder_is_saved` | Nom finissant par une espace | Échec signalé (sauvegardé depuis) |
| `lost_destination_is_reported_quickly` | Destination retirée | Réussi |
| `wb001` à `wb018`, `wb020` | Un problème confirmé chacun (deux tests pour 002 et 010) | Échec (réussis depuis) |
| `moved_source_stays_protected`, `stop_reason_is_not_a_cancellation`, `cloned_pc_is_another_install` | Ajoutés avec les corrections | Sans objet |
| `bench_engine`, `bench_cycle` | Mesures, sans effet sans variables d'environnement | Sans objet |

`wb018` accepte les deux issues correctes : sauvegardes l'une après l'autre, ou seconde refusée.

## 4. Tests automatiques à ajouter

| Priorité | Test | Vise |
|---|---|---|
| 1 | Processus tué à un instant aléatoire, puis reprise et comparaison complète | WB-020 |
| 1 | Restauration depuis une sauvegarde interrompue | WB-020 |
| 1 | Comparaison par empreinte de la source et du résultat sur une arborescence aléatoire | Intégrité |
| 1 | Échec simulé d'un export présent au rapport | CL-01 |
| 2 | Vrai dossier sensible à la casse avec `A.txt` et `a.txt` (exige WSL) | RQ-06 |
| 2 | Deux comptes OneDrive simulés | CL-02 |
| 3 | `backup.json` aléatoirement altéré : aucun plantage | WB-006 |
| 3 | Mesure de couverture (`cargo llvm-cov`) et `cargo audit` en CI | Qualité |

## 5. Machine virtuelle

À faire sur Windows 10 22H2 et Windows 11, avec instantané avant chaque scénario.

| N° | Scénario | Résultat attendu |
|---|---|---|
| V1 | Sauvegarde sur le poste A, restauration sur le poste B avec un autre nom d'utilisateur | Mêmes empreintes, dossiers au bon endroit |
| V2 | Poste B contenant déjà des fichiers du même nom, plus anciens et plus récents | Aucun contenu perdu |
| V3 | Clone sans Sysprep, puis sauvegarde dans le même dossier | Aucun fichier de A supprimé (RQ-01) |
| V4 | Compte standard, élévation avec un autre compte | Avertissement, bon profil (RQ-02) |
| V5 | Arrêt brutal de la machine pendant la copie, puis juste après la fin | Aucun fichier partiel pris pour bon (RQ-04) |
| V6 | Disque de destination plein | Arrêt clair, sauvegarde incomplète (CL-04) |
| V7 | Documents redirigé vers OneDrive entre deux sauvegardes | Anciens fichiers conservés |
| V8 | Compte Microsoft, puis compte de domaine | Même résultat |
| V9 | Volume BitLocker, puis déverrouillage absent | Erreur compréhensible |

## 6. Matériel et réseau

| N° | Scénario | À relever |
|---|---|---|
| M1 | Sauvegarde et restauration SMB, 1 Gb/s puis Wi-Fi | Temps, débit, écarts |
| M2 | Câble réseau débranché 10 s, puis définitivement | Durée avant l'arrêt (RQ-03), gel de l'interface (CL-05) |
| M3 | Disque dur : 1, 2, 4, 8 et 16 threads | Meilleur réglage |
| M4 | Clé USB exFAT, puis FAT32 avec un fichier de 5 Go | Message, dates (RQ-05) |
| M5 | Clé retirée sans éjection juste après la fin | Contenu relu sur un autre poste |
| M6 | NAS Linux avec noms finissant par un point ou une espace | Signalé ou copié |

## 7. Applications

Sur une machine de test, avec des profils créés pour l'occasion. Pour chacune : fermée, puis ouverte pendant la sauvegarde.

| Application | À contrôler après restauration |
|---|---|
| Chrome, Edge, Brave, Opera, Vivaldi | Favoris, historique, extensions, démarrage sans erreur de profil |
| Opera GX, Chrome, Edge et Brave Beta ou Canary | Dossier trouvé, version reconnue, profil restauré |
| Firefox (classique et Microsoft Store, et de l'un vers l'autre) | Favoris, mots de passe, profil par défaut |
| Thunderbird | Comptes, messages locaux, profil personnalisé |
| Outlook classique | Signatures, PST ouvrable |
| Nouvel Outlook | Absence de prise en charge annoncée |

## 8. Fonctions Windows et interface

- Imprimante partagée et IP, lecteur réseau connecté et hors ligne, Wi-Fi avec et sans droits administrateur.
- Fond d'écran sur deux écrans, icônes, échelle, épingles sous Windows 10 et 11.
- Annulation à chaque étape : copie, miroir, export, vérification.
- Fermeture de la fenêtre pendant une opération.
- NAS éteint au démarrage : la fenêtre doit rester utilisable.
- Bilan, pastille, rapport et `backup.json` doivent toujours dire la même chose.

## 9. Performances

Avec les jeux de PERFORMANCE.md : au moins trois répétitions, ordre alterné, une seule mesure à la fois. Une régression de plus de 15 % sur la médiane bloque la version. Une optimisation n'est acceptée que si tous les tests d'intégrité passent.

## 10. Critères de publication

1. Niveau A entièrement réussi.
2. Aucun problème critique ou de gravité haute ouvert, sauf acceptation écrite.
3. V1, V2, V5 et V7 réussis sur Windows 10 et 11.
4. Une ancienne sauvegarde 4.x se restaure avec la nouvelle version.
