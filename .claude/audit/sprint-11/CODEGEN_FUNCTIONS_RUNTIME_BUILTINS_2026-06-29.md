# Codegen — Functions, Runtime Interface & Builtins Audit

**Date:** 2026-06-29

**Scope:**
- `crates/axle_codegen/src/hir_codegen/functions/` — `mod.rs`, `declare.rs`, `emit_body.rs`, `main_prologue.rs`, `return_policy.rs`, `arena_reset.rs`, `bind_params.rs`
- `crates/axle_codegen/src/hir_codegen/runtime/` — `call_builder.rs`, `synchronized.rs`
- `crates/axle_codegen/src/hir_codegen/builtins/` — `mod.rs`, `bits.rs`, `hash.rs`, `print.rs`, `strings.rs`
- `crates/axle_codegen/src/abi_resolver.rs`

Cross-checked against `hir_codegen/mod.rs` (pass layout, re-export aliases) and `ctx/program_codegen.rs` (the pass-3 emit loop + `should_skip_body_emission`).

Audit type: **CONSOLIDATION** — read-only, no edits. Mandate: crash / miscompile / ABI-mismatch / memory hazards first; then architecture, simplification, duplication, SSOT, file-size.

---

## Résumé

| Sévérité | Count | Nature |
|---|---|---|
| **S1** (mémoire / miscompile / ABI mismatch dur) | 0 | — |
| **S2** (logique / ABI-symmetry hazard / panic-surface) | 2 | F1 (arg_int width inférée), F2 (conversions inkwell panickantes) |
| **S3** (convention / dette / couplage latent / oversize) | 3 | F3 (asymétrie declare↔bind_params), F4 (double résolution runtime), F5 (oversize apparent — faux positif) |
| **S4** (naming / idiome / duplication mineure) | 5 | F6, F7, F8, F9, F10 |

**Verdict global : code propre et bien gardé.** Zéro `.unwrap()` / `panic!` / `Span::dummy()` en production (tous sous `#[cfg(test)]`). Tous les symboles ABI passent par `axle_common::abi::*`, tous les labels LLVM par `labels::*` — aucune chaîne inline détectée. Les dispatchers sont exhaustifs (CONV-003), `coerce_print_arg` énumère tous les `HirType`. La chaîne hash-seed respecte l'invariant d'ordonnancement (prologue de `main`, gardé par `check_hash_seed_before_use.sh`).

Les findings réels sont des **hazards latents** (contrats non mécaniquement appliqués) et de la **dette mineure**, pas des bugs actifs.

---

## Findings

### F1 — S2 — `RuntimeCall::arg_int` infère la largeur déclarée depuis la *valeur*, pas la signature C canonique du symbole
`crates/axle_codegen/src/hir_codegen/runtime/call_builder.rs:87-104`

```rust
pub(in crate::hir_codegen) fn arg_int(self, v: IntValue<'ctx>) -> Self {
    let ty = v.get_type();           // ← largeur prise sur la VALEUR
    self.arg(.., BasicMetadataTypeEnum::IntType(ty))
}
```

Le commentaire (l.89-97) le documente honnêtement : *« The declared argument width is taken from the value passed in, not from the runtime symbol's canonical C signature »*, et s'en remet à deux mitigations :
1. le `caller` doit `sext`/`zext` lui-même (contrat non vérifié) ;
2. `declare_runtime_fn`'s signature-conflict guard *« as soon as a second site declares the same symbol with a different width »*.

**Le trou :** si un symbole runtime (ex. `axle_shared_alloc(size_t)`) n'est appelé qu'à **un seul** site et que ce site passe une valeur i32 par erreur, la garde de conflit ne se déclenche **jamais** (pas de second site contradictoire). LLVM émet alors `call axle_shared_alloc(i32 %n)` alors que la `.a` runtime lit un `size_t` (i64) → sur SysV x86-64 le callee lit `rdi` 64 bits dont les 32 bits hauts sont indéfinis → taille d'allocation gigantesque / corruption. C'est exactement le type de drift ABI callee↔caller que cet audit cible.

