# Feuille de route proposée

**Lots 1 à 4 : faits le 26 décembre 2026**, non publiés (détail dans AUDIT.md, section 0). Seul reste du lot 4 : la fenêtre « Renommer » lit encore le disque dans le fil de l'interface (CL-05).

**Reste à faire** : essais du lot 5 sur machine virtuelle et matériel réel, avant toute publication ; puis lots 6 et 7. Les tableaux ci-dessous gardent la trace du plan d'origine.

Taille : S = quelques lignes, M = une fonction ou deux, L = plusieurs modules.

## Lot 1 — Ne plus perdre de données (à faire en premier)

| Ordre | ID | Correction | Taille | Risque de la correction |
|---:|---|---|---|---|
| 1 | WB-001 | Purger seulement si la source est la même que la fois précédente | S | Des fichiers anciens peuvent rester : sans danger |
| 2 | WB-003 | Pas de purge pour un dossier en échec ; purge après la vérification | S | Idem |
| 3 | WB-006 | Refuser un `backup.json` illisible, garder un `.bak` | M | Une confirmation de plus |
| 4 | WB-007 | Garder le fichier local remplacé en `.avant_winbackup` | M | Fichiers supplémentaires sur le nouveau poste |
| 5 | WB-020 | Plus de fichier partiel sous le nom définitif | M | Ralentit les petits fichiers : mesurer |
| 6 | WB-002 | Lire les métadonnées réelles avant de juger « à jour » | M | Ralentit l'incrémental, surtout en SMB : mesurer |

## Lot 2 — Un bilan qui dit la vérité

| ID | Correction | Taille |
|---|---|---|
| WB-009, WB-010, WB-011 | Un seul état final pour le bilan, le rapport et `backup.json` ; ajouter « non vérifié » | M |
| WB-008 | Compter les exclusions par motif et nommer les jonctions | M |
| WB-012 | Fichiers en ligne visibles dans le résumé et la pastille | S |
| WB-014 | Nombre réel d'erreurs et liste complète dans un fichier | S |
| CL-01 | Échecs d'export en avertissement | S |
| CL-03, CL-14 | README conforme au comportement | S |

## Lot 3 — Ne rien oublier

| ID | Correction | Taille |
|---|---|---|
| WB-017 | Chemin de Vivaldi | S |
| CL-02 | Tous les comptes OneDrive | M |
| CL-07 | Profils Mozilla hors du dossier habituel | M |
| WB-004 | Préfixe `\\?\` systématique | M |
| CL-08 | Avertir si une application reste ouverte | S |

WB-017 tient en une ligne et peut partir avec le lot 1.

## Lot 4 — Robustesse

| ID | Correction | Taille |
|---|---|---|
| WB-005 | Comparer les chemins résolus | M |
| WB-018 | Verrou dans la destination | S |
| CL-04 | S'arrêter quand la place manque | S |
| CL-05 | Accès disque hors du fil de l'interface | M |
| CL-11 | Borner les réglages | S |
| WB-013, WB-015, WB-016 | Sources imbriquées, tolérance de date, corbeille | M |
| CL-09, CL-10, CL-13 | Copie de l'ancien menu, copie de secours, CI figée | M |

## Lot 5 — À vérifier avant de décider

Des protections existent déjà pour RQ-01, RQ-02 et RQ-03, mais sans essai réel. À reproduire (TEST_PLAN.md, sections 5 et 6) : RQ-01 (postes clonés), RQ-02 (élévation), RQ-03 (SMB coupé), RQ-04 (coupure de courant). **RQ-01 est le plus important** : s'il se confirme, il devient critique et passe dans le lot 1.

## Lot 6 — Performances

Après le lot 1, jamais avant.

1. PF-01 : petits fichiers, à la restauration et maintenant aussi à la première sauvegarde (WB-020). Un simple changement de nom ou de méthode de renommage n'apporte rien (mesuré) : il faut un journal des copies en cours.
2. Mesures SMB, disque dur et USB.
3. PF-03 et PF-04, seulement si ces mesures le justifient.

À ne pas faire : augmenter le nombre de threads, passer à `CopyFile2` sans mesure, alléger le journal détaillé.

## Lot 7 — Évolutions facultatives

AM-01 (restauration par dossier) apporte le plus à l'usage, suivi d'AM-03 (ce qui ne sera pas sauvegardé) et d'AM-02 (empreintes).

## Décisions

| Sujet | Choix retenu |
|---|---|
| Fichiers cachés | Copiés, sauf ceux marqués « système » |
| Coût de WB-020 sur la première sauvegarde | Accepté pour tous les fichiers : l'intégrité passe avant. Journal des copies en cours à étudier (lot 6) |
| Relecture du contenu | La proposer clairement avant un changement de poste, sans l'imposer |
