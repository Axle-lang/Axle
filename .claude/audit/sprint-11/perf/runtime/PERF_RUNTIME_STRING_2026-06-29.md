# Perf runtime — Strings

**Date:** 2026-06-29
**Lens:** perf

> Audit de performance des opérations chaîne du runtime Axle, lentille **hot-path** :
> allocation churn, recopies redondantes, recalcul de longueur, validation UTF-8
> superflue, absence de SSO. Lecture seule, aucune édition. Optimisations
> sémantiquement neutres et memory-safe uniquement. Citations `fichier:ligne`
> réelles ; statut hot-path marqué `(à confirmer)` quand non prouvé.

---

## Résumé

Le **socle de représentation** (`crates/axle_runtime/src/marshal.rs`) est déjà
excellent : en-tête de longueur `i64` à `ptr-8` → `length`/`byteAt` en O(1) (pas de
`strlen`), et trois constructeurs à **une seule allocation** (`from_bytes`,
`build(len, fill)`, `alloc_string_uninit`). Les chemins chauds *vivants* du
langage (`a + b`, interpolation, `.toString()`, `repeat`, `i64ToString`) passent
par le `.axle`/native stdlib qui exploite déjà `build` — déjà mono-allocation.

Les gains restants sont dans les **shims natifs `std/text`** (qui s'appuient sur la
couche `marshal` du runtime) et dans un **chemin runtime hérité dupliqué**.

| Prio | Finding | Cœur du problème |
|---|---|---|
| **P1-hot** | `__stringTrim` / `TrimStart` / `TrimEnd` | double allocation (`String` puis `alloc_string`) là où une suffit |
| **P1-hot** | `__f64ToString` | `from_rust(v.to_string())` = 2 allocations vs `i64ToString` qui en fait 1 |
| **P2** | `axle_string_concat` + `axle_*_to_string` (ffi.rs) | chemin runtime **dupliqué / superseded** : 3 allocations + re-validation UTF-8 ; aucun appelant trouvé |
| **P2** | `__stringToLowerCase` / `ToUpperCase` | scan NUL redondant (`from_rust`) sur une source déjà NUL-free |
| **P3** | `parseBool` | `to_ascii_lowercase()` alloue une `String` pour comparer 6 littéraux |
| **P3** | `interpolate_format` (ffi.rs) | `format!()` temporaire par directive + pas de `reserve` |
| **P3** | Pas de SSO | toute chaîne (même `"-"`, `"true"`) = malloc + en-tête 8 o + NUL (contrainte ABI) |

---

## Findings

### [P1-hot] — **crates/axle_stdlib/native/text/text.rs:185-197** — `__stringTrim` / `__stringTrimStart` / `__stringTrimEnd`

```rust
fn __axle_stdlib_text___stringTrim(s: AxleString) -> AxleString {
    AxleString::from_rust(s.as_str().trim().to_string())
}
```

**Coût.** Deux allocations + deux recopies par trim :
1. `s.as_str()` valide tout le payload UTF-8 (nécessaire pour `trim` Unicode).
2. `.trim()` → `&str` (gratuit, slice).
3. `.to_string()` → **malloc #1** + memcpy du slice dans une `String`.
4. `from_rust(String)` → scan NUL (`contains('\0')`) + `alloc_string` → **malloc #2** + memcpy dans le buffer `[len|bytes|NUL]`.

La `String` intermédiaire de l'étape 3 est pur gaspillage : ses octets sont
immédiatement recopiés puis libérés. `trim` est une opération de **chemin chaud
de parsing/tokenisation** (CSV, JSON, lignes de config) — l'overhead se paie en
boucle serrée.

**Fix.** Sauter l'intermédiaire `String` en construisant directement depuis le
slice tranché :

```rust
AxleString::from_bytes(s.as_str().trim().as_bytes())   // 1 malloc, 1 memcpy
```

Sécurité/sémantique : `from_bytes` rejette le NUL interne, mais une chaîne Axle
valide n'en contient jamais (invariant `alloc_string`/`from_rust`) et `trim` ne
peut pas en introduire — le scan ne déclenche donc jamais. Identique pour
`trimStart`/`trimEnd`. Encore mieux pour effacer aussi le scan NUL : passer par
`AxleString::build(len, |buf| buf.copy_from_slice(bytes))` (la source est
NUL-free par construction).

**Gain attendu.** −1 malloc et −1 memcpy par trim (≈ −50 % de churn
d'allocation sur l'opération). `(à confirmer)` par micro-bench
`axle bench` sur une boucle de trim.

