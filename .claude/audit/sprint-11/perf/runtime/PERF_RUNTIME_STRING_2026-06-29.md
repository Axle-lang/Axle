# Perf runtime — Strings

**Lens:** perf

> Audit de performance des opérations chaîne du runtime Axle, lentille **hot-path**.

---

## État

Le hot-path chaîne du runtime est au niveau optimal mono-allocation : en-tête de
longueur `i64` à `ptr-8` (`length`/`byteAt` en O(1), pas de `strlen`), trois
constructeurs à une seule allocation (`from_bytes`, `build(len, fill)`,
`alloc_string_uninit`), et le doubling-fill de `repeat`. Les shims `std/text`
chauds (`trim*`, `f64ToString`, `toLowerCase`/`toUpperCase`) construisent
directement via `from_bytes`/`build` (plus de `String` intermédiaire ni de scan
NUL redondant) ; `parseBool` compare via `eq_ignore_ascii_case` (zéro alloc) ;
`interpolate_format` écrit en place via `write!` + `with_capacity`. Le chemin
runtime hérité dupliqué (`axle_string_concat`, `axle_{i64,f64,bool,char}_to_string`)
et ses helpers orphelins ont été retirés (dette ABI + re-validation UTF-8).

---

## Reste : Small-String Optimization (P3)

**Coût.** Toute chaîne, même triviale (`"-"`, `"true"`, un chiffre, un caractère
unique), est un `malloc` de `HEADER(8) + len + 1`. Pour des programmes qui
fabriquent un déluge de petites chaînes (formatage de nombres, tokens, clés),
c'est de l'allocation churn pur.

**Blocage.** L'ABI chaîne est un **`i8*` unique** (`HirType::String` → `i8*`,
contrainte Windows x64) : pas de place pour inliner les octets dans le pointeur
sans changer l'ABI. Une vraie SSO demanderait soit un fat-pointer (rouvre le
piège ABI agrégat), soit un tier d'arène pour les littéraux courts décidé **en
sema** (stamp d'un `slot_class` chaîne) — décision *sema*, pas un hack runtime
(CONV-001). Gain potentiellement élevé sur charges « beaucoup de petites
chaînes », coût/risque ABI élevé.

**Réf.** `marshal.rs` (rationale ABI single-pointer).
