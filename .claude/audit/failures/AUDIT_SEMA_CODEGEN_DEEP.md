# Audit profond — `axle_sema` & `axle_codegen` — **consolidé dans AUDIT_SEMA_CODEGEN.md**

> Cet audit profond a été élagué après landing des Waves W2/W3 partielles. Le contenu résiduel non-doublon avec `AUDIT_SEMA_CODEGEN.md` est synthétisé ci-dessous. Pour le détail historique, voir l'historique git de ce fichier.

## Items spécifiques au DEEP audit (non couverts ailleurs)

### Bugs invalidés par l'audit profond

- §2.1 — « `synchronized` + tail-expression leak le mutex » → **NON-BUG** (Synchronized est un statement, jamais une expression). Trace conservée pour ne pas réintroduire le claim.
- §2.2 — « Field/Index writes ne flushent pas `heap_ptr_cache` » → **NON-BUG** (le cache n'index que les locals/params, pas les pointeurs heap dérivés ; le `_ => {}` est intentionnel et documenté à `assignment/assign.rs:75-83`).
- §2.4 — « defer perdu sur throw caught » → **NON-BUG** (defer est function-scoped, flushé sur lower_return ; le throw caught route vers exit_bb puis continue le flow normal).
- §2.5 — « break dans synchronized saute le cleanup » → réfuté par l'arrivée du `Cleanup::MutexUnlock` dans `synchronized.rs:29-31` (les chemins break/continue passent par `emit_pending_cleanups`).

### Bugs structurels confirmés (à priorité plus basse — non urgent)

- §3.6 — `EscapeCollector` traite `Lambda` comme leaf : **bombe à retardement** quand le codegen lambda atterira. Pas de reproducteur aujourd'hui (lambda codegen est `Unsupported`). À ouvrir avec le futur travail lambda. Couvert dans `axle_unfinished_audit.md` §3.

- §3.7 — `MAX_LOOP_ITERS = 8` widen silencieusement après cap — sound mais aucune diag à la cap. Émettre un warning (E0xxx) quand on sort sans avoir convergé.

### Reste : tout est dans `AUDIT_SEMA_CODEGEN.md`

Voir : LowerCtx découpe, SemaProgram câblage, panics→Result, NamingCache helpers typés, peelers consolidation, IdTable freeze always-on, param_analysis leak, struct_init sentinelle u32::MAX, 4 entrées publiques.
