# Codegen bugs — Lowering des opérations string

**Date:** 2026-07-13

**Lens:** Lowering des opérations sur `string` : concaténation (`a + b` /
interpolation), littéral (global `{ i64 len, [N+1 x i8] }` + pointeur
payload), header de longueur (`value - 8`), primitives byte
(`__string_byte_at` / `__string_byte_len`), et ownership FFI du résultat.
Chasse : builder brut hors `cg.ir()`, terminateurs/φ du scan strlen,
fuites d'ownership sur les temporaires de concat.

Scope lu :
- `crates/axle_codegen/src/hir_codegen/expr/strings.rs` (concat)
- `crates/axle_codegen/src/hir_codegen/expr/leaves/string_literal.rs`
  (littéral + `intern_cstring`)
- `crates/axle_codegen/src/hir_codegen/builtins/strings.rs`
  (`__string_byte_at` / `__string_byte_len`)

---

## Résumé

Les primitives sont soignées : le scan `strlen` inline
(`builtins/strings.rs:74`) scelle correctement son φ (`phi_seal` +
`add_incoming` sur les deux arêtes, `seal()` à `:135`), termine bien ses
blocs (`br`/`cond_br`), et le littéral pose son header i64 aligné 8 avec
le tag statique (`STRING_STATIC_LEN_TAG`) pour que `axle_string_free`
no-op sur de la ROM (`string_literal.rs:66-78`). Le concat vide échoue
fort (`STRING_CONCAT_EMPTY`) plutôt que de rendre un ptr null qui
crasherait au premier deref.

Le point dur est un **usage de builder brut qui échappe au watchdog** :
`lower_string_byte_at` fait `cg.mcg.builder.build_int_z_extend`
(`builtins/strings.rs:60-63`) — pas un GEP, donc pas dans l'exemption de
`check_no_burst_builder.sh` — mais l'appel est **splitté sur 4 lignes**
par rustfmt (`cg` / `.mcg` / `.builder` / `.build_…`), or le gate grepe
la ligne `cg\.mcg\.builder\.build_` : le pattern **ne matche pas** un
appel multi-ligne, donc la violation passe la CI. Le z-extend contourne
les gardes du `FnBuilder` alors qu'un wrapper `cg.ir().int_z_extend`
existe (utilisé ailleurs). Secondairement : les temporaires de concat en
chaîne semblent fuir (ownership non repris).

Comptage : **1 S3 (gate-évadant)**, **1 S3**, **1 S4**, **1 note**.

---

## Findings

### [S3-001] builtins/strings.rs:60-63 — `build_int_z_extend` via builder brut, hors `cg.ir()`, et **évadant** `check_no_burst_builder.sh`
```rust
let widened = cg
    .mcg
    .builder
    .build_int_z_extend(byte, i32_ty, labels::LL_NOOP)?;
```
`check_no_burst_builder.sh` (`tools/`) interdit tout `cg.mcg.builder.build_*`
**sauf** les deux GEP `unsafe` (`build_in_bounds_gep` / `build_gep`).
`build_int_z_extend` n'en fait pas partie : il **doit** passer par
`cg.ir().int_z_extend` (le même wrapper que `sortkey.rs:145` et
`string_byte_len` juste en dessous utilisent). Le contournement saute les
gardes terminateur/φ/type du kernel `FnBuilder`.

Aggravant : le gate **ne l'attrape pas**. Son scan est ligne-à-ligne
(`scan_production_hits 'cg\.mcg\.builder\.build_'`), mais rustfmt a
scindé `cg` `.mcg` `.builder` `.build_int_z_extend` sur 4 lignes → aucune
ligne ne contient le motif complet. La violation est donc **invisible à
la CI** — un faux « OK » du watchdog. (Même mécanique de fuite que la
`safe_field` de FIELD_GEP, cf. fiche `CODEGEN_FIELD_GEP`.)

**Pourquoi S3 :** pas d'UB ici (le z-extend est correct), mais c'est une
violation CONV du contrat « tout op via `cg.ir()` » **et** une preuve que
le gate a un angle mort multi-ligne exploitable.

**Correction :** remplacer par
`let widened = cg.ir().int_z_extend(byte, i32_ty, labels::LL_NOOP)?;`.
Et durcir `check_no_burst_builder.sh` pour tolérer le split multi-ligne
(normaliser les espaces/retours avant grep, ou scanner en `-z`).

---

