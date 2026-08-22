# Folder les primitives string chaudes (`byteAt`, `charCountPrefix`) via le runtime

> **Statut** : idée / plan exécutable. Pas implémenté.
> **Origine** : « chercher des shims natifs axle_stdlib auto-contenus et chauds à
> folder » — l'audit a trouvé exactement 2 candidats réels.
> **ROI** : ciblé (code parser-lourd via `byteAt` ; code lisant `.length` en
> boucle via `charCountPrefix`), pas universel comme les feuilles runtime.

---

## Les 2 candidats (vérifiés auto-contenus + chauds + out-of-line à -O3)

1. **`__axle_stdlib_text___stringByteAt`** (`native/text/text.rs:163`) —
   `fn(s: AxleString, i: i64) -> i32`. `if i<0 → -1` ; `as_bytes()` = vue O(1)
   header (`from_raw_parts(ptr, len)`, pas de copie) ; `.get(i).map(...).
   unwrap_or(-1)` = borne + load + cast, **pas de throw**. ~6-8 instructions.
   Chaud : la primitive de tout parser à la main (CSV/JSON/base64). Confirmé
   appelé out-of-line à -O3.
2. **`__axle_stdlib_text___charCountPrefix`** (`native/text/text.rs:53`) —
   `fn(s: AxleString, byte_end: i64) -> i32`. Vue header + boucle bit-test
   `b & 0xC0 != 0x80` + saturation `i32::MAX`. Pur. Backs `s.length` (compte
   codepoints), `indexOf`, `substring`. Confirmé out-of-line à -O3 (2 appels dans
   `while i < s.length`).

Tout le reste de la stdlib native est éliminé : handle-registry (atomics, locks,
regex, inet), alloc (tous les builders string, uuid, json, format), throw (les
parseXxx), OS (system/net/time/io). Le datetime (`yearOf`/`monthOf`/…) est
auto-contenu mais **pas chaud** (le formatage de date n'est pas une boucle) —
écarté.

---

## Pourquoi PAS une nouvelle infra de fold côté `axle_stdlib`

Le fold runtime compile chaque feuille **en crate standalone** (`rustc
--emit=llvm-ir --crate-type=lib` sur le fichier seul). Une feuille stdlib s'y
heurte à **trois murs** :

1. `#[axle_native]` est un **proc-macro** (`axle_stdlib_macros`) → non résoluble
   dans un `rustc file.rs` standalone (pas de `--extern` en build-script simple).
2. Le corps utilise `AxleString` (type d'`axle_runtime`) → symbole/type externe,
   pas auto-contenu.
3. `axle_stdlib/build.rs` (1058 lignes) scanne les `#[axle_native]`
   (`extract_axle_native_symbols` + `validate_coherence`) pour le lock-step
   FFI — une feuille en `extern "C"` brut le contournerait.

Bâtir un `STDLIB_NATIVE_IR` qui contourne les trois = beaucoup d'infra fragile.

---

## La route propre : re-loger ces 2 primitives dans `axle_runtime`

Elles sont des **primitives bas-niveau** (arithmétique header+byte pure, zéro
policy) — exactement la catégorie de `axle_string_byte_len`, qui vit **déjà**
dans le runtime et est **déjà foldée**. Précédent en place : `text.axle` importe
déjà `strByteLen` depuis `std::ffi::libc::cstr` (un `@link_name(
"axle_string_byte_len")` vers le runtime). On suit ce chemin → **réutilise
l'infra de fold prouvée**, zéro nouvelle infra.

### Plan d'implémentation (étapes vérifiables)

1. **Deux modules runtime auto-contenus** (modèle : `axle_runtime/src/ffi/
   marshal/string_len.rs`) :
   - `axle_runtime/src/ffi/marshal/byte_at.rs` :
     `#[no_mangle] pub extern "C" fn axle_string_byte_at(ptr: *const c_char,
     i: i64) -> i32`. Restater `HEADER`/`STATIC_LEN_TAG` en littéraux (tie-back
     `const _: () = assert!(...)` dans `marshal/mod.rs` comme string_len). Corps :
     null/neg → -1 ; longueur = header load + masque ; borne ; byte load ; cast.
   - `axle_runtime/src/ffi/marshal/char_count.rs` :
     `axle_string_char_count_prefix(ptr, byte_end) -> i32`. Même lecture header,
     boucle bit-test, saturation.
2. **`axle_runtime/build.rs`** : ajouter 2 entrées à `NATIVE_IR_LEAVES` (le fold
   `available_externally` marche alors tout seul).
3. **`axle_common::abi`** : 2 consts symboles (`axle_string_byte_at`,
   `axle_string_char_count_prefix`), dans le module runtime-symbol.
4. **Bindings `@link_name`** dans la couche ffi (à côté de `strByteLen`, sous
   `std::ffi/…` — respecter `check_single_libc_binding` : une seule liaison par
   symbole).
5. **`text.axle`** : remplacer les `extern "C" fn __stringByteAt` /
   `__charCountPrefix`
   par l'import des bindings runtime ; `byteAt`/`.length` appellent alors le
   symbole runtime → foldé.
6. **Supprimer les 2 shims Rust** `__axle_stdlib_text___stringByteAt` /
   `__charCountPrefix` de `native/text/text.rs`, et ajuster le lock-step
   (`build.rs` ne doit plus attendre ces symboles côté stdlib).
7. **Test IR de garde** (mirroir `native_ir_inline.rs`) : à -O3 sur un hot-loop
   `byteAt` / `.length`, asserter **zéro** `call @axle_string_byte_at` /
   `@axle_string_char_count_prefix` ; à -O0, présents.
8. **Vérif corpus complète** — **gros rayon d'impact** : `byteAt` et surtout
   `.length` (via charCountPrefix) sont partout. `cargo test --workspace` +
   corpus compile-and-run doivent rester verts.

### Risques

- **Rayon d'impact** : re-loger `.length`/`byteAt` touche toute manipulation de
  string. Le corpus est le filet (exit None/SIGSEGV = échec).
- **Sémantique identique** : le corps runtime doit reproduire **exactement**
  `-1 sur OOB` (byteAt) et la saturation `i32::MAX` (charCount) — sinon
  divergence de résultat. Vérifier par un sample char-par-char + un `.length`
  UTF-8 (le sample `strings-text` couvre déjà « café » = 4).
- **Layering** : déplace 2 fonctions stdlib→runtime. Légitime (primitives
  bas-niveau), mais c'est une décision de couche à assumer dans le commit.

### Effort / reco

Un demi-journée soigneux, rayon d'impact élevé, gain **ciblé**. À faire dans une
**session focalisée** (pas en fin de session longue). Alternative moindre : ne
folder que `byteAt` (rayon d'impact plus petit — parser-only — vs `.length`
partout), `charCountPrefix` ensuite.

Voir aussi : `.claude/docs/codegen/optimization/overview.md` (les 5 feuilles
runtime déjà foldées), `axle_runtime/build.rs` (`NATIVE_IR_LEAVES`),
`axle_runtime/src/ffi/marshal/string_len.rs` (le modèle auto-contenu).