**Réf.** Le frère `__string_concat` (text.rs:37-47) montre déjà le motif
mono-allocation via `AxleString::build`.

---

### [P1-hot] — **crates/axle_stdlib/native/text/text.rs:274-277** — `__f64ToString`

```rust
fn __axle_stdlib_text___f64ToString(v: f64) -> AxleString {
    AxleString::from_rust(v.to_string())
}
```

**Coût.** `v.to_string()` → **malloc #1** (`String`), puis `from_rust` → scan NUL
+ `alloc_string` → **malloc #2** + memcpy. Deux allocations par float stringifié.
Asymétrie nette avec `i64` : `__txtFormatDecimal` (text.rs:68-93) formate **en
place dans une unique allocation right-sized** (compte les chiffres, écrit dans
`build`). Le float n'a aucun équivalent mono-allocation alors qu'il est tout
aussi chaud (sortie numérique, logs, sérialisation).

**Fix.** Formater dans un buffer de pile puis `from_bytes` (sauve le malloc de la
`String`) :

```rust
use std::io::Write;
let mut buf = [0u8; 32];                 // f64 Display ≤ ~24 octets
let mut cur = std::io::Cursor::new(&mut buf[..]);
let _ = write!(cur, "{v}");
let n = cur.position() as usize;
AxleString::from_bytes(&buf[..n])        // 1 seule allocation heap
```

(ou intégrer `ryu` si déjà disponible). Sémantique préservée :
`write!("{}", f64)` produit exactement la même représentation que
`f64::to_string`.

**Gain attendu.** −1 allocation heap par float→string. `(à confirmer)`.

**Réf.** `__txtFormatDecimal` text.rs:68 (modèle mono-allocation à copier) ;
`marshal::AxleString::from_bytes` marshal.rs:188.

---

### [P2] — **crates/axle_runtime/src/ffi.rs:351-398** — `axle_string_concat` (chemin runtime dupliqué)

```rust
let mut result = Vec::with_capacity(cap);
result.extend_from_slice(slice_a);                 // malloc #1 + memcpy
result.extend_from_slice(slice_b);                 // memcpy
write_string_struct(out, String::from_utf8_lossy(&result).into_owned());
//                        ^ re-validation UTF-8 + malloc #2 + memcpy
//   write_string_struct → s.into_bytes() → alloc_string(&bytes) → malloc #3 + memcpy
```

**Coût.** **Trois allocations** et **trois memcpy** pour une concaténation qui en
demande fondamentalement **une** (malloc `[len|a|b|NUL]`) avec **deux** copies :
1. `Vec::with_capacity` + 2 `extend_from_slice`.
2. `String::from_utf8_lossy(&result).into_owned()` : `from_utf8_lossy` **re-scanne
   tout le payload combiné** pour valider l'UTF-8 — alors que les deux opérandes
   sont déjà des `AxleString` valides (invariant) ; sur entrée valide il renvoie
   `Cow::Borrowed`, mais `.into_owned()` reclone → 2ᵉ allocation + memcpy.
3. `write_string_struct` → `alloc_string` → 3ᵉ allocation + memcpy.

**Statut hot-path : `(à confirmer)` — probablement superseded/mort.** Aucun
appelant trouvé côté sema/codegen : `a + b` et l'interpolation lowerent vers
`HirExprKind::StringConcat` → `__axle_stdlib_text___string_concat`
(`crates/axle_codegen/src/hir_codegen/expr/strings.rs:43`, single-alloc), la
coercition implicite vers `string` vise les symboles `stdlib_text::*`
(`crates/axle_sema/src/hir_builder/expr/coerce/string_concat.rs:54-60`), et le
`.concat()` primitif vise `stdlib_text::STRING_CONCAT = "__stringConcat"`
(`primitive_methods.rs:44`, ≠ `symbol::STRING_CONCAT = "axle_string_concat"`).
La fonction reste **déclarée** dans la table runtime
(`crates/axle_common/src/abi/runtime_fn.rs:233-244`) mais sans site d'appel.

**Fix.** Si confirmée morte : retirer la fonction + son `RuntimeFnDef` (dette ABI,
chemin lent latent). Sinon, la réécrire pour aligner sur `__string_concat` :
`alloc_string_uninit(cap)` + remplissage en place via `split_at_mut`, en
supprimant l'étage `Vec`/`from_utf8_lossy().into_owned()`.

