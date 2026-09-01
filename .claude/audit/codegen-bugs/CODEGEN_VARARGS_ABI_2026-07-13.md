# Codegen bugs — ABI d'appel, varargs & passage d'agrégats

**Date:** 2026-07-13

**Lens:** Convention d'appel côté codegen — varargs C, passage d'agrégats
(tableaux statiques, enums, nullables), strip du `self` synthétique, et
résolution des symboles ABI. Cible : `abi_resolver.rs`, `expr/args.rs`,
`functions/declare.rs`, `abi/fn_name.rs` (modifié), `builtins/print.rs`.
Consolidation seule — aucun code modifié. `file:line` réels ; incertitudes
**(à confirmer)**.

Périmètre lu en entier :
- `crates/0-base/axle_common/src/abi/fn_name.rs` (modifié : ajout `SORT_KEY`)
- `crates/3-codegen/axle_codegen/src/abi_resolver.rs`
- `crates/3-codegen/axle_codegen/src/hir_codegen/expr/args.rs`
- `crates/3-codegen/axle_codegen/src/hir_codegen/functions/declare.rs` (modifié)
- `crates/3-codegen/axle_codegen/src/hir_codegen/read/function.rs` (`abi_params`)
- `crates/3-codegen/axle_codegen/src/hir_codegen/builtins/print.rs` (declare_axle_printf)

---

## Résumé

**Axle n'a aucun varargs C au niveau LLVM.** Le grep `fn_type(..., true)` /
`is_var_args` sur `axle_codegen` ne renvoie rien : chaque signature est bâtie
avec `is_var_args = false`. Ce qui aurait pu être un `printf(i8*, ...)` variadic
est décomposé en **variantes typées monomorphes** — `axle_printf_{0,s,d,ld,lu,f}`
(`fn_name.rs:10-15`), chacune déclarée `i32 (i8* fmt, T arg)` avec le drapeau
variadique **explicitement à `false`** (`print.rs:419`). Le dispatch de type se
fait en amont (`print.rs:219`, `PrintfSpec` par type source), pas via la
promotion d'arguments variadiques. C'est la décision la plus saine possible :
elle élimine par construction toute la classe de bugs varargs (promotion
`float→double`, mismatch de largeur, registres non initialisés).

Le passage d'**agrégats** est correct et défendu : un tableau statique `T[N]`
est passé comme **pointeur opaque** vers son storage (`args.rs:99-122`,
`args.rs:184-238`), avec la distinction load/no-load `Local` vs `Param::Alloca`
explicitée par un commentaire « Do NOT harmonise this branch » (`args.rs:204-209`)
— c'est exactement le piège pointer-to-pointer, correctement évité. La coercition
de frontière enum (`coerce_enum_boundary`, `args.rs:121`) lifte un littéral de
variante nullaire vers la forme struct attendue par le paramètre.

`AbiResolver` (`abi_resolver.rs`) est une résolution pure sans fallback
implicite : rôle inconnu → `Err` (`:69-79`), clé runtime inconnue → `Err`
(`:111-115`), pas de symbole hardcodé qui masquerait un typo. La garde de drift
de signature de `declare_runtime_fn` complète le tableau (voir fiche
`CODEGEN_GLOBAL_INIT` S3-003).

Défauts : la garde de drift ABI est **intra-module** (un mono-site à signature
fausse passe), et `resolve_runtime` reste une table close tenue à la main en
regard de `fn_name.rs`. Aucun **S1/S2**.

Comptes : **0 S1**, **0 S2**, **1 S3**, **2 S4**.

---

## Findings

### [S3-002] abi_resolver.rs:90-120 — `resolve_runtime` mappe une table close de clés ; toute nouvelle primitive runtime doit être ajoutée ici sous peine d'`Err` à la compilation
**Problème.** `resolve_runtime` est un `match key { … other => Err }` énumérant
~22 clés `fn_name::*` (`:91-118`). C'est robuste (une clé inconnue échoue net,
pas de symbole fantôme au link), mais cela fait de ce `match` une **SSOT
implicite** qu'il faut tenir synchronisée avec `fn_name.rs` à la main.

**Pourquoi ça compte.** L'ajout de `SORT_KEY` (`fn_name.rs:74`, modifié) illustre
le risque de surface : `SORT_KEY`/`COMPARE`/`HASH_KEY` sont des builtins
dispatchés **au codegen** par type d'argument, pas des clés `resolve_runtime` —
ils ne passent donc pas par ce `match`. Mais si un jour une de ces familles
devait résoudre un symbole runtime dynamiquement (comme le fait déjà
`alloc/tier_resolver.rs` par tier), l'oubli d'une entrée ici produirait un
`internal_err` runtime-key. Pas un crash (Err propagée), mais un couplage
manuel fragile entre deux fichiers.

