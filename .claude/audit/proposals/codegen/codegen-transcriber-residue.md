# Plan — Reliquat « codegen transcrit » : alias de compat, `coerce_numeric`, `LoopShape`

> **VIABLE** — les blocs d'alias `#[allow(unused_imports)]` de `stmt/mod.rs` et
> d'`expr/mod.rs` sont toujours en place, `coerce_numeric` est toujours le point
> d'entrée de la coercition d'opérandes (`ops/arith.rs`, `ops/cmp.rs`,
> `assignment/assign.rs`, `expr/{control,match_expr,range_value}.rs`,
> `loops/range/{compare,lower}.rs`, `mem/struct_init.rs`), et
> `hir_analyses/loops/loop_shape.rs` ne stampe encore que `has_outer_continue`.

## Contexte

`axle_codegen` doit être un pur transcripteur (« sema décide, codegen lit »,
CONV-001). Ce qui reste est de l'hygiène mécanique plus une dédup réelle : le
seul endroit où codegen fabrique encore des instructions de conversion en marge
de la machinerie `Cast`. Aucun changement de comportement observable
(`compile_pass` / `compile_fail` et `invariants.rs` identiques, CONV-034).

---

## Phase A — Supprimer les alias de compat (zéro changement de comportement)

Deux blocs `#[allow(unused_imports)] pub(crate) use …` aplatissent
l'arborescence de `hir_codegen` (le bloc de `hir_codegen/mod.rs` est devenu des
re-exports plats sans attribut — `dispatch_expr`, `dispatch_stmt`, `free_stmt`,
`allocation`, `runtime_call` — qui ont des lecteurs) :