**FIX :** épingler la signature canonique **par symbole runtime** (une table `symbol → [arg widths]` côté `axle_common::abi`, ou faire passer les allocateurs par `AbiResolver` avec une signature attestée) plutôt que d'inférer la largeur depuis la valeur. À défaut, au minimum un `debug_assert!` sur la largeur attendue dans `arg_int` des allocateurs. *(à confirmer : présence effective du signature-conflict guard dans `declare_runtime_fn`)*

---

### F2 — S2 — Conversions inkwell non vérifiées (`into_pointer_value()` / `into_int_value()`) : surface de panique sur drift sema↔codegen
Multiples sites builtins :
- `print.rs:222` — `ptr_to_i64` : `value.into_pointer_value()` sur l'arm `HeapOwned|HeapShared|HeapWeak|Borrow|Nullable`
- `hash.rs:98` (`lowered.into_pointer_value()` arm `User`), `hash.rs:176` (`v.into_int_value()`), `hash.rs:254`
- `bits.rs:189`, `bits.rs:203`, `bits.rs:244` (`into_int_value()`)
- `strings.rs:40` / `strings.rs:89` (`into_pointer_value()`), `strings.rs:39` (`into_int_value()`)
- `builtins/mod.rs:164` (`lower_abs` : `lowered.into_int_value()`)

Ces conversions inkwell **paniquent** (assertion interne) si la valeur LLVM produite ne correspond pas au type HIR attendu. Le watchdog `check_no_panic_family.sh` ne les voit pas (pas de macro `panic!`), mais une divergence sema↔codegen (le contrat « sema decides » violé en amont) **crashe le compilateur** au lieu de produire un `internal_err`.

Cas le plus concret : `print.rs:140` route `HirType::Nullable(_)` vers `ptr_to_i64`, qui suppose une valeur pointeur. Un `Nullable` autour d'un type non-référence (si jamais sema en stampe un) → `into_pointer_value()` panique.

C'est un pattern **pervasif** dans tout `axle_codegen` (pas propre à ce périmètre) et toléré de facto par le contrat « sema decides, codegen reads ». Je le note en S2 par honnêteté (un crash compilateur reste un crash), mais la correction systémique relève d'une décision transverse.

**FIX (ciblé, sans refacto massif) :** introduire des helpers `cg.expect_ptr(value, msg)` / `cg.expect_int(value, msg)` retournant `Result<_, CodegenError>` via `internal_err`, et router au moins les arms « type-dérivé » (le `Nullable`/`User` de print/hash) à travers eux. Transforme un crash en diagnostic typé.

---

### F3 — S3 — Asymétrie `declare.rs` (strip self) ↔ `bind_params.rs` (bind all) : sûre seulement parce que les natives sautent l'émission de corps
`crates/axle_codegen/src/hir_codegen/functions/declare.rs:84-100` (`abi_param_slice`) vs `bind_params.rs:18-33`

`abi_param_slice` retire le `self : User(class)` synthétique (`&f.params[1..]`) pour les **ctors natifs de handle classes** → la signature LLVM a N-1 params. Mais `bind_parameters` itère `f.params.iter().enumerate()` sur **tous** les params et fait `llvm_fn.get_nth_param(i)`.

Pour un ctor natif de handle : LLVM a N-1 params, `bind_parameters` en demanderait N → `get_nth_param(N-1)` renverrait `None` → `internal_err`. **Confirmé inoffensif aujourd'hui** : `should_skip_body_emission(f) = f.is_native || f.is_template_body` (`ctx/program_codegen.rs:430`) saute le corps des natives, donc `bind_parameters` n'est jamais appelé sur eux. Le slot est conservé, donc l'index `enumerate` de `emit_body` reste aligné (CONV-027).

