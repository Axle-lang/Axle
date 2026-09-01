# Codegen bugs — Lowering des opérations string

**Date:** 2026-07-13

**Lens:** Lowering des opérations sur `string` : concaténation (`a + b` /
interpolation), littéral (global `{ i64 len, [N+1 x i8] }` + pointeur
payload), header de longueur (`value - 8`), primitives byte
(`__string_byte_at` / `__string_byte_len`), et ownership FFI du résultat.
Chasse : builder brut hors `cg.ir()`, lecture du header de longueur,
fuites d'ownership sur les temporaires de concat.

Scope lu :
- `crates/3-codegen/axle_codegen/src/hir_codegen/expr/strings.rs` (concat)
- `crates/3-codegen/axle_codegen/src/hir_codegen/expr/leaves/string_literal.rs`
  (littéral + `intern_cstring`)
- `crates/3-codegen/axle_codegen/src/hir_codegen/builtins/strings.rs`
  (`__string_byte_at` / `__string_byte_len` / `__string_word_at`)

---

## Résumé

Les primitives sont soignées : `__string_byte_len`
(`builtins/strings.rs:115-149`) lit la longueur en O(1) dans le header i64
à `ptr - STRING_HEADER_SIZE` puis masque `STRING_STATIC_LEN_TAG` — aucun
scan, aucun φ à sceller ; le littéral pose ce header aligné 8 avec le tag
statique pour que `axle_string_free` no-op sur de la ROM
(`string_literal.rs:57-75`). Le concat vide échoue fort
(`STRING_CONCAT_EMPTY`, `expr/strings.rs:35-42`) plutôt que de rendre un
ptr null qui crasherait au premier deref.

Le point ouvert est un **footgun de type** : `intern_cstring` rend un
global sans header sous le même `PointerValue` qu'une valeur `string`, la
distinction ne vivant que dans un commentaire de module.

Comptage : **0 S3**, **1 S4**, **1 note**.

---

## Findings

### [S4-001] string_literal.rs:121-134 — `intern_cstring` rend un global **sans header**, réutilisable par erreur comme `string`
`intern_cstring` émet un global C-string plat (pas de préfixe `i64 len`)
et le cache dans `cstring_cache`. Le doc du module (`:10-16`) avertit :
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

### N-1 — `string_byte_at` / `string_word_at` sont sémantiquement `_unchecked` : bornes à la charge de l'appelant
`lower_string_byte_at` (`builtins/strings.rs:28-58`) et son frère large
`lower_string_word_at` (`:79-99`) font GEP+load sans borne (`// SAFETY:` le
documente : forme « unchecked » distincte du `s.byteAt(i)` FFI borné qui
rend -1 en OOB). L'obligation est celle de l'appelant, et elle diffère
entre les deux : `i < length` pour le byte, `off + 8 <= length` pour le
mot. Les appelants sont `text/hashing.axle` (FNV-1a et l'absorption par
mots), `core/bytes.axle:199` (`bytesMatchAt`, dont le doc énonce que
`subl` est validé en amont) et `text/text.axle:833-849` (comparaison par
mots puis par octets). Chacun énonce sa borne en prose ; aucune garde
codegen ne la vérifie. Documenté, pas un bug — chaque nouvel appelant
doit énoncer laquelle des deux obligations il tient.

---

## Synthèse priorisée

| # | Sév | Lieu | Problème | Fix (résumé) |
|---|-----|------|----------|--------------|
| S4-001 | 🔵 S4 | string_literal.rs:121 | `intern_cstring` (sans header) réutilisable par erreur comme `string` | newtype `CStringPtr` distinct |
| N-1 | note | builtins/strings.rs:28,79 | `byte_at` / `word_at` unchecked, obligations différentes | chaque appelant énonce laquelle il tient |

**Verdict de la passe : APPROVED (aucun bloquant).** Les primitives
(lecture O(1) du header, littéral avec header/tag statique, garde du
concat vide) sont **correctes**, et tout passe par `cg.ir()`. Il reste un
footgun de type (`intern_cstring` et une valeur `string` partagent le même
`PointerValue`) et une famille de builtins non bornés dont l'obligation
n'existe qu'en prose côté appelant.
