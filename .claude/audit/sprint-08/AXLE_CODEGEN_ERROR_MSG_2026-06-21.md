# Audit — `axle_codegen::error` + `error::msg::*`

**Périmètre.** `crates/axle_codegen/src/error/mod.rs` (type `CodegenError`,
constructeurs `llvm_err` / `emit_err` / `internal_err` / `unsupported`,
`From<BuilderError>`) et les sept sous-fichiers de factories
`error/msg/{builtin,cast,exception,invariants,layout,linker,runtime}.rs`
+ `error/msg/mod.rs`.

**Thématique.** Centralisation des messages de diagnostic (CONV-008),
interdiction du `format!` multi-ligne inline (CONV-008) et du `{:?}` sur
un type dans un diagnostic (CONV-009), `CodegenError` typé sans god-type
(CONV-020), `Unsupported` qui devrait être un E0xxx amont
(`check_unsupported_in_codegen.sh`), newtypes d'IDs (CONV-016),
couverture de tests (CONV-032/033).

**Sévérité dominante.** S3 (convention / dette). **Aucun** problème de
sûreté mémoire, aucun `panic!`/`unwrap`/`expect` masquant une erreur,
aucun god-type, aucune fuite de couche. Le module est globalement très
sain : il est la *destination* de la centralisation, pas une source de
drift.

**Risque de régression d'un durcissement.** Faible à modéré. Les
factories sont des fonctions pures retournant `String` ; renommer un
paramètre `u32 → LocalId` touche les sites d'appel (qui passent
aujourd'hui `id.0`). Les changements de wording `{:?}` sont
iso-comportementaux côté programmes *valides* (ces messages ne sortent
que sur invariant cassé). On calibre : la majorité du module est
**à conserver tel quel**.

---

## Constat préalable — ce qui est SAIN (à ne pas « corriger »)

Pour éviter une refonte destructrice, voici ce qui est correct et
volontairement conçu ainsi :