- `hir_codegen/stmt/mod.rs` — re-propage les alias plats d'un cran
  (`allocation`, `dispatch_expr`, `free_stmt`, `runtime_call`, `synchronized`,
  les enfants d'`expr`), pour que le dispatcher résolve `super::runtime_call`, …
- `hir_codegen/expr/mod.rs` — le pendant côté expressions
  (`dispatch_stmt`, `free_stmt`, `allocation`, `runtime_call`, …), dont le
  commentaire déclare l'attribut porteur : un enfant atteint ces noms par
  `super::Foo`, que le lint d'import inutilisé ne crédite pas.

Search/replace mécanique vers le chemin canonique :
`dispatch_expr` → `expr::dispatcher`, `dispatch_stmt` → `stmt::dispatcher`,
`allocation` → `alloc::heap`, `free_stmt` → `alloc::free`,
`runtime_call` → `runtime::call_builder`, et les alias `numeric` / `calls` /
`casts` / … repointés sur `expr::*`. Vérifier par
`grep` zéro résidu, puis retirer les deux blocs **et** leurs
`#[allow(unused_imports)]` — l'attribut est ce qui empêche le compilateur de
signaler qu'un alias n'a plus de lecteur.

*Gate A : tests verts + watchdogs verts. Aucun diff de comportement.*

---

## Phase B — `coerce_numeric` → `Cast` explicite en sema (le plus risqué, isolé en dernier)

**Constat.** Sema stampe déjà `unified_ty` sur `HirArithBinary` /
`HirCmpBinary` (`crates/0-base/axle_hir/src/expr/payloads/operators.rs`, posé par
`hir_builder/expr/binary/{arith,cmp}.rs`). `coerce_numeric`
(`hir_codegen/expr/numeric.rs`) ne **décide** rien : il émet mécaniquement
`sext` / `zext` / `trunc` / `sitofp` / `fpext` / `fptrunc` pour amener
l'opérande au type stampé. La cible est donc la **déduplication** avec
`casts::lower` (`hir_codegen/expr/casts.rs:17`), pas une fuite de décision.

- **Sema** : dans `hir_builder/expr/binary/{arith,cmp}.rs`, envelopper chaque
  opérande dont le type ≠ `unified_ty` dans un
  `HirExprKind::Cast { expr, target: unified_ty, kind: <CastKind> }`
  (`CastKind` : `crates/0-base/axle_hir/src/ops.rs`). Les payloads `unified_ty`
  peuvent alors être retirés, ou conservés inertes le temps de la transition.
- **Codegen** : supprimer `expr/numeric.rs::coerce_numeric` ; ses appelants —
  `ops/{arith,cmp}.rs`, `assignment/assign.rs`,
  `expr/{control,match_expr,range_value}.rs`, `loops/range/{compare,lower}.rs`,
  `mem/struct_init.rs` — n'appellent plus rien, les opérandes arrivant au bon
  type LLVM via les nœuds `Cast` lowés par `casts::lower`. Les sites autres que
  les opérateurs binaires élargissent le périmètre : ils coercent une valeur
  affectée, une borne de boucle, un champ initialisé, un bras de `match`, et il
  faut décider pour chacun si le `Cast` est inséré au lowering ou si le site
  conserve un appel.
- **Pièges à couvrir** (sinon régression) : (a) opérande SIMD `Vec` — pas de
  `Cast`, les shapes sont déjà égales ; (b) le passage tolérant
  `null` / pointeur-dans-slot-numérique que `coerce_numeric` laisse passer par
  son bras `_ => Ok(v)` — `casts::lower` doit reproduire ce pass-through, ou
  sema ne pas insérer de `Cast` dans ce cas ; (c) `i1` / bool → `zext`, pas
  `sext` ; (d) `Char` lowe en `i32` et réconcilie par le chemin entier — un
  `char`/`int` de largeurs mixtes qui perdrait sa coercition produit une IR
  textuellement valide que le lecteur de bitcode rejette.
- **Signedness** : `coerce_to_float` fait toujours `sitofp` et la coercition
  entière `sext` sauf `i1`, sans lire la `ScalarSignedness` par opérande que les
  sites `arith` / `cmp` reçoivent déjà. Le `Cast` inséré par sema est
  l'occasion de porter ce stamp jusqu'à l'émission.
- **Tests** : régénérer les dumps `pretty/hir_dump` (la HIR contient désormais
  des `Cast` explicites) ; tous les `tests/samples/compile_pass/arith_*` doivent
  produire un binaire identique.
- **Fallback** : si l'insertion de `Cast` s'avère trop invasive (cas tolérants
  ci-dessus), conserver `coerce_numeric` et documenter que la décision
  (`unified_ty`) est déjà en sema — le contrat est alors respecté en esprit.
  Décision à l'implémentation, selon l'ampleur du diff.

*Gate B : binaire / IR observable-identique ; samples arith verts.*

---

## Phase C — Enrichir `LoopShape` (optionnel)

`crates/2-sema/axle_sema/src/hir_analyses/loops/loop_shape.rs` ne stampe aujourd'hui
que `has_outer_continue`. L'enrichir vers `LoopShape { Affine | Strided |
RandomAccess | Generic }` stampé sur les boucles factoriserait les détecteurs
de `hir_analyses/loops/loop_unroll/*`. Gros chantier, valeur moyenne ; à évaluer
seulement une fois les phases A et B livrées. Le nom `LoopShape` est déjà pris
côté codegen (`hir_codegen/loops/mod.rs:21`, `While | For | DoWhile`, la forme
du CFG émis) : le stamp sema en a besoin d'un autre.

---

## Phase D — Splits de fichiers (polish, **pas de gate CI rouge**)

Le cap CONV-017 / la règle `file-too-long` d'`axle_internal_lint` est 450 lignes de
prod (hors tests inline) et personne ne le dépasse. Un seuil plus bas est une
préférence, pas la règle. **À faire uniquement si le temps le permet**, par
sous-thème : `loops/range/{header,body,update,induction}`,
`ctx/emit_state/{bindings,scopes,caches,cache_keys}`,
`ctx/program_codegen/{new,compile,api}`,
`ctx/cache_api/{locals,heap_ptr,gep,arith,cast}`,
`alloc/{kinds,init,ctor,stdlib_handle}`,
`error/msg/invariants/{expr,stmt,types,runtime}`.

---

## Fichiers critiques

| Zone | Fichiers |
|---|---|
| Alias (Phase A) | `hir_codegen/stmt/mod.rs`, `hir_codegen/expr/mod.rs` (les re-exports plats de `hir_codegen/mod.rs` ont des lecteurs et restent) |
| Sema (Phase B) | `hir_builder/expr/binary/{arith,cmp}.rs` |
| Codegen (Phase B) | `expr/numeric.rs` (suppr. `coerce_numeric`), `ops/{arith,cmp}.rs`, `assignment/assign.rs`, `expr/{control,match_expr,range_value}.rs`, `loops/range/{compare,lower}.rs`, `mem/struct_init.rs` |
| Sema (Phase C) | `hir_analyses/loops/loop_shape.rs`, `hir_analyses/loops/loop_unroll/` |

## Réutilisation (existant à ne pas réinventer)

- `CastKind` (`axle_hir/src/ops.rs`) + `casts::lower`
  (`hir_codegen/expr/casts.rs:17`) : la machinerie de la Phase B existe déjà.
- Modèle de stamp lu en codegen : `LoadAbiAttrs.nonnull` →
  `nonnull_md::attach_from_stamp` (`mem/field.rs`) ; `unroll_directive` →
  `vectorize_hint_from_directive` (`loops/`).
- `hir_analyses/loops/loop_unroll/*` montre comment une analyse déplacée-en-sema est
  structurée.

## Vérification (par phase, gated)

1. `cargo build --workspace && cargo test --workspace`
2. `cargo build -p axle_stdlib -p axle_runtime && cargo test -p axle_cli --test integration`
3. `cargo clippy --workspace -- -D warnings && cargo fmt --check`
4. `for s in tools/watchdogs/check_*.sh; do bash "$s"; done` et
   `cargo run -p axle_internal_lint` — notamment les règles
   `hir-walker-in-codegen`, `hir-read-outside-reading-surface`,
   `no-panic-family` et `file-too-long`, et `check_layers.sh`.
5. `tests/samples/{compile_pass,compile_fail}` +
   `crates/2-sema/axle_sema/tests/invariants.rs` : **identiques** (CONV-034).
6. Après Phase B : diff IR nul sur `arith_*` ; régénérer les dumps
   `pretty/hir_dump` et inspecter que seuls des nœuds `Cast` apparaissent.
7. Greps de non-régression : `coerce_numeric`, `dispatch_expr`, `free_stmt`,
   `runtime_call` ⇒ zéro hit hors docs.
8. CONV-035 : mettre à jour la doc d'aire (`.claude/docs/sema/analyses/*`,
   `.claude/docs/codegen/*`) **dans le même commit** que le comportement.

## Risques

- **Phase B** : seul changement de forme HIR ; risque sur les dumps et sur les
  cas tolérants (null / SIMD / bool / `Char`). Isolée en dernier, fallback
  documenté.
- **Phase A** : mécanique — suppression de shims et repointage d'imports.