**Correction.** Aucune corrective urgente — le comportement d'échec est correct.
Documenter que toute clé passée à `resolve_runtime` doit avoir une branche ici,
et que les builtins dispatchés-par-type (`HASH_KEY`/`COMPARE`/`SORT_KEY`) ne
transitent PAS par ce chemin (ils vont au `BuiltinRouter`).

**Réf.** `abi_resolver.rs:90-120` ; `fn_name.rs:51,63,74`.

---

### [S4-001] print.rs:414-421 — variantes printf monomorphes typées, `is_var_args=false` : signalé pour l'inventaire (bonne décision, pas de bug)
**Problème.** Aucun. `declare_axle_printf` bâtit `i32 (params…)` avec le drapeau
variadique à `false` (`:419`). Le dispatch par type (`print.rs:219`) choisit
la variante + fait les promotions **explicitement** (`zext_to_i32` pour `bool`,
`sext_to_i32` pour `i8/i16/i32`, `fpext_to_f64` pour `f32`, `ptr_to_i64` pour
pointeurs/nullables) avant l'appel — jamais via la promotion implicite d'un
`...` C.

**Pourquoi ça compte.** Élimine par construction la classe de bugs varargs
(mismatch de promotion, ABi variadique dépendant de la plateforme). Le seul point
de vigilance : chaque promotion doit correspondre à ce que le runtime
`axle_printf_*` attend réellement — c'est la même drift FFI que S3-003 de la
fiche GLOBAL_INIT, pas spécifique aux varargs.

**Correction.** Aucune.

**Réf.** `print.rs:219,414-421`.

---

### [S4-002] args.rs:216-236 — arm `_` du unpacker d'adressage tableau : lower + spill dans une entry-alloca fraîche à chaque site
**Problème.** Pour un argument tableau statique qui n'est ni `Local` ni `Param`
(`args.rs:216-236`), `array_arg_pointer` lowere la valeur puis la spille dans
`entry_alloca_init(ty, v, …)`. Correct (le callee reçoit un pointeur dans tous
les cas), et l'alloca est bien placée en entry-block (via `entry_alloca_init`,
cf. `alloca_in_entry`). Un cache par `HirNodeId` (`cached_array_arg_spill` /
`record_array_arg_spill`, `:228,234`) évite le second spill quand le même nœud
est relowéré dans la fonction. Signalé seulement parce que ce chemin matérialise
une copie du tableau à chaque site — coût, pas correction.

**Pourquoi ça compte.** Pas un bug. Un tableau statique passé par une expression
temporaire (p.ex. un littéral tableau en argument) est copié dans une alloca ;
sémantiquement sain (le callee ne mute pas au-delà de sa frame), mais à noter
côté perf si des sites chauds passent des tableaux temporaires.

**Correction.** Aucune requise ; item d'optimisation éventuel (@perf).

**Réf.** `args.rs:216-236`.

---

## Synthèse priorisée

| # | Sév | Lieu | Problème | Fix (résumé) |
|---|-----|------|----------|--------------|
| S3-002 | 🟡 S3 | abi_resolver.rs:90-120 | `resolve_runtime` = table close synchronisée à la main avec `fn_name.rs` | doc du contrat ; builtins dispatchés-par-type hors de ce chemin |
| S4-001 | 🔵 S4 | print.rs:414-421 | (positif) printf monomorphe `is_var_args=false`, promotions explicites | RAS |
| S4-002 | 🔵 S4 | args.rs:216-236 | arm `_` spille le tableau temporaire dans une entry-alloca (coût) | RAS ; opti éventuelle |

**Verdict de la passe : APPROVED (aucun bloquant).** L'ABI d'appel est le point
fort : **zéro varargs LLVM** (tout monomorphisé en variantes printf typées avec
`is_var_args=false`), passage d'agrégats par pointeur opaque avec la distinction
load/no-load `Local`/`Param` correctement isolée, résolveur ABI pur sans
fallback masquant, et garde de drift de signature intra-module. Le nombre de
paramètres que porte la signature est un fait stampé (`SelfAbiKind` sur le
`HirFunction`, lu par `read::function::abi_params`), pas une lecture du nom du
symbole. Reste un couplage implicite : la table close `resolve_runtime`, tenue à
la main en regard de `fn_name.rs`. À confirmer : que la signature codegen des
variantes `axle_printf_*` correspond bit-pour-bit à la déclaration runtime.
