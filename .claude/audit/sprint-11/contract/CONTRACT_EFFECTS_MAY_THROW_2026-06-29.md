# Contrat sema↔codegen — Effets / may_throw

**Date:** 2026-06-29
**Lens:** CONTRAT pour les EFFETS / `may_throw`. Sema stampe `may_throw`
(et les faits d'effet/tail) sur les fonctions ; codegen les lit pour
décider s'il émet un post-call exception poll / une cleanup edge et si une
fonction porte `nounwind`. On audite la **complétude** (tout call/fn qui
peut throw est taint — y compris cibles Import/Lambda/TraitMethod/Await) et
le **drift** (codegen émettant des checks à partir de sa propre
re-dérivation). Audit de consolidation : lecture seule, aucune édition, on
ne touche pas le contrat de test. Citations `fichier:ligne`, faits
incertains marqués `(à confirmer)`.

---

## Résumé

Le fait `may_throw` est stampé en **un seul endroit** :
`hir_analyses::may_throw::compute` (`crates/axle_sema/src/hir_analyses/may_throw.rs:57`),
qui écrit à la fois `HirProgram::may_throw: HashSet<FunctionId>` (la table
canonique, `:169`) et le miroir par-fonction `HirFunction.may_throw: bool`
(`:167`) dans la même boucle (single writer, lockstep). Codegen ne
re-dérive jamais le fait : tous les consommateurs passent par
`ProgramCodegen::callee_may_throw` → `HirProgram::may_throw_for`
(`crates/axle_codegen/src/hir_codegen/ctx/program_codegen.rs:249`,
`crates/axle_hir/src/program/queries.rs:74`). **CONV-001 est respecté** :
aucun `fn(&HirExpr)->bool` de throwing-ness dans codegen, aucun walker HIR
côté backend. Le `BodyScanner` qui calcule le fixpoint vit en sema via
`HirVisit` (`may_throw.rs:224`).

La passe est un point fixe `O(N+E)` sur le graphe d'appels inverse, avec
résolution précise des `Method` (`method_lookup`), `Constructor`
(`ctor_lookup`), et des allocations `new Foo()` (`record_ctor_edge`,
`:211`) — sans quoi un constructeur throwant verrait son exception
avalée. Les cibles non résolues (`TraitMethod`, méthode/ctor manquant) sont
taint conservativement (`unresolvable = true`).

**Le trou principal trouvé** : le chemin `await` / `.timeout()` est
correctement taint en sema (`direct_throw = true` sur
`Await`/`AwaitTimeout`, `may_throw.rs:239-244`) et émet bien son poll en
codegen, **mais avec `call_id = None`** (`await_op.rs:63,169,210`), et le
collecteur de cleanup sema (`CallIdCollector`) **n'inclut jamais les nœuds
`Await`** (`walker_ops.rs:372-379`). Conséquence : sur l'edge d'unwind d'un
`await` throwant dans une frame sans `try` englobant, les locals `owned`
vivants au site **fuient** — alors que les sites `Call`/alloc, eux, voient
leurs cleanups re-émis. C'est une asymétrie de contrat = fuite mémoire sur
le chemin exceptionnel (S1, à confirmer par repro runtime).

Le reste est sain mais porte deux dérives documentaires/conceptuelles
(S3) : le doc-comment de `callee_may_throw` annonce un fallback
pessimiste (`missing → true`) que le code contredit (`contains → false`),
et la polarité de sécurité du même verdict `may_throw` diffère entre le
poll (skip-on-false, anti-conservateur) et `nounwind` (off-on-true,
conservateur), ce qui révèle que `may_throw` conflate « peut stasher une
exception » et « peut unwind la stack LLVM » — dans le modèle polling rien
n'unwind, donc les fns Axle `may_throw` pourraient aussi être `nounwind`
(optimisation manquée).

---

## Matrice de couverture

| Construct throwant | Taint sema (`may_throw`) | Source du taint | Poll codegen | Cleanup unwind (owned locals) | `nounwind` |
|---|---|---|---|---|---|
| `throw` stmt direct | ✅ | `direct_throw` (`may_throw.rs:226`) | n/a (le throw lui-même ne poll pas ; les callers pollent) | via le throw lowering | Axle: OFF (`declare.rs:209`) |
| clause `throws T` | ✅ | `!f.throws.is_empty()` (`:135`) | callers via poll | — | Axle: OFF / Native: ON |
| `Call(Function(id))` throwant | ✅ transitif | edge `callees.insert(id)` (`:258`) | gated `callee_may_throw` (`calls.rs:148-153`) | stampé (Call id, `CallIdCollector:374`) | — |
| `Call(Method{class,method})` | ✅ transitif | `method_lookup` (`:266`) | gated (`calls.rs:64-65`) | stampé (Call id) | — |
| `Call(Constructor(ty))` | ✅ transitif | `ctor_lookup` (`:275`) | path `heap_alloc` | stampé | — |
| `new Foo()` (`HeapAlloc`/`Stack`/`Shared`/`ArenaAlloc`) | ✅ transitif | `record_ctor_edge` (`:250-253`) | gated `callee_may_throw(ctor_fid)` (`heap.rs:251`) | stampé (alloc id, `CallIdCollector:375-378`) | — |
| `Call(TraitMethod{..})` | ✅ conservateur | `unresolvable=true` (`:294-300`) | **inconditionnel** (`trait_dispatch.rs:146`) | stampé `Some(expr_id)` | caller: OFF |
| `await` / `await.timeout()` | ✅ conservateur | `direct_throw` sur `Await`/`AwaitTimeout` (`:239-244`) | **inconditionnel** (`await_op.rs:63,169,210`) | **`None` → AUCUNE re-émission ⇒ FUITE** | caller: OFF |
| Native fn (`throws E`) | ✅ | `!f.throws.is_empty()` (`:135`) | callers via poll | — | **ON malgré may_throw** (`declare.rs:205`) — correct (polling) |
| Native fn (`throws` vide) | ❌ (correct) | contrat FFI (`:17-28`) | skip | — | ON |
| `Builtin` / `VectorBuiltin` | ❌ (correct) | jamais throwant (`:301-311`) | bypass `lower_llvm_call` | — | — |
| `Lambda` / `Import` | ❌ | jamais en codegen (`:304`) | rejeté (`calls.rs:96-99`) | — | — |

Consommateurs codegen recensés (tous lisent le champ, zéro re-dérivation) :
- `expr/calls.rs:148-153` — skip-the-poll sur `Function`/`Method`.
- `alloc/heap.rs:251-257` — poll du ctor gated sur `callee_may_throw(ctor_fid)`.
- `alloc/transitions.rs:94` — poll `Some(node_id)`.
- `expr/trait_dispatch.rs:146` — poll inconditionnel sur le merge.
- `concurrency/await_op.rs:63,169,210` — poll inconditionnel `None`.
- `functions/declare.rs:200-213` — `nounwind` (`apply_nounwind_if_pure`).
- `optimization/attrs/runtime_attrs.rs` — `nounwind`/`cold`/`readonly` des helpers runtime (`HAS_EXCEPTION`, `TAKE_EXCEPTION`, `THROW`, `NATIVE_THROW`, `UNHANDLED_EXCEPTION`).

---

## Findings

### F1 — [S1] `await` throwant : fuite des locals `owned` sur l'edge d'unwind

**Faits.** `may_throw.rs:239-244` taint la fonction awaitante (`direct_throw`
sur `Await`/`AwaitTimeout`), et le commentaire `await_op.rs:58-62` confirme
que le verbe peut lever `TimeoutException` / `IllegalStateException` /
ré-émettre l'exception d'une coroutine finie exceptionnellement. Le poll
est donc émis (`await_op.rs:63,169,210`). **Mais** il est appelé avec
`call_id = None`. Sur l'edge d'unwind sans `try` englobant,
`emit_post_call_unwind_check` exécute `emit_finallies_above_depth(0)` puis
`emit_call_site_unwind_cleanups(cg, None)` qui est un **no-op** sur `None`
(`post_call_check.rs:176-178`), puis `emit_unwind_propagation`. Or sema ne
stampe de toute façon **aucun** cleanup pour un nœud `Await` : le
`CallIdCollector` n'énumère que `Call`/`HeapAlloc`/`StackAlloc`/`ArenaAlloc`/
`SharedAlloc` (`walker_ops.rs:372-379`). Donc même si `await` passait son
`expr.id`, `call_site_unwind_cleanups.get(&id)` retournerait `None`.

**Conséquence.** Un `owned<T>` (ou tout local à drop) vivant au site d'un
`await` qui lève, dans une fonction sans `try`, **n'est pas libéré** sur le
chemin de propagation — fuite mémoire silencieuse. Les sites `Call`/alloc
ne souffrent pas du problème (ils sont stampés et passent `Some(id)`).
C'est exactement l'asymétrie de contrat que le lens cherche : le fait
`may_throw` est complet (await est taint), mais le **fait corollaire**
nécessaire à l'edge — `call_site_unwind_cleanups` — ne couvre pas await.

**Direction du fix (hors scope code).** Étendre `CallIdCollector`
(`walker_ops.rs:372`) à `Await`/`AwaitTimeout` et faire passer `expr.id` au
lieu de `None` dans `await_op.rs`. (à confirmer par un sample compile-run :
`owned` local + `await` d'une coroutine throwante dans une fn try-less,
observer la fuite via le harness anti-double-free / valgrind.)

### F2 — [S3] Doc-drift : `callee_may_throw` annonce un fallback `true`, le code retourne `false`

`program_codegen.rs:246-248` documente : « Wraps `hir.may_throw_for(fid)`
with a pessimistic fallback — sema marks every native / unresolved fn as
may-throw, so a missing entry conservatively reports `true`. » Mais
`may_throw_for` est littéralement `self.may_throw.contains(&id)`
(`queries.rs:74-76`), qui retourne **`false`** pour un id absent — et son
propre doc le dit (`queries.rs:69-70` : « Returns `false` when the analyzer
has not run yet »). Les deux commentaires se contredisent frontalement.

La sûreté réelle ne vient PAS d'un fallback de la query mais du fait que
`compute` stampe *toutes* les fonctions de `program.functions` (`:166-169`)
et seed les native/unresolvable dans le set. Pour un id absent du set, le
verdict est `false` → **skip du poll** (direction anti-conservatrice, cf.
F3). Le commentaire de `callee_may_throw` est donc faux et trompeur sur la
polarité de sûreté (CONV-031/035 : doc qui ment). À corriger en décrivant
l'état réel : « missing/non-stampé ⇒ `false` ⇒ skip ; la conservativeness
est assurée par le seeding de sema, pas par cette query ».

### F3 — [S2] Polarité de sûreté divergente du même verdict `may_throw` (poll vs nounwind)

Le même booléen est lu avec deux polarités de sûreté opposées :

- **Poll** (`calls.rs:148-151`) : `skip_check = Some(id) => !callee_may_throw(id)`.
  Un verdict `false` ⇒ **on saute le poll**. Si jamais une fn throwante
  ressortait `false` (analyse non lancée, HIR partiel, fid hors
  `program.functions`), l'exception stashée serait **avalée** au runtime
  (miscompile S1-class). Direction **anti-conservatrice**.
- **`nounwind`** (`declare.rs:209-212`) : `if callee_may_throw(f.id) { return; }`
  — un verdict `false`/manquant **laisse `nounwind` OFF**. Direction
  **conservatrice** (au pire on garde des unwind tables inutiles).

Le filet de sécurité unique est « `compute` a tourné et a stampé toute fn
throwante ». C'est vrai dans le pipeline nominal (la passe est dans
`SemaPipeline` après `slot_class`), mais le LSP tourne sema en preset
réduit (`for_lsp()`) — `(à confirmer)` que `may_throw::compute` y est
exécutée ; si non, le LSP n'émet pas de codegen donc l'impact est nul, mais
la fragilité structurelle demeure : aucun garde-fou n'empêche un appelant
futur de consulter `callee_may_throw` sur un HIR pré-analyse et de droper
silencieusement le poll. Recommandation : documenter l'invariant de phase
(la passe `may_throw` *doit* avoir tourné avant tout codegen) à côté de
`may_throw_for`, et envisager un `debug_assert` d'analyses-ran (il existe
déjà un étage « assert_analyses_ran », `(à confirmer)` qu'il couvre
`may_throw`).

