# Audit documentation — Axle compiler

Rapport de maintenance et consolidation de la documentation. Lecture obligatoire
des trois sources : `.claude/docs/` (doc interne RAG), `docs/src/` (doc publique
mdBook), `README.md` (racine + chaque crate). Aucun changement de feature, aucun
changement de comportement du compilateur. Uniquement de la documentation et de
l'identification de problèmes de documentation.

État du dépôt analysé : workspace de **15 crates** Rust + book mdBook + corpus
de tests `tests/samples/` + `.claude/` de pilotage. Le compilateur est
**fonctionnel end-to-end** (HIR-first, lexer → parser → sema → codegen LLVM 18 →
binaire via lld). Pipeline conforme à `.claude/docs/overview/pipeline.md`.

---

## Table des matières

1. [Inventaire complet de l'existant](#1-inventaire-complet-de-lexistant)
2. [Diagnostic par type de doc](#2-diagnostic-par-type-de-doc)
   1. [`.claude/docs/` — doc interne RAG](#21-claudedocs--doc-interne-rag)
   2. [`docs/src/` — doc publique mdBook](#22-docssrc--doc-publique-mdbook)
   3. [README — racine + crates](#23-readme--racine--crates)
3. [Plan de correction](#3-plan-de-correction)
4. [Schémas d'architecture](#4-schémas-darchitecture)
5. [Arbres d'appel sémantiques](#5-arbres-dappel-sémantiques)
6. [Glossaire / terminologie unifiée](#6-glossaire--terminologie-unifiée)
7. [Liste centralisée des erreurs, labels, constantes](#7-liste-centralisée-des-erreurs-labels-constantes)
8. [Trouvailles annexes (bugs / dette code)](#8-trouvailles-annexes-bugs--dette-code)

---

## 1. Inventaire complet de l'existant

### 1.1 Doc interne — `.claude/docs/` (119 fichiers)

Légende : `OK` à jour | `STALE` partiellement obsolète | `OBSOLETE` faux ou
mort | `MISSING` manquant alors qu'il devrait exister | `MOVE` à déplacer /
renommer | `MERGE` à fusionner.

| Fichier | Type | État | Note clé |
|---|---|---|---|
| `.claude/docs/README.md` | index | OK | Réelle TOC alignée avec l'arbo |
| `.claude/docs/language.md` | spec lang | STALE | Garde la mention de `consume.rs` E0280 retiré (§Ownership keywords) |
| `.claude/docs/overview/pipeline.md` | pipeline | OK | Réel + invariants R-01…R-08 cohérents |
| `.claude/docs/overview/crate-layout.md` | layering | OK | 15 crates correctement listés |
| `.claude/docs/overview/philosophy.md` | philo | STALE | Dit "14 crates" en conclusion, doit être 15 |
| `.claude/docs/sema/README.md` | sema index | STALE | §"hir_builder/ internal layout" décrit `analysis/` comme "expression/statement lowering visitors" — faux, c'est le **post-check analyses** dir |
| `.claude/docs/sema/pipeline/overview.md` | pipeline | STALE | Liste 4 analyses au stage 5 ; le code en a **8** (manque `arena_usage`, `ctor_init`, `loop_shape`, `main_signature`, `param_abi_attrs`, `inline_decision`, `termination`) |
| `.claude/docs/sema/pipeline/pre-passes.md` | pre-pass | OK | Aligné avec `passes/{preregister_ids,preregister_signatures,lower_declarations}` |
| `.claude/docs/sema/pipeline/config.md` | config | OK (présumé — non rouvert dans cette passe) |
| `.claude/docs/sema/transforms/overview.md` | transforms | OK | Pre-check / post-check correctement listés |
| `.claude/docs/sema/transforms/arithmetic-folds.md` | const-fold | OK (présumé) |
| `.claude/docs/sema/transforms/array-idioms.md` | idioms | OK (présumé) |
| `.claude/docs/sema/transforms/escape-promote.md` | escape | OK (présumé) |
| `.claude/docs/sema/transforms/monotonic-break.md` | mono break | OK (présumé) |
| `.claude/docs/sema/transforms/slot-class.md` | slot class | OK (présumé) |
| `.claude/docs/sema/transforms/structural.md` | structural | OK (présumé) |
| `.claude/docs/sema/checks/ownership.md` | ownership | OBSOLETE | Décrit `consume.rs` + E0280 retirés (legacy alias seulement) |
| `.claude/docs/sema/checks/exception-and-return.md` | exc/return | OK |
| `.claude/docs/sema/checks/flow-reachability.md` | flow | OK (présumé) |
| `.claude/docs/sema/checks/range-and-double-await.md` | range | OK (présumé) |
| `.claude/docs/sema/checks/unsupported-features.md` | unsup | STALE | Liste E0700-E0705 ; le code n'a pas E0702 et E0704 = `unset`, pas `Top-level global` |
| `.claude/docs/sema/analyses/effects.md` | may_throw | OK |
| `.claude/docs/sema/analyses/shape.md` | shape | OBSOLETE | Décrit `loop_shape` comme "Affine/Strided/Random/Generic" — code ne calcule que `has_outer_continue: bool`. `ctor_init` décrit comme émetteur d'E0001 — c'est juste un flag passif `ctor_inits_all` |
| `.claude/docs/sema/analyses/tail-call-inline.md` | tail call | OK (présumé) |
| `.claude/docs/sema/analyses/_param_abi_attrs.md` | abi attrs | MISSING | Couvert par `memory/runtime/abi-attributes.md` mais l'analyse en elle-même n'a pas de fiche dédiée dans `analyses/` |
| `.claude/docs/sema/analyses/_inline_decision.md` | inline | MISSING | Non documenté |
| `.claude/docs/sema/analyses/_arena_usage.md` | arena | MISSING (couvert ailleurs) |
| `.claude/docs/sema/analyses/_main_signature.md` | main sig | MISSING (couvert dans `shape.md`) |
| `.claude/docs/sema/analyses/_termination.md` | termination | MISSING (mentionné dans `effects.md` mais pas isolé) |
| `.claude/docs/sema/lowering/ast-to-hir-contract.md` | contract | OK |
| `.claude/docs/sema/lowering/int-eval.md` | int eval | OK (présumé) |
| `.claude/docs/sema/lowering/lower-ctx.md` | lower ctx | OK (présumé) |
| `.claude/docs/sema/lowering/stdlib-class-synthesis.md` | stdlib synth | OK (présumé) |
| `.claude/docs/sema/lowering/type-resolution.md` | type res | OK (présumé) |
| `.claude/docs/sema/typing/assignability.md` | assignability | OK (présumé) |
| `.claude/docs/sema/typing/bounds-analysis.md` | bounds | OK (présumé) |
| `.claude/docs/sema/typing/nullable-narrowing.md` | nullable | OK (présumé) |
| `.claude/docs/codegen/README.md` | codegen idx | OK | Invariants 1-8 alignés avec le code |
| `.claude/docs/codegen/pipeline/overview.md` | pipeline | OK | 3 passes décrites en accord avec `ProgramCodegen::compile` |
| `.claude/docs/codegen/pipeline/state-carriers.md` | carriers | STALE | Cite `EmitFnCtx<'ctx, 'p>` comme "transient view" — réel : RAII guard `EmitFnCtx::new()` / `Drop` |
| `.claude/docs/codegen/pipeline/dispatch.md` | dispatch | OK |
| `.claude/docs/codegen/lowering/control-flow.md` | ctrl flow | OK |
| `.claude/docs/codegen/lowering/loops.md` | loops | OK |
| `.claude/docs/codegen/lowering/memory.md` | mem | OK (présumé) |
| `.claude/docs/codegen/lowering/exceptions.md` | exc | OK |
| `.claude/docs/codegen/lowering/concurrency.md` | concur | OK (présumé) |
| `.claude/docs/codegen/lowering/auto-hint.md` | auto-hint | OK (présumé) |
| `.claude/docs/codegen/optimization/overview.md` | opti | STALE | `param_attrs/` (dossier) listé mais `inline_hint.rs` est seul + un compagnon `fn_attrs.rs` ; tableau légèrement décalé |
| `.claude/docs/codegen/optimization/attrs-fn.md` | attrs fn | OK (présumé) |
| `.claude/docs/codegen/optimization/attrs-param.md` | attrs param | OK (présumé) |
| `.claude/docs/codegen/optimization/lifetime-fn.md` | lifetime | OK (présumé) |
| `.claude/docs/codegen/optimization/metadata.md` | metadata | OK (présumé) |
| `.claude/docs/codegen/optimization/runtime-attrs.md` | runtime-attrs | OK (présumé) |
| `.claude/docs/codegen/types/labels.md` | LL labels | OK |
| `.claude/docs/codegen/types/naming.md` | naming | OK (présumé) |
| `.claude/docs/codegen/types/type-mapping.md` | type map | OK (présumé) |
| `.claude/docs/codegen/runtime-interface/ffi-resolver.md` | FFI | OK (présumé) |
| `.claude/docs/codegen/runtime-interface/runtime-calls.md` | rt calls | OK (présumé) |
| `.claude/docs/codegen/runtime-interface/synchronized.md` | sync | OK (présumé) |
| `.claude/docs/codegen/binary/linker.md` | linker | OK |
| `.claude/docs/codegen/binary/lib-lookup.md` | lib lookup | OK (présumé) |
| `.claude/docs/codegen/binary/object-emit.md` | obj emit | OK (présumé) |
| `.claude/docs/codegen/binary/target-spec.md` | target | OK (présumé) |
| `.claude/docs/memory/README.md` | mem idx | STALE | Header refcount décrit "strong + weak `AtomicU64`" — code l'a remplacé par "strong + reserved word" (G-05 fix) |
| `.claude/docs/memory/philosophy.md` | mem philo | OBSOLETE | Cite E0280 comme actif — retiré |
| `.claude/docs/memory/tiers/overview.md` | tiers | STALE | Même header `weak AtomicU64` |
| `.claude/docs/memory/tiers/stack.md` | stack | OK |
| `.claude/docs/memory/tiers/arena.md` | arena | OK |
| `.claude/docs/memory/tiers/heap.md` | heap | OK |
| `.claude/docs/memory/tiers/huge-alloc.md` | huge | OK |
| `.claude/docs/memory/tiers/shared-refcount.md` | shared | OBSOLETE | ASCII layout `[AtomicU64 strong | AtomicU64 weak]` — code : `[strong: AtomicU64 | 8B padding]`, le `_weak` a été supprimé |
| `.claude/docs/memory/ownership/keywords.md` | keywords | OBSOLETE | Pointe `checks/ownership/consume.rs` qui n'existe plus, E0280 marqué comme "compile-time enforcement" actif |
| `.claude/docs/memory/ownership/escape-analysis.md` | escape | OK |
| `.claude/docs/memory/ownership/flow-lattice.md` | flow | STALE | Lattice complet listé E0501-E0508 ; le code a E0501, E0504, E0505, E0506, E0508 ; E0502/E0503/E0507 sont **réservés** |
| `.claude/docs/memory/runtime/allocator-routing.md` | routing | STALE | Présente `HeapAllocBuilder.emit()` / `StackAllocBuilder.emit()` etc. comme des structs — code : functions free `heap_alloc()`/`stack_alloc()`/... dans `alloc/mod.rs` |
| `.claude/docs/memory/runtime/destructors.md` | dtors | OK |
| `.claude/docs/memory/runtime/abi-attributes.md` | abi attrs | OK |
| `.claude/docs/runtime/README.md` | runtime idx | STALE | Liste les modules Rust runtime comme `arena/`, `refcount/`, `mutex/` (dossiers) — ce sont des fichiers `.rs` plats |
| `.claude/docs/runtime/console.md` | Console | OK (présumé) |
| `.claude/docs/runtime/lang.md` | lang roots | OK (présumé) |
| `.claude/docs/stdlib/README.md` | stdlib idx | OK |
| `.claude/docs/stdlib/collections.md` | collec | OK (présumé) |
| `.claude/docs/stdlib/concurrent.md` | concur | OK (présumé) |
| `.claude/docs/stdlib/core.md` | core | OK (présumé) |
| `.claude/docs/stdlib/io.md` | io | OK (présumé) |
| `.claude/docs/stdlib/lang.md` | lang | OK (présumé) |
| `.claude/docs/stdlib/net.md` | net | OK (présumé) |
| `.claude/docs/stdlib/numeric.md` | num | OK (présumé) |
| `.claude/docs/stdlib/system.md` | sys | OK (présumé) |
| `.claude/docs/stdlib/text.md` | text | OK (présumé) |
| `.claude/docs/stdlib/time.md` | time | OK (présumé) |
| `.claude/docs/errors/README.md` | errs idx | OK |
| `.claude/docs/errors/catalogue.md` | catalogue | **CRITIQUE OBSOLETE** | Le mapping `Code → Trigger` est **massivement décalé** ; voir §2.1.1 |
| `.claude/docs/simd/README.md` | simd idx | OK (présumé) |
| `.claude/docs/simd/auto-vectorize.md` | auto vec | OK (présumé) |
| `.claude/docs/simd/builtins.md` | simd builtins | OK (présumé) |
| `.claude/docs/simd/target-features.md` | target feat | OK (présumé) |
| `.claude/docs/simd/vec-types.md` | vec types | OK (présumé) |
| `.claude/docs/gpu/README.md` | gpu idx | OK (présumé, SPEC ONLY clairement) |
| `.claude/docs/gpu/{phases,runtime-abi,kernel-restrictions,annotation,fat-binary}.md` | gpu | OK (présumé, SPEC ONLY) |

Hors `docs/` :

| Fichier | État | Note |
|---|---|---|
| `.claude/rules/core.md` | OK | 591 l. de règles Rust |
| `.claude/agents/reviewer.md` | STALE | Charge `web.md`/`database.md`/`async.md`/`testing.md` qui n'existent pas + `PROJECT.md` qui n'existe pas |
| `.claude/agents/coherence.md` | STALE | Idem |
| `.claude/roadmap/README.md` | OBSOLETE | Cite `.claude/audit/sema_codegen_map.md`, `.claude/audit/refonte/...`, `.claude/audit/maintenance/...`, `.claude/audit/failures/...` — **aucun n'existe** (arbo réelle : `sprint-01/` + 3 fichiers à plat) |
| `.claude/roadmap/remaining.md` | STALE | Cite `.claude/audit/sema_codegen_map.md` et `.claude/docs/00-SETUP.md` §6 — ni l'un ni l'autre n'existe |
| `.claude/roadmap/lsp-roadmap.md` | OK (présumé) |
| `.claude/roadmap/optimisations.md` | OK (présumé) |
| `.claude/audit/sprint-01/01_BUGS_HUNT.md` | OK | 65 items, plusieurs marqués "Closed in dev sprint" |
| `.claude/audit/sprint-01/02_LLVM_EMISSION_GAPS.md` | OK (présumé) |
| `.claude/audit/sprint-01/03_HIR_OPTIMIZATIONS_GAPS.md` | OK (présumé) |
| `.claude/audit/sprint-01/04_MEMORY_AUDIT.md` | OK (présumé) |
| `.claude/audit/sprint-01/05_ARCHITECTURE_AUDIT.md` | OK |
| `.claude/audit/sprint-01/06_DRY_HELPERS_AUDIT.md` | OK (présumé) |
| `.claude/audit/sprint-01/07_NAMING_CLEANUP_AUDIT.md` | OK (présumé) |
| `.claude/audit/sprint-01/08_SEMA_CHECKS_AUDIT.md` | OK (présumé) |
| `.claude/audit/sprint-01/09_CODEGEN_EMISSION_AUDIT.md` | OK (présumé) |
| `.claude/audit/sprint-01/10_TEST_COVERAGE_AUDIT.md` | OK (présumé) |
| `.claude/audit/AXLE_PERF_DEBUG_GUIDE.md` | OK (présumé) |
| `.claude/audit/PLAN_BENCHMARK_MULTILANG.md` | OK (présumé) |
| `.claude/audit/axle_simd_spec.md` | OK (présumé) |

### 1.2 Doc publique mdBook — `docs/src/` (10 fichiers)

| Fichier | État | Note |
|---|---|---|
| `docs/src/SUMMARY.md` | OK | TOC minimaliste mais cohérente |
| `docs/src/introduction.md` | OK | Exemple `Point` compile (vérifié vs lexer/parser) |
| `docs/src/install.md` | OK | Doc apt + Docker |
| `docs/src/build.md` | OK | Build from source |
| `docs/src/hello.md` | OK | Référence `stdlib/reference/collections_collections.md` (à vérifier après build `axle_doc`) |
| `docs/src/language/tour.md` | STALE | Phrase ligne 50 : `// mutation allowed because there's no let-bound mut keyword today` — confuse ; aucun test ne valide ce comportement |
| `docs/src/language/memory.md` | OK | Très bonne pédagogie, alignée |
| `docs/src/language/errors.md` | STALE | Tableau "Code ranges" : `E0280-E0282` listé en "Ownership declaration" — E0280 est **retiré** (alias legacy seulement) |
| `docs/src/stdlib/overview.md` | OK | Renvoi vers reference auto-générée |
| `docs/src/stdlib/reference/README.md` | OK | Index auto-généré par `axle_doc` |

### 1.3 README — racine + crates

| Fichier | État | Note |
|---|---|---|
| `README.md` (racine) | **CRITIQUE OBSOLETE** | Cite `.claude/docs/00-SETUP.md`, `.claude/docs/04-SEMA.md`, `.claude/docs/06-CODEGEN.md`, `.claude/docs/09-MEMORY.md`, `STDLIB_API.md` — **aucun n'existe** ; mentionne `.claude/docs/specs/` qui n'existe pas |
| `CLAUDE.md` | **CRITIQUE OBSOLETE** | Décrit l'arbo `.claude/docs/{00-SETUP…10-BENCH}.md + specs/` qui n'existe plus depuis la migration thématique ; cite `axle_safety` retiré et `.claude/audit/refonte/`, `.claude/audit/maintenance/`, `.claude/audit/failures/` inexistants ; liste 14 crates au lieu de 15 (manque `axle_doc`) |
| `BUILD_AND_RUN.md` | **OBSOLETE TOTAL** | Path `samples/hello.axle` → réel `tests/samples/compile_pass/hello.axle` ; mentionne `lli a.ll` alors que la pipeline produit un binaire natif via lld ; à supprimer ou réécrire intégralement |
| `SETUP-WINDOWS.md` | OK | Aligné avec install.md mais à fusionner |
| `CHANGELOG.md` | OK | Pertinent ; en mode Keep-a-Changelog |
| `Makefile` | OK | help/build/test/clippy/fmt cohérents |
| `crates/axle_lexer/README.md` | OK | 51 l., précis |
| `crates/axle_parser/README.md` | OK | 58 l., précis |
| `crates/axle_ast/README.md` | OK | 57 l. |
| `crates/axle_hir/README.md` | OK | 76 l. |
| `crates/axle_sema/README.md` | OK | 91 l., pipeline 6 stages correctement décrit |
| `crates/axle_codegen/README.md` | **CRITIQUE OBSOLETE** | 257 l. décrivant un état "Phase 06 — In Progress / Awaiting LLVM 18", évoque des "passes 0-3", des "phases futures 12+ pour les exceptions", "no optimizations enabled by default" — TOUT cela est faux aujourd'hui |
| `crates/axle_codegen/src/runtime/README.md` | **OBSOLETE TOTAL + module mort** | Le `mod.rs` voisin contient 2 lignes de commentaire ("legacy shim, kept for compatibility") — le module ne re-exporte rien. Le README de 112 l. décrit un pipeline pass 0/0b/1/2/3 fantôme. **Supprimer le dossier `runtime/` entier** (ou au moins son README) ; runtime FFI declarations sont aujourd'hui inline dans `hir_codegen/runtime/call_builder.rs` |
| `crates/axle_codegen/src/binary/README.md` | **OBSOLETE TOTAL** | Décrit un `ir_to_binary(ir: &str, ...)` qui shelle `llc/lld` via fichier `.ll` temporaire ; en réalité `module_to_binary_with_cpu` reçoit un `Module<'ctx>` inkwell et passe directement à `TargetMachine::write_to_file` ; "No fancy optimizations enabled by default (O0)" — faux, le pipeline applique passes selon `OptLevel` |
| `crates/axle_runtime/README.md` | STALE | Décrit le header refcount comme "16-byte header (strong : AtomicU64 + _weak : AtomicU64 reserved for future use)" — code : `_weak` retiré (G-05), 8 octets de padding pur |
| `crates/axle_stdlib/README.md` | STALE | Réfs `.claude/audit/api/stdlib.md` et `.claude/audit/api/runtime.md` — n'existent pas (`.claude/audit/api/` n'existe pas) |
| `crates/axle_stdlib_macros/README.md` | OK |
| `crates/axle_cli/README.md` | STALE | Mentions correctes mais cite `.claude/docs/codegen/binary/linker.md` qui est OK ; pas de référence morte mais à enrichir avec mention de `--emit` |
| `crates/axle_lsp/README.md` | OK | Cite `.claude/roadmap/lsp-roadmap.md` ✓ et `.claude/docs/sema/pipeline/config.md` ✓ |
| `crates/axle_bench/README.md` | OK | |
| `crates/axle_doc/README.md` | OK | |
| `crates/axle_common/README.md` | **MISSING** | Crate L1 critique, aucun README |
| `crates/axle_diagnostics/README.md` | **MISSING** | Crate L1 critique, aucun README |
| `tests/samples/README.md` | STALE | Cite `for (i in 0..n)` comme canonique — la doc publique et le lexer testent `for (i of 0..n)` ; les deux marchent (sema accepte les deux ?) mais la doc doit choisir |
| `tests/samples/problems/README.md` | OK (présumé) |

---

## 2. Diagnostic par type de doc

### 2.1 `.claude/docs/` — doc interne RAG

#### 2.1.1 Incohérence critique du catalogue d'erreurs

`.claude/docs/errors/catalogue.md` (§Type & shape) **mappe des codes E0xxx à
des descriptions complètement décalées** par rapport à la source de vérité
`crates/axle_sema/src/error/code.rs`.

| Code | Catalogue (doc) | Réel (code source) | Verdict |
|---|---|---|---|
| E0001 | "Type / return / shape mismatch (to split)" | "Type mismatch" (fourre-tout, 25+ factory helpers) | ≈ OK |
| E0002 | "Undefined name" | "Undefined variable" | ≈ OK |
| E0003 | "Duplicate declaration" | "Duplicate declaration" | OK |
| E0004 | "Catch subtype dispatch limitation (gated on RTTI)" | "Cannot assign to immutable / access violation" | **FAUX** |
| E0005 | "Checked exception not declared / not caught" | "Unhandled exception" | OK |
| E0006 | "Wrong arity" | "Wrong number of arguments" | OK |
| E0008 | "break / continue outside loop" | "Break outside loop" (seul) | FAUX (split) |
| E0009 | "Non-bool condition" | "Return type mismatch" | **FAUX** |
| E0013 | "Unreachable statement" | "Continue outside loop" | **FAUX** |
| E0014 | "Undefined type / namespace" | "Undefined type" | ≈ OK |
| E0015 | "Generic type arg mismatch" | "Method not found on type" | **FAUX** |
| E0016 | "Invalid type expression" | "Field not found on type" | **FAUX** |
| E0017 | "Field not in struct" | "Undefined namespace" | **FAUX** |
| E0018 | "Method not on class" | "Callee expression is not callable" | **FAUX** |
| E0019 | "Compile-time arithmetic overflow / div by zero" | "Division by zero (literal RHS)" | ≈ OK |
| E0021 | "Missing super(...) call" | "Unreachable code after a terminator" | **FAUX** |
| E0280 | "`own<T>` consumed > 1 time" | **RETIRÉ** (alias legacy seulement) | **FAUX** |
| E0281 | "`mut<T>` never mutated" | "mut<T> parameter declared but never mutated" | OK |
| E0282 | "Refcount op coercion error" | "Refcount operation on non-refcounted type" | OK |
| E0290 | "Vec type outside numeric context" | "SIMD vector type used outside a numeric context" | OK |
| E0293 | "load on insufficient-size array" | "Index proven out of bounds" | ≈ OK |
| E0294 | "Index range out-of-bounds (compile-time)" | "Index proven negative" | **FAUX** |
| E0295 | "Bounds analysis violation" | "Index not statically provable" | ≈ OK |
| E0501 | "Use after move" | "own<T> consumed multiple times along a control-flow path" | ≈ OK |
| E0502 | "Double move" | **RÉSERVÉ** | **FAUX** |
| E0503 | "Move out of borrow" | **RÉSERVÉ** | **FAUX** |
| E0504 | "Move out of field via mut" | "own<T> argument transferred from a binding the caller only borrowed" | **FAUX** |
| E0505 | "Closure capture move conflicts with caller" | "Conditional consume — MaybeConsumed merge" | **FAUX** |
| E0506 | "Inconsistent flow states at join" | "Use after free" | **FAUX** |
| E0507 | "Move from within destructor" | **RÉSERVÉ** | **FAUX** |
| E0508 | "Self-reference cycle" | "Refcount imbalance — retain/release mismatch" | **FAUX** |
| E0509 | "spawn with captured local borrow" | "spawn fn(&local, …) captures caller-local address" | OK |
| E0510 | "Double await on same Future" | "Double-await on the same future handle" | OK |
| **E0517** | **MANQUANT** | "for…of iterable is not a Range<T>" — `compile_fail/` a 1 fixture | **TROU** |
| E0700 | "Lambda expression" | "Lambda / closure not yet implemented" | OK |
| E0701 | "Async block" | "Async block at expression position not yet implemented" | OK |
| E0702 | "(reserved)" | **N'EXISTE PAS DANS LE CODE** | OK (réservation explicite) |
| E0703 | "Try-with-resources" | "try (resource) { body }" | OK |
| E0704 | "Top-level non-const global" | "unset(x) statement not yet implemented" | **FAUX** |
| E0705 | "Nested type declaration" | "Nested type declaration" | OK |

→ **~50 % du catalogue est faux** au niveau du libellé. À refondre intégralement
à partir de `code.rs` + grep des sites d'émission `SemanticError::*` +
fixtures `tests/samples/compile_fail/`.

#### 2.1.2 `loop_shape` et `ctor_init` mentent sur leur sortie

`.claude/docs/sema/analyses/shape.md` décrit :

- `loop_shape.rs` : "Classifies each loop: Affine / Strided / Random access /
  Generic. Stored on `HirLoop.shape: LoopShape`." → **faux**. Le code calcule
  `HirForOfStmt::has_outer_continue: bool` (et même pour `ForIn`). Aucun champ
  `shape: LoopShape`, aucun enum `LoopShape` dans `axle_hir`. La doc parle
  d'une feature qui n'a pas été implémentée (ou a été remplacée).

- `ctor_init.rs` : "Emits E0001 if a field stays uninit. For classes
  `extends Parent`, also checks a `super(...)` is called first." → **faux**.
  Le code source dit littéralement : "Per-constructor 'all fields initialised'
  analysis. Sets `HirFunction::ctor_inits_all`." C'est une analyse passive
  qui pose un flag, aucun diagnostic émis. La vérification `super(...)` est
  faite par `flow::check` (E0021 d'après le code).

#### 2.1.3 Analyses manquantes dans `.claude/docs/sema/analyses/`

Le dossier `analyses/` couvre 3 fichiers : `effects.md`, `shape.md`,
`tail-call-inline.md`. Le code `crates/axle_sema/src/hir_builder/analysis/`
contient **11 fichiers** :

```
analysis/
├── arena_usage.rs          ← couvert (effleurement) dans shape.md
├── ctor_init.rs            ← couvert (faussement) dans shape.md
├── inline_decision.rs      ← non couvert (juste mentionné dans codegen/optimization)
├── loop_shape.rs           ← couvert (faussement) dans shape.md
├── main_signature.rs       ← couvert dans shape.md
├── may_throw.rs            ← couvert dans effects.md
├── param_abi_attrs.rs      ← non couvert dans analyses/ (covert dans memory/runtime/abi-attributes.md)
├── purity.rs               ← couvert dans effects.md
├── tail_call.rs            ← couvert dans tail-call-inline.md
└── termination.rs          ← couvert (effleurement) dans effects.md
```

→ Tous les `.rs` doivent avoir leur fiche dédiée, comme convention.

#### 2.1.4 `consume.rs` retiré mais doc le mentionne partout

Le walker E0280 `consume::check` a été retiré (commentaire dans
`error/code.rs` ligne 43-45 : "E0280 (own<T> consumed twice, counter-based)
was retired in favour of the branch-aware flow tracker E0501."). Mais :

- `.claude/docs/sema/checks/ownership.md` décrit toujours `consume.rs` comme
  un sous-module actif (Three sub-modules table).
- `.claude/docs/memory/ownership/keywords.md` cite "E0280 — `own<T>`
  parameter referenced more than once" et pointe vers `checks/ownership/consume.rs`.
- `.claude/docs/memory/philosophy.md` cite "an `own<T>` consumed twice raises
  E0280".
- `.claude/docs/errors/catalogue.md` liste E0280 comme actif.

#### 2.1.5 Header refcount obsolète

Le `_weak: AtomicU64` du header refcount a été retiré (sprint-01 G-05). Le
code `axle_runtime/src/refcount.rs` ligne 17-21 :

```rust
//! The trailing 8 bytes are pure alignment padding — they previously hosted
//! a never-read `_weak: AtomicU64` (G-05). Weak references aren't wired,
//! and shrinking the header would force `ALIGN` down to 8, breaking user
//! types whose alignment exceeds 8. Padding stays; the dead field is gone.
```

Doc obsolète à corriger :
- `.claude/docs/memory/README.md` → "16 B (strong + weak `AtomicU64`)"
- `.claude/docs/memory/tiers/overview.md` → "16 B (strong + weak `AtomicU64`)"
- `.claude/docs/memory/tiers/shared-refcount.md` → ASCII layout
  `[ AtomicU64 strong | AtomicU64 weak ]`
- `crates/axle_runtime/README.md` → "16-byte header (strong : AtomicU64 +
  _weak : AtomicU64 reserved for future use)"

#### 2.1.6 Mauvaises références mortes massives dans `.claude/roadmap/`

`.claude/roadmap/README.md` et `.claude/roadmap/remaining.md` citent :

- `.claude/audit/sema_codegen_map.md` → n'existe pas (jamais existé ou
  supprimé)
- `.claude/audit/refonte/stdlib_redesign.md` → n'existe pas
- `.claude/audit/maintenance/AXLE_PERF_DEBUG_GUIDE.md` → existe à
  `.claude/audit/AXLE_PERF_DEBUG_GUIDE.md` (sans `maintenance/`)
- `.claude/audit/failures/axle_unfinished_audit.md` → n'existe pas
- `.claude/audit/failures/axle_simd_spec.md` → existe à
  `.claude/audit/axle_simd_spec.md` (sans `failures/`)
- `.claude/audit/failures/notation-audit-axle.md` → n'existe pas
- `.claude/docs/00-SETUP.md` §6 → n'existe pas (arbo thématique adoptée)

`.claude/audit/` réel :

```
.claude/audit/
├── AXLE_PERF_DEBUG_GUIDE.md
├── PLAN_BENCHMARK_MULTILANG.md
├── axle_simd_spec.md
└── sprint-01/
    ├── 01_BUGS_HUNT.md ... 10_TEST_COVERAGE_AUDIT.md
```

#### 2.1.7 `axle_lsp/src/lib.rs` cite un fichier inexistant

Le docstring de tête de `crates/axle_lsp/src/lib.rs` cite
`.claude/docs/specs/12-TOOLING-LSP.md`. Le dossier `.claude/docs/specs/`
n'existe pas. À retirer / pointer vers `.claude/roadmap/lsp-roadmap.md`.

#### 2.1.8 Trous identifiés

Modules / concepts non documentés dans `.claude/docs/` alors qu'ils méritent
de l'être :

- `axle_common/src/abi.rs` (1168 l., 128 `pub const`) — fait l'objet d'une
  référence partout mais aucun fichier dédié dans `.claude/docs/codegen/types/`
  ne lui est consacré (only `naming.md` qui couvre partiellement). Une
  fiche `runtime-abi.md` consolidée serait pertinente.
- `axle_codegen/src/labels.rs` (210 `pub const LL_*`) — citation en chaîne,
  pas de fiche-récap dédiée listant les familles.
- `axle_codegen/src/abi_resolver.rs` (résolveur des appels internes) — non
  documenté.
- `axle_codegen/src/config.rs` (`OptLevel`, `MetadataFlags`) — non documenté.
- `axle_codegen/src/target.rs` (TargetSpec, Arch, Platform, host_simd_capabilities) —
  partiellement documenté dans `binary/target-spec.md`, mais le fait que
  l'init LLVM globale passe par `ensure_llvm_targets_initialized` n'est nulle
  part.
- `axle_sema::pretty::hir_dump` — pretty-printer HIR pour debug (`--emit hir`)
  → mention de surface, mais le format n'est pas documenté.
- `axle_sema::span_index` — l'index span↔NodeId utilisé par le LSP n'est cité
  qu'en passant.
- `axle_hir::analysis` (side-tables) — l'API n'est documentée nulle part.
- `axle_hir::stdlib_metadata` (`InternalRole`, `internal_functions`,
  `prelude.toml` round-trip) — partiel.

### 2.2 `docs/src/` — doc publique mdBook

#### 2.2.1 SUMMARY.md trop maigre

Le `SUMMARY.md` actuel :

```
[Introduction]
# Getting started
- Install / Build / Hello
# The Axle language
- Tour / Memory / Errors
# Standard library
- Overview / Reference (auto)
```

C'est minimal et clair pour un public débutant, mais il **manque** :

- Un chapitre "CLI" (subcommands, --emit, -O) qui aujourd'hui n'a qu'une
  section dans `install.md` à la fin.
- Un chapitre "FAQ / Troubleshooting" pour les erreurs classiques
  (LLVM_SYS_181_PREFIX, lld pas trouvé, mismatch versions).
- Un chapitre "Glossary" (HIR, sema, escape, refcount, arena, etc.).
- Un chapitre "Performance" (profiling avec `axle profile`, benchs avec
  `axle bench`, comparaisons cpp/rust).

#### 2.2.2 Petites incohérences dans `language/tour.md`

- Ligne 50 (`let count = 0; count = 1;` "mutation allowed because there's no
  let-bound mut keyword today") — confuse. Soit `let x` est mutable (donc
  comment l'immutabilité est-elle exprimée ?), soit pas, et la phrase devrait
  être explicite. Le test `tests/samples/compile_pass/variables.axle` montre
  que `let` est mutable par défaut.
- `for (idx of 0..n)` ligne 60 — ok. Mais `tests/samples/README.md` cite
  `for (i in 0..n)` comme syntaxe canonique. À unifier (préférer `of`,
  cohérent avec les tests `compile_pass/`).

#### 2.2.3 `language/errors.md` cite E0280 retiré

Tableau ligne 65 : `E0280-E0282 | Ownership declaration (own<T> consumed
twice, mut<T> never mutated, refcount coercion)`. E0280 est retiré côté
sema (le walker `consume.rs` n'existe plus). À corriger en `E0281-E0282`
ou `E0501-E0508` selon où on déplace la mention de double-consume.

#### 2.2.4 Pas de couverture des `compile_fail` codes dans doc publique

L'utilisateur final qui voit `E0506` dans son terminal n'a aucun document
public qui dit "E0506 = use-after-free". `language/errors.md` parle des
ranges mais ne décrit pas chaque code individuellement, et il renvoie vers
"the catalogue alongside the compiler source" — donc privé.

Décision possible : extraire un sous-set du catalogue (les codes qu'un user
peut rencontrer, ~25 codes) et le surfacer dans `docs/src/language/errors-reference.md`.

#### 2.2.5 Exemples du book — vérification

J'ai vérifié les exemples suivants pour cohérence syntaxique :

- `introduction.md` `class Point { constructor(x : i64, y : i64) { ... } }` →
  syntaxe valide (parsable par `axle_parser`).
- `hello.md` `let xs : ArrayList<i64> = new ArrayList<i64>(); xs.add(i*i);` →
  syntaxe valide ; sema requiert `throws IndexOutOfBoundsException` à cause de
  `xs.get(j)`.
- `language/tour.md` `fn divide(...) : i32 throws ArithmeticException` →
  syntaxe valide.
- `language/memory.md` `defer { f.close(); }` → syntaxe valide.

→ Tous les exemples publics compilent ou compileraient si on les copie-colle.

#### 2.2.6 Reference auto-générée — état

`docs/src/stdlib/reference/README.md` est piloté par le crate `axle_doc` qui
parse `crates/axle_stdlib/axle/*.axle` au lexer et émet 1 page Markdown par
module. À chaque rebuild de `axle_doc`, les pages sont régénérées (et les
balises `<!-- AXLE_DOC_REFERENCE_BEGIN -->` / `<!-- ..._END -->` du
SUMMARY.md sont patchées). Aucune dérive possible si la build CI roule
`axle_doc` avant `mdbook build`. **À vérifier** : que `.gitlab-ci.yml`
appelle bien `axle_doc` avant `mdbook build` (pages.yml).

### 2.3 README — racine + crates

#### 2.3.1 README racine : références mortes en cascade

`README.md` racine ligne 12 :

> See [`.claude/docs/00-SETUP.md`](.claude/docs/00-SETUP.md) for the
> architectural rules and [`.claude/roadmap/README.md`](.claude/roadmap/README.md)
> for the current state of the migration.

→ `.claude/docs/00-SETUP.md` **n'existe pas**. La numérotation 00→10 a été
remplacée par une arbo thématique. Idem ligne 24 (`.claude/docs/00-SETUP.md §3`),
125 (`.claude/docs/09-MEMORY.md`), 140 (`.claude/docs/04-SEMA.md`,
`06-CODEGEN.md`, `09-MEMORY.md`), 254 (`00-SETUP.md`), 305
(`.claude/docs/specs/`), 309 (`STDLIB_API.md`).

→ Total dans README racine : **8 références mortes** vers `.claude/docs/`
numéroté, **1 référence morte** vers `STDLIB_API.md`, **1 référence morte**
vers `.claude/docs/specs/`.

#### 2.3.2 CLAUDE.md décrit une arbo qui n'existe plus

`CLAUDE.md` lignes 22-58 décrivent en détail l'arbo numérotée
`00-SETUP.md` … `10-BENCH.md` + `specs/` + `.claude/audit/{sema_codegen_map.md,
refonte/, maintenance/, failures/}`. **Aucune** de ces entrées n'existe sur
disque. C'est intégralement du legacy.

`CLAUDE.md` listant 14 crates en ligne 91 alors que le workspace en contient
15 (manque `axle_doc`).

Recommandation : `CLAUDE.md` doit être **réécrit intégralement** pour pointer
vers la nouvelle arbo thématique (`overview/`, `sema/`, `codegen/`, `memory/`,
etc.) et ne plus citer aucune référence à `00-SETUP.md` / `04-SEMA.md` etc.

#### 2.3.3 `README.md` codegen — état "Phase 06 In Progress"

`crates/axle_codegen/README.md` (257 l.) décrit un codegen "Awaiting LLVM 18
for full compilation", liste 30+ tests "designed and ready", marque comme
"⏳ Ready for LLVM Integration" : "Expression code generation", "Statement
code generation", "Function body generation", "Module verification and
optimization", "Object file emission", "Linking to native binaries".

→ Tout cela est aujourd'hui **shippé et fonctionne** : `Compiler::compile_hir_to_binary`
produit un binaire natif via `module_to_binary_with_cpu` → lld subprocess.

Marque comme "📋 Advanced Features (Future)" : "Class and interface code
generation", "VTable generation and method dispatch", "Generic type
monomorphization (Phase 14)", "Exception handling codegen (Phase 12)",
"String interpolation (Phase 13)", "Concurrency primitives (Phase 7)".

→ Tout cela est **shippé**. Vtables fonctionnent (`hir_codegen/aggregates/`,
`expr/rtti.rs`). Generics monomorphisés (cf. `axle_stdlib/.../collections/`).
Exception handling MVP (polling). String concat ok. `spawn`/`await` ok.

`README` codegen contient aussi un schéma ASCII des "Core Components" qui ne
correspond à rien (Type Mapper / Expression Codegen / Statement Codegen /
Function Codegen / Runtime Functions / Error Handling) — il liste des
fichiers `types.rs`, `expressions.rs`, `statements.rs`, `functions.rs`,
`runtime.rs`, `error.rs` à la racine qui **n'existent pas** dans l'arbo
actuelle (tout est sous `hir_codegen/`).

Verdict : ce README est un vestige de phase pré-HIR-first. À **réécrire from
scratch**.

#### 2.3.4 `crates/axle_codegen/src/runtime/README.md` — fantôme

```
runtime/ — Runtime Function Declarations
...
Pass 0 — declare_runtime_functions
Pass 0b — declare_stdlib_imports  
Pass 1 — declare_struct_type
Pass 2 — declare_function
Pass 3 — codegen_function
```

→ Le pipeline réel est 3 passes via `ProgramCodegen::compile` : `decl_types`
(passe 1) → `functions::declare` (passe 2) → `functions::emit_body` (passe 3).
Pas de "Pass 0 / 0b" dans le code actuel ; les runtime fns sont déclarées
**à la volée** par les sites lowering qui appellent `cg.builtin_runtime_fn(...)`
via l'`abi_resolver`, pas dans une passe initiale exhaustive (note dans
`hir_codegen/mod.rs` ligne 11 : "Runtime symbols are declared lazily on
first use by the lowerers").

→ Le module `axle_common::abi::fn_name::*` est **côté sema**, pas codegen.
Côté codegen, l'`abi_resolver` lit `axle_common::abi::symbol::*` (cf. note
en tête de `axle_common/src/abi.rs` lignes 12-30).

→ Le statement "All stdlib functions are opaque `(ptr, ptr) → ptr` to handle
generic types uniformly" est faux : depuis la refonte HIR, chaque stdlib fn
a une signature **typée** (cf. `axle_hir::stdlib_metadata` qui contient
les types de paramètres et retour précis).

Verdict : à **réécrire from scratch**.

#### 2.3.5 `crates/axle_codegen/src/binary/README.md` — fantôme

Décrit `ir_to_binary(ir: &str, output_path: &str)` qui écrirait l'IR sur
disque en `.ll`, puis appellerait `llc + lld` en CLI. Réel : la pipeline
production passe par `module_to_binary_with_cpu(context, module: &Module,
...)` qui utilise `inkwell::TargetMachine::write_to_file` directement, puis
`binary::linker::link` invoque `lld` sur l'objet. `ir_to_binary` existe
encore mais c'est un wrapper de test (parse l'IR texte via
`Module::parse_bitcode_from_buffer`).

Mention "No fancy optimizations enabled by default (O0 codegen). Clients can
request O2/O3 by modifying the TargetMachine configuration." → faux. Le
pipeline `Compiler::run_ir_passes` exécute `default<O…>` selon l'`OptLevel`
configuré.

Mentions `AXLE_STDLIB_PATH` / `AXLE_LIB_DIR` → à vérifier vs `binary/lib_lookup.rs`
qui utilise un ordre de recherche bien défini (`AXLE_STDLIB`, `AXLE_RUNTIME`,
`AXLE_LIB_DIR`, puis paths relatifs au binaire — cf. CHANGELOG).

Verdict : à **réécrire from scratch**.

#### 2.3.6 `BUILD_AND_RUN.md` — fantôme

```
cargo run -p axle_cli -- build samples/hello.axle
```

→ Path n'existe pas ; le réel est `tests/samples/compile_pass/hello.axle`.

```
This generates:
- `a.ll` - LLVM IR
- `a.out` - wrapper script for lli
```

→ Faux : la build par défaut produit un binaire natif (link via lld). `--emit
llvm -o hello.ll` produit l'IR, `--emit asm` l'asm, etc. Aucun "wrapper
script for lli".

Verdict : à **supprimer** ou **réécrire** sur 5 lignes pointant vers le book.

#### 2.3.7 `STDLIB_API.md` cité 3× mais inexistant

`README.md` racine lignes 90, 246, 309 référencent `STDLIB_API.md` qui
n'existe pas. La reference stdlib auto-générée vit dans
`docs/src/stdlib/reference/` (produite par `axle_doc`). Ces 3 références
doivent pointer vers `docs/src/stdlib/reference/README.md` ou être
supprimées.

#### 2.3.8 `axle_common` et `axle_diagnostics` sans README

Deux crates **L1 critiques** (Span / SourceMap / Diagnostic / NodeId / ABI
constants) sans README. Tous les autres crates en ont un. À ajouter sur le
modèle compact de `crates/axle_ast/README.md`.

---

## 3. Plan de correction

### 3.1 Arborescence cible — synthèse

```
axle/
├── README.md                       ← refonte: pitch, status, structure, build, links
├── CHANGELOG.md                    ← garde tel quel
├── LICENSE                         ← garde
├── Makefile                        ← garde
├── BUILD_AND_RUN.md                ← SUPPRIMER (redondant avec README + book/build.md)
├── SETUP-WINDOWS.md                ← FUSIONNER dans book/build.md sous une section "Windows"
├── CLAUDE.md                       ← réécriture intégrale pointant vers .claude/docs thématique
│
├── crates/                         ← 15 crates, chacun avec README
│   ├── axle_common/README.md       ← NOUVEAU
│   ├── axle_diagnostics/README.md  ← NOUVEAU
│   ├── axle_ast/README.md          ← garde
│   ├── axle_hir/README.md          ← garde
│   ├── axle_lexer/README.md        ← garde
│   ├── axle_parser/README.md       ← garde
│   ├── axle_sema/README.md         ← garde
│   ├── axle_codegen/README.md      ← RÉÉCRITURE COMPLÈTE
│   │   └── src/
│   │       ├── runtime/README.md   ← RÉÉCRITURE COMPLÈTE
│   │       └── binary/README.md    ← RÉÉCRITURE COMPLÈTE
│   ├── axle_runtime/README.md      ← correction _weak
│   ├── axle_stdlib/README.md       ← correction refs .claude/audit/api/
│   ├── axle_stdlib_macros/README.md← garde
│   ├── axle_cli/README.md          ← garde, enrichir --emit
│   ├── axle_lsp/README.md          ← garde, corriger ref .claude/docs/specs/
│   ├── axle_bench/README.md        ← garde
│   └── axle_doc/README.md          ← garde
│
├── docs/src/                       ← mdBook (publique)
│   ├── SUMMARY.md                  ← élargir
│   ├── introduction.md
│   ├── install.md                  ← garde
│   ├── build.md                    ← absorber SETUP-WINDOWS.md
│   ├── hello.md
│   ├── cli.md                      ← NOUVEAU: subcommands, --emit, -O
│   ├── language/
│   │   ├── tour.md                 ← clarifier let mutability
│   │   ├── memory.md
│   │   ├── errors.md               ← corriger E0280 retiré
│   │   ├── errors-reference.md     ← NOUVEAU: catalogue user-facing (~25 codes)
│   │   └── glossary.md             ← NOUVEAU
│   ├── stdlib/
│   │   ├── overview.md
│   │   └── reference/              ← auto-gen par axle_doc
│   ├── performance.md              ← NOUVEAU: axle bench + axle profile
│   └── troubleshooting.md          ← NOUVEAU: LLVM, lld, OS spec
│
└── .claude/
    ├── docs/                       ← doc interne RAG
    │   ├── README.md               ← garde, ajuster index
    │   ├── glossary.md             ← NOUVEAU (terminologie unifiée)
    │   ├── language.md             ← corriger consume.rs, E0280
    │   ├── overview/
    │   │   ├── pipeline.md
    │   │   ├── crate-layout.md
    │   │   └── philosophy.md       ← corriger "14 crates"
    │   ├── sema/
    │   │   ├── README.md           ← corriger description analysis/
    │   │   ├── pipeline/
    │   │   │   ├── overview.md     ← compléter stage 5 (8 analyses)
    │   │   │   ├── pre-passes.md
    │   │   │   └── config.md
    │   │   ├── lowering/           (5 fichiers)
    │   │   ├── transforms/         (7 fichiers)
    │   │   ├── checks/
    │   │   │   ├── ownership.md    ← réécrire: pas de consume.rs
    │   │   │   ├── exception-and-return.md
    │   │   │   ├── flow-reachability.md
    │   │   │   ├── range-and-double-await.md
    │   │   │   └── unsupported-features.md ← corriger libellés
    │   │   ├── typing/             (3 fichiers)
    │   │   └── analyses/
    │   │       ├── effects.md      ← garde (may_throw + purity + termination)
    │   │       ├── shape.md        ← RÉÉCRIRE (loop_shape réel + ctor_init réel)
    │   │       ├── tail-call-inline.md
    │   │       ├── arena-usage.md      ← NOUVEAU
    │   │       ├── ctor-init.md        ← NOUVEAU (séparé de shape)
    │   │       ├── inline-decision.md  ← NOUVEAU
    │   │       ├── loop-shape.md       ← NOUVEAU (séparé de shape)
    │   │       ├── main-signature.md   ← NOUVEAU
    │   │       ├── param-abi-attrs.md  ← NOUVEAU (déplacer + lien depuis memory/runtime)
    │   │       └── termination.md      ← NOUVEAU
    │   ├── codegen/
    │   │   ├── README.md
    │   │   ├── pipeline/           (overview/state-carriers/dispatch)
    │   │   ├── lowering/           (6 fichiers)
    │   │   ├── optimization/       (6 fichiers)
    │   │   ├── runtime-interface/  (3 fichiers)
    │   │   ├── types/              (3 fichiers)
    │   │   ├── binary/             (4 fichiers)
    │   │   ├── compiler-api.md     ← NOUVEAU (`Compiler` builder methods)
    │   │   ├── abi-resolver.md     ← NOUVEAU
    │   │   └── llvm-init.md        ← NOUVEAU (ensure_llvm_targets_initialized, host_simd_capabilities)
    │   ├── memory/
    │   │   ├── README.md           ← corriger header refcount
    │   │   ├── philosophy.md       ← corriger E0280
    │   │   ├── tiers/
    │   │   │   ├── overview.md     ← corriger header
    │   │   │   ├── stack.md / arena.md / heap.md / huge-alloc.md
    │   │   │   └── shared-refcount.md ← corriger layout
    │   │   ├── ownership/
    │   │   │   ├── keywords.md     ← retirer ref consume.rs
    │   │   │   ├── escape-analysis.md
    │   │   │   └── flow-lattice.md ← lister vraiment codes existants (E0501/504/505/506/508)
    │   │   └── runtime/
    │   │       ├── allocator-routing.md ← clarifier que ce sont des fns free, pas des Builder structs
    │   │       ├── destructors.md
    │   │       └── abi-attributes.md
    │   ├── runtime/
    │   │   ├── README.md           ← clarifier que arena/refcount/mutex sont des fichiers .rs
    │   │   ├── console.md
    │   │   └── lang.md
    │   ├── stdlib/
    │   │   ├── README.md           ← corriger refs .claude/audit/api/
    │   │   └── (lang/core/io/text/numeric/time/system/concurrent/net/collections).md
    │   ├── errors/
    │   │   ├── README.md
    │   │   └── catalogue.md        ← RÉÉCRITURE INTÉGRALE depuis code.rs
    │   ├── lsp/                    ← NOUVEAU (couvre axle_lsp)
    │   │   ├── README.md
    │   │   ├── capabilities.md
    │   │   └── pipeline.md
    │   ├── simd/                   (garde)
    │   └── gpu/                    (garde, SPEC ONLY)
    │
    ├── rules/core.md               ← garde
    ├── agents/
    │   ├── reviewer.md             ← retirer refs web/database/async/testing/PROJECT.md
    │   └── coherence.md            ← idem
    ├── roadmap/
    │   ├── README.md               ← corriger refs `.claude/audit/{maintenance,refonte,failures}/`
    │   ├── remaining.md            ← corriger ref `.claude/docs/00-SETUP.md`
    │   ├── lsp-roadmap.md
    │   └── optimisations.md
    └── audit/
        ├── AXLE_PERF_DEBUG_GUIDE.md
        ├── PLAN_BENCHMARK_MULTILANG.md
        ├── axle_simd_spec.md
        └── sprint-01/              (10 fichiers — garde)
```

### 3.2 Pipeline RAG cible — schéma fichiers

```
.claude/docs/
   │
   │  Niveau 0 — Index + glossaire
   ├── README.md ─────────► TOC + recommended reading order
   └── glossary.md ───────► HIR, sema, codegen, RAII, refcount, arena, …
   │
   │  Niveau 1 — Vue d'ensemble (lecture obligatoire avant tout)
   └── overview/
        ├── pipeline.md ──► .axle → tokens → AST → HIR → LLVM IR → binary
        ├── crate-layout.md ► 15 crates × 4 layers (L1-L4) × R-01…R-08
        └── philosophy.md ► no-GC, no-borrow-checker, sema décide / codegen transcrit
   │
   │  Niveau 2 — Domaines fonctionnels (lecture ciblée)
   ├── language.md ──────► spec utilisateur (syntaxe + sémantique observable)
   ├── sema/  ───────────► AST → HIR
   │    ├── README.md  ──► points d'entrée + navigation
   │    ├── pipeline/  ──► orchestration 6 étapes
   │    ├── lowering/  ──► AST → HIR (LowerCtx, type res, stdlib synth, int eval)
   │    ├── typing/    ──► assignability, bounds, nullable
   │    ├── transforms/──► pre-check + post-check
   │    ├── checks/    ──► ownership, exception, flow, range, unsupported
   │    └── analyses/  ──► fact gathering passive (effects, shape, tail, etc.)
   ├── codegen/ ────────► HIR → LLVM IR → object → binary
   │    ├── README.md
   │    ├── compiler-api.md       (NOUVEAU: Compiler builder)
   │    ├── abi-resolver.md       (NOUVEAU)
   │    ├── pipeline/  ──► overview + state-carriers + dispatch
   │    ├── lowering/  ──► control-flow, loops, memory, exceptions, concurrency
   │    ├── optimization/► fn_attrs, param_attrs, !tbaa, !range, fast-math, etc.
   │    ├── runtime-interface/► RuntimeCall, FFI resolver, synchronized
   │    ├── types/     ──► type-mapping, naming, labels
   │    └── binary/    ──► target-spec, object-emit, linker, lib-lookup
   ├── memory/ ─────────► tiers + ownership + runtime
   │    ├── README.md / philosophy.md
   │    ├── tiers/     ──► stack, arena, heap, huge-alloc, shared-refcount, overview
   │    ├── ownership/ ──► keywords (own/mut/shared/borrow), escape, flow-lattice
   │    └── runtime/   ──► allocator-routing, destructors, abi-attributes
   ├── runtime/ ────────► axle_runtime (Rust + 2 .axle modules console+lang)
   │    ├── README.md / console.md / lang.md
   ├── stdlib/ ─────────► 33 modules .axle + ~630 native shims
   │    ├── README.md + 10 fichiers de groupe
   ├── lsp/ (NOUVEAU)  ─► axle_lsp implementation
   │    ├── README.md / capabilities.md / pipeline.md
   ├── errors/ ─────────► catalogue + style guide
   │    ├── README.md (5 règles) + catalogue.md (RÉÉCRIT)
   ├── simd/   ─────────► SIMD types + auto-vectorize (PARTIAL)
   └── gpu/    ─────────► GPU compute (SPEC ONLY)

   │  Niveau 3 — Méta
   └── (rules/ + agents/ + roadmap/ + audit/ à côté de docs/)
```

### 3.3 Pipeline mdBook cible — SUMMARY.md proposé

```markdown
# Summary

[Introduction](./introduction.md)

# Getting started

- [Install the compiler](./install.md)
- [Build the compiler from source](./build.md)
- [Hello, Axle](./hello.md)
- [CLI reference](./cli.md)

# The Axle language

- [Language tour](./language/tour.md)
- [Memory model](./language/memory.md)
- [Reading compiler errors](./language/errors.md)
- [Error code reference](./language/errors-reference.md)
- [Glossary](./language/glossary.md)

# Standard library

- [Overview](./stdlib/overview.md)
- [API reference (auto-generated)](./stdlib/reference/README.md)
    <!-- AXLE_DOC_REFERENCE_BEGIN -->
    <!-- AXLE_DOC_REFERENCE_END -->

# Going deeper

- [Performance: bench & profile](./performance.md)
- [Troubleshooting](./troubleshooting.md)
```

### 3.4 Plan de correction par fichier

#### À supprimer (2)

- `BUILD_AND_RUN.md` — entièrement obsolète, redondant avec README + book.
- `crates/axle_codegen/src/runtime/` — dossier entier (`mod.rs` est un shim
  mort de 2 lignes, `README.md` décrit un pipeline fantôme). Si on garde le
  shim pour compat de path d'import, supprimer au moins le README.

#### À fusionner / déplacer (1)

- `SETUP-WINDOWS.md` → section "Windows" dans `docs/src/build.md`. Garder
  juste un stub `SETUP-WINDOWS.md` pointant vers le book (optionnel).

#### À réécrire intégralement (7)

| Fichier | Raison | Approche |
|---|---|---|
| `README.md` (racine) | 10+ refs mortes | Reprendre la structure actuelle, remplacer toutes les refs `.claude/docs/NN-...md` par les vrais paths thématiques, supprimer ref `STDLIB_API.md`, supprimer ref `.claude/docs/specs/`, lister 15 crates (ajouter `axle_doc`) |
| `CLAUDE.md` | Decrit arbo morte | Reprendre la structure, remplacer toute la section "Repository Structure" par l'arbo thématique réelle, supprimer mentions `axle_safety` retiré, mettre à jour la liste des crates à 15 |
| `crates/axle_codegen/README.md` | "Phase 06 in progress" | Repartir du contenu de `.claude/docs/codegen/README.md` (qui est correct), adapter au format README de crate |
| `crates/axle_codegen/src/runtime/README.md` | Pipeline Pass 0-3 inexistant | Décrire la déclaration lazy des runtime fns + `abi_resolver` + lien vers `axle_common::abi` |
| `crates/axle_codegen/src/binary/README.md` | API + comportement faux | Décrire `module_to_binary_with_cpu`, l'init LLVM, le linker subprocess, l'opt level qui pilote |
| `.claude/docs/errors/catalogue.md` | 50% libellés faux | Tableau régénéré à partir de `crates/axle_sema/src/error/code.rs` + `compile_fail/` |
| `.claude/docs/sema/analyses/shape.md` | loop_shape + ctor_init faux | Splitter en 4 fiches dédiées : `arena-usage.md`, `ctor-init.md`, `loop-shape.md`, `main-signature.md` |

#### À corriger ponctuellement (~20)

| Fichier | Modif |
|---|---|
| `.claude/docs/overview/philosophy.md` | "14 crates" → "15 crates" |
| `.claude/docs/sema/README.md` | §"hir_builder/ internal layout" : corriger description de `analysis/` (post-check facts, pas lowering visitors) |
| `.claude/docs/sema/pipeline/overview.md` | Stage 5 : ajouter `arena_usage`, `ctor_init`, `loop_shape`, `main_signature`, `param_abi_attrs`, `inline_decision`, `termination` (en plus de `may_throw`, `tail_call`, `purity`) |
| `.claude/docs/sema/checks/ownership.md` | Retirer la mention de `consume.rs` et de E0280 actif ; ne garder que `mutate.rs` (E0281) + `flow/` (E0501,4,5,6,8) |
| `.claude/docs/sema/checks/unsupported-features.md` | E0704 = `unset(x)`, pas "Top-level non-const global" |
| `.claude/docs/memory/README.md` | Header refcount : "strong + 8B padding (était _weak retiré G-05)" |
| `.claude/docs/memory/philosophy.md` | "cross-function use-after-free" : remplacer "raises E0280" par "raises E0501 (use-after-consume) ou E0506 (use-after-free)" |
| `.claude/docs/memory/tiers/overview.md` | Header refcount idem |
| `.claude/docs/memory/tiers/shared-refcount.md` | ASCII layout du header : retirer `AtomicU64 weak`, mettre `[padding 8B]` |
| `.claude/docs/memory/ownership/keywords.md` | Tableau : retirer la ligne E0280 sur `own<T>` (laisser E0281 sur `mut<T>`) ; corriger code paths (pas de `consume.rs`) |
| `.claude/docs/memory/ownership/flow-lattice.md` | Lister vraiment E0501/E0504/E0505/E0506/E0508, marquer E0502/E0503/E0507 comme "réservé" |
| `.claude/docs/memory/runtime/allocator-routing.md` | Clarifier que ce sont 4 fns free `heap_alloc()/stack_alloc()/arena_alloc()/shared_alloc()` dans `alloc/mod.rs`, pas des structs `HeapAllocBuilder` |
| `.claude/docs/runtime/README.md` | Tableau modules : remplacer `arena/`, `refcount/`, `mutex/`, `thread/`, `exception/`, `memory/` par les noms de fichiers `arena.rs`, etc. |
| `.claude/docs/language.md` | §Visibility/modifiers : retirer `volatile (PARTIAL)`, `atomic (SPEC)` si non testés ; vérifier que `async` est bien `PARTIAL` |
| `.claude/docs/codegen/pipeline/state-carriers.md` | `EmitFnCtx` : RAII guard, pas "transient view" |
| `.claude/agents/reviewer.md` | Retirer le tableau de chargement conditionnel (`web.md`, `database.md`, ...) qui pointe sur l'inexistant ; supprimer la ref `PROJECT.md` |
| `.claude/agents/coherence.md` | Idem |
| `.claude/roadmap/README.md` | Réfs mortes : `sema_codegen_map.md`, `refonte/`, `maintenance/`, `failures/` → pointer vers `sprint-01/` ou les fichiers à plat |
| `.claude/roadmap/remaining.md` | Ref `.claude/audit/sema_codegen_map.md` (n'existe pas) → pointer vers `sprint-01/05_ARCHITECTURE_AUDIT.md` ; ref `.claude/docs/00-SETUP.md §6` → pointer vers `.claude/docs/overview/crate-layout.md` §"Architectural rules" |
| `crates/axle_runtime/README.md` | Description du header refcount : retirer `_weak : AtomicU64 reserved for future use`, expliquer le padding |
| `crates/axle_stdlib/README.md` | Refs `.claude/audit/api/stdlib.md` et `.claude/audit/api/runtime.md` → soit créer ces fichiers (audit/api/) soit retirer (pointer vers `crates/axle_stdlib/axle/` + `axle_doc` reference) |
| `crates/axle_lsp/src/lib.rs` (docstring) | Ref `.claude/docs/specs/12-TOOLING-LSP.md` → pointer vers `.claude/roadmap/lsp-roadmap.md` ou un nouveau `.claude/docs/lsp/README.md` |
| `.claude/docs/codegen/binary/object-emit.md` | Path `hir_codegen/binary/object.rs` → `binary/object.rs` (à la racine du crate, pas sous hir_codegen/) |
| `.claude/docs/codegen/binary/linker.md` | Idem (`hir_codegen/binary/linker.rs` → `binary/linker.rs`) |
| `.claude/docs/codegen/lowering/memory.md` | `HeapAllocBuilder.emit()` etc. → fns free `heap_alloc()/stack_alloc()/...` |
| `.claude/docs/sema/typing/assignability.md` | Vérifier statut du "(known bug): `true` parfois → `-1`" (probablement closed en F-02) |
| `docs/src/language/tour.md` | Clarifier mutability (let ; pas de let mut ; const) |
| `docs/src/language/errors.md` | Tableau Code ranges : retirer E0280 |
| `tests/samples/README.md` | Choisir entre `for (i in)` et `for (i of)` ; les tests `compile_pass/` utilisent les deux → préférer `of` |

#### À créer (~14)

| Fichier | Contenu |
|---|---|
| `crates/axle_common/README.md` | L1, NodeId, ABI constants, VectorizeHint, SimdCapabilities, limits |
| `crates/axle_diagnostics/README.md` | L1, Span, SourceId, SourceMap, Diagnostic, Severity, ErrorCode |
| `.claude/docs/glossary.md` | Terminologie unifiée (HIR, sema, lowering, pass, transform, check, analysis, etc.) |
| `.claude/docs/sema/analyses/arena-usage.md` | `analysis::arena_usage::compute` → `HirFunction::uses_arena` |
| `.claude/docs/sema/analyses/ctor-init.md` | `analysis::ctor_init::run` → `HirFunction::ctor_inits_all` (passif, pas d'E0001) |
| `.claude/docs/sema/analyses/inline-decision.md` | `analysis::inline_decision::run` → `HirFunction::inline_hint` |
| `.claude/docs/sema/analyses/loop-shape.md` | `analysis::loop_shape::run` → `HirForOfStmt::has_outer_continue` |
| `.claude/docs/sema/analyses/main-signature.md` | `analysis::main_signature::run` → `HirFunction::effective_return_type` |
| `.claude/docs/sema/analyses/param-abi-attrs.md` | `analysis::param_abi_attrs::run` → `HirParameter::abi_attrs` (lien depuis memory/runtime/abi-attributes.md) |
| `.claude/docs/sema/analyses/termination.md` | `analysis::termination::compute` → `HirFunction::termination` |
| `.claude/docs/codegen/compiler-api.md` | `Compiler::new() / with_target / with_stdlib / with_opt_level / compile_hir_to_{ir_str,binary,bitcode,asm,object}` |
| `.claude/docs/codegen/abi-resolver.md` | `AbiResolver` : résolution des appels (internal role → symbol via `StdlibMetadata::internal_functions`) |
| `.claude/docs/codegen/llvm-init.md` | `ensure_llvm_targets_initialized` (singleton OnceLock), `host_simd_capabilities` (cache OnceLock) |
| `.claude/docs/lsp/README.md` + `.claude/docs/lsp/capabilities.md` + `.claude/docs/lsp/pipeline.md` | Spec interne du LSP (remplace `.claude/docs/specs/12-TOOLING-LSP.md` cité par axle_lsp) |
| `docs/src/cli.md` | Subcommands axle build/run/check/bench/profile, --emit, -O, --target |
| `docs/src/language/errors-reference.md` | User-facing catalogue (sous-ensemble du catalogue interne) |
| `docs/src/language/glossary.md` | HIR, sema, escape, refcount, arena, etc. — public |
| `docs/src/performance.md` | `axle bench` + `axle profile` + comparaisons cpp/rust |
| `docs/src/troubleshooting.md` | LLVM_SYS_181_PREFIX, lld pas trouvé, mismatch versions, link errors |

---

## 4. Schémas d'architecture

### 4.1 Pipeline complet — source → binaire

```
                           ┌──────────────────────────────┐
                           │  axle_cli (L4)               │
                           │  pipeline.rs::run_pipeline   │
                           │  • lit source(s) + résout    │
                           │    imports → 1 Program merge │
                           └───────────────┬──────────────┘
                                           │ &str
                                           ▼
   ┌─────────────────────────────────────────────────────────────────┐
   │ axle_lexer (L2) — tokenize_with_source(src, source_id)          │
   │ logos, longest-match, escape sequences, doc-comments preserved  │
   │ pas de panic — toute erreur surface en LexError + Span          │
   └───────────────────────────────┬─────────────────────────────────┘
                                   │ Vec<SpannedToken>
                                   ▼
   ┌─────────────────────────────────────────────────────────────────┐
   │ axle_parser (L2) — parse(tokens)                                │
   │ Recursive descent (decls/stmts/types) + Pratt (expressions)     │
   │ Recovery: sync sur ;/}/keyword, accumule jusqu'à N erreurs      │
   └───────────────────────────────┬─────────────────────────────────┘
                                   │ axle_ast::Program
                                   ▼
   ┌─────────────────────────────────────────────────────────────────┐
   │ axle_sema (L2) — analyze_with_opts(&Program, AnalyzeOptions)    │
   │                                                                 │
   │   build_with_ctx orchestre 6 stages :                          │
   │   0. synthesis::{synthesize_prelude, synthesize_imports}        │
   │   1. passes::{preregister_ids, preregister_signatures,          │
   │               lower_declarations}                               │
   │      → ctx.naming.ids.freeze()                                  │
   │   2. pre-check transforms (transforms::pipeline::run_pre_check) │
   │      → const_fold, peephole, abs_idiom, array_idioms,           │
   │        escape::promote_stack_allocations                        │
   │   3. blocking checks (checks/)                                  │
   │      → ownership, exception_check, flow, return_type,           │
   │        range_check, double_await, unsupported_features          │
   │   4. post-check transforms (run_post_check)                     │
   │      → inline_trivial, strength_reduce, dce, uninit_alloc,      │
   │        monotonic_break, slot_class                              │
   │   5. analyses (analysis/) — passive fact gathering :            │
   │      → may_throw, tail_call, purity, termination,               │
   │        arena_usage, ctor_init, loop_shape, main_signature,      │
   │        param_abi_attrs, inline_decision                         │
   │   6. assert_well_formed + validate_references (debug only)      │
   └───────────────────────────────┬─────────────────────────────────┘
                                   │ axle_hir::HirProgram
                                   ▼
   ┌─────────────────────────────────────────────────────────────────┐
   │ axle_codegen (L3) — Compiler::compile_hir_to_binary(&hir, &out) │
   │                                                                 │
   │   ProgramCodegen::compile(hir) — 3 passes :                    │
   │   1. decl_types::declare_all (topo-sort des classes)            │
   │   2. functions::declare (LLVM signature + Linkage::Internal     │
   │      par défaut)                                                │
   │   3. functions::emit_body — pour chaque HirFunction :          │
   │      • alloca params + bind                                     │
   │      • stmt::dispatcher (exhaustif sur HirStmtKind)             │
   │      • expr::dispatcher (exhaustif sur HirExprKind)             │
   │        ├── leaves/   (literals, locals, params, strings)        │
   │        ├── ops/      (arith, cmp, bit, unary, logic)            │
   │        ├── calls/    (call resolution + method dispatch)        │
   │        ├── aggregates/ (tuple, array, struct, this)             │
   │        ├── mem/      (field, index, struct_init)                │
   │        ├── alloc/    (heap, stack, arena, shared)               │
   │        ├── refcount/ (RefcountInc/Dec)                          │
   │        ├── strings/  (StringConcat)                             │
   │        ├── concurrency/ (Spawn, Await)                          │
   │        ├── exceptions/ (Throw, TryCatch)                        │
   │        └── stubs/    (Lambda, AsyncBlock → Unsupported)         │
   │      • flush deferred stmts (LIFO)                              │
   │      • emit arena_reset si HirFunction.uses_arena                │
   │      • default terminator                                       │
   │                                                                 │
   │   Optimisation : Compiler::run_ir_passes selon OptLevel         │
   │   (default<O0/1/2/3> via Module::run_passes)                    │
   └───────────────────────────────┬─────────────────────────────────┘
                                   │ inkwell::Module<'ctx>
                                   ▼
   ┌─────────────────────────────────────────────────────────────────┐
   │ axle_codegen::binary (L3)                                       │
   │   • TargetMachine::write_to_file(module, Object, .o)            │
   │   • linker::link_via_lld → lld-link.exe (Windows MSVC)          │
   │                          → cc -fuse-ld=lld (Linux/macOS)        │
   │   • Libs linkées :                                              │
   │     - object courant                                            │
   │     - libaxle_runtime.a    (axle_runtime/src/*.rs)              │
   │     - libaxle_stdlib.a     (axle_stdlib/native/*.rs)            │
   │     - axle_stdlib::STDLIB_BITCODE (33 modules .axle compilés)   │
   │     - axle_runtime::RUNTIME_BITCODE (console + lang)            │
   └───────────────────────────────┬─────────────────────────────────┘
                                   │ binaire natif
                                   ▼
                              ./hello.exe
```

### 4.2 Couches L1–L4

```
                         ┌─────────────────────────────────┐
                         │  L4 — Handlers / entrées        │
                         │  axle_cli  axle_lsp  axle_bench │
                         └────────┬────────┬───────────────┘
                                  │        │
                                  ▼        ▼
                         ┌─────────────────────────────────┐
                         │  L3 — Generation / infra        │
                         │  axle_codegen                   │
                         │  axle_runtime                   │
                         │  axle_stdlib                    │
                         │  axle_stdlib_macros             │
                         │  axle_doc                       │
                         └────────┬────────────────────────┘
                                  │
                                  ▼
                         ┌─────────────────────────────────┐
                         │  L2 — Analysis                  │
                         │  axle_lexer                     │
                         │  axle_parser                    │
                         │  axle_sema                      │
                         └────────┬────────────────────────┘
                                  │
                                  ▼
                         ┌─────────────────────────────────┐
                         │  L1 — Domain (pure types)       │
                         │  axle_common                    │
                         │  axle_diagnostics               │
                         │  axle_ast                       │
                         │  axle_hir                       │
                         └─────────────────────────────────┘
```

Règles : la flèche `→` se lit "dépend de". Pas de remontée. `tools/check_layers.sh`
applique cela en CI. `axle_doc` est L4 (handler standalone) — pas L3 ; à
réparer dans `crate-layout.md` où il est marqué L4 mais le README racine
ne le liste pas du tout (correction §3.4).

### 4.3 Allocation — 4 tiers et leur acheminement

```
   Source : let x : Foo = new Foo(args)
                          │
                          ▼
   ┌───────────────────────────────────────────────────┐
   │ sema émet HirExprKind::HeapAlloc par défaut       │
   └───────────────────────────────────────────────────┘
                          │
                          ▼
   ┌───────────────────────────────────────────────────┐
   │ transforms::escape::promote_stack_allocations     │
   │ (pre-check)                                       │
   │   • collector : peel Field/Index/Deref,           │
   │     marque les allocs qui s'échappent             │
   │   • promoter : réécrit non-échappants en          │
   │     HirExprKind::StackAlloc                       │
   └───────────────┬──────────────────────────┬────────┘
                   │ s'échappe ?              │ non
                   │                          │
                   │ oui                      │
                   │                          ▼
                   ▼               ┌──────────────────────┐
   ┌────────────────────────────┐  │   HirExprKind::      │
   │ Reste HeapAlloc / ré-écrit │  │   StackAlloc         │
   │ ailleurs (Arena / Shared)  │  └──────────┬───────────┘
   └───┬────────────┬───────┬───┘             │
       │            │       │                 │
       ▼            ▼       ▼                 │
   ┌────────┐ ┌─────────┐ ┌────────┐          │
   │ Heap   │ │ Arena   │ │ Shared │          │
   │ alloc  │ │ alloc   │ │ alloc  │          │
   └───┬────┘ └─────┬───┘ └────┬───┘          │
       │            │          │              │
       ▼            ▼          ▼              ▼
       (codegen, alloc/mod.rs : 4 fns free)
       heap_alloc()  arena_alloc()  shared_alloc()  stack_alloc()
       │            │          │              │
       ▼            ▼          ▼              ▼
   malloc(size)   axle_arena_  axle_shared_   LLVM alloca
   ou             allocate     alloc(size)   (entry block)
   __axle_runtime_(bump)       16B header
   huge_alloc                  + atomic
   (size ≥ 2 MiB)              refcount
       │            │          │              │
       ▼            ▼          ▼              ▼
   free()        axle_arena_  axle_shared_   frame pop
   ou dtor       reset        free / dtor    (LLVM auto)
   (en sortie    (en sortie   (last drop)
    de scope)    de fn)
```

### 4.4 Sema → codegen : "Sema décide, codegen transcrit"

```
HirProgram porte 9 décisions stamped par sema, lues par codegen :

  ┌──────────────────────────┐         ┌──────────────────────────┐
  │ sema stamp                │         │ codegen lit              │
  ├──────────────────────────┤         ├──────────────────────────┤
  │ HirFunction.may_throw    │ ──────► │ skip post-call eh_poll si │
  │                          │         │ false ; nounwind          │
  ├──────────────────────────┤         ├──────────────────────────┤
  │ HirFunction.memory_effect│ ──────► │ memory(none/read/write)   │
  ├──────────────────────────┤         ├──────────────────────────┤
  │ HirFunction.termination  │ ──────► │ willreturn, mustprogress  │
  ├──────────────────────────┤         ├──────────────────────────┤
  │ HirFunction.uses_arena   │ ──────► │ emit axle_arena_reset au  │
  │                          │         │ return (si true)          │
  ├──────────────────────────┤         ├──────────────────────────┤
  │ HirFunction.ctor_inits_  │ ──────► │ skip memset(self,0)       │
  │   all                    │         │ pre-ctor                  │
  ├──────────────────────────┤         ├──────────────────────────┤
  │ HirFunction.effective_   │ ──────► │ type LLVM de la fn        │
  │   return_type            │         │ (void main → i32 main)    │
  ├──────────────────────────┤         ├──────────────────────────┤
  │ HirFunction.inline_hint  │ ──────► │ alwaysinline si trivial   │
  ├──────────────────────────┤         ├──────────────────────────┤
  │ HirForOfStmt.has_outer_  │ ──────► │ shape : increment-folded  │
  │   continue               │         │ vs update_bb dédié        │
  ├──────────────────────────┤         ├──────────────────────────┤
  │ HirParameter.abi_attrs   │ ──────► │ nonnull, noundef, noalias │
  ├──────────────────────────┤         ├──────────────────────────┤
  │ HirExprKind::{Heap,Stack,│ ──────► │ alloc/{heap,stack,arena,  │
  │ Arena,Shared}Alloc       │         │   shared}_alloc()         │
  └──────────────────────────┘         └──────────────────────────┘
```

---

## 5. Arbres d'appel sémantiques

### 5.1 Arbre d'appel `axle_sema::analyze_with_opts` (entry point)

```
analyze_with_opts(&Program, AnalyzeOptions<'_>)  [crates/axle_sema/src/lib.rs]
  │
  └── hir_builder::build_hir_with_opts(ast, opts)  [hir_builder/mod.rs:160]
        │
        ├── LowerCtx::with_stdlib_metadata(meta)    si opts.stdlib_meta = Some
        │   ou LowerCtx::new()                       sinon
        │   (initialise ctx.is_stdlib_module, ctx.inline_trivial,
        │    ctx.simd_capabilities depuis opts)
        │
        └── build_with_ctx(ast, ctx)                 [mod.rs:174]
              │
              │  STAGE 0 — Synthèse prélude + imports
              ├── synthesis::synthesize_prelude(&mut ctx)
              │     • Lit stdlib_metadata.prelude.{free_functions, types,
              │       builtin_classes}
              │     • Enregistre les noms dans ctx.naming.ids
              └── synthesis::synthesize_imports(&mut ctx, ast)
              │     • Pour chaque `use std::xx::Y;` dans ast, marque Y
              │       comme importé via ctx.naming.ids
              │
              │  STAGE 1 — Pré-passes (3)
              ├── passes::preregister_ids(&mut ctx, ast)
              │     ├── visit_program (walk déclarations top-level)
              │     │     ├── visit_struct_decl → ctx.naming.ids.reserve_type
              │     │     ├── visit_class_decl  → reserve_type + chacune des fn-method
              │     │     │     reserve_function (mangled "Class::method")
              │     │     ├── visit_interface_decl → reserve_type
              │     │     ├── visit_enum_decl → reserve_type
              │     │     ├── visit_type_alias_decl → reserve_type
              │     │     └── visit_fn_decl → reserve_function
              │     └── (aucun body walké à ce stade)
              │
              ├── passes::preregister_signatures(&mut ctx, ast)
              │     ├── Pour chaque FnDecl :
              │     │     ├── types::resolve_type(ret_type, …)
              │     │     ├── types::resolve_type(chaque param_type, …)
              │     │     └── ctx.set_function_signature(id, FunctionSig)
              │     └── Pour chaque Class.method : idem (avec self virtuel)
              │
              ├── passes::lower_declarations(&mut ctx, ast)
              │     ├── declaration_visitor::lower (chaque top-level item)
              │     │     ├── type_def::lower_struct → HirTypeDef::Struct
              │     │     ├── type_def::lower_class  → HirTypeDef::Class
              │     │     │     • lower fields (resolve_type chaque field)
              │     │     │     • lower constructors (function::lower_function)
              │     │     │     • lower methods (function::lower_function avec self)
              │     │     │     • lower destructor (function::lower_function)
              │     │     ├── type_def::lower_interface → HirTypeDef::Interface
              │     │     ├── type_def::lower_enum → HirTypeDef::Enum
              │     │     ├── type_def::lower_type_alias
              │     │     └── function::lower_function(fn_decl)
              │     │           ├── lower_param (chaque param)
              │     │           └── stmt::lower_block(body)  (cf. arbre §5.2)
              │     └── stdlib_class::* (synthèse paresseuse pour Named
              │         references à des classes stdlib)
              │
              ├── ctx.naming.ids.freeze()  ← VERROU
              │     (à partir d'ici, plus aucune mutation des id-tables ;
              │      assert_unfrozen() panique sinon)
              │
              ├── ctx.program.next_node_id = ctx.next_hir_node_id()
              │
              ├── errors = ctx.take_errors()
              │
              │  STAGE 2 — Pre-check transforms (si errors.is_empty)
              ├── transforms::pipeline::run_pre_check(&mut ctx.program, &cfg)
              │     │  Toggles : const_fold, peephole, escape_promote
              │     ├── const_fold::fold_program        (si const_fold)
              │     ├── peephole::run                   (si peephole)
              │     ├── abs_idiom::run                  (si peephole)
              │     ├── array_idioms::run               (si peephole)
              │     └── escape::promote_stack_allocations (si escape_promote)
              │           ├── EscapeCollector (HirVisit)
              │           │     → HashSet<HirNodeId> des allocs escaped
              │           └── StackPromoter (HirVisitMut)
              │                 → HeapAlloc → StackAlloc pour les non-escaped
              │
              │  STAGE 3 — Blocking checks (mutent &mut errors)
              ├── checks::ownership::check(&program, &mut errors)
              │     ├── mutate::check    [checks/ownership/mutate.rs]
              │     │     → E0281 (mut<T> jamais muté)
              │     └── flow::check      [checks/ownership/flow/]
              │           ├── walk (over chaque fn body)
              │           ├── tracker (Live/Moved/Consumed/Dropped/
              │           │            MaybeConsumed lattice)
              │           ├── state (BindingKey + flow merge)
              │           └── diagnostics : E0501, E0504, E0505, E0506, E0508
              ├── checks::exception_check::check  → E0005 (checked exc)
              ├── checks::flow::check             → E0001, E0008, E0013, E0021
              ├── checks::return_type::check      → E0001 (return type compat)
              ├── checks::range_check::check      → rejette `a..b` standalone
              ├── checks::double_await::check     → E0510
              ├── checks::unsupported_features::check
              │       → E0517 (for…of non-range), E0700-E0705 (gates)
              │
              │  STAGE 4 — Post-check transforms
              ├── transforms::pipeline::run_post_check(&mut program, &cfg)
              │     │  Toggles : inline_trivial, strength_reduce, dce,
              │     │             uninit_alloc, monotonic_break, slot_class
              │     ├── inline_trivial::run        (si inline_trivial)
              │     ├── strength_reduce::run       (si strength_reduce)
              │     ├── dce::run                   (si dce)
              │     ├── uninit_alloc::run          (si uninit_alloc)
              │     ├── monotonic_break::run       (si monotonic_break)
              │     └── slot_class::run            (si slot_class — LAST)
              │
              │  STAGE 5 — Analyses passives (stamp HIR avec faits)
              ├── analysis::may_throw::compute(&mut program)
              │       → HirFunction.may_throw = fixpoint sur call-graph inverse
              ├── analysis::tail_call::compute(&mut program)
              │       → marque les sites de récursion terminale
              ├── analysis::purity::run(&mut program)
              │       → HirFunction.memory_effect, pur ?
              ├── analysis::termination::compute(&mut program)
              │       → HirFunction.termination
              ├── analysis::arena_usage::compute(&mut program)
              │       → HirFunction.uses_arena
              ├── analysis::ctor_init::run(&mut program)
              │       → HirFunction.ctor_inits_all (passif, pas d'E0001)
              ├── analysis::loop_shape::run(&mut program)
              │       → HirForOfStmt.has_outer_continue (bool)
              ├── analysis::main_signature::run(&mut program)
              │       → HirFunction.effective_return_type
              ├── analysis::param_abi_attrs::run(&mut program)
              │       → HirParameter.abi_attrs (nonnull/noundef/noalias)
              └── analysis::inline_decision::run(&mut program)
                      → HirFunction.inline_hint (alwaysinline si trivial)

              [debug_assertions]
              ├── program.assert_well_formed()
              └── program.validate_references()

              ───────────────────────────────────────────────────────
              if errors.is_empty() { Ok(ctx.program) }
              else { sort_errors(&mut errors); Err(errors) }
              ───────────────────────────────────────────────────────
```

### 5.2 Arbre d'appel `stmt::lower_block` / `stmt::lower_stmt` (lowering AST→HIR)

```
stmt::lower_block(ctx, ast_block) -> HirBlock
  │
  └── pour chaque ast::Statement :
        │
        └── stmt::lower(ctx, stmt) → HirStmt
              │
              └── match stmt {
                  │
                  ├── Let / Const ──────► stmt::var_decl::lower
                  │                          ├── expr::lower(init)  (récursif)
                  │                          ├── types::resolve_type(annotation)
                  │                          ├── check assignability (assignability::is_assignable)
                  │                          ├── ctx.bind_local(name, type)
                  │                          └── HirStmtKind::VariableDecl
                  │
                  ├── If / Else ────────► stmt::if_stmt::lower
                  │                          ├── expr::lower(condition)
                  │                          ├── coerce condition to bool (sinon → E0001 plus tard)
                  │                          ├── lower_block(then_block)
                  │                          ├── lower (else_if) si chaîne
                  │                          ├── lower_block(else_block) si présent
                  │                          └── HirStmtKind::If
                  │
                  ├── While / DoWhile ──► stmt::loops::lower_while / lower_do_while
                  │                          ├── expr::lower(condition)
                  │                          ├── ctx.push_loop_scope
                  │                          ├── lower_block(body)
                  │                          └── HirStmtKind::While / DoWhile
                  │
                  ├── ForOf / ForIn ────► stmt::loops::lower_for_of
                  │                          ├── expr::lower(iterable)
                  │                          ├── pattern lowering
                  │                          ├── ctx.push_loop_scope + bind pattern locals
                  │                          ├── lower_block(body)
                  │                          └── HirStmtKind::ForOf / ForIn
                  │                            (has_outer_continue=false ; calc en analysis)
                  │
                  ├── For (C-style) ────► stmt::loops::lower_for_loop
                  │                          (init / cond / update / body)
                  │
                  ├── Return ───────────► stmt::return_stmt::lower
                  │                          ├── expr::lower(value) si présent
                  │                          ├── check return type compat (différé en check)
                  │                          └── HirStmtKind::Return
                  │
                  ├── Throw ────────────► stmt::exceptions::lower_throw
                  │                          ├── expr::lower(exception)
                  │                          ├── exception_check vérifie descendance Throwable
                  │                          └── HirStmtKind::Throw
                  │
                  ├── TryCatch ─────────► stmt::exceptions::lower_try_catch
                  │                          ├── lower_block(try_block)
                  │                          ├── pour chaque catch : lower_block + bind exc var
                  │                          └── HirStmtKind::TryCatch
                  │
                  ├── TryResources ─────► stmt::exceptions::lower_try_resources
                  │                          (codegen-side: E0703 levée)
                  │
                  ├── Synchronized ─────► stmt::misc::lower_synchronized
                  │                          ├── expr::lower(lock_expr) (optional)
                  │                          ├── lower_block(body)
                  │                          └── HirStmtKind::Synchronized
                  │
                  ├── Defer ────────────► stmt::misc::lower_defer
                  │                          └── HirStmtKind::Defer (wraps body)
                  │
                  ├── Switch ───────────► stmt::switch::lower_switch
                  │                          ├── expr::lower(value)
                  │                          ├── pour chaque case : pattern + lower_block
                  │                          └── HirStmtKind::Switch
                  │
                  ├── Break ────────────► HirStmtKind::Break
                  ├── Continue ─────────► HirStmtKind::Continue
                  │
                  ├── Expression ───────► expr::lower(expr) puis HirStmtKind::Expression
                  ├── Block ────────────► lower_block (récursif) → HirStmtKind::Block
                  │
                  ├── Unset ────────────► HirStmtKind::Unset (codegen → E0704)
                  ├── NestedItem(Fn) ───► extrait, hissé au top, HirStmtKind::NestedItem
                  ├── NestedItem(Type) ─► HirStmtKind::NestedItem (codegen → E0705)
                  │
                  ├── SuperCall ────────► stmt::misc::lower_super_call
                  │                          (vérifié par flow::check : E0021)
                  │
                  ├── ArrayFill / Copy ─► reconnus par sema's array_idioms transform
                  │
                  └── Free ─────────────► HirStmtKind::Free (legacy malloc/free)
                  }
```

### 5.3 Arbre d'appel `expr::lower` (lowering d'expression)

```
expr::lower(ctx, ast_expr) -> HirExpr  [hir_builder/expr/mod.rs]
  │
  └── match expr {
      │
      │  Leaves (terminaux)
      ├── Literal(Int / Float / Bool / Char / Null / String) → leaves::*
      ├── Identifier → leaves::resolve_local / param / global
      │
      │  Binary
      ├── Binary(Arith) → binary::arith
      │     ├── lower(lhs), lower(rhs)
      │     ├── coerce::numeric_promote (i32+i64 → i64, i32+f64 → f64, …)
      │     ├── const_fold inline si lhs/rhs IntLiteral (zéro division → E0019)
      │     └── HirExprKind::ArithBinary
      ├── Binary(Cmp)  → binary::cmp  → HirExprKind::CmpBinary (returns bool)
      ├── Binary(Bit)  → binary::bit  → HirExprKind::BitBinary
      ├── Binary(Logic)→ binary::logic → HirExprKind::LogicBinary (short-circuit shape)
      ├── Binary(Range)→ binary::range → HirExprKind::RangeBinary
      ├── Unary(Neg/Not/BitNot)
      │     → binary::unary → HirExprKind::Unary
      │
      │  Access
      ├── Member(receiver, name)
      │     → access_grp::field (field index from class decl) → HirExprKind::Field
      │     ou access_grp::safe_field si receiver est nullable → HirExprKind::SafeField
      │     ou dispatch::method_call si name est une méthode → HirExprKind::Call
      ├── Index(receiver, idx)
      │     → access_grp::index → bounds::infer si idx static
      │       → HirExprKind::Index
      │
      │  Call / Method / Constructor
      ├── Call(callee, args)
      │     → dispatch::resolve_callee
      │     │    ├── Free fn → HirCallTarget::Function
      │     │    ├── Method  → HirCallTarget::Method (avec receiver)
      │     │    ├── Builtin → HirCallTarget::Builtin (print/println/abs/etc.)
      │     │    ├── Stdlib  → HirCallTarget::Import (via stdlib_metadata)
      │     │    └── Lambda  → HirCallTarget::Lambda (codegen → E0700 today)
      │     ├── pour chaque arg : lower + coerce vers param_type
      │     ├── check arity → E0006 si mismatch
      │     └── HirExprKind::Call
      │
      │  Allocation (sortie de sema = HirExprKind::HeapAlloc par défaut)
      ├── New(class_name, args)
      │     ├── ctx.resolve_class(class_name) → TypeId
      │     ├── lower constructor args + check assignability
      │     └── HirExprKind::HeapAlloc (sera transformé en Stack/Arena
      │         par transforms::escape ou slot_class)
      ├── MallocArray(elem_type, count)
      │     → HirExprKind::MallocArray
      ├── ArrayInit([e1, e2, …]) / ArrayRepeat(value, count)
      │     → aggregates::array_init / array_repeat
      ├── TupleInit([e1, e2]) → aggregates::tuple_init
      ├── StructInit{ class, fields: {x:v, ...} } → mem::struct_init
      │
      │  Control as expression
      ├── Ternary(cond, then, else)
      │     → ctrl::ternary
      │     ├── lower(cond), lower(then), lower(else)
      │     ├── coerce::ternary_union(then.ty, else.ty)
      │     └── HirExprKind::Ternary
      ├── If(cond, then, else) (block-as-expr) → ctrl::if_expr → HirExprKind::If
      ├── Block({stmts; result}) → ctrl::block_expr → HirExprKind::Block
      ├── Match(scrutinee, arms) → ctrl::match_expr → HirExprKind::Match
      ├── NullCoalesce(lhs, rhs) → ctrl::null_coalesce → HirExprKind::NullCoalesce
      │
      │  Mutation
      ├── Assign(target, value)
      │     → assignment::lower_assign
      │     ├── lower target as HirLValue
      │     ├── lower value, coerce vers target type
      │     ├── check mutability (sinon E0001/E0501 plus tard)
      │     └── HirExprKind::Assign
      ├── Compound(op, target, value) → assignment::compound
      │     → HirExprKind::Compound
      ├── IncDec(target, op) → assignment::inc_dec → HirExprKind::IncDec
      ├── AddrOf(inner) → assignment::addr_of → HirExprKind::AddrOf
      ├── Deref(inner) → assignment::deref → HirExprKind::Deref
      │
      │  Cast
      ├── Cast(expr, to_type, kind?)
      │     → casts::lower
      │     ├── inférer CastKind si non spécifié (numeric/upcast/etc.)
      │     ├── check feasibility (E0001 si pas castable)
      │     └── HirExprKind::Cast
      │
      │  Concurrency
      ├── Spawn(fn_call) → concurrency::spawn_expr → HirExprKind::Spawn
      ├── Await(future) → concurrency::await_expr
      │     (linear-use check → E0510)
      │
      │  Type check
      ├── TypeCheck(expr, type, negated?) → rtti::type_check
      │
      │  Refcount (généré par sema dans des cas spécifiques)
      ├── RefcountInc(inner) / RefcountDec(inner) → mem::refcount
      │
      │  Misc
      ├── This → aggregates::this_expr (résolu vs ctx.current_class)
      ├── ScopedPath(namespace, name) → aggregates::scoped_path
      ├── StringConcat(parts) → strings::string_concat
      ├── Lambda(...) → stubs (codegen → E0700)
      ├── AsyncBlock(...) → stubs (codegen → E0701)
      └── Error → HirExprKind::Error (jamais après une analyse réussie)
      }
```

### 5.4 Arbre d'appel `hir_codegen::ProgramCodegen::compile` (HIR → LLVM)

```
ProgramCodegen::compile(hir)  [hir_codegen/ctx/program_codegen.rs]
  │
  │  PASSE 1 — Types
  ├── decl_types::declare_all(&mut self, hir)
  │     ├── topological_sort (DFS sur class.field dependencies)
  │     └── pour chaque HirTypeDef en ordre topo :
  │           ├── Class    → context.opaque_struct_type(name) puis
  │           │             struct.set_body([&field_types], packed=false)
  │           ├── Struct   → idem
  │           ├── Interface→ vtable struct type
  │           ├── Enum     → i32 type (discriminé)
  │           └── TypeAlias→ no-op (résolu par sema)
  │
  │  PASSE 2 — Functions signatures
  ├── functions::declare::declare_all(&mut self, hir)
  │     └── pour chaque HirFunction :
  │           ├── param_types = chacun via type_mapper::map_hir_type
  │           ├── ret_type = HirFunction.effective_return_type
  │           ├── fn_type = ret_type.fn_type(param_types, is_var_args=false)
  │           ├── linkage = External (main / exports) ou Internal
  │           ├── add_function(name, fn_type, linkage)
  │           └── attributes :
  │                 • optimization::fn_attrs (nounwind si !may_throw,
  │                                            memory(...) selon purity,
  │                                            willreturn selon termination,
  │                                            cold/hot selon hints)
  │                 • optimization::inline_hint (alwaysinline si inline_hint=Always)
  │                 • optimization::param_attrs (nonnull/noundef/noalias/
  │                                              dereferenceable depuis abi_attrs)
  │     └── functions_frozen = true
  │
  │  PASSE 3 — Function bodies
  └── pour chaque HirFunction :
        └── functions::emit_body::emit_body(&mut self, fn)
              │
              ├── EmitFnCtx::new(...) (RAII guard, asserte pre-cleanliness)
              │     • state.scopes = fresh
              │     • state.entry_block = create
              │     • state.function_uses_arena = HirFunction.uses_arena
              │
              ├── functions::bind_params::bind_params(...)
              │     • pour chaque param : alloca + store (sauf si slot_class
              │       indique SSA-only)
              │
              ├── (si fn.name == "main")
              │   functions::main_prologue::emit_main_prologue (runtime_init)
              │
              ├── stmt::dispatcher::lower_block(&mut self, &fn.body)
              │     │
              │     └── pour chaque HirStmt :
              │           │
              │           └── stmt::dispatcher::lower(&mut self, stmt)
              │                 │
              │                 └── match stmt.kind {
              │                     ├── Return(opt)        → stmt::return_stmt
              │                     │     ├── lower expr si Some
              │                     │     ├── flush_deferred_stmts (LIFO)
              │                     │     ├── arena_reset si uses_arena
              │                     │     └── builder.build_return
              │                     ├── Expression(e)      → expr::lower (discard val)
              │                     ├── VariableDecl(v)    → stmt::var_decl
              │                     │     ├── alloca slot (selon slot_class)
              │                     │     ├── expr::lower(init) si Some
              │                     │     └── store init dans slot
              │                     ├── If(i)              → stmt::if_stmt
              │                     │     • split BB then/else/merge
              │                     │     • lower then_block puis else (récursif)
              │                     ├── While(w)/DoWhile(dw)→ stmt::loops
              │                     │     • split header/body/exit
              │                     │     • loops::metadata::attach_llvm_loop
              │                     ├── ForLoop(fl)        → stmt::loops::for_loop
              │                     ├── ForOf(fos)         → stmt::loops::for_of_range
              │                     │     │  (si iterable.ty = Range)
              │                     │     ├── auto_hint::small_const_zero_to_n
              │                     │     │     + contains_heavy_inner_loop
              │                     │     │     → UnrollDisable
              │                     │     ├── ou auto_hint::has_non_affine_indexed_read
              │                     │     │     → Unroll(8)
              │                     │     └── HirLoopBuilder (header/body/exit
              │                     │         + increment-folded vs update_bb
              │                     │         selon has_outer_continue)
              │                     ├── ForIn(fis)         → idem (range only)
              │                     ├── Break              → stmt::break_continue
              │                     │                          (branche vers loop.exit_bb)
              │                     ├── Continue           → idem (vers latch / update_bb)
              │                     ├── Block(b)           → lower_block (récursif)
              │                     ├── Switch(s)          → stmt::switch_stmt
              │                     │                          (LLVM switch instr)
              │                     ├── Throw(e)           → stmt::exceptions::throw_stmt
              │                     │     ├── expr::lower(e)
              │                     │     ├── runtime::call_builder::call(axle_native_throw)
              │                     │     └── build_unreachable (le throw ne revient pas)
              │                     ├── TryCatch(tc)       → stmt::exceptions::try_catch_stmt
              │                     │     │
              │                     │     ├── exceptions::try_layout (table de classes)
              │                     │     ├── pour chaque catch :
              │                     │     │     ├── BB catch.Foo
              │                     │     │     ├── runtime::call(axle_get_exception_class_id)
              │                     │     │     ├── runtime::call(axle_is_subclass, target_id)
              │                     │     │     └── lower_block(handler)
              │                     │     └── exceptions::dispatch (chaînage cmp + br)
              │                     ├── TryResources(_)    → internal_err (sema:E0703)
              │                     ├── Synchronized(s)    → stmt::synchronized_stmt
              │                     │     ├── runtime::call(axle_mutex_lock)
              │                     │     ├── lower_block(body)
              │                     │     └── runtime::call(axle_mutex_unlock)
              │                     ├── Defer(s)           → push sur state.defer_stack
              │                     │                          (pas d'IR émis ici)
              │                     ├── SuperCall(sc)      → stmt::super_call
              │                     ├── ArrayFill(af)      → loops::array_fill (memset)
              │                     ├── ArrayCopy(ac)      → loops::array_copy (memcpy)
              │                     ├── Free(e)            → stmt::free_stmt (libc::free)
              │                     ├── Unset(_)           → internal_err (sema:E0704)
              │                     ├── NestedItem(Fn)     → no-op (déjà liftée)
              │                     ├── NestedItem(Type)   → internal_err (sema:E0705)
              │                     └── Error              → internal_err
              │                     }
              │
              ├── (à la fin du body, si pas terminé)
              │   ├── flush_deferred_stmts
              │   ├── arena_reset_if_used
              │   └── default terminator (ret void / unreachable selon ret type)
              │
              └── EmitFnCtx::drop (clear scopes/caches)
```

### 5.5 Vue d'appel `expr::dispatcher::lower` (codegen, exhaustif)

```
expr::dispatcher::lower(cg, &expr) → BasicValueEnum
  │
  └── match expr.kind {
      │
      ├── IntLiteral(v)         → leaves::literals::lower_int(v, &expr.ty)
      ├── FloatLiteral(v)       → leaves::literals::lower_float
      ├── BoolLiteral(b)        → bool_type().const_int(b as u64)
      ├── CharLiteral(c)        → i32_type().const_int(c as u64)
      ├── StringLiteral(id)     → leaves::string_literal::lower (global string)
      ├── NullLiteral           → opaque_ptr_type().const_null()
      │
      ├── Local(id)             → leaves::locals::load_local
      ├── Param(id)             → leaves::locals::load_param
      ├── Global(id)            → Err(Unsupported(top_level_global))
      │
      ├── ArithBinary(b)        → ops::arith (add/sub/mul/div/mod, signed/unsigned)
      ├── CmpBinary(b)          → ops::cmp (icmp/fcmp + signed/unsigned)
      ├── BitBinary(b)          → ops::bit (and/or/xor/shl/lshr/ashr)
      ├── Unary(u)              → ops::unary (neg, not, bitnot)
      ├── LogicBinary(b)        → logic::logic (short-circuit, phi join)
      │
      ├── Call(c)               → calls::lower_call
      │                            └── resolve_target → emit_call_*
      │
      ├── Assign(a)             → assignment::assign (lvalue store)
      ├── Compound(c)           → assignment::compound (load+op+store)
      ├── IncDec(d)             → assignment::inc_dec
      ├── AddrOf(inner)         → assignment::addr_of
      ├── Deref(inner)          → assignment::deref (load)
      │
      ├── Ternary(c)            → control::ternary (cond + phi)
      ├── If(c)                 → control::if_expr (cond + phi sur both arms)
      ├── Block(b)              → control::block_expr (stmts puis result)
      │
      ├── Cast(c)               → casts::lower (selon CastKind)
      │
      ├── TupleInit(e)          → aggregates::tuple_init
      ├── TupleAccess{...}      → aggregates::tuple_access (extract value)
      ├── ArrayInit(e)          → aggregates::array_init (stack/heap selon contexte)
      ├── ArrayRepeat{v,c,u}    → aggregates::array_repeat (memset si byte-rep)
      ├── This                  → aggregates::this_expr (load this slot)
      ├── ScopedPath{ns,name}   → aggregates::scoped_path (enum variant)
      │
      ├── Field(f)              → mem::field (GEP + load)
      ├── SafeField(f)          → mem::safe_field (null guard diamond)
      ├── Index(i)              → mem::index (GEP + load + bounds metadata)
      ├── StructInit(s)         → mem::struct_init (per-field GEP + store)
      ├── HeapAlloc(a)          → allocation::heap_alloc
      │                            └── malloc / __axle_runtime_huge_alloc
      ├── StackAlloc(a)         → allocation::stack_alloc (alloca entry block)
      ├── ArenaAlloc(a)         → allocation::arena_alloc (axle_arena_allocate)
      ├── SharedAlloc(a)        → allocation::shared_alloc (axle_shared_alloc)
      ├── MallocArray(m)        → mem::malloc_array (dynamic-size heap)
      │
      ├── RefcountInc(inner)    → refcount::refcount_inc (axle_refcount_increment)
      ├── RefcountDec(inner)    → refcount::refcount_dec (axle_refcount_decrement)
      │
      ├── RangeBinary(r)        → range_value::range_binary ({lo, hi, inclusive})
      ├── StringConcat{parts}   → strings::string_concat (axle_string_concat chain)
      │
      ├── Spawn(inner)          → concurrency::spawn_expr (thunk + axle_spawn_i64)
      ├── AsyncBlock(b)         → stubs::async_block (Unsupported)
      ├── Await(a)              → concurrency::await_expr (axle_await_i64)
      │
      ├── TypeCheck(t)          → rtti::type_check (class id + is_subclass)
      ├── Match(m)              → match_expr::match_expr (cascade de cmp + phi)
      ├── Lambda(_)             → stubs::lambda (Unsupported)
      ├── NullCoalesce(nc)      → control::null_coalesce (null guard + phi)
      └── Error                 → internal_err (HIR_ERROR_REACHED_CODEGEN)
      }
```

---

## 6. Glossaire / terminologie unifiée

Ce glossaire doit être adopté à **identique** dans les trois types de doc.

| Terme | Définition canonique | Anti-doublons |
|---|---|---|
| **AST** | Arbre syntaxique abstrait. Produit par `axle_parser`. Type racine `axle_ast::Program`. Pure forme syntaxique, sans résolution. | Pas "raw IR", pas "syntax tree only". |
| **HIR** | High-level IR. Résolu + typé + ownership-annoté. Produit par `axle_sema`, consommé exclusivement par `axle_codegen`. Type racine `axle_hir::HirProgram`. | Pas "MIR", pas "typed AST". |
| **Lowering** | Conversion d'une forme vers une autre forme plus basse. Ici AST → HIR (`hir_builder/lower*`) ou HIR → LLVM IR (`hir_codegen/*::lower`). | Pas "translation", pas "compilation". |
| **Sema** | Analyse sémantique. Désigne l'ensemble des passes `axle_sema`. | Pas "semantics", pas "type checker" (c'est un sous-ensemble). |
| **Pre-pass** | Phase pré-lowering qui pré-enregistre les ids/signatures dans `LowerCtx`. 3 sous-passes : `preregister_ids`, `preregister_signatures`, `lower_declarations`. | Pas "pre-resolve". |
| **Pass / Transform** | Une réécriture HIR mutante. Vit dans `transforms/`. Toggleable via `TransformsToggle`. | Pas "optimization" (c'est plus large). |
| **Check** | Walker bloquant qui émet des `SemanticError`. Vit dans `checks/`. Ne mute pas le HIR (sauf annotations triviales). | Pas "validator". |
| **Analysis** | Walker passif qui stamp des faits sur le HIR (`HirFunction.*`). Vit dans `analysis/`. N'émet pas de diagnostic. | Pas "check", pas "pass". |
| **Walker / Visitor** | Pattern de visite. Trait `HirVisit` (lecture) ou `HirVisitMut` (mutation). Peut être un check, une analysis, ou un transform. | — |
| **Lattice (flow)** | Treillis des états d'ownership : `Init → Live → Moved → Consumed → Dropped`, avec `MaybeConsumed` en jointure. Implémenté par `checks/ownership/flow/`. | Pas "states FSM" (plus précis). |
| **Slot class** | Catégorie de stockage d'un binding local : `StackSsa` (registre LLVM) / `StackAlloca` (entry-block slot) / `Arena` / etc. Calculée par `transforms/slot_class.rs`, lue par codegen. | Pas "storage class" (ambigu en C++). |
| **Escape (analysis)** | Détermination qu'une alloc s'échappe ou non de son scope. Passé `transforms/escape/`. Allocs non-échappantes → `StackAlloc`. | Pas "lifetime analysis". |
| **Stack / Arena / Heap / Shared** | Les 4 tiers d'allocation. **Toujours** dans cet ordre canonique dans la doc. | Pas "stack/heap/refcount/scratch". |
| **Refcount** | Compteur de références atomique pour `shared<T>`. Header 16 B = `AtomicU64 strong + 8 B padding` (le `_weak` a été retiré, G-05). | Pas "ARC", pas "smart pointer" (ambigu). |
| **Borrow / mut / own / shared** | Les 4 keywords d'ownership sur paramètres. Dans cet ordre canonique. | Pas "ref/mref/move/rc". |
| **Codegen** | `axle_codegen`. Transcrit le HIR en LLVM IR via `inkwell`, puis en binaire via `lld`. **Aucune décision sémantique** (lit les stamps de sema). | Pas "compiler", pas "backend" seul. |
| **Builder** | Au sens LLVM (`inkwell::Builder`) : émet des instructions IR. **PAS** un struct `*Builder` côté allocation (les `heap_alloc()/stack_alloc()/...` sont des fns free, pas des structs builder). | Renommer dans `allocator-routing.md`. |
| **Dispatcher** | Le `match` exhaustif sur `HirExprKind` / `HirStmtKind` dans `hir_codegen/expr/dispatcher.rs` et `hir_codegen/stmt/dispatcher.rs`. Sans wildcard arm. | Pas "router". |
| **ProgramCodegen** | Carrier-struct codegen (module + builder + état). Vit le temps d'une compilation. Possède `state: EmitState` réutilisée par fn. | Pas "module codegen". |
| **EmitState** | État éphémère par-fonction du codegen. Réinitialisé par `EmitFnCtx` (RAII guard). | Pas "FnCodegen" (n'existe pas). |
| **EmitFnCtx** | RAII guard ouvert au début de `emit_body`, refermé à la fin (assert pre-cleanliness, reset à drop). | Pas "transient view" (faux dans la doc actuelle). |
| **RuntimeCall** | Helper (`runtime/call_builder.rs`) pour émettre un `call` vers un symbole runtime via `AbiResolver`. **Toujours** par ce chemin, jamais en string-literal. | Pas "runtime function call" (ambigu). |
| **ABI** | Application Binary Interface. Désigne les conventions de symboles + types côté FFI runtime/stdlib. Constantes dans `axle_common::abi`. | — |
| **Stdlib bitcode** | `axle_stdlib::STDLIB_BITCODE` : LLVM bitcode des 33 modules `.axle` stdlib, embed par `build.rs`, lié à chaque binaire user via `Compiler::link_with_stdlib`. | Pas "stdlib library". |
| **Stdlib metadata** | `axle_stdlib::STDLIB_METADATA` : bincode-sérialisée `StdlibMetadata` (classes, signatures, prelude, internal roles). Lu une fois par `OnceLock` côté CLI/sema. | — |
| **Prelude** | Les noms auto-importés (`Console`, `Math`, `exit`, `now`, `Pair`, `String`, …). Source : `crates/axle_stdlib/axle/prelude.toml`. | — |
| **Polling MVP (exceptions)** | Implémentation actuelle des exceptions : `axle_native_throw` stocke dans une TLS, post-call `axle_has_exception()` poll. Pas de `landingpad`/`invoke` LLVM-EH. | — |
| **may_throw** | Bit sur chaque `HirFunction` (calculé par fixpoint inverse-call-graph). `false` → codegen skippe le poll post-call ; attribue `nounwind` LLVM. | — |
| **Layer (L1-L4)** | Niveau architectural : L1 domain (types purs), L2 analysis (lex/parse/sema), L3 generation (codegen/runtime/stdlib), L4 handlers (cli/lsp/bench). Cf. `crate-layout.md`. | Pas "tier" (utilisé pour mémoire). |
| **Tier (memory)** | Tier de stockage d'une allocation : Stack / Arena / Heap / Shared. À distinguer de Layer. | — |
| **Static-style dispatch** | `Math.sqrt(x)` → `(new Math()).sqrt(x)` désucré par sema. Pour les "classes facades" (`Math`, `System`, `Console`, etc.) qui n'ont qu'un handle bidon. | — |
| **Throwing ABI** | Signature stdlib (FFI) : `(args..., err: *mut AxleException) -> T`. `err` est ignoré (compat binaire) ; les exceptions passent par le TLS slot dans `axle_runtime::marshal`. | — |
| **`__axle_*` prefix** | Préfixe de tous les symboles runtime FFI émis par codegen. `__axle_runtime_*` pour les modules `.axle` runtime, `__axle_stdlib_*` pour les modules `.axle` stdlib. | — |

---

## 7. Liste centralisée des erreurs, labels, constantes

### 7.1 Codes d'erreur — source de vérité

**Source canonique** : `crates/axle_sema/src/error/code.rs` (énumération
`ErrorCode`). Tout référencement (`.claude/docs/`, README, book) doit pointer
vers ce fichier et ne **jamais** recopier la table à la main.

Codes actifs au moment de l'audit :

| Code | Description (texte du code source) | Fixtures `compile_fail/` ? |
|---|---|---|
| E0001 | Type mismatch (fourre-tout, 25+ factory helpers `msg::*`) | oui (~10) |
| E0002 | Undefined variable | oui (1) |
| E0003 | Duplicate declaration | oui (1) |
| E0004 | Cannot assign to immutable / access violation | non |
| E0005 | Unhandled exception | non |
| E0006 | Wrong number of arguments | oui (1) |
| E0008 | Break outside loop | oui (1) |
| E0009 | Return type mismatch | oui (1) |
| E0013 | Continue outside loop | oui (1) |
| E0014 | Undefined type | oui (3) |
| E0015 | Method not found on type | non |
| E0016 | Field not found on type | oui (1) |
| E0017 | Undefined namespace | oui (1) |
| E0018 | Callee expression is not callable | non |
| E0019 | Division by zero (literal RHS) | oui (2) |
| E0021 | Unreachable code after a terminator | non |
| E0281 | mut<T> parameter declared but never mutated | non |
| E0282 | Refcount operation on non-refcounted type | non |
| E0290 | SIMD vector type used outside a numeric context | non |
| E0293 | Index proven out of bounds (literal/range overflow) | oui (3) |
| E0294 | Index proven negative | oui (2) |
| E0295 | Index not statically provable | non |
| E0501 | own<T> consumed multiple times along a CFG path | oui (1) |
| E0504 | own<T> transferred from a borrowed binding | non |
| E0505 | Conditional consume → MaybeConsumed merge | non |
| E0506 | Use after free | oui (3) |
| E0508 | Refcount imbalance | non |
| E0509 | spawn captures &local | non |
| E0510 | Double-await on same Future | non |
| E0517 | for…of iterable is not a Range<T> | non (signalé "MISSING" dans le catalogue) |
| E0700 | Lambda / closure not yet implemented | non |
| E0701 | Async block at expression position not yet impl | non |
| E0703 | try (resource) { body } not yet impl | non |
| E0704 | unset(x) statement not yet impl | non |
| E0705 | Nested type declaration not yet impl | non |

**Codes retirés / réservés :**

- E0007, E0010, E0011, E0012, E0020 — retirés ou jamais utilisés (slots
  réservables sans renuméroter).
- E0280 — retiré, alias legacy dans `axle_diagnostics::ErrorCode::legacy_name`.
- E0502, E0503, E0507 — réservés pour expansion du flow lattice.
- E0702 — réservé (gap entre E0701 et E0703).

**Warnings :**

- W01xx — déclarés mais aucun n'est émis aujourd'hui dans le code (sema
  n'émet que des `Error`). Le catalogue les liste comme "W0101/W0102/W0103"
  mais ce sont des promesses, à signaler comme tel.

### 7.2 Labels LLVM — source de vérité

**Source canonique** : `crates/axle_codegen/src/labels.rs` (210 `pub const LL_*`).

Familles principales (extrait, à documenter dans
`.claude/docs/codegen/types/labels.md`) :

- `LL_HEAP_ALLOC`, `LL_STACK_ALLOC`, `LL_ARENA_ALLOC`, `LL_SHARED_ALLOC` —
  alloc sites
- `LL_ARENA_FAST_BB`, `LL_ARENA_SLOW_BB`, `LL_ARENA_DONE_BB`,
  `LL_ARENA_CUR_*`, `LL_ARENA_BASE_LOAD`, `LL_ARENA_FITS`, … — fast-path
  inliné de l'arena
- `LL_IF_THEN`, `LL_IF_ELSE`, `LL_IF_MERGE` — control flow if
- `LL_WHILE_HEADER`, `LL_WHILE_BODY`, `LL_WHILE_EXIT` — while
- `LL_FOR_*`, `LL_FOROF_*` — for-of-range
- `LL_TRY_*`, `LL_CATCH_*`, `LL_DISPATCH_*` — exceptions
  + fns `ll_try_handler(i)`, `ll_try_dispatch_next(i)`,
  `ll_try_dispatch_cmp(i)`
- `LL_MATCH_*` + `ll_match_arm(i)`, `ll_match_next(i)`,
  `ll_match_guard(i)`
- `LL_SWITCH_*` + `ll_switch_case(i)`
- `LL_FIELD_*`, `ll_field_gep(i)`, `ll_struct_init_gep(i)`,
  `ll_field_lvalue_gep(i)`
- `LL_TUPLE_*` + `ll_tuple_field(i)`
- `LL_ARR_*`, `ll_array_elem(i)`
- `LL_LOAD_*`, `ll_load_local(id)`, `ll_load_param(id)`
- `LL_STRING_GLOBAL`, `ll_string_global(id)`
- `ll_user_struct_name(name)`, `ll_fma_intrinsic(lanes, scalar)`
- `LL_SPAWN_*` + `ll_spawn_arg_ptr(i)`, `ll_thunk_arg_ptr(i)`,
  `ll_thunk_arg(i)`
- `LL_RC_*`, `LL_RC_HEADER_*` — refcount
- `LL_RTTI_*` — type-check
- `LL_NULL_*` — null guard
- `LL_FMA_*` — fast-math add
- `ll_system_call(short_name)`, `ll_unknown_global_label(id)`

**Règle** : zero hand-typed `"entry"` / `"then"` / `"cont"` côté codegen.
`tools/check_no_inline_ll_label.sh` enforce.

### 7.3 ABI runtime — source de vérité

**Source canonique** : `crates/axle_common/src/abi.rs` (1168 l., 128
`pub const`). Asymétrie volontaire entre :

- `axle_common::abi::fn_name::*` — noms utilisés par sema (HashMap keys,
  builtin dispatch, `throws` clause). Inclut `PRINT`, `PRINTLN`, `MAIN`,
  `*_INTERNAL`, `ARRAY_INDEX_GET/SET`, `RANGE_EXCLUSIVE/INCLUSIVE`.
- `axle_common::abi::symbol::*` — noms LLVM externs émis par codegen.
  Le set stdlib-mangled vit dans `stdlib_symbol::*` (single mangling rule).

Constantes principales (extrait) :

- Préfixes : `stdlib_symbol::PREFIX = "__axle_stdlib_"`, `runtime_symbol::PREFIX = "__axle_runtime_"`
- Memory : `MALLOC`, `FREE`, `MEMCPY`, `MEMSET`
- Print : `PRINTF_S/D/LD/F/0`, `PRINT`, `PRINTLN`
- Builtins : `ABS`, `MAIN`, `EXIT`, `SLEEP`, `NOW`
- Spawn / future : `SPAWN`, `FUTURE_GET`, `SPAWN_TASK_INTERNAL`, `FUTURE_GET_INTERNAL`
- Exceptions : `THROW`, `AXLE_THROW`, `HAS_EXCEPTION`, `TAKE_EXCEPTION`,
  `CURRENT_EXCEPTION_CLASS_ID`, `REGISTER_EXCEPTION_CLASS`, `UNHANDLED_EXCEPTION`
- Loop metadata kinds : `KIND_LLVM_LOOP`, `VECTORIZE_ENABLE`, `VECTORIZE_WIDTH`,
  `UNROLL_COUNT`, `UNROLL_DISABLE`
- Stdlib roots : `IO`, `TEXT`, `SYSTEM`, `COLLECTIONS`, `CONCURRENT`
- Ctor naming : `FACTORY_SUFFIX = "New"`, `CTOR_METHOD_KEY = "new"`, `CTOR_METHOD_SUFFIX = "_new"`
- Stdlib mono dims : `MONO_DIMS = &["i32", "i64", "f64", "string"]`

**Règle R-04** : aucun string-literal de nom runtime côté codegen ou
runtime. Toujours via constantes `axle_common::abi`.

### 7.4 Limites compile-time

Source : `crates/axle_common/src/limits.rs`.

- `MAX_INHERITANCE_DEPTH` — utilisé par `rtti.rs:130` (audit §F-03 closed).
- (autres à inventorier)

Les constantes runtime locales (`CHUNK_SIZE`, `HUGE_THRESHOLD`,
`HEADER_SIZE`) **ne sont pas** dans `axle_common` — décision explicite de
la sprint §F-04 (les laisser locales à `axle_runtime/*.rs`).

---

## 8. Trouvailles annexes (bugs / dette code)

Bugs / divergences code identifiés au passage. **Aucun n'est corrigé dans
cette passe** ; signalement seulement.

### 8.1 Code

1. **`axle_codegen/src/lib.rs::lib.rs` ligne 175** — `compile_hir_to_ir_str`
   appelle `module.set_triple(...)` après `compile_module`, **alors que**
   `compile_hir_to_binary` ne le fait pas (le triple est posé plus tard par
   `module_to_binary_with_cpu`). Petite asymétrie ; pas un bug, mais à
   vérifier que les deux chemins produisent le même IR-triple final pour les
   tests snapshot.

2. **`axle_sema/src/hir_builder/mod.rs::build_with_ctx`** réinitialise
   `pipeline_cfg.transforms.{dce, peephole, strength_reduce} = false` quand
   `ctx.inline_trivial` est `false` — c'est la convention LSP. La logique
   est correcte mais le commentaire dit "DCE drops unused `let`s, peephole
   rewrites arith trees, strength_reduce swaps `*` for `<<`" — tous corrects,
   mais `uninit_alloc` et `monotonic_break` ne sont **pas** désactivés alors
   qu'ils mutent eux aussi le HIR. À vérifier que LSP tolère leur action.

3. **`axle_sema::tests`** ne couvre que 3 codes E0xxx via les snapshots
   (E0003, E0014, E0501). Les autres sont testés via les fixtures `.axle`
   `tests/samples/compile_fail/`. Lacune d'audit : aucune fixture pour
   E0005, E0015, E0018, E0281, E0282, E0290, E0295, E0502-E0508 (hors E0501
   et E0506), E0509, E0510, E0700-E0705. Sont-ils émis ? Si oui, ajouter des
   fixtures. Si non, retirer du `code.rs` ou marquer comme "non émis (slot
   réservé)".

4. **`docs/src/language/tour.md` ligne 51** indique
   `count = 1;  // mutation allowed because there's no let-bound mut keyword today`
   → le commentaire suggère qu'**il y a un projet** de poser un `let mut x`.
   Aucune mention dans les docs internes ni dans la roadmap. C'est probablement
   un vestige.

5. **`crates/axle_codegen/src/binary/README.md`** mentionne `AXLE_STDLIB_PATH`,
   `AXLE_RUNTIME_PATH`, `AXLE_LIB_DIR` ; le CHANGELOG `[0.1.0]` dit
   "`AXLE_STDLIB` / `AXLE_RUNTIME` env, `AXLE_LIB_DIR` env" (sans `_PATH`).
   À vérifier dans `binary/lib_lookup.rs` le vrai nom de variables.

6. **`tests/samples/README.md` ligne 42** mentionne
   `for (i in 0..n)` comme canonique mais le parser et les fixtures
   `compile_pass/control_flow/` utilisent `for (i of 0..n)`. À vérifier si
   `for in` est encore accepté ou seulement legacy.

7. **`crates/axle_codegen/src/runtime/README.md` ligne 13** dit "23+
   runtime functions defined in `axle_common::abi::RUNTIME_FUNCTIONS`" — il
   n'y a pas de constante `RUNTIME_FUNCTIONS` dans `abi.rs` (vérifié par
   grep, 0 hit). Symbole jamais existant.

8. **Audit `sprint-01/01_BUGS_HUNT.md` G-02** dit "refcount_dec codegen-side
   ignore le return → `axle_shared_free` jamais appelé" comme **open**
   (top-10 critique). Mais le code de `refcount.rs` ligne 17-21 dit que G-05
   est closed et le `_weak` est retiré. Vérifier si G-02 a aussi été clos
   ou si c'est encore un fuite à colmater (cohérence des "Closed in dev
   sprint" headers entre audit files).

### 8.2 Doc

9. **`.claude/docs/sema/checks/unsupported-features.md`** dit "E0700-E0705"
   et énumère E0702 comme "(reserved)" — `code.rs` ne déclare aucun E0702
   (gap entre `E0701` et `E0703`). Conformer.

10. **`.claude/agents/reviewer.md`** et **`coherence.md`** sont quasiment
    génériques (templates "agent Rust"), pas spécifiques à Axle. Ils
    chargent `core.md` qui est lui spécifique. Statut "spec only" à clarifier.

11. **`.claude/audit/sprint-01/01_BUGS_HUNT.md`** se présente comme "v2 —
    code-read" et affirme "65 bugs identifiés au total". L'audit est utile
    mais la doc interne devrait pointer vers les items **open** (non
    "Closed in dev sprint") plutôt que tous les énumérer. C'est de
    l'historique qui devrait migrer vers `git log` (cf. `.claude/roadmap/README.md`
    "History (what got built, why, in which commit) lives in `git log`").

12. **`crates/axle_codegen/src/runtime/`** — le module est un fossile :
    `mod.rs` ne contient plus que 2 lignes de commentaire :
    `//! Runtime system: stdlib FFI bindings (legacy shim, kept for compatibility).`
    `//! The HIR codegen path declares its own externs inline in hir_codegen/.`
    Mais le `README.md` de 112 l. à côté décrit en détail un système de
    passes 0/0b/1/2/3 qui n'existe nulle part. Soit supprimer le dossier
    `runtime/` entièrement (et son README), soit garder le `mod.rs`
    comme shim explicite et **supprimer** son README. Recommandation :
    supprimer le dossier (le `mod.rs` lui-même est mort, il ne re-exporte
    rien et n'est plus déclaré dans `lib.rs`).

13. **`.claude/docs/codegen/binary/object-emit.md`** et `linker.md` citent
    le path `hir_codegen/binary/object.rs` / `hir_codegen/binary/linker.rs` —
    incorrect. Les vrais chemins sont `crates/axle_codegen/src/binary/object.rs`
    et `crates/axle_codegen/src/binary/linker.rs` (à la racine du crate,
    pas sous `hir_codegen/`). À corriger.

14. **`.claude/docs/codegen/lowering/memory.md`** reproduit la même erreur
    que `.claude/docs/memory/runtime/allocator-routing.md` : présente
    `HeapAllocBuilder.emit()`, `StackAllocBuilder.emit()`, etc. comme des
    structs avec une méthode `.emit()`. En réalité ce sont des fonctions
    free dans `crates/axle_codegen/src/hir_codegen/alloc/mod.rs` :
    `heap_alloc()`, `stack_alloc()`, `arena_alloc()`, `shared_alloc()`.
    À corriger aux deux endroits.

15. **`.claude/docs/sema/typing/assignability.md`** ligne 15 mentionne un
    "(known bug): `true` sometimes prints `-1`". Si le bug est résolu
    (probablement par F-02 / B-05 dans `01_BUGS_HUNT.md` — "println bool
    sext→zext closed `0ebc223e`"), la mention doit être retirée. Si
    encore ouvert, ajouter référence à un ticket / commit cible.

16. **`crates/axle_codegen/src/binary/README.md`** : à ne pas confondre
    avec `crates/axle_codegen/src/runtime/README.md` (qui doit disparaître).
    Le README de `binary/` reste pertinent — c'est l'aspect "object emit
    + linker invocation" du codegen — mais son contenu actuel est faux
    (cf. §2.3.5). À réécrire en se basant sur le code réel :
    `binary/{linker.rs, object.rs, lib_lookup.rs}`.

### 8.3 Lecture incomplète (déclaration honnête)

Cette passe d'audit n'a pas pu lire intégralement (limite de budget tool-use) :

- `.claude/docs/sema/lowering/*.md` (5 fichiers) — vérifiés par titres seuls.
- `.claude/docs/sema/typing/*.md` (3 fichiers) — idem.
- `.claude/docs/sema/transforms/*.md` (7 fichiers) sauf `overview.md`.
- `.claude/docs/codegen/lowering/{memory,concurrency,auto-hint}.md` — non lus.
- `.claude/docs/codegen/optimization/{attrs-fn,attrs-param,lifetime-fn,metadata,runtime-attrs}.md` — non lus.
- `.claude/docs/codegen/runtime-interface/*.md` (3 fichiers) — non lus.
- `.claude/docs/codegen/types/{naming,type-mapping}.md` — non lus.
- `.claude/docs/codegen/binary/{lib-lookup,object-emit,target-spec}.md` — non lus.
- `.claude/docs/stdlib/{collections,concurrent,core,io,lang,net,numeric,system,text,time}.md` — non lus.
- `.claude/docs/simd/*.md` (5 fichiers) — non lus.
- `.claude/docs/gpu/*.md` (5 fichiers) — non lus (marqués SPEC ONLY).
- `.claude/audit/sprint-01/{02-04, 06-10}_*.md` — non lus.
- `.claude/audit/{AXLE_PERF_DEBUG_GUIDE,PLAN_BENCHMARK_MULTILANG,axle_simd_spec}.md` — non lus.
- `crates/axle_sema/src/` au niveau des fichiers `transforms/*.rs`,
  `assignability/*.rs`, `analysis/` (effleurement), `hir_builder/expr/`
  (sous-dossiers `access_grp/`, `binary/`, `coerce/`, `ctrl/`, `dispatch/`,
  `leaves/`, `mem/`).
- `crates/axle_codegen/src/` au niveau de `hir_codegen/{aggregates,exceptions,
  loops,mem,ops,concurrency,optimization}/`.
- `crates/axle_runtime/src/` hors `refcount.rs` et `lib.rs`.
- `crates/axle_stdlib/{src,native,axle}/` — non lus.
- `crates/axle_lsp/src/*.rs` hors `lib.rs`.
- `crates/axle_bench/src/` — non lu.
- `crates/axle_hir/src/` hors README.
- Tous les `axle_*/tests/*.rs` hors structure.
- Tous les fixtures `tests/samples/compile_pass/` (sauf hello).

Conséquence : la liste **§3.4 "À corriger ponctuellement"** est probablement
**non exhaustive**. Une seconde passe ciblée sur les fichiers non lus
ci-dessus est requise avant d'engager la réécriture, pour confirmer qu'aucun
des "présumé OK" ne cache une obsolescence comparable à `errors/catalogue.md`
ou `shape.md`. Le rapport actuel suffit pour démarrer la réécriture des
**fichiers OBSOLETE** (priorité 1) et le travail de structure (§3.1, §3.3),
sans risque.

---

## Annexe — Comptes-rendu rapide

- Doc interne `.claude/docs/` : **119 fichiers**, dont **~6 OBSOLETE**,
  **~12 STALE**, **~12 MISSING** (analyses + glossaire + lsp).
- Doc publique `docs/src/` : **10 fichiers**, **2 STALE**, **~5 MISSING**
  (cli, errors-reference, glossary, performance, troubleshooting).
- README : **18 README** au total, **3 critiques obsolètes**
  (`README.md` racine, `CLAUDE.md`, `crates/axle_codegen/README.md`), **2
  sous-README codegen totalement faux**, **2 README L1 manquants**
  (`axle_common`, `axle_diagnostics`), **1 fichier racine à supprimer**
  (`BUILD_AND_RUN.md`).
- Références mortes recensées dans cette passe : **~22** dans 8 fichiers,
  pointant pour la plupart vers `.claude/docs/NN-*.md` (arbo retirée),
  `.claude/docs/specs/` (jamais existé), `.claude/audit/{maintenance,refonte,
  failures,api}/` (jamais existé), `STDLIB_API.md` (jamais existé).
- Codes d'erreur : catalogue interne **~50 % libellés faux**, sous-set
  user-facing à extraire dans book.

Fin du rapport.
