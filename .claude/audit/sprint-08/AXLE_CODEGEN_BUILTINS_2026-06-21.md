# Audit sprint-08 — `axle_codegen::hir_codegen::builtins`

**Périmètre :** `crates/axle_codegen/src/hir_codegen/builtins/`
(`mod.rs`, `print.rs`, `bits.rs`, `hash.rs`, `strings.rs` — 1075 lignes prod, 4 fichiers de tests inline dans `mod.rs`).

**Thématique :** lowering des builtins (`print` / `println`, `abs`, `hash_key`, `cttz`/`ctlz`/`popcnt`, `__string_byte_at` / `__string_byte_len`), mapping ABI vers les wrappers `axle_printf_*` / intrinsics LLVM.

**Sévérité dominante :** S3/S4. Aucun bug S1 (sûreté mémoire) ni S2 (logique) confirmé. Le périmètre est globalement SAIN : arité gardée partout, symboles ABI centralisés, labels LLVM centralisés, `unsafe` documenté, dispatcher exhaustif sans bras `_`. Les findings portent sur de la dette de convention et des durcissements iso-sémantiques.

**Risque de régression des corrections proposées :** très faible. Tout est iso-sémantique (renommage de constantes, ajout de tests, doc, exhaustivité de match remplaçant un `_` qui retournait déjà une erreur).

---

## Ce qui est SAIN (calibrage — ne pas « corriger »)

Pour éviter une refonte destructrice d'un code déjà solide, voici les axes vérifiés et jugés corrects :

- **Garde d'arité :** TOUS les builtins non-variadiques vérifient leur arité avant tout lowering (`lower_abs` len==1 ligne 136, `lower_unary_intrinsic` len==1 ligne 119, `lower_hash_key` len==1 ligne 59, `lower_string_byte_at` len==2 ligne 31, `lower_string_byte_len` len==1 ligne 81). `print`/`println` n'en ont volontairement pas (variadiques) — correct. La consigne « builtin sans garde d'arité » ne trouve aucune cible.
- **Symboles ABI (CONV-005) :** aucun littéral `__axle_*` / `axle_printf_*` codé en dur. Tout passe par `axle_common::abi::{fn_name, symbol, stdlib_symbol, mod_path, printf_spec}`. `stdlib_symbol::mangle(mod_path::RANDOM, fn_name::NEXT_I64)` (hash.rs:140) et `mangle(mod_path::HASHING, fn_name::HASH_STRING_SEEDED)` (hash.rs:209) sont propres.
- **Labels LLVM (CONV-006) :** tout passe par `crate::labels::*` (`LL_NOOP`, `LL_ABS`, `ll_abs_intrinsic`, `ll_cttz_intrinsic`, `LL_HASH_SEED_LO/HI`, `LL_STRLEN_*`, …). Aucun `format!("label.{}")` inline.
- **Dispatcher exhaustif (CONV-003) :** `lower_builtin_call` (mod.rs:111-124) énumère les 13 variantes de `Builtin` sans bras `_` ; ajouter un variant casse la compilation. `classify` résout par nom via `axle_hir::builtins::name_for` donc un réordonnancement de `BUILTIN_NAMES` ne casse rien silencieusement — bonne défense.
- **`unsafe` (CONV-030) :** les deux `build_in_bounds_gep` de `strings.rs` (lignes 50, 123) portent un `// SAFETY:` concret et exact (contrat `AxleString` NUL-terminé, responsabilité de bornes côté appelant documentée).
- **Pas de panic family explicite (CONV-023) :** aucun `panic!`/`unreachable!`/`todo!`. Aucun `.unwrap()` hors tests. Les chemins « impossibles » retournent `internal_err(msg::…)`.
- **`Span::dummy()` (CONV-024) :** présent uniquement dans le module de tests (`sp()` mod.rs:174) — conforme.
- **Boucle strlen (`lower_string_byte_len`) :** le PHI est correct — `i_val` (index du NUL) est bien la longueur ; l'edge entrant `(zero64, entry_bb)` et la back-edge `(next_i, loop_bb)` sont bien câblées, l'`entry_bb` est résolu une seule fois. La sémantique strlen est juste.
- **Mix d'entiers (`inline_mix_i64`) :** SplitMix64 double-clé correctement implémenté ; le post-XOR `k1` empêche l'inversion. Le `User(_)` → `ptrtoint` → mix est cohérent (identité de pointeur comme base de hash) ; un pointeur null donnerait `ptrtoint null = 0` puis un hash déterministe — pas de crash. `peel_hash_key` s'arrête à `Nullable`/`ArenaRef`, donc un `Nullable<User>` retombe sur le bras `other =>` et est rejeté proprement (pas de deref non gardé).
- **Garde d'ordre du seed (CONV via watchdog) :** `emit_hash_seed_init` documenté + figé par `check_hash_seed_before_use.sh`.