### F4 — [S3] `nounwind` Axle vs Native : `may_throw` conflate deux faits distincts

Dans le modèle polling, **rien n'unwind la stack LLVM** : un `throw` (Axle
ou native) stashe un thread-local et **retourne normalement** (Axle via
`emit_unwind_propagation` → return undef ; native via `axle_native_throw`).
`declare.rs:187-196` l'assume explicitement pour justifier que toute fn
native est `nounwind` *même si elle throw*. Or le **même raisonnement
s'applique mot pour mot aux fns Axle** : une fn Axle `may_throw` ne fait
jamais d'`invoke`/`landingpad`/`resume` (MVP polling, `exceptions.md:6-12`),
donc elle est elle aussi `nounwind`. Pourtant `declare.rs:209` **retire**
`nounwind` aux fns Axle `may_throw`.

Ce n'est pas un bug de correction (laisser `nounwind` OFF est sûr), mais
une **optimisation manquée** et surtout un signal conceptuel : `may_throw`
sert ici à répondre à « peut unwind LLVM ? » alors qu'il répond à « peut
stasher une exception ? ». Les deux ne coïncident que parce que le poll
existe. Marquer toutes les fns Axle `nounwind` (indépendamment de
`may_throw`) serait sound sous le MVP polling et éliderait les unwind
tables partout. (à confirmer qu'aucun chemin n'émet d'`invoke` réel — grep
`build_invoke` attendu vide.)

