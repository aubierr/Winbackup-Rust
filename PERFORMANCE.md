# Performances de WinBackup-Rust 4.4.3

Mesures du 26 décembre 2026, compilation Release. Les sections « Conclusion » et suivantes donnent la référence **avant** les corrections d'AUDIT.md ; la première compare **avant et après**.

## Avant et après les corrections

Même machine, mêmes données, `C:` vers `D:`. « Après » : une mesure par ligne, sauf mention contraire.

| Opération | Avant | Après |
|---|---:|---:|
| 100 000 petits, première sauvegarde | 10,6 s | **25,2 s** |
| Relance sans changement (2 mesures) | 0,55 à 0,56 s | **1,8 à 1,9 s** |
| Relance avec 200 fichiers modifiés | 0,57 s | 1,9 s |
| Restauration sur dossier absent | 39,8 à 40,2 s | 39,8 s |
| Restauration relancée | 1,8 s | 1,9 s |
| Ensemble de 10 Go, première sauvegarde | 24,7 s | 37,4 s |
| Ensemble de 10 Go, sans changement | 0,8 s | 2,1 s |
| Ensemble de 10 Go, avec relecture du contenu | 28,8 s | 33,8 s |
| Première sauvegarde avec journal détaillé | 10,9 s | 26,6 s |
| RAM max (sans relecture) | 11 à 14 Mo | 12 à 15 Mo |

**La sauvegarde est plus lente, volontairement.** Deux garanties en sont la cause :

- **Fichier temporaire pour chaque copie (WB-020)** : un arrêt brutal ne laisse plus de fichier incomplet sous son vrai nom. C'est le renommage final qui coûte, donc surtout avec beaucoup de petits fichiers.
- **Lecture de la taille et de la date réelles (WB-002)** : chaque fichier jugé « à jour » est ouvert une fois à la copie et une fois à la vérification. En SMB, ce coût n'est pas mesuré et peut être nettement plus élevé.

**Option « Forcer l'écriture sur le disque »** (désactivée par défaut) : sur un autre jeu de 100 000 petits fichiers, première sauvegarde en 8 min 14 s (1 mesure) contre 29,2 à 48,2 s sans elle (4 mesures). Le coût n'apparaît que sur la durée : un essai sur 5 000 fichiers ne montrait qu'un doublement. Ce jeu, placé dans un autre dossier, est plus lent que celui du tableau : ne pas comparer les deux. La version précédente du code y donne le même temps (29,8 et 30,0 s, mesures alternées).

Alternatives essayées pour le renommage, hors WinBackup, 20 000 petits fichiers, 16 threads, un seul passage :

| Méthode | Vers `D:` | Vers `C:` |
|---|---:|---:|
| Copie directe, sans garantie | 1,95 s | 4,06 s |
| Nom temporaire long (méthode retenue) | 4,65 s | 6,78 s |
| Nom temporaire court (8.3) | 4,86 s | 6,66 s |
| Dossier temporaire commun | non terminé | 67,89 s |
| Renommage par handle | non mesuré | 7,11 s |
| Renommage POSIX | non mesuré | 7,08 s |

Aucune ne fait mieux. La seule piste restante est un journal des copies en cours (PF-01).

## Conclusion

- **Sauvegarde locale : rien à gagner d'urgent.** WinBackup fait jeu égal avec Robocopy `/MT:16` sur les petits et moyens fichiers.
- **Restauration de petits fichiers : principal gisement.** 39 s pour 100 000 fichiers, contre 20 s en copie directe. C'est le prix du fichier temporaire, donc d'une garantie à ne pas retirer.
- **Ne pas dépasser 16 threads** : à 32, la copie de petits fichiers prend deux fois plus de temps.
- **Aucune conclusion pour SMB, disque dur ou USB** : non mesurés.

## Conditions

| Élément | Valeur |
|---|---|
| Processeur, mémoire | Core Ultra 7 265KF (20 cœurs), 32 Go |
| Source | `C:`, NVMe Crucial T700, NTFS |
| Destination | `D:`, NVMe Force MP510, NTFS |
| Système | Windows 11 build 26300, Defender actif |
| Données | Synthétiques et aléatoires, dossiers temporaires hors d'AppData |

**Limites à garder en tête** : la source était le plus souvent déjà en mémoire cache, qu'on ne peut pas vider sans droits administrateur. Les écritures ne sont pas forcées sur le disque : les débits élevés mesurent en partie la RAM. Les mesures ont été faites l'une après l'autre pour ne pas se fausser. Les résultats donnés sur une seule mesure sont signalés.

## Jeux de données

| Jeu | Fichiers | Volume |
|---|---:|---:|
| Petits (0,2 à 8 Ko) | 100 000 | 410 Mo |
| Moyens (0,2 à 2 Mo) | 3 000 | 3,31 Go |
| Gros (2 Go) | 3 | 6,44 Go |
| Profond (30 niveaux, environ 400 caractères) | 1 000 | 2 Mo |
| Ensemble | 104 003 | 10,16 Go |

## Cycle complet

| Opération | Temps | Débit | RAM max |
|---|---:|---:|---:|
| 100 000 petits, première sauvegarde (2 mesures) | 10,6 s | 9 500 fichiers/s | 12 Mo |
| Relance sans changement (2 mesures) | 0,55 à 0,56 s | 180 000 fichiers/s | 12 Mo |
| Relance avec 200 fichiers modifiés | 0,57 s | | 11 Mo |
| Restauration sur dossier absent (2 mesures) | 39,8 à 40,2 s | 2 500 fichiers/s | 13 Mo |
| Restauration relancée | 1,8 s | | 13 Mo |
| Ensemble de 10 Go, première sauvegarde (1 mesure) | 24,7 s | 412 Mo/s | 12 Mo |
| Ensemble de 10 Go, sans changement (1 mesure) | 0,8 s | | 12 Mo |
| Ensemble de 10 Go, avec relecture du contenu (1 mesure) | 28,8 s | 20,3 Go lus | 46 Mo |