**Le risque :** l'invariant *« toute fonction dont le self est strippé de la signature LLVM est aussi skippée à l'émission de corps »* est **implicite et non documenté dans `bind_params.rs`**. Si un jour une fonction non-native voit son self strippé (ou si `should_skip_body_emission` change), `bind_parameters` lirait les mauvais slots LLVM = miscompile silencieuse.

**FIX :** soit faire passer `bind_parameters` par le **même** `abi_param_slice` que `declare` (symétrie stricte, source unique de la tranche ABI), soit ajouter un `//!`/`debug_assert!` dans `bind_params` documentant la dépendance sur `should_skip_body_emission`.

---

### F4 — S3 — Double mécanisme de résolution des symboles runtime
`crates/axle_codegen/src/abi_resolver.rs:61-88` (`resolve_runtime`, gros `match` codé en dur) coexiste avec :
- `AbiResolver::resolve_internal` (l.40-50, via `StdlibMetadata::internal_functions`), et
- l'usage **direct** des constantes `symbol::*` injectées dans `RuntimeCall::new` (ex. `arena_reset.rs:59` passe `symbol::ARENA_RESET` ; `main_prologue.rs` passe `symbol::REGISTER_EXCEPTION_CLASS` / `symbol::SIMD_INIT`).

Plusieurs symboles sont résolubles par **deux** chemins : `Throw`/`Free`/`ArenaAllocate`/`ArenaReset` existent à la fois comme `InternalRole` (métadonnée) et comme clé `fn_name::*` (match codé en dur). Tous tirent in fine de `axle_common::abi` (donc pas de littéral hardcodé — SSOT respectée), mais la **double porte** est un risque de drift logique : un site qui résout `ArenaReset` via la métadonnée et un autre via `resolve_runtime` pourraient diverger si l'une des deux tables est modifiée seule.

Par ailleurs, le path `RuntimeCall` court-circuite entièrement `AbiResolver` (symbole brut en argument), ce qui interroge l'utilité résiduelle de `resolve_runtime`.

**FIX :** clarifier la frontière — `resolve_internal` (rôles stampés en métadonnée) vs `resolve_runtime` (primitives runtime) — et **confirmer que `resolve_runtime` a encore des appelants** *(à confirmer)*. S'il est mort, le retirer ; sinon documenter quel chemin est canonique pour les symboles à double appartenance.

---

### F5 — S3 — `builtins/mod.rs` 614 lignes : faux positif d'oversize (prémisse de l'audit à corriger)
`crates/axle_codegen/src/hir_codegen/builtins/mod.rs` — 614 lignes **totales**, mais le module de tests `#[cfg(test)]` commence ligne **185**. Code de **production ≈ 184 lignes** → **conforme** à CONV-017 (≤450, hors modules de test inline). De même `runtime/call_builder.rs` = 360 lignes, tests à partir de l.285 → ~284 lignes prod, **conforme**.

La suggestion de l'énoncé (« builtins/mod 614 → split ; call_builder 360 → review ») est induite par le comptage brut incluant les tests. **Aucun split requis.** À noter pour ne pas découper inutilement (un découpage rapprocherait au contraire les tests de leur sujet, gain nul). Tous les autres fichiers du périmètre sont largement sous le cap (declare 214, emit_body 204, hash 265, bits 285, print 240, strings 134).

---

## Doublons

### F6 — S4 — Garde de mismatch de largeur dupliquée dans `bits.rs`
`bits.rs:191-198` (`lower_funnel_rotate`) et `bits.rs:252-260` (`lower_unary_intrinsic`) répètent le même bloc :
```rust
let value_bits = value.get_type().get_bit_width();
if value_bits != intrinsic_bits {
    return Err(internal_err(msg::bit_intrinsic_width_mismatch(intrinsic, value_bits, intrinsic_bits)));
}
```
**FIX :** extraire `fn check_intrinsic_width(value, int_ty, intrinsic) -> Result<IntValue, CodegenError>` (renvoyant la valeur typée) et l'appeler des deux côtés.