---

## Findings

### 1. `match ty` de `coerce_print_arg` se termine par `_ =>` — un futur type imprimable deviendrait silencieusement « unsupported » au lieu de forcer une décision (CONV-003)

**Le fait.** `print.rs:123-142` :

```rust
match ty {
    HirType::Bool => …,
    HirType::I8 | HirType::I16 | HirType::I32 => …,
    …
    HirType::HeapOwned(_) | HirType::HeapShared(_) | HirType::HeapWeak(_)
        | HirType::Borrow(_) | HirType::Nullable(_) => …,
    _ => Err(internal_err(msg::print_unsupported_hir_type(ty))),   // ligne 141
}
```

Symétriquement, `lower_hash_key` (hash.rs:71-96) se termine par `other => Err(internal_err(msg::hash_key_unsupported_ty(other)))` — mais celui-là énumère explicitement chaque variant accepté et capte le reste par `other`, ce qui est acceptable car le binding nomme la valeur. Le cas de `print` utilise un `_` muet.

**Pourquoi c'est un risque.** Ces deux fonctions sont des dispatchers de *forme HIR* (elles décident l'ABI d'émission par variant de `HirType`). La constitution veut que l'ajout d'un variant casse la compilation plutôt que de tomber dans un bras générique (CONV-003, esprit). Ici le `_` ne miscompile pas (il retourne une erreur typée, pas du mauvais IR) — donc **ce n'est pas un bug de sûreté**. Le risque réel est plus faible : si un nouveau type imprimable apparaît (p. ex. un `ArenaRef` qu'on déciderait d'autoriser à l'impression, ou un futur type pointeur), il deviendra silencieusement « print: unsupported HIR type » au lieu d'un échec de compilation Rust qui force l'auteur à choisir son spec printf. C'est de la dette d'exhaustivité, pas un crash.

**Correction/durcissement proposé (iso-sémantique).** Remplacer le `_ =>` par l'énumération explicite des variants restants menant tous à la même erreur, p. ex. :

```rust
HirType::Ptr(_) | HirType::ArenaRef(..) | HirType::Array { .. }
    | HirType::Tuple(_) | HirType::Function(_) | HirType::Task(_)
    | HirType::Future(_) | HirType::Range(_) | HirType::Vec { .. }
    | HirType::User(_) | HirType::TypeParam(_) | HirType::Unit
    | HirType::Error => Err(internal_err(msg::print_unsupported_hir_type(ty))),
```

Comportement identique (même erreur), mais l'ajout d'un variant `HirType` casse désormais la compilation et force une décision consciente. Strictement iso-sémantique.

**Sévérité : S3.**

---

### 2. Constantes magiques SplitMix64 et décalages codés en dur dans `inline_mix_i64`

**Le fait.** `hash.rs:170, 173, 178, 181, 186` :

```rust
let c1 = i64_ty.const_int(0xbf58476d1ce4e5b9u64, false);
… build_right_shift(h0, i64_ty.const_int(30, false), …)
let c2 = i64_ty.const_int(0x94d049bb133111ebu64, false);
… build_right_shift(h1, i64_ty.const_int(27, false), …)
… build_right_shift(h2, i64_ty.const_int(31, false), …)
```

Les deux multiplicateurs de l'avalanche SplitMix64 et les trois amplitudes de xor-shift (30/27/31) sont des littéraux inline.

**Pourquoi c'est un risque.** Ce ne sont pas des seuils partagés sema↔codegen (CONV-007 ne s'applique pas stricto sensu), donc ce n'est pas une violation SSOT formelle. Mais ce sont des constantes d'algorithme à valeur cryptographique douce : si la version Axle de `hashStringSeeded` (stdlib) devait un jour partager le même finaliseur, la divergence serait silencieuse. Surtout, des nombres magiques nus nuisent à la lisibilité et à la vérifiabilité (un lecteur ne peut pas confirmer que ce sont bien les constantes SplitMix64 de Steele 2014 sans un commentaire — heureusement le `//!` les documente).

**Correction/durcissement proposé (iso-sémantique).** Extraire en `const` nommés locaux au module `hash` (ou dans `axle_common` si on veut les partager avec une éventuelle implémentation native) :