**Gain attendu.** Si jamais chaude : −66 % d'allocations + suppression d'un scan
UTF-8 O(n) du payload combiné. Sinon : suppression de code mort et d'un chemin
lent prêt à redevenir chaud silencieusement.

**Réf.** `write_string_struct` ffi.rs:327 ; modèle correct `__string_concat`
text.rs:37 ; table runtime `runtime_fn.rs:233`.

---

### [P2] — **crates/axle_runtime/src/ffi.rs:400-430** — `axle_i64_to_string` / `axle_f64_to_string` / `axle_bool_to_string` / `axle_char_to_string`

**Coût.** Chacune fait `write_string_struct(out, X.to_string())` :
**malloc #1** (`String` via `to_string`) + `into_bytes` (gratuit) +
`alloc_string` **malloc #2** + memcpy. Deux allocations par conversion, et
`axle_i64_to_string` est doublement sous-optimale face à `__txtFormatDecimal`
(qui formate en place, 1 allocation).

**Statut hot-path : `(à confirmer)` — superseded.** La coercition `string` en
sema vise `stdlib_text::I64_TO_STRING` etc. (string_concat.rs:54-60), pas ces
symboles runtime. Grep : aucun `fn_name::I64_TO_STRING` / `STRING_CONCAT` /
`BOOL_TO_STRING` / `CHAR_TO_STRING` côté codegen/sema hors la table de
déclaration `runtime_fn.rs`.

**Fix.** Confirmer mortes → retirer (entrées `runtime_fn.rs:245-268` incluses) ;
sinon router vers `__txtFormatDecimal` (i64) et `from_bytes`/buffer-pile (f64,
cf. P1) pour mono-allocation.

**Gain attendu.** Suppression de dette / −1 allocation par conversion si chaud.

**Réf.** `runtime_fn.rs:245-268` ; `write_string_struct` ffi.rs:327.

---

### [P2] — **crates/axle_stdlib/native/text/text.rs:199-207** — `__stringToLowerCase` / `__stringToUpperCase`

```rust
AxleString::from_rust(s.as_str().to_lowercase())
```

**Coût.** Trois passes O(n) : `as_str()` valide tout le payload, `to_lowercase()`
alloue une `String` (inévitable — la longueur de sortie diffère, p. ex.
`'İ'`→`'i̇'`), puis `from_rust` **re-scanne** la sortie pour le NUL interne
(`contains('\0')`) avant `alloc_string`. Le scan NUL est **redondant** : la
source est une chaîne Axle valide NUL-free, et le case-folding Unicode ne produit
jamais de NUL.

**Fix.** Sauter le scan NUL en construisant via `build` à longueur connue :

```rust
let lower = s.as_str().to_lowercase();
AxleString::build(lower.len(), |buf| buf.copy_from_slice(lower.as_bytes()))
```

(La `String` intermédiaire reste nécessaire car la longueur n'est pas connue
a priori ; seul le scan NUL O(n) est éliminé.)

**Gain attendu.** −1 scan O(n) par conversion de casse (marginal sur petites
chaînes, mesurable sur gros payloads). `(à confirmer)`.

**Réf.** `marshal::AxleString::build` marshal.rs:210 ; `from_rust` (scan NUL)
marshal.rs:166-179.

---

### [P3] — **crates/axle_stdlib/native/text/text.rs:256-270** — `parseBool`

```rust
match s.as_str().trim().to_ascii_lowercase().as_str() { "true" | "1" | "yes" => … }
```

**Coût.** `to_ascii_lowercase()` alloue une `String` complète uniquement pour
comparer à 6 littéraux.

**Fix.** Comparer sans allouer :

```rust
let t = s.as_str().trim();
if t.eq_ignore_ascii_case("true") || t == "1" || t.eq_ignore_ascii_case("yes") { true }
else if t.eq_ignore_ascii_case("false") || t == "0" || t.eq_ignore_ascii_case("no") { false }
else { /* raise */ }
```

**Gain attendu.** −1 allocation par `parseBool`. `parse*` peu chaud → P3.

**Réf.** —

---

### [P3] — **crates/axle_runtime/src/ffi.rs:78-130** — `interpolate_format`

**Coût.** `output.push_str(&format!("{}", args[arg_idx]))` (ffi.rs:89, 102) alloue
une `String` **temporaire par directive** seulement pour la re-pousser. De plus
`output = String::new()` (ffi.rs:79) sans `with_capacity` → réallocations en
croissance, et `write_stdout` **flush à chaque appel** (ffi.rs:137).

