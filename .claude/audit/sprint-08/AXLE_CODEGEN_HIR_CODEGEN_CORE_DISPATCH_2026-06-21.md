# Audit — axle_codegen / hir_codegen : câblage des dispatchers & frontière HIR-only

**Thématique** : noyau de dispatch de codegen — `hir_codegen/mod.rs` (wiring + entrées
publiques), les deux dispatchers (`expr/dispatcher.rs`, `stmt/dispatcher.rs`), les carriers
(`ctx/program_codegen.rs`, `ctx/emit_state.rs`, `ctx/emit_fn_ctx.rs`, `ctx/resolve.rs`,
`ctx/local_index.rs`, `ctx/cache_api.rs`, `ctx/block_caches.rs`, `ctx/llvm_helpers.rs`), le
driver trois-passes et la frontière HIR-only (R-06, CONV-001/002/028).

**Sévérité dominante** : S2 (un fait de forme re-dérivé en codegen au lieu d'être stampé par sema).

**Risque de régression** : faible. Le périmètre est globalement très sain — la correction
phare (stamper le flag "template" sur le HIR) est iso-sémantique et purement défensive.

---

## Constat préalable — ce qui est SAIN (calibrage anti-correction-destructrice)

Avant les findings, l'inventaire de ce qui est correct, pour éviter toute « correction »
qui casserait un invariant déjà tenu :

- **Frontière HIR-only (R-06)** : `Cargo.toml` ne liste en `[dependencies]` de production
  que `axle_common`, `axle_diagnostics`, `axle_hir`, `inkwell`, `thiserror`. Aucun
  `axle_ast` / `axle_sema` / `axle_lexer` / `axle_parser` en prod. Les seuls imports
  amont (`axle_lexer::tokenize`, `axle_parser::Parser`, `axle_sema::analyze_with_opts`)
  sont dans `tests/samples.rs` (dev-dependency, exclu de `check_layers.sh`). **Conforme.**
- **CONV-028 (pas de `HirVisit` en codegen)** : aucun `impl HirVisit*`, aucun `walk_hir*`
  dans `crates/axle_codegen/src/`. La seule occurrence est documentaire (README). **Conforme.**
- **CONV-002 (`match &x.kind` hors dispatchers)** : les 9 occurrences de `match &…\.kind`
  (`expr/dispatcher.rs:24`, `stmt/dispatcher.rs:49`, `assignment/mod.rs:44`,
  `concurrency/spawn.rs:125`, `mem/index/gep.rs:120`, `mem/index/receiver.rs:32/113`,
  `loops/range.rs:207`, `expr/args.rs:91`) sont **exactement** la whitelist de CONV-002.
  Aucune fuite. **Conforme.**
- **CONV-003 (dispatchers exhaustifs)** : `expr/dispatcher.rs` et `stmt/dispatcher.rs` ne
  comportent aucun bras `_`. Chaque variant nomme son lowerer ; `HirExprKind::Error` /
  `HirStmtKind::Error` terminent par `internal_err(...)`. Un nouveau variant casse la
  compilation. **Conforme.**
- **CONV-004 (pas de mirror d'un fait stampé dans `EmitState`)** : `BindingState.local_index`
  ne stocke que des *offsets* dans `f.locals`, pas un champ stampé (le commentaire l.230-238
  l'explique). `current_local` lit `slot_class` / `owns_ffi_string` / `static_buf_count`
  directement sur le `HirLocal`. Pas de `nonneg_locals` / `heap_buf_sizes` reconstitués. **Conforme.**
- **CONV-027 (table write-once)** : `ModuleCg::declare_function` `assert!(!self.frozen)`,
  `freeze()` posé entre passe 2 et passe 3. L'alignement d'index `mcg.functions[i] ↔
  hir.functions[i]` est garanti (`declare` pousse un `FunctionValue` par itération de
  `hir.functions` en ordre — `declare.rs:68`). **Conforme.**
- **RAII `EmitFnCtx`** : `Drop` ne panique jamais (reset pur), les asserts de fuite vivent
  uniquement sur les chemins non-déroulants (`new` pré-check + queue de succès d'`emit_body`).
  Raisonnement panic-in-panic correct. **Sain.**
- **Soundness mémoire des helpers de load** (`llvm_helpers.rs`) : `!noundef` restreint aux
  scalaires (padding d'agrégat = `undef` légitime), `!align` restreint aux pointeurs. Le
  raisonnement est juste et non-trivial. **Sain.**
- **Invalidation des caches** (`cache_api.rs` / `block_caches.rs`) : rotation par bloc
  centralisée + test `rotate_clears_all_per_block_caches`, `heap_ptr_cache_fn` (dominator-
  stable) délibérément préservé, `clear_local_load_cache` après appel aliasant. Le
  commentaire l.27-30 documente une régression historique évitée. **Sain.**

La traque mémoire/pointeurs sur ce périmètre **n'a relevé aucun double-free / UAF / leak** :
le noyau de dispatch ne manipule pas directement alloc/free/refcount (il route vers les
lowerers spécialisés, hors périmètre). Les seules manipulations de pointeurs sont les
caches SSA (clés `as_value_ref() as u64`, voir finding 5) et les loads/stores typés, tous
gardés.

---

## Finding 1 — `is_generic_template_method` re-dérive en codegen un fait de forme HIR (CONV-001)

### Le fait

`ctx/program_codegen.rs:381-430`, dans la passe 3 du driver `compile` :

```rust
// Pass 3 — emit bodies.
for (i, f) in hir.functions.iter().enumerate() {
    if f.is_native { continue; }
    if is_generic_template_method(hir, f) {   // ← décision d'émission
        continue;
    }
    if let Err(e) = functions::emit_body(self, i, f) { errors.push(e); }
}
...
fn is_generic_template_method(hir: &axle_hir::HirProgram, f: &axle_hir::HirFunction) -> bool {
    let Some(class) = f.kind.class() else { return false; };
    let Some((_, def)) = hir.types.get(class.0 as usize) else { return false; };
    matches!(
        def,
        axle_hir::HirTypeDef::Class { type_params, type_args, .. }
            if !type_params.is_empty() && type_args.is_empty(),
    )
}
```

Codegen lit la *forme* du `HirTypeDef::Class` (params génériques non vides + args vides)
pour décider de **sauter** l'émission du corps. C'est une dérivation de fait à partir du
shape HIR, faite côté codegen — exactement la classe de décision que CONV-001 confie à sema.

### Pourquoi c'est un risque

Tous les autres « faut-il traiter ce corps différemment ? » sont stampés sur le `HirFunction`
par une passe sema et lus comme un champ : `is_native`, `may_throw`, `uses_arena`,
`tail_expr_returns`, `ctor_inits_all`, `async_frame`, `effective_return_type`, `inline_hint`
(voir `axle_hir/src/program/function.rs:129-292`). Le « est-ce un corps de template
générique non instancié ? » est la **seule** décision de cette famille qui reste re-dérivée
côté codegen.

Le danger est le drift silencieux que CONV-001 protège : la décision dépend de la convention
d'instanciation de sema (« un template = `type_params` non vide ET `type_args` vide »,
établie dans `hir_builder/stdlib_class/instantiate/`). Si cette convention évolue — p.ex.
sema commence à populer `type_args` autrement, ou instancie via un autre champ — l'heuristique
codegen diverge **sans diagnostic** :

- soit elle saute une instance réelle → symbole mangled non défini au link (le commentaire de
  `body_subst.rs:228-243` décrit précisément ce mode d'échec) ;
- soit elle émet un corps de template → un `TypeParam(i)` atteint codegen, qui n'a pas de
  mapping LLVM → `internal_err` ou IR corrompue.

Aucun watchdog ne couvre ce cas (ce n'est ni un `match &expr.kind`, ni un `fn(&HirExpr)->bool`),
donc le drift passerait CI.

### Correction / durcissement proposé (iso-sémantique)

Stamper un booléen sur le `HirFunction`, p.ex. `pub is_template_body: bool` (avec
`#[serde(default)]` si sérialisé — voir le tripwire stdlib_metadata), positionné par la passe
sema qui crée les instances (`stdlib_class/instantiate/`) : `true` sur les méthodes du
template non instancié, `false` sur les instances clonées. Codegen devient :

```rust
if f.is_native || f.is_template_body { continue; }
```

et `is_generic_template_method` + son helper disparaissent du codegen. Strictement
iso-sémantique (le même ensemble de fonctions est sauté), et la décision retourne à sa
couche (sema décide, codegen lit). Le `#[derive(Default)]` de `HirFunction` couvre déjà la
valeur par défaut `false` (CONV-026), donc aucune fixture de test n'a à changer.

### Sévérité : **S2** (fait de forme dérivé au mauvais endroit — canal de drift sema↔codegen
non couvert par les watchdogs).

---

## Finding 2 — Aucune couverture unitaire du driver trois-passes ni du skip template

### Le fait

`hir_codegen/mod.rs` n'a qu'un seul test (`compile_empty_program_produces_empty_module`,
l.188-199). `ctx/program_codegen.rs` — qui porte `compile`, `is_generic_template_method`,
`declare_runtime_fn`, `freeze`, le `assert!` write-once — n'a **aucun** `#[cfg(test)] mod`.
`is_generic_template_method` n'est référencé nulle part ailleurs (grep) : il est entièrement
non testé.

### Pourquoi c'est un risque

CONV-033 impose happy-path + au moins un cas d'erreur par unité. Le cœur du driver porte
plusieurs invariants à fort impact :

- l'accumulation d'erreurs sur les trois passes (le commentaire l.328-339 décrit une
  politique précise — « ne pas court-circuiter à la première erreur ») ;
- le bail avant émission de corps si une passe de déclaration a échoué ;
- le skip `is_native` / template avec **préservation de l'alignement d'index** `mcg.functions[i]`
  (un bug ici = IR contre la mauvaise fonction, finding catastrophique CONV-027).

Aucun de ces invariants n'est verrouillé par un test ; une régression (p.ex. un `return Err`
prématuré, ou un skip qui décale l'index) ne serait attrapée que par le corpus e2e — tard,
et sans pointer la cause.

### Correction / durcissement proposé (iso-sémantique)

Ajouter à `program_codegen.rs` un `#[cfg(test)] mod tests` couvrant, sur des `HirProgram`
synthétisés via `axle_hir::*` (pas de dépendance sema) :

1. `test_compile_skips_native_body_preserves_index` — programme `[native fn @0, fn @1]` ;
   vérifier que le corps de `@1` est émis et que son `FunctionValue` reste à l'index 1.
2. `test_is_generic_template_method_*` — un template (class `type_params` non vide,
   `type_args` vide) → `true` ; une instance (`type_args` non vide) → `false` ; une free fn →
   `false`. (À convertir en test du nouveau champ stampé si le finding 1 est appliqué.)
3. `test_compile_accumulates_declaration_errors` — deux fonctions invalides → `Err` contenant
   les deux erreurs (verrouille la politique d'accumulation).

### Sévérité : **S3** (lacune de tests sur le noyau de dispatch — dette).

---

## Finding 3 — Numérotation des passes incohérente entre le driver et les en-têtes de module (doc)

### Le fait

Le driver canonique et le `//!` racine numérotent **trois** passes :

- `mod.rs:3-8` : « Three passes: 1. Declare LLVM struct types … 2. Declare the LLVM signature
  of every HirFunction … 3. Emit each function body … »
- `ctx/program_codegen.rs:324-327` : « Three-pass compilation: 1. declare user types. 2. declare
  every function signature. 3. emit bodies. »

Mais les en-têtes des deux modules de fonctions numérotent **deux** passes, et de surcroît
en collision avec le schéma à trois :

- `functions/declare.rs:1-3` : « **Pass 1**: register the LLVM function for each HirFunction.
  Signature only — bodies are emitted in **pass 2** via super::emit_body. »
- `functions/emit_body.rs:1` : « **Pass 2**: lower a HirFunction's body into LLVM IR. »

Donc `functions::declare` est « Pass 2 » pour le driver mais « Pass 1 » dans son propre
en-tête ; `functions::emit_body` est « Pass 3 » pour le driver mais « Pass 2 » dans le sien.

### Pourquoi c'est un risque

CONV-035/036 : la doc d'aire doit dire la vérité, complète et cohérente, pour qu'un lecteur
(humain ou LLM) reconstruise le pipeline correctement. Ici deux numérotations contradictoires
cohabitent dans le même sous-arbre ; un lecteur qui suit `declare.rs` croit que la
déclaration de types n'existe pas (« Pass 1 = register the LLVM function »), ce qui masque la
passe `decl_types`. Pas un bug d'exécution, mais une dérive documentaire qui érode la
fiabilité de la base de connaissances.

### Correction / durcissement proposé (iso-sémantique)

Aligner les deux en-têtes sur le schéma à trois passes du driver :

- `declare.rs` → « **Pass 2**: register the LLVM function signature for each HirFunction.
  Bodies are emitted in pass 3 via `super::emit_body`. (Pass 1 declares user struct types —
  see `decl_types`.) »
- `emit_body.rs` → « **Pass 3**: lower a HirFunction's body into LLVM IR. »

Aucun code touché.

### Sévérité : **S4** (incohérence documentaire intemporelle).

---

## Finding 4 — `for x of (…)` non-Range : décision de forme dans le dispatcher → `CodegenError::Unsupported`

### Le fait

`stmt/dispatcher.rs:78-105`, arme `HirStmtKind::ForOf` :

```rust
} => match &iterable.ty {
    axle_hir::HirType::Range(elem_ty) => { loops::for_of_range(...) }
    _ => Err(unsupported(msg::UNSUPPORTED_FOR_OVER_NON_RANGE)),
},
```

Le dispatcher inspecte `iterable.ty` et, hors `Range`, renvoie un `CodegenError::Unsupported`.
C'est une décision de support de feature prise côté codegen (forme du type), alors que
l'application end-to-end de CONV-001 (`check_unsupported_in_codegen.sh`) veut que toute
feature non supportée soit rejetée *en amont par sema* avec un E0xxx.

### Pourquoi c'est un risque

C'est un `CodegenError::Unsupported` (catégorie plafonnée par `check_unsupported_in_codegen.sh`).
Tant qu'il existe, il atteste qu'une entrée HIR « légale du point de vue des types »
(`ForOf` sur un itérable non-`Range`) peut traverser sema et n'échouer qu'en codegen, sans
span source précis ni hint utilisateur. Si un jour sema autorise un autre itérable
(p.ex. tableau) sans wiring codegen, l'utilisateur voit un message interne de codegen au
lieu d'un diagnostic de surface.

### Correction / durcissement proposé (iso-sémantique)

Vérifier que sema garantit déjà `ForOf.iterable.ty == Range(_)` (le commentaire l.77 dit
« requires a Range iterable today »). Si la garantie existe, l'arme `_` est inatteignable et
le `unsupported(...)` devrait devenir un `internal_err(...)` (drift sema↔codegen, pas une
limite utilisateur) — cohérent avec les autres armes « leaked past sema » du même dispatcher
(`TRY_RESOURCES_LEAKED_PAST_SEMA` l.144, `NESTED_TYPE_LEAKED_PAST_SEMA` l.176). Si la
garantie **n'existe pas**, le vrai durcissement est un gate sema (E0xxx) rejetant
`for … of <non-range>`, après quoi l'arme codegen devient `internal_err`. Iso-sémantique
dans les deux cas (le programme reste rejeté ; seul le *canal* du diagnostic change).

### Sévérité : **S3** (responsabilité de rejet mal placée ; dette CONV-001/diagnostics).

---

## Finding 5 — Clé de cache GEP-value = `as_value_ref() as u64` (pointeur LLVM brut)

### Le fait

`ctx/cache_api.rs:204-255` (`cached_gep_value` / `record_gep_value` / `seed_gep_value_from_load`) :

```rust
use inkwell::values::AsValueRef;
let key = gep.as_value_ref() as u64;
self.state.caches.gep_value_cache.get(&key).copied()
```

La clé du cache de store-forwarding GEP est l'adresse brute du `LLVMValueRef` du pointeur GEP,
castée en `u64`.

### Pourquoi c'est un risque

C'est un **risque latent**, pas un bug actif. Une clé par identité-pointeur est correcte
tant qu'aucune instruction LLVM n'est libérée puis ré-allouée à la même adresse pendant la
construction du module — et durant codegen, les instructions ne sont jamais effacées sauf via
`pending_local_stores` → `erase_from_basic_block()` (`record_pending_local_store`, l.179-188).
Une instruction GEP effacée dont l'adresse serait recyclée par une nouvelle valeur **dans le
même bloc** (avant rotation) produirait un faux hit → store-forwarding d'une valeur périmée →
miscompile silencieux. Le cache étant scoping-bloc et invalidé largement (`invalidate_all_gep_values`,
rotation, appels), la fenêtre est étroite ; aucun chemin actuel ne semble effacer un GEP puis
réinsérer dans le cache au même bloc. Mais l'invariant « aucune adresse de valeur cachée n'est
recyclée tant que l'entrée vit » n'est ni énoncé ni testé.

### Correction / durcissement proposé (iso-sémantique)

Ne pas changer la clé (le coût d'une clé structurelle serait disproportionné). Documenter
explicitement l'invariant sur le champ `gep_value_cache` (`emit_state.rs:358-359`) : « clé =
identité SSA du pointeur ; valide car aucune instruction cachée n'est effacée avant
invalidation du cache ; le seul `erase_from_basic_block` (pending store) concerne des `store`,
jamais des `gep` indexés ici ». Optionnellement, en build debug, asserter dans
`record_gep_value` que la clé n'est pas déjà présente avec une valeur différente d'identité.
Aucun changement de comportement release.

### Sévérité : **S4** (invariant de soundness non documenté ; risque latent étroit).

---

## Finding 6 — `8` magique pour l'alignement pointeur (SSOT, CONV-007)

### Le fait

`ctx/llvm_helpers.rs:181-187` :

```rust
fn loaded_pointer_alignment(ty: &axle_hir::HirType) -> Option<u32> {
    match ty {
        HeapOwned(_) | HeapShared(_) | ArenaRef(_, _) | Borrow(_) | Nullable(_) | String => Some(8),
        _ => None,
    }
}
```

Le `8` (alignement pointeur 64-bit) est un littéral. Aucun `PTR_ALIGN` / `POINTER_ALIGN`
n'existe dans `axle_common` (grep négatif), donc cette valeur ABI est probablement
hand-typée à plusieurs endroits du codegen.

### Pourquoi c'est un risque

CONV-007 veut que tout seuil/constante partagé entre passes vive une seule fois
(`axle_common::abi` / `limits`). L'alignement pointeur est une constante d'ABI cible : un port
32-bit ou un changement d'AddressSpace devrait la propager mécaniquement. Un `8` dispersé est
un canal de drift ABI (le finding est hors du cœur de dispatch strict mais dans un fichier
de tête du périmètre).

### Correction / durcissement proposé (iso-sémantique)

Centraliser dans `axle_common::abi` un `pub const PTR_ALIGN_BYTES: u32 = 8;` (avec sa
justification ABI 64-bit) et lire `Some(abi::PTR_ALIGN_BYTES)` ici. Iso-valeur. Grep des
autres `8` d'alignement pour les rallier au même const lors d'un passage dédié.

### Sévérité : **S4** (SSOT/constante ABI hand-typée).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | CONV / Règle | Sévérité |
|---|---------|---------------|--------------|----------|
| 1 | `is_generic_template_method` re-dérive le « est-ce un template » du shape HIR au lieu de lire un champ stampé sema | `ctx/program_codegen.rs:381-430` | CONV-001 | **S2** |
| 2 | Driver trois-passes + skip template + politique d'accumulation d'erreurs non testés | `mod.rs`, `ctx/program_codegen.rs` | CONV-033 | **S3** |
| 4 | `for of` non-Range : rejet de feature en codegen (`Unsupported`) au lieu d'un gate sema/`internal_err` | `stmt/dispatcher.rs:78-105` | CONV-001 / unsupported cap | **S3** |
| 3 | Numérotation des passes contradictoire (driver « 3 passes » vs en-têtes `declare.rs`/`emit_body.rs` « pass 1/2 ») | `functions/declare.rs:1`, `functions/emit_body.rs:1` | CONV-035/036 | **S4** |
| 5 | Clé de cache GEP-value = pointeur LLVM brut ; invariant de soundness non documenté | `ctx/cache_api.rs:204-255`, `ctx/emit_state.rs:358` | (latent) | **S4** |
| 6 | `8` magique pour l'alignement pointeur, pas de const SSOT | `ctx/llvm_helpers.rs:181-187` | CONV-007 | **S4** |

**Synthèse** : le noyau de dispatch est d'une rigueur remarquable sur la frontière HIR-only,
l'exhaustivité des dispatchers, le contrat write-once et l'absence de mirror d'état
(CONV-001/002/003/004/027/028 tous tenus). La seule faille structurelle réelle est le
**finding 1** : le « skip des corps de template génériques » est la dernière décision de
forme encore re-dérivée côté codegen au lieu d'être stampée par sema — la stamper sur
`HirFunction` ferme un canal de drift sema↔codegen non couvert par les watchdogs et est
strictement iso-sémantique. Le reste est de la dette de test (finding 2) et de la propreté
doc/SSOT.
