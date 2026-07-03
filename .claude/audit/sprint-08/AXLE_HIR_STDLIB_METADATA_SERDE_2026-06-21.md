# AXLE_HIR_STDLIB_METADATA_SERDE — résiduel ouvert

> Rapport réduit à son seul item ouvert (statut 2026-07-04). Les 5
> autres findings sont résolus et retirés — preuves dans l'historique
> git de ce fichier.

## F5 — Lookups linéaires O(M) dans `StdlibMetadata` (S4, mesurer avant d'agir)

Les résolutions par nom (`lookup_function`, recherches de classe par
module) restent des scans linéaires sur les vecteurs du blob décodé.
`find_class_any_module` est indexé, mais pas le reste.

**Condition d'action** : uniquement si `--timings` montre ces lookups
dans le budget sema d'une compilation réelle (stdlib ≈ centaines
d'entrées — un scan est probablement invisible). Ne pas indexer à
l'aveugle : chaque index ajoute un invariant de cohérence à maintenir
au décodage.
