# Bugs — Wildcards dans les walkers HIR (anti-exhaustivité) — reliquat

S1-004 / S1-005 / S2-010 fermés (classifieurs exhaustifs `axle_hir` déjà en place). Living
état : `.claude/roadmap/remaining.md` §0.05.

## Ouvert — refactor choke-points (différé : latent + haut risque)

Les watchdogs `check_no_hir_stmt_walk_wildcard.sh` / `check_no_manual_full_hir_walk.sh` exemptent
tout `match` dans un `impl HirVisit*`. Donc l'ajout d'un variant HIR casse le build **uniquement**
dans `axle_hir::visitor` (la descente), et chaque analyse **avale silencieusement** le nouveau
variant dans son bras `_ =>` avec le traitement par défaut. **Latent** : aucun trou déclenchable
sur l'ensemble actuel de variants (les deux derniers ajoutés, `MatchType`/`ReclaimSlot`, ont été
gérés). S'arme au prochain ajout de variant.

**Sites** (tous `_ =>` dans un `impl HirVisit*`) : `hir_passes/escape/collector.rs` (S1 stack-escape),
`hir_passes/escape/arena/escape.rs` (S1 arène-escape), `hir_passes/drop_insertion/{collectors,handle_stmt}.rs`
(S1 move-out / S2 boucle+en-tête-throwant), `hir_checks/async_check.rs` + `double_await.rs` +
`flow/break_continue.rs` + `flow/definite_assignment.rs` (S2 async/loop/branche).

**Fix (recommandation principale du rapport)** : généraliser le pattern déjà adopté pour les
branches (`HirExpr::as_control_flow()` + `for_each_branch`) à toutes les catégories sémantiques —
classifieurs **exhaustifs sans `_`** dans `axle_hir` (L1), lus par les analyses :
`for_each_escape_child`/`escape_positions()`, `move_into_owner_targets()`, `is_loop()`,
`is_suspension_point()`, `is_suspend_protected_scope()`. Un nouveau variant casse le build *là* et
force une décision unique. **À faire classifieur-par-classifieur** (chacun indépendamment utile) —
ne pas déstabiliser les walkers sûreté-mémoire d'un bloc. Complément tooling : une 3ᵉ passe de
watchdog qui, dans un `impl HirVisit*`, flagge un `match &{stmt,expr}.kind` énumérant ≥3 variants
dont ≥1 bras de boucle terminé par `_ =>`, sauf via un classifieur whitelisté.