**Fix.** `use std::fmt::Write; let _ = write!(output, "{}", args[arg_idx]);`
(écrit en place, zéro temporaire). Pré-réserver `String::with_capacity(fmt.len())`.

**Statut hot-path : `(à confirmer)`.** `Console.*` lowerent directement vers
`puts`/`fputs`/`fflush` (cf. runtime/README) — `axle_printf_*` semble un chemin
secondaire/froid.

**Gain attendu.** −1 allocation temporaire par directive interpolée si chaud.

**Réf.** runtime/README.md (Console → libc direct).

---

### [P3] — **crates/axle_runtime/src/marshal.rs:138-146** — pas de Small-String Optimization

**Coût.** Toute chaîne, même triviale (`"-"`, `"true"`, un chiffre, un caractère
unique via `char_to_string`), est un `malloc` de `HEADER(8) + len + 1` octets. Pour
des programmes qui fabriquent un déluge de petites chaînes (formatage de nombres,
tokens, clés), c'est de l'allocation churn pur.

**Fix (architectural — hors patch runtime simple).** L'ABI chaîne est un **`i8*`
unique** (`HirType::String` → `i8*`, contrainte Windows x64 documentée
marshal.rs:9-45) : pas de place pour inliner les octets dans le pointeur sans
changer l'ABI. Une vraie SSO demanderait soit un fat-pointer (rouvre le piège
ABI agrégat), soit un tier d'arène pour les littéraux courts décidé **en sema**
(stamp d'un `slot_class` chaîne) — c'est une décision *sema*, pas un hack runtime
(CONV-001). À documenter comme piste, pas à implémenter ici.

**Gain attendu.** Potentiellement élevé sur charges « beaucoup de petites
chaînes », mais coût/risque ABI élevé. `(à confirmer)` — note d'orientation.

**Réf.** marshal.rs:9-45 (rationale ABI single-pointer).

---

## Synthèse priorisée

**À corriger d'abord (P1, live + chaud, fix runtime/stdlib local, sémantique neutre) :**

1. **`__stringTrim`/`TrimStart`/`TrimEnd`** (text.rs:185-197) — remplacer
   `from_rust(slice.to_string())` par `from_bytes(slice.as_bytes())` (idéal :
   `build`). **−1 malloc + −1 memcpy par trim.** Le gain le plus net : trim est
   chaud (parsing) et le fix est trivial + à risque nul.
2. **`__f64ToString`** (text.rs:274-277) — formater en buffer de pile puis
   `from_bytes` ; aligner sur l'asymétrie déjà résolue pour `i64`
   (`__txtFormatDecimal`). **−1 malloc par float→string.**

**Ensuite (P2) :**

3. **Trancher le sort du chemin runtime dupliqué** `axle_string_concat` +
   `axle_*_to_string` (ffi.rs:351-430, table runtime_fn.rs:233-268) : confirmer
   l'absence d'appelant (forte présomption de mort), puis **supprimer**
   (fonctions + `RuntimeFnDef`) — élimine 3-allocs/2-allocs latents et une
   re-validation UTF-8, et une divergence avec le chemin live mono-allocation.
4. **`__stringToLowerCase`/`ToUpperCase`** (text.rs:199-207) — `build`
   à longueur connue pour effacer le scan NUL redondant.

**Hygiène (P3) :**

5. `parseBool` — `eq_ignore_ascii_case` au lieu de `to_ascii_lowercase()`
   (−1 alloc).
6. `interpolate_format` — `write!` au lieu de `format!` temporaire + `reserve`
   (si le chemin `axle_printf_*` est confirmé chaud — sinon ignorable).
7. **SSO** — orientation seulement : décision *sema* (stamp `slot_class`
   chaîne / arène littéraux), pas un patch runtime ; piège ABI à respecter.

**Constat global.** Le hot-path chaîne *vivant* du runtime est déjà au niveau
optimal mono-allocation (en-tête O(1), `build`/`from_bytes`, doubling-fill du
`repeat`, formatage `i64` en place). Les gains résiduels sont (a) deux shims
natifs `std/text` (`trim`, `f64ToString`) qui ratent le motif `build` déjà
adopté par leurs voisins, et (b) un chemin runtime hérité dupliqué (ffi.rs) à
auditer pour suppression. Aucune optimisation proposée ne change un résultat
observable (tous les samples doivent rester verts).