- **`error/mod.rs`** : `CodegenError` est un enum typé à 6 variantes,
  `thiserror::Error`, `Clone` + `Debug`. Pas de `Box<dyn Error>`, pas de
  god-type (CONV-020 ✅). `span()` / `hint()` retournent `None` avec une
  doc honnête expliquant pourquoi (pas de variante porteuse aujourd'hui).
  Les helpers `llvm_err` / `emit_err` / `internal_err` / `unsupported` +
  `llvm_err_vec` sont propres et bien documentés.
- **Le `format!` multi-ligne DANS les factories est légitime** : le
  watchdog `check_no_format_in_diag.sh` exempte explicitement
  `*/error/msg/*|*/error/mod.rs` (lignes 41-43). C'est précisément le
  rôle du module. Aucun reproche CONV-008 sur ces `format!`.
- **`linker.rs` / `runtime.rs`** : factories nettes, paramètres
  `impl Display` (chaînes / erreurs IO), zéro `{:?}` sur un type. RAS.
- **Tous les fichiers ≤ 450 lignes** (`invariants.rs` à 445, dans le
  cap). CONV-017 ✅ — mais voir finding #6 (proximité du plafond).
- **Les constantes `*_LEAKED_PAST_SEMA`** documentent leur code E0xxx
  jumeau en sema : la discipline « sema décide » est explicitée dans la
  prose. C'est exemplaire.

---

## Findings

### Finding 1 — `{:?}` sur un `HirType` dans des factories de diagnostic (CONV-009, contournement du watchdog)

**Le fait.** Plusieurs factories rendent un **type HIR** (ou un type LLVM
inkwell) à l'utilisateur via `{:?}` au lieu de
`axle_sema::pretty::pretty_type`. Échantillon :

`error/msg/builtin.rs:23-25`
```rust
pub fn print_unsupported_hir_type(ty: impl std::fmt::Debug) -> String {
    format!("print: unsupported HIR type {:?}", ty)
}
```
`error/msg/cast.rs:43-49`
```rust
pub fn callee_void_but_non_unit(result_ty: impl std::fmt::Debug) -> String {
    format!("callee returned void but HIR expected non-Unit result type {:?} …", result_ty)
}
```
Idem : `builtin.rs:34` (`spawn_return_type_unsupported`), `:39`
(`await_cannot_produce`), `:60` (`hash_key_unsupported_ty`) ;
`cast.rs:35` (`arith_coerce_non_numeric_for_float`) ;
`exception.rs:8` (`throw_operand_not_pointer`), `:16`
(`free_operand_not_pointer`), `:44` (`safe_field_receiver_not_pointer`),
`:79` (`diamond_type_mismatch`) ; `runtime.rs:7` (`no_abi_binding`),
`:29` (`runtime_alloc_size_unknown`) ; `invariants.rs:18, 25, 46, 72,
77, 355, 419, 436` (`index_*`, `call_target_not_implemented`,
`int/float_literal_non_*`, `expected_pointer_at`,
`is_check_receiver_not_class`, `vec_non_scalar_elem`).

Le watchdog `check_no_debug_format_in_diag.sh` ne les attrape **pas** :
son motif est étroit —
`format!\("\{:\?\}".*\.(ty|return_type|expected|found)` — il ne déclenche
que sur un argument *littéral* `x.ty` / `x.return_type`. Ici l'argument
est un paramètre `ty: impl Debug`, donc invisible au grep. La règle
CONV-009 est cependant respectée *en intention* sur l'axe critique :
**ces sites sont presque tous `internal_err`** (invariant sema cassé),
donc invisibles pour un programme valide.

**Pourquoi c'est un risque.** Deux sites parmi ceux-ci sont
`unsupported(...)` et **peuvent réellement sortir vers un utilisateur**
sur un programme valide mais utilisant une feature non lowerée :
- `await_cannot_produce(other)` → `await_op.rs:279` (`Err(unsupported(…))`)
- `spawn_return_type_unsupported` (sortie du widener)

Sur ces deux-là, l'utilisateur voit la représentation interne
(`HeapOwned(User(TypeId(3)))`) au lieu de la forme source (`Point*`) :
diagnostic illisible — exactement le préjudice que CONV-009 interdit.
Pour les sites `internal_err`, c'est de la dette « message lisible le jour
où l'invariant casse » plutôt qu'un bug.

**Correction proposée (iso-sémantique).** Ne PAS faire un remplacement
massif (les factories ne disposent pas de la `TypeTable` ; `pretty_type`
exige `&TypeTable`, et le faire remonter jusqu'ici serait un changement
d'API intrusif, pas iso-sémantique). Cibler **uniquement les 2 chemins
`unsupported`** réellement atteignables : faire passer la forme jolie
*depuis le site d'appel* (qui a déjà `cg` → accès à la table de types) et
changer la factory pour accepter un `name: impl Display` déjà pretty-print.
Pour les sites `internal_err`, laisser tel quel et **élargir le motif du
watchdog** pour qu'il couvre `format!("…{:?}…", <ident: impl Debug>)` afin
de geler l'invariant — sans imposer de réécriture immédiate (allow-list
des sites internes restants).

**Sévérité.** S3 (S2 pour les deux sites `unsupported` réellement
user-facing : `await_cannot_produce`, `spawn_return_type_unsupported`).

---

### Finding 2 — `local_not_bound` / `param_not_bound` prennent un `u32` brut au lieu d'un newtype (CONV-016)

**Le fait.** `error/msg/layout.rs:39-47`
```rust
pub fn local_not_bound(ctx: &str, id: u32) -> String { … }
pub fn param_not_bound(ctx: &str, id: u32) -> String { … }
```
Sites d'appel (`hir_codegen/ctx/resolve.rs:137,152`) : ils passent
`id.0`, c'est-à-dire qu'ils **détruisent le newtype** `LocalId` /
`ParamId` à la frontière, puis le réemballent en `Local({})` dans le
message. Toutes les autres factories de `layout.rs` (`struct_layout_missing`,
`function_not_registered`, `method_out_of_range`, …) prennent au contraire
le newtype (`TypeId`, `FunctionId`, `MethodId`) et font `.0` *à l'intérieur*.
Ces deux fonctions sont l'exception incohérente.

**Pourquoi c'est un risque.** CONV-016 : un `u32` brut en signature
permet de croiser silencieusement un `LocalId` et un `ParamId` (deux
espaces d'index disjoints adressant des slots différents). Le réétiquetage
`Local(…)` vs `Param(…)` étant choisi *par la factory*, passer le mauvais
id au mauvais helper produirait un message faux sans erreur de type. Le
reste du fichier prouve que la convention newtype est la norme locale.

**Correction proposée (iso-sémantique).** Changer les signatures en
`id: axle_hir::LocalId` / `id: axle_hir::ParamId` (le newtype existe déjà,
cf. `HirExprKind::Local(LocalId)`), faire `id.0` dans le `format!`, et
retirer le `.0` aux deux sites d'appel `resolve.rs`. Texte du message
inchangé → strictement iso-sémantique.

**Sévérité.** S3.

---

### Finding 3 — `super_base_no_ctor` prend `impl Display` au lieu de `TypeId` (CONV-016 + incohérence d'API)

**Le fait.** `error/msg/runtime.rs:52-57`
```rust
pub fn super_base_no_ctor(base_type_id: impl std::fmt::Display) -> String {
    format!("super(...): base class TypeId({}) has no constructor", base_type_id)
}
```
Site : `super_call.rs:38` → `msg::super_base_no_ctor(base_id.0)` (passe le
`u32` nu). Le message rééncapsule pourtant `TypeId({})` à la main. Même
anti-pattern que le finding 2, mais via `Display` générique. Les jumelles
`scoped_path_not_enum(id: TypeId)`, `enum_backing_not_int(id: TypeId)`
(`exception.rs`) prennent, elles, le newtype et font `.0` dedans —
preuve que la bonne forme existe.

**Pourquoi c'est un risque.** `impl Display` accepte *n'importe quoi qui
s'affiche* : un `usize`, un `i32`, une `String`. Le wrapper `TypeId(…)`
devient un mensonge si un jour on passe autre chose qu'un id de type. La
convention newtype protège contre exactement ce glissement.

**Correction proposée (iso-sémantique).** `pub fn super_base_no_ctor(id:
axle_hir::TypeId) -> String` + `.0` interne ; site `super_call.rs:38` →
`msg::super_base_no_ctor(base_id)` (base_id est déjà un `TypeId`).
Message inchangé.

**Sévérité.** S3.

---

### Finding 4 — `DOWNCAST_NEEDS_RTTI` : un `Unsupported` qui décrit une feature, à terme un E0xxx amont

**Le fait.** `error/msg/cast.rs:28-31` + site `expr/casts.rs:45`
```rust
CastKind::Downcast => Err(unsupported(msg::DOWNCAST_NEEDS_RTTI)),
```
Le message est long, orienté-utilisateur (« Use a sema-side `is`-check
fallback… »). C'est un des **13 sites comptés** par
`check_unsupported_in_codegen.sh`, dont la prose dit explicitement :
« Every site is a feature sema should reject upstream with a typed E0xxx
diagnostic. `Unsupported` is a transitional whitelist ». Le `Downcast`
est typé/accepté par sema, puis refusé en codegen avec un span de module
(la variante `Unsupported` ne porte pas de `Span` — cf. `mod.rs:62`).

**Pourquoi c'est un risque (dette, pas bug).** Le contrat fondateur veut
que sema *décide* et rejette tôt, avec un `Span` source pointant le `as`
fautif via ariadne. Aujourd'hui l'utilisateur reçoit un message sans
localisation source (`CodegenError::Unsupported` n'a pas de span). Idem
pour `super_base_no_ctor` / `SUPER_OUTSIDE_CLASS` / `SUPER_BASE_MISSING`
(`super_call.rs:31,35,38`) : tous des conditions structurelles que sema
peut détecter à la résolution de classe.

**Correction proposée (NON iso-sémantique → à NE PAS faire dans une
consolidation).** Migrer ces refus vers un `E0xxx` dans
`axle_sema/.../checks/unsupported_features.rs` *change le comportement
observable* (code d'erreur, span, message) — hors périmètre consolidation.
**Action de consolidation possible et iso-sémantique** : aucune sur le
message. Se contenter de *consigner* ces sites dans
`.claude/roadmap/remaining.md` comme candidats E0xxx (ils y sont peut-être
déjà — le watchdog les whiteliste à 13). Ne rien casser.

**Sévérité.** S4 (info / dette déjà trackée par le watchdog).

---

### Finding 5 — Zéro test unitaire dans tout le module `error/` (CONV-032/033)

**Le fait.** `grep` de `#[cfg(test)]` / `#[test]` / `mod tests` sur
`error/` → **aucun résultat**. Les ~80 factories et les 4 constructeurs
(`llvm_err`, `emit_err`, `internal_err`, `unsupported`) n'ont aucune
couverture directe. Le `From<inkwell::builder::BuilderError>`
(`mod.rs:121-127`) non plus.

**Pourquoi c'est un risque.** Faible mais réel : ces fonctions sont la
source de vérité du *wording* des diagnostics. Un refactor qui inverse
deux paramètres (p.ex. `method_out_of_range(method, class)` →
`(class, method)`, deux `TypeId`/`MethodId` voisins) produirait un
message faux sans qu'aucun test ne rougisse. C'est précisément le risque
d'inversion que CONV-014/015 veut écarter, et un test de wording le
gèlerait. Le module entier viole CONV-032/033 (« tout doit être testé,
happy path + 1 cas »).

**Lacunes précises à combler.**
- `internal_err("x")` / `unsupported("x")` / `llvm_err("x")` /
  `emit_err("x")` → assert sur le `Display` (`thiserror`) : préfixe
  correct (`"Internal codegen error: x"`, etc.).
- `llvm_err_vec("x")` → `len()==1` et même message.
- Une factory paramétrée par id : `struct_layout_missing(TypeId::new(7))`
  → contient `"TypeId(7)"`.
- `method_out_of_range(MethodId::new(2), TypeId::new(5))` → gèle
  l'**ordre** des deux ids dans le texte (anti-inversion).
- `From<BuilderError>` → variante `LlvmError` produite (cas d'erreur,
  CONV-033).

**Correction proposée (iso-sémantique).** Ajouter un `#[cfg(test)] mod
tests` (dans `mod.rs` et un par sous-fichier, ou un fichier de tests
unique) couvrant les points ci-dessus. Pur ajout, zéro impact runtime.

**Sévérité.** S3.

---

### Finding 6 — `invariants.rs` à 445/450 lignes : plafond CONV-017 quasi atteint

**Le fait.** `invariants.rs` = 445 lignes prod, à 5 lignes du cap dur
`check_file_lengths.sh`. Il mélange plusieurs sous-thèmes déjà balisés
par des bandeaux `// ──` : « Unlowered HIR variant leaked past sema »,
« fill_heap_buffer », « Allocation / runtime-call », « this/super »,
« Control-flow », « Loops », « match/pattern », « RTTI », « SIMD ».

**Pourquoi c'est un risque.** Le prochain ajout d'une constante
d'invariant fait franchir le cap et casse le watchdog — friction garantie
pour le prochain contributeur. Le fichier porte de facto ≥ 9
responsabilités (CONV-018 : 1 fichier = 1 responsabilité).

**Correction proposée (iso-sémantique).** Scinder par taxonomie de
langage, en réutilisant `pub use *` dans `msg/mod.rs` (déjà la mécanique
de flat-export en place, lignes 26-40) : p.ex. `invariants/leaked.rs`
(les `*_LEAKED_PAST_SEMA`), `invariants/alloc.rs`, `invariants/loops.rs`,
`invariants/control_flow.rs`, en gardant `invariants.rs` (ou
`invariants/mod.rs`) comme câblage. Les chemins d'appel `msg::FOO`
restent identiques grâce au flat re-export → strictement iso-sémantique.

**Sévérité.** S3 (préventif).

---

### Finding 7 — `index_lvalue_non_indexable` / `index_receiver_not_indexable` : libellés quasi identiques, factorisables

**Le fait.** `invariants.rs:18-27`
```rust
pub fn index_lvalue_non_indexable(other: impl Debug) -> String {
    format!("Index lvalue over non-indexable type: {:?}", other)
}
pub fn index_receiver_not_indexable(other: impl Debug) -> String {
    format!("Index receiver is not a pointer or array: {:?}", other)
}
```
Deux messages décrivant le même invariant (« le récepteur d'index n'est
ni pointeur ni tableau ») sur deux chemins (read / write). La doc dit
explicitement « shared by the read and write paths ».

**Pourquoi c'est mineur.** Pas un bug ; juste deux formulations divergentes
du même fait, qui dériveront indépendamment au prochain reword (le genre
de duplication que CONV-008 veut justement éviter *à l'intérieur* même du
module de factories).

**Correction proposée (iso-sémantique-ish).** Soit les unifier en une
factory paramétrée par `site: &'static str` (cf. le précédent propre
`expected_pointer_at(site, ty)` à la ligne 355, qui est *exactement* ce
pattern bien fait), soit laisser tel quel si les deux wordings sont
volontairement distincts. Unifier *change le wording* d'un des deux sites
→ pas strictement iso-sémantique ; à arbitrer. Recommandation : aligner
sur `expected_pointer_at` uniquement si le wording peut être harmonisé
sans régresser un test.

**Sévérité.** S4.

---

### Finding 8 — `From<BuilderError>` aplatit la variante d'erreur en `String`

**Le fait.** `mod.rs:121-127`
```rust
impl From<inkwell::builder::BuilderError> for CodegenError {
    fn from(e: inkwell::builder::BuilderError) -> Self {
        CodegenError::LlvmError { message: e.to_string() }
    }
}
```
La conversion conserve uniquement `e.to_string()` ; la variante typée de
`BuilderError` (p.ex. `UnsetPosition`, `PointeeTypeMismatch`) est perdue.

**Pourquoi c'est acceptable (pas un bug).** `CodegenError::LlvmError` est
volontairement un sac à message au niveau module ; `BuilderError` n'a pas
de span source exploitable et ces erreurs sont des bugs codegen internes.
La perte d'info est tolérable. Je le note pour honnêteté, pas pour
réclamer un changement.

**Correction proposée.** Aucune. Conserver. (Si un jour on veut tracer la
catégorie inkwell, ce serait une *feature* de diagnostic, hors
consolidation.)

**Sévérité.** S4 (info).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | CONV / règle | Sévérité | Action consolidation |
|---|---------|---------------|--------------|----------|----------------------|
| 1 | `{:?}` sur type HIR ; 2 sites `unsupported` réellement user-facing (`await_cannot_produce`, `spawn_return_type_unsupported`) | `builtin.rs:23,34,39,60` ; `cast.rs:35,43` ; `exception.rs:8,16,44,79` ; `runtime.rs:7,29` ; `invariants.rs` (8 sites) | CONV-009 | S2 (les 2 user-facing) / S3 (le reste) | Pretty-print au site pour les 2 `unsupported` ; élargir le watchdog + allow-list pour les `internal_err` |
| 2 | `local_not_bound`/`param_not_bound(id: u32)` | `layout.rs:39,45` | CONV-016 | S3 | Newtype `LocalId`/`ParamId`, `.0` interne |
| 3 | `super_base_no_ctor(impl Display)` | `runtime.rs:52` | CONV-016 | S3 | Newtype `TypeId`, `.0` interne |
| 5 | Zéro test unitaire dans `error/` | tout le module | CONV-032/033 | S3 | Ajouter `#[cfg(test)] mod tests` (wording + ordre des ids + `From`) |
| 6 | `invariants.rs` 445/450 lignes, ≥9 responsabilités | `invariants.rs` | CONV-017/018 | S3 | Scinder par taxonomie via flat re-export |
| 7 | Doublon de wording index lvalue/receiver | `invariants.rs:18,25` | CONV-008 (interne) | S4 | Unifier sur le pattern `expected_pointer_at` (si wording harmonisable) |
| 4 | `DOWNCAST_NEEDS_RTTI` + `SUPER_*` = `Unsupported` sans span, candidats E0xxx | `cast.rs:28` ; `super_call.rs:31,35,38` | watchdog unsupported | S4 | Consigner dans `remaining.md` ; migration E0xxx = NON iso-sémantique, hors scope |
| 8 | `From<BuilderError>` aplatit la variante | `mod.rs:121` | — | S4 | Conserver (acceptable) |

**Priorité d'exécution.** #1 (les 2 sites user-facing) > #2/#3 (newtypes,
correctifs locaux sûrs) > #5 (tests) > #6 (split préventif) > #7/#4/#8
(info). **Aucun S1.** Le module est sain sur l'axe sûreté
mémoire/pointeurs/erreurs masquées : rien à durcir de ce côté.