```rust
const SPLITMIX64_MUL1: u64 = 0xbf58476d1ce4e5b9;
const SPLITMIX64_MUL2: u64 = 0x94d049bb133111eb;
const SPLITMIX64_SHIFT1: u64 = 30;
const SPLITMIX64_SHIFT2: u64 = 27;
const SPLITMIX64_SHIFT3: u64 = 31;
```

Aucun changement d'IR émis. Lisibilité et anti-drift améliorés.

**Sévérité : S4.**

---

### 3. Couverture de tests : seuls `print`/`println` et l'ID inconnu sont testés ; aucun test pour `abs`, `hash_key`, les intrinsics de bits, ni les chemins d'erreur d'arité (CONV-033)

**Le fait.** Le module `tests` de `mod.rs` (lignes 161-311) couvre :
- `println_i32_emits_printf_and_newline` (happy)
- `println_variadic_emits_one_printf_per_arg` (happy)
- `println_no_args_only_newline` (happy)
- `unknown_builtin_id_errors` (erreur)

Rien pour : `lower_abs` (happy + arité), `lower_hash_key` (chaque backend : String/I64/int-widen/User + type rejeté `f64` + arité), `bits::*` (happy + arité + width-mismatch), `strings::*` (happy + arité). Soit ~10 chemins non testés, dont plusieurs portent des erreurs typées non couvertes.

**Pourquoi c'est un risque.** CONV-033 exige happy path **et** au moins un cas d'erreur par unité. Les factory de messages `BUILTIN_ABS_ARITY`, `bit_intrinsic_arity`, `bit_intrinsic_width_mismatch`, `hash_key_arity`, `hash_key_unsupported_ty`, `string_intrinsic_arity` ne sont vérifiées par aucun test — une régression (p. ex. un `args.len() != 1` transformé en `< 1`) passerait inaperçue. Le `hash_key_unsupported_ty(f64)` est une garde de *correction sémantique* (rejet documenté des clés flottantes) : ne pas la tester laisse partir une régression qui réintroduirait un footgun NaN-equality.

**Correction/durcissement proposé (iso-sémantique).** Ajouter des tests `test_<unit>_<scenario>_<expected>` :
- `test_lower_abs_i32_emits_llvm_abs` / `test_lower_abs_wrong_arity_errors`
- `test_hash_key_i64_inlines_mix` / `test_hash_key_string_calls_seeded` / `test_hash_key_f64_rejected` / `test_hash_key_wrong_arity_errors`
- `test_cttz_i32_emits_intrinsic` / `test_bit_intrinsic_wrong_arity_errors` / `test_bit_intrinsic_width_mismatch_errors`
- `test_string_byte_at_emits_gep_load` / `test_string_byte_len_emits_strlen_loop` / `test_string_byte_at_wrong_arity_errors`

N'ajoute aucun code de prod, ne change aucun comportement.

**Sévérité : S3.**

---

### 4. `{:?}` (Debug) sur un `HirType` dans deux messages de diagnostic (CONV-009) — atténué par la contrainte de couche

**Le fait.** `error/msg/builtin.rs:23-25, 60-62` :

```rust
pub fn print_unsupported_hir_type(ty: impl std::fmt::Debug) -> String {
    format!("print: unsupported HIR type {:?}", ty)
}
pub fn hash_key_unsupported_ty(ty: impl std::fmt::Debug) -> String {
    format!("hash_key: unsupported key type {:?}", ty)
}
```

CONV-009 interdit `format!("{:?}", ty)` dans un message au profit de `pretty_type`.