### [S3-002] expr/strings.rs:28-33 — les temporaires de concat en chaîne ne sont jamais repris (fuite mémoire)
`string_concat` plie `a + b + c` en `concat(concat(a, b), c)` :
```rust
let mut acc = cg.lower_expr(&parts[0])?;
for rest in &parts[1..] {
    let next = cg.lower_expr(rest)?;
    acc = lower_pair(cg, acc, next)?;   // alloue un AxleString heap frais
}
```
Chaque `lower_pair` appelle le runtime `__string_concat` qui **alloue un
nouveau buffer heap**. Sur une chaîne de N `+`, les N-2 accumulateurs
intermédiaires (le résultat de `concat(a,b)` consommé par le concat
suivant) ne sont **jamais libérés** : codegen ne pose aucun `free`, et
comme ce sont des SSA temporaires sans `HirLocal`, aucune passe de drop
sema ne les voit non plus. Fuite proportionnelle à la longueur de la
chaîne d'interpolation.

**Pourquoi S3 :** fuite mémoire, pas un crash/UB. En boucle chaude
d'interpolation, la fuite est linéaire par itération.

**Correction :** décision sema (CONV-001) — soit sema stampe une reprise
sur chaque temporaire de concat intermédiaire, soit le runtime
`__string_concat` free son 1er argument quand il est un temporaire
non-statique (le tag `STRING_STATIC_LEN_TAG` distingue déjà littéral vs
heap). **(à confirmer)** qu'aucune passe de drop ne couvre déjà ces
temporaires (le lowering ici ne matérialise pas de `HirLocal`, donc a
priori non).

---

### [S4-001] string_literal.rs:124-137 — `intern_cstring` rend un global **sans header**, réutilisable par erreur comme `string`
`intern_cstring` émet un global C-string plat (pas de préfixe `i64 len`)
et le cache dans `cstring_cache`. Le doc du module (`:12-16`) avertit :
un tel global **ne doit jamais** être rendu là où un `string` Axle est
attendu, car son `value - 8` lirait des octets arbitraires (le header
n'existe pas). C'est `pub(in crate::hir_codegen)` : un futur site
(print, panic, format) qui l'utiliserait par erreur pour une valeur
`string` produirait une lecture de longueur corrompue → OOB au premier
`length()`/`byteAt()`.

**Pourquoi S4 :** aucun appelant fautif aujourd'hui (les deux chemins
sont bien séparés : littéraux via `lower`, formats C via `intern_cstring`)
— c'est un footgun de type, pas un bug live.

**Correction :** encoder la distinction dans le type de retour plutôt que
dans un commentaire : un newtype `CStringPtr` distinct du `StringValue`
pour que le compilateur Rust rejette un mauvais mélange (esprit CONV-016).

---

## Note

### N-1 — `string_byte_at` est sémantiquement `_unchecked` : bornes à la charge de l'appelant
`lower_string_byte_at` (`builtins/strings.rs:44-52`) GEP+load sans borne
(`// SAFETY:` le documente : forme « unchecked » distincte du
`s.byteAt(i)` FFI borné qui rend -1 en OOB). Correct par contrat, mais le
seul appelant est la boucle FNV-1a de `hashing.axle` qui s'arrête au NUL.
Si un futur `.axle` appelle `__string_byte_at` avec un `i >= length`,
c'est une lecture OOB **silencieuse** (pas de garde codegen). Documenté,
pas un bug — à surveiller si le builtin gagne d'autres appelants.

---

## Synthèse priorisée

| # | Sév | Lieu | Problème | Fix (résumé) |
|---|-----|------|----------|--------------|
| S3-001 | 🟡 S3 | builtins/strings.rs:60 | `build_int_z_extend` builder brut, **évade** le watchdog (split multi-ligne) | `cg.ir().int_z_extend` + durcir le gate multi-ligne |
| S3-002 | 🟡 S3 | expr/strings.rs:31 | temporaires de concat en chaîne jamais repris → fuite | reprise stampée en sema, ou free côté runtime `__string_concat` |
| S4-001 | 🔵 S4 | string_literal.rs:124 | `intern_cstring` (sans header) réutilisable par erreur comme `string` | newtype `CStringPtr` distinct |
| N-1 | note | builtins/strings.rs:44 | `byte_at` unchecked, un seul appelant sûr | surveiller les futurs appelants |

**Verdict de la passe :** les primitives (scan strlen, littéral avec
header/tag statique, garde du concat vide) sont **correctes** ; le
finding le plus actionnable est **S3-001** — une violation CONV réelle
qui, en plus, **révèle un angle mort du watchdog** (motif builder brut
splitté par rustfmt sur plusieurs lignes que le grep ligne-à-ligne rate).
La fuite S3-002 est à trancher côté sema/runtime.