### F7 — S4 — `lower_abs` ré-implémente la machinerie « unary intrinsic + flag poison » de `bits.rs`
`builtins/mod.rs:156-183` (`lower_abs`) construit manuellement `fn_ty = int_ty.fn_type([int_ty, bool_ty])`, `declare_runtime_fn`, `build_call` avec un `i1 poison=false` — c'est exactement la forme `lower_unary_intrinsic(.., needs_is_zero_poison=true)` de `bits.rs:231`. De plus `lower_abs` valide `bits ∈ {8,16,32,64}` à la main alors que `lower_unary_intrinsic` exige une égalité exacte de largeur.
**FIX :** déplacer `lower_abs` dans `bits.rs` et le faire déléguer à `lower_unary_intrinsic` (avec l'intrinsic `ll_abs_intrinsic(bits)`), ce qui ré-aligne aussi la sémantique de validation de largeur. Bonus architecture : `lower_abs` n'a rien à faire dans le module dispatcher (`mod.rs`) — c'est un intrinsèque entier.

### F8 — S4 — 6 wrappers quasi-identiques dans `bits.rs`
`lower_cttz_i32/i64`, `lower_ctlz_i32/i64`, `lower_popcnt_i32/i64` (`bits.rs:31-113`) ne diffèrent que par `int_ty`, la factory `ll_*_intrinsic`, et le flag poison. Lisibles tels quels, mais une table `(BuiltinId-family, int_ty, intrinsic_factory, poison)` les collapserait. **Priorité basse** — la duplication est triviale et explicite ; à ne traiter que si le dispatcher grossit.

---

## Fichiers trop longs / découpage

Aucune violation CONV-017 dans le périmètre (voir **F5**). Comptage production (hors `#[cfg(test)]`) :

| Fichier | Lignes totales | ≈ prod | Statut |
|---|---|---|---|
| `builtins/mod.rs` | 614 | ~184 | OK (tests = l.185→614) |
| `runtime/call_builder.rs` | 360 | ~284 | OK (tests = l.285→360) |
| `builtins/bits.rs` | 285 | 285 | OK |
| `builtins/hash.rs` | 265 | 265 | OK |
| `builtins/print.rs` | 240 | 240 | OK |
| `functions/declare.rs` | 214 | 214 | OK |
| `functions/emit_body.rs` | 204 | 204 | OK |
| `functions/main_prologue.rs` | 82 | 82 | OK |
| `runtime/synchronized.rs` | 73 | 73 | OK |
| `functions/return_policy.rs` | 72 | 72 | OK |
| `functions/arena_reset.rs` | 67 | 67 | OK |
| `functions/bind_params.rs` | 36 | 36 | OK |
| `abi_resolver.rs` | 202 | ~89 | OK |

**Recommandation : ne pas découper.** Le périmètre est sain en taille.

---

## Centralisation / SSOT

État **bon**. Vérifications :

- **Symboles ABI** : tous via `axle_common::abi::{symbol, fn_name, stdlib_symbol, mod_path, stdlib_naming, printf_spec}`. Exemples : `symbol::ARENA_RESET` (arena_reset), `symbol::REGISTER_EXCEPTION_CLASS`/`SIMD_INIT` (main_prologue), `symbol::MUTEX_LOCK`/`MUTEX_UNLOCK` (synchronized), `symbol::PANIC_MSG`/`PANIC_OOB` (call_builder), `stdlib_symbol::mangle(RANDOM, NEXT_I64)` (hash seed). **Aucune chaîne `__axle_*` inline détectée** (CONV-005 respecté). Les seuls littéraux sont sous `#[cfg(test)]` (`"axle_void_probe"`, `"call_builder_host"`).
- **Labels LLVM** : tous via `labels::LL_*` / `labels::ll_*(...)` (intrinsics : `ll_abs_intrinsic`, `ll_cttz_intrinsic`, `ll_fshl_intrinsic`, …). CONV-006 respecté.
- **printf** : la paire (fmt, symbole) vient de `axle_common::abi::printf_spec::PRINTF_*_SPEC` — source unique de l'ABI printf (print.rs:120-122). Bien.
- **Constantes SplitMix64** : `hash.rs:60-64` les nomme localement (`SPLITMIX64_MUL1/2`, `SHIFT1/2/3`). Le commentaire (l.55-59) justifie de les épingler ici comme SSOT *« should a native hashI64 ever share the same finaliser »*. **Point d'attention** : si un `hashI64` natif existe déjà côté runtime/stdlib avec les mêmes constantes, c'est un doublon SSOT à fusionner. *(à confirmer côté `axle_runtime`/`axle_stdlib`)*

Points négatifs déjà listés : **F1** (largeur d'arg non épinglée par symbole) et **F4** (double résolution runtime).

---

## Synthèse priorisée

1. **F1 (S2) — épingler les signatures runtime par symbole** (largeur des args allocateurs). C'est le seul vrai hazard ABI callee↔caller du périmètre : un site unique avec une valeur étroite passe sous le radar du conflict-guard et corrompt une taille d'allocation. Action : table de signatures canoniques côté `axle_common::abi` + `debug_assert!` dans `arg_int`.
2. **F2 (S2) — neutraliser la surface de panique des `into_*_value()`** au moins sur les arms type-dérivés de `print.rs`/`hash.rs` via des helpers `expect_ptr`/`expect_int` retournant `internal_err`. Transforme un crash compilateur (drift sema↔codegen) en diagnostic typé. Pervasif — peut être traité incrémentalement.
3. **F3 (S3) — documenter/unifier l'asymétrie `abi_param_slice` ↔ `bind_parameters`.** Inoffensif aujourd'hui (natives skippées), mais l'invariant est implicite. Idéal : `bind_parameters` consomme la même tranche que `declare`.
4. **F4 (S3) — clarifier la frontière `resolve_internal` / `resolve_runtime` / `symbol::*` direct** et confirmer les appelants de `resolve_runtime` (candidat à suppression si mort).
5. **F6/F7 (S4) — dédupliquer** : helper `check_intrinsic_width` ; déplacer `lower_abs` dans `bits.rs` en délégant à `lower_unary_intrinsic`.
6. **F5 (S3, méta) — ne PAS découper `builtins/mod.rs`/`call_builder.rs`** : oversize apparent dû aux tests inline, production conforme.
7. **F8/F9/F10 (S4) — dette cosmétique** : table-driven des 6 wrappers bits (F8) ; import alias `runtime_call` non-canonique dans `arena_reset.rs` (F9) ; clone complet de `HirFunction` dans `return_policy::effective_return_type` sur chemin froid (F10).

### Annexe — F9, F10 (S4)

- **F9** — `arena_reset.rs:12` importe `crate::hir_codegen::runtime_call::{RuntimeCall, RuntimeReturn}` (alias défini `mod.rs:88` `call_builder as runtime_call`), alors que `main_prologue.rs:26` et `synchronized.rs:10` utilisent le chemin canonique `runtime::call_builder` / `super::call_builder`. Le doc de `mod.rs:79` dit explicitement *« New imports should prefer the canonical nested path »*. Aligner `arena_reset.rs`.
- **F10** — `return_policy.rs:23-35` (`effective_return_type`) `clone()` la **`HirFunction` entière (corps inclus)** sur le chemin de fallback pour appeler `promote_main_signature()`. Chemin froid (déclenché uniquement quand sema n'a pas stampé `effective_return_type` — fixtures de test ; en production `main_signature::run` le remplit toujours → chemin emprunté = `Cow::Borrowed`). Lourd mais non chaud ; à terme exposer une promotion qui ne touche que la signature.

---

*Audit consolidation, lecture seule. Aucune modification de code, aucun contrat de test touché. Références `file:line` vérifiées sur HEAD (branche `feat/type-system-refonte`).*