Répartition d'une relance sans changement : copie 0,2 s, miroir 0,1 s, vérification 0,2 s. L'énumération seule de 100 000 fichiers prend 0,07 s.

## Nombre de threads

Copie de `C:` vers `D:`, moteur seul.

| Threads | 100 000 petits | 3 000 moyens |
|---:|---:|---:|
| 1 | 32,3 s | non mesuré |
| 4 | 14,8 s | 1,95 s |
| 8 | 10,7 et 12,2 s | 1,85 à 2,01 s |
| **16 (réglage SSD actuel)** | 10,9 et 12,8 s | 1,73 et 1,79 s |
| 32 | 23,1, 23,6 et 24,0 s | 1,95 s |

Le premier passage sur les fichiers moyens a pris 5,0 s à 16 threads. Il s'agissait de la première lecture de la source ; il est écarté de la comparaison, mais il est plus proche d'un usage réel.

**Le réglage actuel de 16 threads est bon.** De 8 à 16, l'écart est dans le bruit de mesure.

## Comparaison avec Robocopy

`/E /MT:16 /COPY:DAT /R:0 /W:0`, sans affichage.

| Cas | WinBackup (16) | Robocopy |
|---|---:|---:|
| Petits, `C:` vers `D:` | 10,9 à 12,8 s | 13,8 s |
| Petits, `D:` vers `C:` | 20,1 et 20,2 s | 19,3 s |
| Moyens | 1,73 et 1,79 s | 1,83 et 1,87 s |
| Gros (1 mesure chacun, non concluant) | 7,6 s | 5,7 s |
| Profond (1 mesure chacun) | 0,43 s | 0,37 s |
| Petits, sans changement | 0,24 s (moteur) | 0,07 s |

L'écart sur les gros fichiers demande plusieurs répétitions avant toute décision : une seule mesure, et le cache d'écriture du SSD varie.

## Relecture du contenu

| Cas | Temps |
|---|---:|
| 100 000 petits, premier passage après la copie | 27,5 s |
| 100 000 petits, second passage | 1,05 s |
| 3 000 moyens | 3,5 s |
| 3 gros | 2,2 s |

L'écart entre les deux passages vient peut-être de l'analyse antivirus des fichiers neufs ; ce n'est pas démontré. Relire juste après la copie contrôle surtout la mémoire cache : pour prouver l'état du disque, il faut une lecture sans cache.

## Journal détaillé

| Opération sur 100 000 petits | Sans | Avec |
|---|---:|---:|
| Première sauvegarde | 10,6 s | 10,9 s |
| Relance sans changement | 0,56 s | 1,02 s |

Coût négligeable. **Aucune raison de réduire le journal.**

## Pistes

| ID | Piste | Constat | Avis |
|---|---|---|---|
| PF-01 | Sauvegarde et restauration : éviter un renommage par petit fichier | 25 s contre 11 s, 39 s contre 20 s | Prioritaire, seulement avec une protection équivalente (journal des copies en cours) |
| PF-02 | Conserver le plafond de 16 threads | 32 threads doublent le temps | Fait : 64 au plus dans le fichier de réglages, et 16 en automatique |
| PF-03 | Lister la destination par dossier au lieu d'ouvrir chaque fichier | 0,24 s contre 0,07 s pour Robocopy | Gain nul en local, peut-être fort en SMB ; mesurer d'abord. Attention à WB-002 |
| PF-04 | Parcourir la source une fois au lieu de quatre au plus | 0,07 s par passage | Seulement si SMB ou disque dur le justifie |
| PF-05 | `CopyFile2` à la place de `CopyFileExW` | Non mesuré | Aucun bénéfice démontré : ne pas changer |
| PF-06 | Régler séparément source et destination (SSD vers USB) | Lecture du code | À mesurer sur une vraie clé |

## Parallélisme par support

| Support | Réglage actuel | Statut |
|---|---|---|
| SSD NVMe | 16 | Validé ici |
| SSD SATA | 16 | Non mesuré |
| Disque dur, support inconnu | 8 | Non mesuré ; valeur peut-être trop élevée |
| Réseau rapide | 8 | Non mesuré |
| Réseau sous 500 Mb/s | 4 | Non mesuré |
| USB | Selon le type détecté | Non mesuré |

## Démarrage et exécutable

Le handle de fenêtre apparaît après 202 ms au premier lancement, puis 26 à 28 ms. Ce n'est pas le temps du premier affichage complet, qui n'a pas été mesuré. Au repos : 80 Mo de RAM, 0 ms de processeur sur 2 s. Exécutable : 6,3 Mo.

## Non mesuré

Sauvegarde et restauration SMB, disque dur, USB, SSD SATA, profil utilisateur réel, plusieurs dizaines de Go (maximum atteint : 10 Go), cache froid garanti.

## Refaire les mesures

```powershell
$env:WB_SRC='C:\essai\source'; $env:WB_DST='D:\essai\copie'; $env:WB_THREADS='16'; cargo test --release audit::bench_engine -- --ignored --nocapture
```

```powershell
$env:WB_SRC='C:\essai\source'; $env:WB_DST='D:\essai\sauvegarde'; cargo test --release audit::bench_cycle -- --ignored --nocapture
```

`WB_MODES` choisit les étapes, `WB_LOG=1` active le journal détaillé, `WB_CONTENT=1` la relecture. **Attention** : l'étape `restauration` écrit dans `WB_SRC` ; n'y mettre que des données d'essai.