### F5 — [S2] `await` échappe au gate de couverture `exception_check` (non-silence)

`exception_check::ExceptionVisitor::visit_expr` (`exception_check.rs:99-118`)
ne traite que `Call` et les allocations pour la couverture des `throws`.
Les nœuds `Await`/`AwaitTimeout` ne sont **pas visités** → aucun check de
couverture E0005/non-silence. Sous le modèle **strict** (code user,
`:80-83` : « there is no unchecked exemption »), tout throwable doit être
déclaré ou catché ; or une `TimeoutException` levée par `.timeout(ms)` dans
du code strict n'est ni exigée ni signalée. C'est une **asymétrie entre les
deux analyses d'effet** : `may_throw` taint await (et émet le poll), mais le
gate de non-silence l'ignore. Selon l'intention (les exceptions d'await
sont-elles « unchecked » par design ?), c'est soit un trou du contrat de
non-silence (S2), soit un comportement voulu à documenter. (à confirmer :
la famille de `TimeoutException`/`IllegalStateException` est-elle
`RuntimeException` ? si oui, lenient l'exempte — mais strict, non.)

### F6 — [S4] `exception_check` et `may_throw` calculent la throwing-ness séparément

Les deux passes résolvent indépendamment la throwing-ness d'une cible :
`callee_fid` (`exception_check.rs:264-285`) vs `BodyScanner` (`may_throw.rs`).
Elles servent des buts différents et **n'ont pas** à être équivalentes —
`exception_check` valide la couverture des `throws` *déclarés/checked*,
`may_throw` calcule la propagation *transitive de n'importe quelle*
exception (checked + unchecked) pour le poll. Mais elles partagent la même
géométrie de résolution (Method via `methods.get`, Constructor via
`indices.constructors`, TraitMethod → None/conservateur) sans helper commun.
Deux copies de la logique de résolution = canal de drift latent si l'une
évolue (ex. : un jour Method résolu différemment). Débt : factoriser un
`resolve_call_fid` partagé (il en existe déjà un dans `drop_insertion`,
`collectors.rs:214`). Aucun impact runtime actuel.

### F7 — [S4] Justification fragile dans le docstring `may_throw` pour Lambda/Import

`may_throw.rs:301-311` traite `Lambda`/`Import` comme non-throwants au motif
qu'ils « go through paths that aren't polling-instrumented ». En réalité ils
**ne codegenèrent pas du tout** : `Lambda` → `internal_err`
(`calls.rs:96`), `Import` → `unsupported` (`calls.rs:97`). La conclusion
(pas de taint) est correcte, mais la justification devrait pointer le rejet
sema (E0700 lambdas) / l'`Unsupported` plutôt que « pas instrumenté ».
Cosmétique.

---

## Canaux de drift

**D1 — Couverture (exception_check) ≠ taint (may_throw) sur `await`.**
Le canal le plus net pour ce lens : `may_throw` taint await, mais
`exception_check` ne visite pas await (F5). Pour les `Call`/alloc, les deux
passes sont alignées (mêmes arms visités, `exception_check.rs:101-114` vs
`may_throw.rs:249-300`). L'écart est isolé à await. Risque : un throwable
d'await échappe au gate de non-silence côté sema tout en étant pollé côté
codegen — divergence de surface (le langage promet la non-silence, le
backend la respecte mais le check ne l'exige pas).

**D2 — Cleanup-stamp ≠ taint sur `await` (F1).** `may_throw` (taint) et
`call_site_unwind_cleanups` (re-émission) sont deux faits stampés par deux
passes (`hir_analyses::may_throw` et `hir_passes::drop_insertion`) qui
doivent couvrir le **même ensemble de sites throwants**. Ils divergent sur
await : taint OUI, cleanup NON. C'est le drift à fort impact (fuite).

**D3 — Polarité poll vs nounwind (F3/F4).** Un seul champ `may_throw` lu
avec deux conventions de sûreté opposées et appliqué à deux faits LLVM
distincts (poll d'exception vs unwind-table). Pas de drift de *valeur*
(single writer en `may_throw.rs`), mais drift de *sémantique d'usage* : le
champ porte implicitement deux contrats.

**D4 — Re-dérivation codegen : ABSENTE (sain).** Vérifié : aucun consommateur
codegen ne recalcule la throwing-ness. Tous passent par
`callee_may_throw`/`may_throw_for` (lecture de champ). Les watchdogs
`check_no_hir_walker_in_codegen.sh` / `check_no_hir_visit_in_codegen.sh`
restent verts pour ce sous-système. Le `BodyScanner` (HirVisit) et le
`CallIdCollector` vivent en sema. CONV-001 / CONV-028 respectés.

**D5 — Représentation double `HashSet` + `bool` (sain).** `HirProgram::may_throw`
et `HirFunction.may_throw` sont écrits dans la même boucle
(`may_throw.rs:166-169`), single writer, lockstep — pas de canal de drift
interne. Le `bool` ne nourrit que le dump HIR debug ; les consommateurs
opérationnels lisent le `HashSet` via `may_throw_for`.

---

## Synthèse priorisée

| # | Sév | Titre | Site | Action |
|---|---|---|---|---|
| F1 | **S1** | Fuite des `owned` locals sur unwind d'un `await` throwant | `await_op.rs:63,169,210` + `walker_ops.rs:372-379` | Étendre `CallIdCollector` à `Await`/`AwaitTimeout` ; passer `Some(expr.id)` |
| F3 | **S2** | Polarité anti-conservatrice du skip-poll (verdict `false` ⇒ exception avalée si analyse absente) | `calls.rs:148-151` + `queries.rs:74` | Documenter/asserter l'invariant « may_throw a tourné avant codegen » |
| F5 | **S2** | `await` hors du gate de non-silence `exception_check` | `exception_check.rs:99-118` | Visiter `Await` pour la couverture, ou documenter l'exemption |
| F2 | S3 | Doc-comment `callee_may_throw` faux (`missing→true` vs code `false`) | `program_codegen.rs:246-248` | Réécrire le doc à l'état réel |
| F4 | S3 | Fns Axle `may_throw` privées de `nounwind` alors que rien n'unwind (MVP polling) | `declare.rs:209` | Évaluer `nounwind` inconditionnel (après confirmation zéro `invoke`) |
| F6 | S4 | Double résolution throwing-ness sema (drift latent) | `exception_check.rs:264` vs `may_throw.rs` | Factoriser `resolve_call_fid` partagé |
| F7 | S4 | Justification Lambda/Import imprécise dans le docstring | `may_throw.rs:301-311` | Pointer le rejet E0700 / Unsupported |

**Lecture d'ensemble.** Le contrat `may_throw` est structurellement propre :
un seul stamper, lecture-de-champ partout côté codegen, fixpoint linéaire
avec résolution précise des edges (Method/Constructor/alloc). La complétude
du *taint* est bonne — toutes les cibles throwantes (y compris TraitMethod
et Await) sont couvertes. Le défaut réel n'est pas dans `may_throw`
lui-même mais dans le **fait corollaire** que l'edge d'unwind exige
(`call_site_unwind_cleanups`) et dans le **gate de couverture**
(`exception_check`), qui tous deux oublient `await` (D1/D2). À fixer en
priorité F1 (fuite), puis l'alignement de couverture F5 et le durcissement
de l'invariant de phase F3.