**Pourquoi ce n'est PAS facilement corrigeable (et reste mineur).** `pretty::pretty_type` vit dans `axle_sema` (L2). `axle_codegen` (L3) ne peut dépendre que de `axle_common` + `axle_hir` (R-06) — il **ne peut pas** importer le pretty-printer de sema sans violer la couche. Par ailleurs ces deux messages sont des `internal_err` : ils signalent une dérive sema↔codegen (un builder bug), pas un diagnostic destiné à l'utilisateur final. Le watchdog `check_no_debug_format_in_diag.sh` cible la forme `format!("{:?}", *_ty)` (déréférencement d'un binding nommé `*_ty`) ; ici l'argument est un `ty: impl Debug` générique, donc la forme exacte interdite n'est probablement pas matchée — à confirmer en exécutant le watchdog.

**Correction/durcissement proposé (iso-sémantique).** Deux options, toutes deux conservatrices :
1. Laisser tel quel (chemin interne, couche L3 sans accès au pretty-printer) — acceptable et documenté ici.
2. Si l'on veut une sortie source-like, exposer un `Display` minimal pour `HirType` dans `axle_hir` (L1, accessible à codegen) et l'utiliser à la place de `{:?}`. C'est le seul moyen propre respectant les couches ; à faire seulement si ces messages remontent jamais à un utilisateur.

Recommandation : **option 1** (statu quo justifié), car ces sites sont des erreurs internes de drift, jamais des diagnostics utilisateur.

**Sévérité : S4.**

---

### 5. Doc `//!` de `hash.rs` : la table de dispatch des types omet `Char`

**Le fait.** Le tableau du `//!` de `hash.rs` (lignes 12-17) liste `string`, `i64`, `i32`/`i16`/`i8`/`bool`, `User(_)`. Or le code (hash.rs:74) accepte aussi `HirType::Char` dans le bras `i32 | i16 | i8 | bool | Char` (widen → mix). La doc de module ne mentionne pas `Char`.

**Pourquoi c'est un risque.** CONV-035/036 : la doc d'aire doit dire la vérité ; une table de dispatch incomplète envoie un lecteur (humain ou agent) sur une fausse piste (« `Char` n'est pas hashable ? »). Risque faible mais réel pour la maintenabilité.

**Correction/durcissement proposé (iso-sémantique).** Ajouter `char` à la ligne `| i32 / i16 / i8 / bool |` du tableau : `| i32 / i16 / i8 / bool / char |`. Pure doc.

**Sévérité : S4.**

---

### 6. Observation systémique (hors-périmètre, non-finding) : `into_int_value()` / `into_pointer_value()` non gardés

**Le fait.** Les builtins font 9 appels à `into_int_value()` / `into_pointer_value()` (mod.rs:140, hash.rs:87/163/164/165/233, strings.rs:39/40/59/126, print.rs:208) qui **panique** côté inkwell si la valeur LLVM n'a pas le type attendu.

**Pourquoi ce n'est pas retenu comme finding builtins.** C'est le pattern établi sur **tout** le crate `axle_codegen` (84 sites `into_int_value()` répartis sur 37 fichiers). La précondition est que sema a type-vérifié l'argument avant le lowering. En faire un finding isolé sur les builtins serait du bruit incohérent avec le reste du crate. Si l'équipe veut durcir CONV-021/023 sur ces conversions, c'est une décision crate-wide (introduire un helper `cg.expect_int(value, msg)` retournant `Result`), pas un correctif local builtins — à traiter dans un sprint dédié « ergonomie des conversions inkwell », pas ici.

**Sévérité : (non chiffrée — décision d'architecture crate-wide).**

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | CONV | Sévérité | Régression correction |
|---|---------|---------------|------|----------|------------------------|
| 1 | `match ty` de `coerce_print_arg` se clôt par `_ =>` (exhaustivité) | `print.rs:141` | CONV-003 | **S3** | nulle (même erreur) |
| 3 | Tests manquants : `abs`/`hash_key`/bits/strings + tous les cas d'arité/type-rejeté | `mod.rs` tests | CONV-033 | **S3** | nulle (ajout pur) |
| 2 | Constantes magiques SplitMix64 + shifts inline | `hash.rs:170-186` | CONV-007 (esprit) | **S4** | nulle (const nommés) |
| 4 | `{:?}` Debug sur `HirType` dans 2 messages (atténué par couche L3) | `error/msg/builtin.rs:24,61` | CONV-009 | **S4** | statu quo recommandé |
| 5 | Doc `//!` de `hash.rs` omet `Char` dans la table de dispatch | `hash.rs:12-17` | CONV-035/036 | **S4** | nulle (doc) |
| 6 | `into_int_value()`/`into_pointer_value()` non gardés (systémique, hors-périmètre) | 9 sites builtins / 84 crate | CONV-021/023 | (archi crate-wide) | n/a |

**Bilan.** Périmètre solide. Zéro S1 (aucune merde mémoire : les deux `unsafe`/GEP sont gardés et documentés, le contrat AxleString NUL-terminé tient, `ptrtoint(null)=0` ne crashe pas, `peel_hash_key` empêche tout deref de `Nullable`). Zéro S2. Le travail utile est : (1) rendre `coerce_print_arg` exhaustif, (3) combler la couverture de tests des chemins d'erreur. Le reste est cosmétique/doc.
