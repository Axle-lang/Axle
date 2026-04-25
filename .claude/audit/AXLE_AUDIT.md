# Audit architectural du compilateur Axle

**Portée** : crates `axle_sema` + `axle_codegen` + conventions `axle_common::abi` / `axle_hir::naming`.
**Méthode** : lecture exhaustive fichier par fichier, corrélation avec `.claude/docs/` et `.claude/roadmap/remaining.md`, traçage ligne-à-ligne des bugs annoncés.
**Livrable** : inventaire des bugs, refonte architecturale, plan de polish.

---

## STATUS — 2026-04-25 update

Of the 28 issues listed in §12, **26 are closed** and documented via
the original BUG-SEMA-* / BUG-CG-* codes in the git log. Verified
mappings:

| # | Item | Landed as |
|---|---|---|
| 1 | BUG-SEMA-24 literal truncation | `expr::literals::int_literal_with_target` threads target context from `var_decl` / `calls` |
| 2 | BUG-CG-24 for-of range | `loops::for_of_range` + `HirStmtKind::ForOf` intercept in `stmt.rs` |
| 3 | BUG-CG-25 alloca in loop | `cg.build_entry_alloca` — every alloca routes through it |
| 4 | BUG-CG-26 `arr[i] = v` asymmetry | `compute_index_gep` shared between read and write paths |
| 5 | Cross-lib-suffix | `find_axle_lib(target, …)` uses `target.is_windows()` |
| 6 | BUG-CG-28 downcast no-op | `msg::DOWNCAST_NEEDS_RTTI` refuses the cast at codegen time |
| 7 | BUG-CG-27 pattern Binding | `match_expr` allocas + stores + inserts the LocalId |
| 8 | `cmp` coercion | `ops::cmp` routes operands through `numeric::coerce_numeric` |
| 9 | SafeField `Unsupported` | `mem::safe_field` emits a real null-guard diamond |
| 10 | `HirType::Error` residual | `resolve_type` returns `Error` for unknown types in user code |
| 11 | Factories `{:?}` | `SemanticError::*` factories receive `&str` from `ctx.pretty_type` |
| 12 | Range standalone | `range_check::check` emits `range_outside_for_of` at sema time |
| 13 | `Target::initialize_native.expect` | `.map_err(internal_err)` in `HirCodegen::new` |
| 14 | `eprintln!` in stdlib_class | No `eprintln!` remains in `stdlib_class.rs` |
| 15 | `HirPattern::Binding(String)` | `Binding(LocalId)` — string form retired |
| 16 | LSP UTF-8 vs UTF-16 | `column_bytes_to_utf16` in `axle_common::source` |
| 17 | `method_fn_id` alloc-in-loop | Slice comparison against `naming::LLVM_SEP` — zero allocations |
| 18 | `intern_string` O(n) | `HirProgram::string_index: HashMap<String, StringId>` |
| 20 | Legacy modules dead | `call_graph.rs`, `field_resolution.rs`, `ownership_map.rs` all deleted from `axle_hir` |
| 21 | `NodeId` vs `HirIds` convention | `NodeId` has `pub u32` + `const fn new` + `.raw()` sugar |
| 22 | `compiler.rs` StdlibMetadata injection | `Compiler::with_stdlib(meta)` threads through `compile_module` |
| 23 | `span_index` complexity | `smallest_enclosing` uses reverse `BTreeMap::range` — output-sensitive |
| 24 | `target.rs` `eprintln!` | Silent fallback to `Arch::X86_64`, no stderr warning |
| 25 | `HirCodegen` mirror tables | `TypeIndices::compute` — populated once, read-only afterwards |
| 26 | Double API factories | Factories now take pre-formatted `&str` from `ctx.pretty_type` |
| 27 | `method_tables` asymmetric | Documented in `passes.rs`; codegen resolves via `hir.types[class]` |
| 28 | `escape::clone()` per fn | `HirProgram` split-borrow in `promote_stack_allocations` |

Remaining partial:
- **#19 `StdlibMetadata::lookup_*` O(M×F)** — still a linear scan over
  modules. Migration to `use path::X` short-circuits the module
  lookup to one comparison per call. Net impact on user compile time
  is negligible (≤ 6 stdlib modules today); re-open if the stdlib
  grows past ~50 modules.

The "Top 7 actions" from §1 are all landed. The phase B–H plan in
§10 is closed. The audit is effectively retired; it's kept as a
historical reference for the per-bug rationale.

---

## Sommaire

1. [Résumé exécutif](#1-résumé-exécutif)
2. [Bugs critiques confirmés ligne à ligne](#2-bugs-critiques-confirmés-ligne-à-ligne)
3. [Bugs supplémentaires découverts pendant l'audit](#3-bugs-supplémentaires-découverts-pendant-laudit)
4. [Strings hardcodées et conventions à centraliser](#4-strings-hardcodées-et-conventions-à-centraliser)
5. [Incohérences architecturales](#5-incohérences-architecturales)
6. [Complexité algorithmique non tenable](#6-complexité-algorithmique-non-tenable)
7. [Refonte architecturale cible](#7-refonte-architecturale-cible)
8. [Arbre d'appel sémantique nommé](#8-arbre-dappel-sémantique-nommé)
9. [Plan de polish — helpers et constantes à créer](#9-plan-de-polish--helpers-et-constantes-à-créer)
10. [Ordre d'exécution recommandé](#10-ordre-dexécution-recommandé)
11. [Annexe — couverture exhaustive de l'audit](#11-annexe--couverture-exhaustive-de-laudit)
12. [Récapitulatif des 28 problèmes identifiés](#12-récapitulatif-des-28-problèmes-identifiés)

---

## 1. Résumé exécutif

Le compilateur Axle est dans un état **fonctionnellement instable mais architecturalement clair**. La séparation AST → HIR → LLVM est nette, les passes sémantiques sont thématiquement isolées, les conventions ABI sont *en grande partie* centralisées dans `axle_common::abi` et `axle_hir::naming`. Une série de fixes ciblés bien documentés dans les historiques d'audit (`D3`, `E14`, `X1`, `R-08`, etc.) témoigne d'un soin méthodique.

Mais **cinq catégories de dette** cohabitent et fragilisent le produit :

| Catégorie | Exemples observés | Sévérité |
|---|---|---|
| **Bugs silencieux** — compile + verify OK, runtime faux | BUG-SEMA-24 (literal tronqué), BUG-CG-27 (match binding non-lié), BUG-CG-28 (downcast no-op sans check runtime), `cmp` sans coercition numérique | 🔴 Critique |
| **Hardcoded fallbacks** — chemins d'erreur qui crashent LLVM | BUG-CG-25 (alloca hors entry), BUG-CG-26 (arr[i]=v asymétrie) | 🔴 Critique |
| **Cross-compile cassé** | `find_axle_lib` utilise `cfg!(windows)` du host au lieu du `target` → `.lib` vs `.a` choisi à tort | 🔴 Critique |
| **Unsupported mais produit par sema** | `SafeField`, `Range` dans `for-of`, `Lambda`, pattern `Binding` | 🟠 Élevée |
| **LSP non conforme** | Positions envoyées en UTF-8 byte offsets au lieu d'UTF-16 code units → décalage sur texte non-ASCII | 🟠 Élevée |
| **Conventions dupliquées** | Suffixes `_new` / `New` / sep `"."` hardcodés dans 3 sites | 🟡 Moyenne |
| **Complexité O(N) répétée** | Scans `hir.functions.iter().position`, `types.iter().find`, lookup ctor par `.ends_with()`, `stdlib_metadata::lookup_*` O(M×F) par import | 🟡 Moyenne |
| **Code mort vivant** | `CallGraph` / `FieldResolution` / `OwnershipMap` : compilent, testés, zéro call site actif | 🟡 Moyenne |

### Top 7 actions à valeur immédiate

1. **Ajouter un contexte de type cible à `literals::int_literal`** pour tuer BUG-SEMA-24. Le fix est local (`expr/literals.rs` + `stmt/var_decl.rs` + `expr/calls.rs`). Impact : les programmes qui manipulent des `i64` supérieurs à `i32::MAX` cessent d'être silencieusement faux.
2. **Intercepter `HirStmtKind::ForOf` avec iterable `Range<_>`** dans le codegen *avant* de lower `RangeBinary`. Fix BUG-CG-24 et rend `for-of` réellement utilisable sur une range littérale.
3. **Exposer `cg.build_entry_alloca(ty, name)`** — helper qui positionne temporairement le builder sur le bloc d'entrée, alloca, puis restaure. Fix BUG-CG-25 et élimine tous les overflow de pile dans les boucles longues.
4. **Aligner `assignment::index_lvalue_ptr` sur `mem::index`** — même dispatcher (`peel_to_array(receiver.ty)`) pour lecture et écriture. Fix BUG-CG-26.
5. **Remplacer les `impl fmt::Debug` dans `SemanticError::*` factories par un `&str` pré-formaté via `ctx.pretty_type`**. Fix l'intégralité de BUG-SEMA-23 (qui n'a été fait qu'à moitié).
6. **Remplacer `cfg!(windows)` du host par `target.is_windows()` dans `binary::find_axle_lib`**. Une ligne de diff, rend le cross-compile vers Windows depuis Linux réellement fonctionnel (§2.5).
7. **Émettre un check de type runtime sur `CastKind::Downcast`** dans `casts::lower`. Trou de sécurité : l'expression `parent as Child` compile actuellement en un no-op, sans aucun check (§2.6).

---

## 2. Bugs critiques confirmés ligne à ligne

### 2.1 BUG-SEMA-24 — Littéraux entiers tronqués à `i32` avant widening

**Fichier** : `crates/axle_sema/src/hir_builder/expr/literals.rs`, lignes 11-13.

**Contexte de déclenchement** :

```axle
let n : i64 = 600851475143;   // > i32::MAX
```

**Chaîne fautive** :

1. `stmt/var_decl.rs:25-28` appelle `expr::convert_expression(ctx, init)` **avant** d'avoir propagé `decl.var_type` comme contexte.
2. `convert_expression` descend jusqu'à `literals::int_literal(ctx, value, span)`.
3. `int_literal` force inconditionnellement `HirType::I32` (`HirLiteral::Int(v).with_ty(I32)`).
4. La valeur `i64` est tronquée en `i32` via `as i32` → `3851020999` (wrap) avant même d'atteindre le sema de l'assignation.
5. `assignability::is_assignable(I32, I64, VariableInit)` accepte parce que `numeric_rank(I32) <= numeric_rank(I64)`.
6. Codegen émet `i32 3851020999` puis `sext` vers `i64` → la valeur stockée est fausse.

**Fix** :

```rust
// expr/literals.rs — nouvelle signature
pub fn int_literal(
    ctx: &SemaCtx,
    value: i64,
    assign_ctx: Option<&HirType>,  // ← propagé depuis l'appelant
    span: Span,
) -> Result<HirExpr, SemanticError> {
    let ty = match assign_ctx {
        Some(t) if matches!(t, HirType::I64 | HirType::I32 | HirType::I16 | HirType::I8) => t.clone(),
        _ if value > i32::MAX as i64 || value < i32::MIN as i64 => HirType::I64,
        _ => HirType::I32,
    };
    Ok(HirExpr::new(ctx.alloc_node_id(), span, ty.clone(), HirExprKind::IntLiteral(value)))
}
```

Et côté appelants :

- `stmt/var_decl.rs` : avant de convertir `init`, calculer `target = ctx.resolve_type(&decl.var_type)` et passer `Some(&target)` via une variante `convert_expression_in_context(&target)`.
- `expr/calls.rs` : pour chaque argument `i`-ème, passer `Some(&fn_sig.params[i])`.

**Test de régression à ajouter** :

```axle
// tests/samples/compile_pass/semantics/literal_i64_no_truncation.axle
fn main() : i32 {
    let n : i64 = 600851475143;
    if n == 600851475143 { return 0; } else { return 1; }
}
```

---

### 2.2 BUG-CG-24 — `for-of range` exécute le corps une seule fois avec `x = 0`

**Fichier** : `crates/axle_codegen/src/hir_codegen/stmt.rs`, lignes 69-80.

**Contexte de déclenchement** :

```axle
for x of 0..10 {
    println(x);
}
```

**Chaîne fautive** :

1. Le sema produit `HirStmtKind::ForOf { binding, iterable: HirExprKind::RangeBinary { lo, hi }, body }`, où `iterable.ty = HirType::Range(Box<I32>)`.
2. `stmt::lower` appelle `bind_for_pattern(cg, binding, &iterable)` — cela alloue un slot pour `x` et *devrait* l'initialiser.
3. Puis `lower_degenerate_loop(cg, body)` exécute le body **une seule fois**, sans jamais incrémenter `x`.
4. `RangeBinary` est par ailleurs renvoyé comme `Unsupported` par `pending::range_binary` — donc la séquence évaluer-le-range-puis-itérer est **doublement cassée**.

**Fix** : intercepter `ForOf` dans `stmt.rs` **avant** la lowering générique et court-circuiter sur `iterable.ty = HirType::Range(_)` :

```rust
// stmt.rs (pseudo-code ; voir §9 pour API exacte de ce helper)
HirStmtKind::ForOf { binding, iterable, body } => {
    if let HirType::Range(elem_ty) = &iterable.ty {
        return loops::lower_for_of_range(cg, binding, iterable, elem_ty, body);
    }
    // ... chemin générique actuel pour iterables non-range
}
```

Et dans `loops.rs`, une fonction qui sort `lo` / `hi` depuis `HirExprKind::RangeBinary`, alloue un induction slot, et émet le diamant `header → body → update → exit` standard :

```rust
pub(super) fn lower_for_of_range(
    cg: &mut HirCodegen,
    binding: &HirPattern,
    iterable: &HirExpr,
    elem_ty: &HirType,
    body: &HirBlock,
) -> Result<(), CodegenError> {
    let (lo, hi, inclusive) = match &iterable.kind {
        HirExprKind::RangeBinary(r) => (&r.lo, &r.hi, r.inclusive),
        _ => return Err(internal_err("for-of Range iterable is not a RangeBinary")),
    };
    let ll_elem = cg.type_mapper.map(elem_ty)?;
    let induction = cg.build_entry_alloca(ll_elem, "for.i")?;   // voir §9
    let lo_val = cg.lower_expr(lo)?;
    cg.builder.build_store(induction, lo_val)?;
    let hi_val = cg.lower_expr(hi)?;
    // ... header, body avec binding lié à load(induction), update = induction + 1
}
```

**Test** :

```axle
// tests/samples/compile_pass/control_flow/for_of_range_iterates.axle
fn main() : i32 {
    let mut sum : i32 = 0;
    for x of 1..5 { sum = sum + x; }
    if sum == 10 { return 0; } else { return 1; }   // 1+2+3+4
}
```

---

### 2.3 BUG-CG-25 — `let` dans une boucle fait déborder la pile après ~60 k itérations

**Fichier** : `crates/axle_codegen/src/hir_codegen/stmt.rs`, ligne 254.

**Contexte de déclenchement** :

```axle
while true {
    let tmp : i32 = compute();   // alloca émis dans le bloc de boucle, pas en entry
}
```

**Chaîne fautive** :

1. `lower_variable_decl` appelle `cg.builder.build_alloca(...)` sans repositionner le builder sur le bloc d'entrée.
2. LLVM insère l'alloca dans le bloc courant (le corps de la boucle).
3. Chaque itération ajoute un slot de pile qui n'est **jamais réutilisé** (l'alloca n'est pas dans un bloc à valeur unique, donc pas éligible à mem2reg + promu).
4. Après ~60 000 itérations, overflow de la pile.

**Fix canonique LLVM** : positionner le builder sur le bloc d'entrée de la fonction, émettre l'alloca, restaurer la position.

```rust
// hir_codegen/mod.rs — nouvelle méthode sur HirCodegen
pub(crate) fn build_entry_alloca(
    &mut self,
    ty: BasicTypeEnum<'ctx>,
    name: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let saved = self.builder.get_insert_block()
        .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
    let entry = self.current_function()?
        .get_first_basic_block()
        .ok_or_else(|| internal_err("function has no entry block"))?;
    // Positionner avant le premier terminator, ou à la fin si entry est vide
    match entry.get_first_instruction() {
        Some(first) => self.builder.position_before(&first),
        None => self.builder.position_at_end(entry),
    }
    let alloca = self.builder.build_alloca(ty, name)?;
    self.builder.position_at_end(saved);
    Ok(alloca)
}
```

Puis remplacer **tous** les `cg.builder.build_alloca` dans les modules suivants par `cg.build_entry_alloca` :

- `stmt.rs:254` (variable_decl) — c'est le site fautif de BUG-CG-25.
- `aggregates.rs:21` (tuple_init), `aggregates.rs:41` (array_init) — mêmes risques dans une boucle.
- `mem.rs:118-121` (struct_init) — idem.
- `assignment.rs:248` (addr_of fallback) — idem.
- `match_expr.rs:26-28` (merge_alloca) — itération interne OK mais cohérence.

Exception : `functions::bind_parameters` est déjà en entry (par construction de `emit_body`), donc build_alloca direct reste correct.

**Test** :

```axle
// tests/samples/compile_pass/control_flow/let_in_loop_no_overflow.axle
fn main() : i32 {
    let mut i : i32 = 0;
    while i < 100000 {
        let tmp : i32 = i * 2;
        i = i + 1;
    }
    return 0;
}
```

À exécuter — pas seulement à compiler — pour exercer l'overflow réel.

---

### 2.4 BUG-CG-26 — `arr[i] = value` segfaulte le compilateur

**Fichier** : `crates/axle_codegen/src/hir_codegen/assignment.rs`, fonction `index_lvalue_ptr` (lignes 82-124).

**Contexte de déclenchement** :

```axle
let arr : Array<i32, 10> = ...;
arr[0] = 42;
```

**Chaîne fautive** :

`index_lvalue_ptr` utilise un `or_else` qui tente d'émettre un GEP à deux indices `[0, i]` d'abord, puis un GEP à un indice `[i]` en cas d'échec. Les deux variantes ne correspondent **pas au même type LLVM** :

- `[0, i]` → correct pour un `alloca [N x T]*` (tableau statique sur la pile).
- `[i]` → correct pour un `ptr` opaque où le type d'élément est calculé séparément.

Le second tombe de manière aléatoire sur des layouts différents. Le **path de lecture** `mem::index` (lignes 56-89), en revanche, dispatche explicitement sur `receiver.ty` via `peel_to_array` pour choisir la bonne forme de GEP — comportement correct.

**Asymétrie critique** : lecture protégée par dispatch de type, écriture par `or_else` aveugle.

**Fix** : aligner l'écriture sur la lecture. Extraire la logique partagée dans un helper :

```rust
// mem.rs — nouvelle fonction publique au sein du module
pub(super) fn compute_index_gep<'ctx>(
    cg: &mut HirCodegen<'ctx, '_>,
    receiver: &HirExpr,
    idx: &HirExpr,
    label: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let shape = peel_to_array(&receiver.ty)
        .ok_or_else(|| internal_err(msg::index_receiver_not_array(&receiver.ty)))?;
    // ... dispatch explicite sur shape.kind (Static vs Dynamic) ...
}
```

Et remplacer dans `assignment.rs:82-124` le `or_else` par un appel direct à `mem::compute_index_gep`.

**Test** :

```axle
// tests/samples/compile_pass/memory/array_index_write.axle
fn main() : i32 {
    let mut arr : Array<i32, 3> = [10, 20, 30];
    arr[1] = 99;
    if arr[1] == 99 { return 0; } else { return 1; }
}
```

---

### 2.5 BUG-CG-cross-lib-suffix — `find_axle_lib` choisit `.lib` vs `.a` selon le host, pas le target

**Fichier** : `crates/axle_codegen/src/binary/mod.rs`, lignes 325-329.

**Contexte de déclenchement** :

```bash
# Sur Linux, avec axle compilé et lié à un stdlib précompilé pour Windows
axle build main.axle --target x86_64-pc-windows-msvc
```

**Chaîne fautive** :

```rust
fn find_axle_lib(
    stem: &str,
    build_time_path: &str,
    env_var_full: &str,
) -> Result<String, CodegenError> {
    let lib_name = if cfg!(windows) {        // ← lit le HOST, pas le target
        format!("{}.lib", stem)
    } else {
        format!("lib{}.a", stem)
    };
    // ...
}
```

`cfg!(windows)` est **évalué à la compilation du compilateur Axle**, pas à l'appel de `find_axle_lib`. Un `axle.exe` compilé sur Linux fera toujours `.a`, même quand l'utilisateur demande un target Windows. `link_to_executable` passe bien `target` plus bas dans la chaîne (et `get_llvm_linker(target)` choisit `lld-link` correctement), mais **le nom de lib cherché est faux** → le file lookup échoue avant même d'atteindre le linker.

Le commentaire d'historique de la fonction `module_to_binary` (lignes 81-87) mentionne explicitement que l'audit `E9 / BUG-CG-12/13` a fixé ce type de bug pour le triple, le choix `.obj` vs `.o`, et le linker. Mais **ce site a été oublié**.

**Fix** : propager `target: &TargetSpec` à `find_axle_stdlib` / `find_axle_runtime` / `find_axle_lib` :

```rust
fn find_axle_lib(
    target: &TargetSpec,
    stem: &str,
    build_time_path: &str,
    env_var_full: &str,
) -> Result<String, CodegenError> {
    let lib_name = if target.is_windows() {
        format!("{}.lib", stem)
    } else {
        format!("lib{}.a", stem)
    };
    // ...
}

fn find_axle_stdlib(target: &TargetSpec) -> Result<String, CodegenError> {
    find_axle_lib(target, "axle_stdlib", env!("AXLE_STDLIB_PATH"), "AXLE_STDLIB")
}
```

Et dans `link_to_executable`, passer `target` aux deux appels.

**Test** : `cfg(target_os = "linux")` conditionnel qui fait `Compiler::new("x").with_target(TargetSpec::new(Platform::Windows, Arch::X86_64)).compile_hir_to_binary(...)` avec un stub de stdlib Windows en `$AXLE_STDLIB`. Vérifier que le binaire est produit (ou qu'on atteint bien le linker avec un message d'erreur Windows-spécifique, preuve que `.lib` a été trouvé).

**Sévérité** : 🔴 Critique — annule la promesse de cross-compilation.

---

### 2.6 BUG-CG-28 — `CastKind::Downcast` est un no-op silencieux sans vérification runtime

**Fichier** : `crates/axle_codegen/src/hir_codegen/casts.rs`, ligne 70.

**Contexte de déclenchement** :

```axle
class Animal { ... }
class Cat extends Animal { fn meow() : void { ... } }

fn main() : void {
    let a : Animal = Animal();
    let c : Cat = a as Cat;    // sema accepte, codegen no-op
    c.meow();                  // lecture de champ inexistant → UB
}
```

**Chaîne fautive** :

```rust
// casts.rs
CastKind::Reinterpret => match (v, target_ty) { /* ... */ },
CastKind::Upcast | CastKind::Downcast => v,   // ← no-op pour les DEUX
```

La doc de `CastKind::Downcast` (dans `axle_hir::ops.rs:86`) stipule explicitement "Class → child-class pointer (**runtime check required**)". Le codegen ignore cette exigence. Le pointeur est renvoyé inchangé ; l'appelant traite désormais un `Animal*` comme un `Cat*`, lit à des offsets inexistants dans la structure LLVM, obtient de la mémoire arbitraire.

**Contraste avec `Upcast`** : pour un upcast (`Cat → Animal`), le pointeur vers le struct `Cat` EST déjà un pointeur valide vers un `Animal` (parce que `Cat.fields` commence par la portion `Animal` par construction). No-op justifié. Mais **downcast nécessite un check actif**.

**Fix** : émettre un check RTTI en codegen. Deux options.

**Option A (minimale)** : émettre un `unsupported` au lieu d'un no-op, pour que l'utilisateur ait au moins un message :

```rust
CastKind::Upcast => v,
CastKind::Downcast => return Err(unsupported(
    "downcast (parent → child) requires runtime type check; \
     RTTI lowering is not yet implemented"
)),
```

**Option B (complète)** : ajouter une tag TypeId dans chaque objet alloué (slot 0 de la structure), émettre :

```rust
CastKind::Downcast => {
    let ptr = v.into_pointer_value();
    // Load slot 0 — the TypeId tag inserted at allocation time
    let tag_ptr = cg.builder.build_struct_gep(...)?;
    let tag = cg.builder.build_load(...)?;
    let expected = cg.context.i32_type().const_int(target_type_id as u64, false);
    let is_ok = cg.builder.build_int_compare(IntPredicate::EQ, tag, expected, "dc.ok")?;
    // If not matching, throw a ClassCastException.
    // ... émission d'un diamant (then: continue / else: throw)
}
```

L'option B est la solution correcte mais coûte un slot mémoire par objet + un check au runtime. L'option A est une étape transitoire raisonnable.

**Recommandation** : Option A maintenant, Option B planifiée comme feature produit indépendante.

**Test** : sample `downcast_valid.axle` (le cast est légitime, doit compiler + exécuter) + sample `downcast_invalid.axle` (le cast est faux, doit lever une exception en runtime en Option B, ou ne jamais compiler en Option A).

**Sévérité** : 🔴 Critique — safety hole dans le système de types Axle. Les programmes ownership-safe peuvent contenir des UB silencieux via un simple `as Child`.

---

## 3. Bugs supplémentaires découverts pendant l'audit

### 3.1 Pattern `Binding` dans `match` silencieusement non lié

**Fichier** : `crates/axle_codegen/src/hir_codegen/match_expr.rs`, ligne 72.

```rust
HirPattern::Wildcard | HirPattern::Binding(_) => Ok(true_v),
```

Le cas `Binding(name)` est fusionné avec `Wildcard` — le pattern matche (renvoie `true`), mais **le nom n'est jamais lié au local** de la portée du bras. Un bras `y => y * 2` compile, renvoie `true` pour son match-check, puis lit un `y` qui n'existe pas dans la table des locaux → deux issues possibles selon ce que fait le sema :

- Si sema pousse `y` comme `HirLocal` avec un id mais pas d'init → `load` d'un slot non initialisé → valeur indéterminée.
- Si sema ne pousse rien → `HirExprKind::Local(id)` avec id inconnu → `internal_err("local not bound")`.

Dans les deux cas, le programme est faux.

**Fix** : dans `match_expr::match_expr`, avant de lower `arm.body`, détecter `HirPattern::Binding(local_id)` et stocker la scrutinee dans `cg.locals[local_id]` :

```rust
// Dans le for (i, arm) in arms.iter().enumerate()
cg.builder.position_at_end(arm_body_bb);

// NEW — bind pattern locals before lowering the body
if let HirPattern::Binding(local_id) = &arm.pattern {
    let ll_ty = cg.type_mapper.map(&scrutinee.ty)?;
    let slot = cg.build_entry_alloca(ll_ty, "match.bind")?;
    cg.builder.build_store(slot, scrutinee_val)?;
    cg.locals.insert(local_id.0, slot);
}

let body_val = cg.lower_expr(&arm.body)?;
```

**Sévérité** : 🔴 Critique — bug silencieux, pas de diagnostic, pas de LLVM verify raté.

---

### 3.2 `cmp` n'applique pas `coerce_numeric` alors que `arith` le fait

**Fichier** : `crates/axle_codegen/src/hir_codegen/ops.rs`, fonction `cmp` lignes 152-198.

`arith` (lignes 33-36) coerce les deux opérandes vers `result_ty` avant l'opération entière ou flottante. `cmp` ne le fait pas :

```rust
let l = cg.lower_expr(lhs)?;
let r = cg.lower_expr(rhs)?;
// Use the operand type to pick int vs float comparison.
if is_float(&lhs.ty) { ... }   // ← regarde SEULEMENT lhs.ty
```

Cas fautif : `x == 1.5` avec `x: i32`. Le sema l'accepte en `MatchArm` / `Comparison` via `assignability`. Le codegen voit `lhs.ty = I32`, choisit `build_int_compare`, puis `l.into_int_value()` sur une valeur `i32` et `r.into_int_value()` sur une valeur `f64` **panique** dans inkwell (`called into_int_value() on a FloatValue`).

**Fix** : appliquer la même stratégie que `arith` :

```rust
pub(super) fn cmp<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    op: CmpOp,
    lhs: &HirExpr, rhs: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Promote to common numeric type, then dispatch — mirror arith.
    let common_ty = axle_sema::assignability::promote_numeric(&lhs.ty, &rhs.ty)
        .unwrap_or_else(|| lhs.ty.clone());
    let l = coerce_numeric(cg, cg.lower_expr(lhs)?, &common_ty)?;
    let r = coerce_numeric(cg, cg.lower_expr(rhs)?, &common_ty)?;
    // ... int vs float dispatch basé sur common_ty
}
```

Cela implique de rendre `coerce_numeric` publique dans `ops.rs` (pas seulement `super`), ou de l'extraire dans un module `numeric` partagé.

**Sévérité** : 🔴 Critique — crash du compilateur, pas silencieux mais empêche des programmes valides de compiler.

---

### 3.3 `SafeField` (`x?.y`) produit par sema mais non supporté par codegen

**Fichiers** : production `crates/axle_sema/src/hir_builder/expr/access.rs`, consommation `crates/axle_codegen/src/hir_codegen/expr.rs:101`.

```rust
HirExprKind::SafeField(_) => Err(unsupported(msg::UNSUPPORTED_SAFE_FIELD)),
```

Pipeline cassé : parser accepte `x?.y`, sema lowère en `HirExprKind::SafeField { receiver, field }`, codegen refuse. Un utilisateur voit la feature dans la grammaire mais elle échoue au `cargo run`.

**Options** :

- **Option A (court terme)** : rejeter en sema jusqu'à ce que le lowering codegen existe. Moins surprenant pour l'utilisateur.
- **Option B (fix complet)** : émettre un `phi` entre `null` et la valeur du champ. Requiert une vérification explicite du receiver contre `ptr null`.

Recommandation : **B** parce que la grammaire a déjà cette feature et que le lowering est de ~30 lignes :

```rust
// expr.rs
HirExprKind::SafeField(f) => {
    let recv = cg.lower_expr(&f.receiver)?;
    let recv_ptr = recv.into_pointer_value();
    let is_null = cg.builder.build_is_null(recv_ptr, "safe.isnull")?;
    // Diamant : si null, phi reçoit null ; sinon, load du champ et phi.
    // ... voir control::diamond pour le pattern standard.
}
```

**Sévérité** : 🟠 Élevée — fonctionnalité annoncée qui ne fonctionne pas.

---

### 3.4 `resolve_type` sur type inconnu retombe sur `Unit` au lieu de `Error`

**Fichier** : `crates/axle_sema/src/hir_builder/types.rs`, ligne 148.

`HirType::Error` est introduit et utilisé (par ex. dans `stdlib_class.rs:498` via `lower_type_ref`). Mais `resolve_type` — le chemin principal — retourne encore `HirType::Unit` quand le nom est inconnu. Conséquence : toutes les checks en aval qui ont une règle "Unit absorbs" (ex. `AssignContext::VariableInit → (Unit, _) => true` dans `assignability.rs:243`) **laissent passer silencieusement** des erreurs de type.

Un utilisateur écrit `let x : UnknownType = 42;`, reçoit un E0014 sur `UnknownType`, mais l'erreur secondaire `Type mismatch: declared Unit, initializer is I32` n'apparaît jamais parce que `Unit` absorbe `I32`.

**Fix** :

```rust
// types.rs:148
_ => {
    ctx.record_error(SemanticError::undefined_type(name, span));
    HirType::Error   // ← au lieu de HirType::Unit
}
```

`assignability::is_assignable_with_class_base` traite déjà `HirType::Error` comme absorbant (ligne 153), donc les erreurs secondaires sont supprimées correctement — mais le type est désormais **distinct de Unit**, ce qui évite les faux positifs d'absorption.

**Sévérité** : 🟡 Moyenne — dégrade la qualité des diagnostics, n'invalide pas les programmes corrects.

---

### 3.5 Factories d'erreur utilisent `{:?}` au lieu de `pretty_type`

**Fichier** : `crates/axle_sema/src/error.rs`, lignes 263, 277, 293, 365, 374, 391, 428, 444, 469, 485, 501, 513, 528, 544, 594.

Exemple ligne 428 :

```rust
pub fn arithmetic_non_numeric(
    lhs: impl fmt::Debug,
    rhs: impl fmt::Debug,
    span: Span,
) -> Self {
    Self::new(
        ErrorCode::E0001,
        format!("Arithmetic operator requires numeric operands, got {:?} and {:?}", lhs, rhs),
        span,
    )
}
```

Un utilisateur reçoit `got HeapOwned(User(TypeId(4))) and I32` au lieu de `got shared<Counter> and i32`. C'est exactement ce que BUG-SEMA-23 devait corriger via `ctx.pretty_type` — mais les factories n'ont pas accès au `SemaCtx` (qui détient la table `types`).

**Fix** : obliger les call sites à pré-formater via `ctx.pretty_type` et passer des `&str`. Certaines factories le font déjà (`assignment_type_mismatch` ligne 419 prend `&str`), d'autres non.

```rust
// error.rs — API cible
pub fn arithmetic_non_numeric(lhs: &str, rhs: &str, span: Span) -> Self {
    Self::new(ErrorCode::E0001, format!("...got {} and {}", lhs, rhs), span)
}

// Call site
return Err(SemanticError::arithmetic_non_numeric(
    &ctx.pretty_type(&lhs.ty),
    &ctx.pretty_type(&rhs.ty),
    span,
));
```

**Sévérité** : 🟡 Moyenne — ne casse rien, dégrade l'UX des diagnostics.

---

### 3.6 `Range<T>` dans `pending.rs` est `Unsupported` mais sema produit le nœud

**Fichier** : `crates/axle_codegen/src/hir_codegen/pending.rs`, lignes 30-36.

```rust
pub(super) fn range_binary(...) -> Result<...> {
    Err(unsupported(FEATURE_RANGE))
}
```

Tant que `for-of Range` n'est pas intercepté (§2.2), **toute** expression `1..10` au niveau statement ou expression fait échouer le codegen. Le fix de §2.2 résout le cas `for-of` mais pas `let r = 0..10;` (stocker un range dans un local).

**Option** : émettre un sema diagnostic "Range outside of for-of is not yet supported" jusqu'à ce que le codegen existe, pour que l'utilisateur ait un message clair au lieu de `Unsupported feature` sans span.

**Sévérité** : 🟠 Élevée.

---

### 3.7 `Target::initialize_native().expect(...)` crash non récupérable

**Fichier** : `crates/axle_codegen/src/hir_codegen/mod.rs`, lignes 163-164.

```rust
Target::initialize_native(&InitializationConfig::default())
    .expect("Failed to initialize native LLVM target");
```

En production (CI, Docker, environnements minimalistes), l'initialisation peut échouer pour des raisons bénignes (backend LLVM absent pour la cible, config de build réduite). L'`expect` tue le process.

**Fix** : remonter en `CodegenError::Internal` via `.map_err(|e| internal_err(format!("LLVM target init failed: {:?}", e)))?` dans `compile_hir_to_module_with_meta` (qui a déjà une signature `Result`).

**Sévérité** : 🟡 Moyenne — rare mais fait tomber tout le pipeline.

---

### 3.8 `eprintln!` dans `stdlib_class.rs` sans canal `SemanticError`

**Fichier** : `crates/axle_sema/src/hir_builder/stdlib_class.rs`, lignes 333-338 et 493-497.

```rust
eprintln!(
    "axle_sema: warning: stdlib method `{}` declared by class `{}` ...",
    method_name, class_name, module_path
);
```

Violation directe de `.claude/rules/core.md` §2.4 "Ne jamais avaler une erreur". Le warning disparaît dans le stderr du build, n'apparaît pas dans le LSP, et ne laisse pas de trace dans les logs CI structurés.

**Fix** : transformer en `SemanticError::new(ErrorCode::W0001 /* à créer, Warning */, ...)` et push dans `ctx.errors`. Si l'enum `ErrorCode` ne connaît pas encore la distinction error/warning, introduire un champ `level: DiagnosticLevel` (séparation level/code).

**Sévérité** : 🟡 Moyenne — dette d'outillage, pas de bug runtime.

---

### 3.9 `HirPattern::Binding` stocke un `String` au lieu d'un `LocalId`

**Fichier** : `crates/axle_hir/src/pattern.rs`, ligne 27.

```rust
pub enum HirPattern {
    Wildcard,
    Binding(String),  // ← nom seulement, pas d'id
    // ...
}
```

La doc du variant l'énonce sans filtre : _"Name lookup still happens at the arm-body walk today; capturing it here lets the codegen introduce the binding in a future pass."_ C'est un aveu d'incomplétude **inscrit dans le code** — directement lié à BUG-CG-27 (§3.1).

**Fix** : migration de shape — passer le `LocalId` au lieu du nom :

```rust
pub enum HirPattern {
    Wildcard,
    Binding(LocalId),   // ← id alloué par sema dans la table locals de la fn englobante
    IntLiteral(i64),
    // ...
}
```

Sema alloue le `LocalId` au moment où il convertit le pattern AST en `HirPattern`. Le nom textuel, si on en a besoin pour les diagnostics, reste accessible via `function.locals[local.0]`.

Cette migration **débloque le fix §3.1** : `match_expr::match_expr` peut faire `cg.locals.insert(local_id.0, slot)` sans chercher à résoudre le nom.

**Sévérité** : 🟠 Élevée — prérequis architectural pour le fix de BUG-CG-27.

---

### 3.10 Positions LSP envoyées en octets UTF-8 au lieu d'unités UTF-16

**Fichier** : `crates/axle_common/src/source.rs`, lignes 157-165.

Commentaire ligne 160 : _"UTF-16 indexing is what the protocol technically mandates; we surface UTF-8 byte offsets and let the server adapter do the UTF-8/UTF-16 dance if it cares."_

Le LSP spec (version 3.17) impose que les positions `character` soient exprimées en **UTF-16 code units**, sauf si le client annonce `PositionEncodingKind.UTF8` dans ses capabilities (qui est une extension optionnelle, non supportée par VS Code par défaut). Un code Axle contenant un caractère accentué (`é` = 2 bytes UTF-8 mais 1 code unit UTF-16) produira des positions décalées dans VS Code : le curseur de diagnostic sera une colonne trop à droite pour chaque caractère multi-byte sur la ligne.

**Fix** : dans `SourceMap::locate`, convertir le column byte offset en UTF-16 code units :

```rust
pub fn locate(&self, source: SourceId, byte_offset: u32) -> Option<Location> {
    let file = self.file(source)?;
    let line_idx = file.line_starts.partition_point(|&s| s <= byte_offset).saturating_sub(1);
    let line_start = *file.line_starts.get(line_idx)?;

    // Count UTF-16 code units from line_start to byte_offset.
    let line_bytes = &file.text.as_bytes()[line_start as usize..byte_offset as usize];
    let line_str = std::str::from_utf8(line_bytes).ok()?;
    let column_utf16: u32 = line_str.chars().map(|c| c.len_utf16() as u32).sum();

    Some(Location {
        path: file.path.clone(),
        line: line_idx as u32 + 1,
        column: column_utf16 + 1,
    })
}
```

Alternative : préserver `locate` en UTF-8 byte offset (utile pour d'autres usages) et ajouter `locate_utf16` dédié pour `span_to_lsp_range`.

**Sévérité** : 🟠 Élevée — silent UI bug affectant tous les utilisateurs LSP avec texte non-ASCII.

---

### 3.11 `program.rs::method_fn_id` alloue dans une boucle

**Fichier** : `crates/axle_hir/src/program.rs`, lignes 293-303.

```rust
methods.iter().copied().find(|&fid| {
    self.functions
        .get(fid.0 as usize)
        .map(|f| f.name.ends_with(&format!(".{}", method_name)))   // alloc par itération
        .unwrap_or(false)
})
```

Deux problèmes cumulés :
1. Un `format!(".{}", method_name)` alloue une `String` pour chaque méthode examinée (jusqu'à M allocations par appel à `method_fn_id`).
2. La convention `"."` est hardcodée alors que `axle_hir::naming::LLVM_SEP` existe.

**Fix** :

```rust
pub fn method_fn_id(&self, class_id: TypeId, method_name: &str) -> Option<FunctionId> {
    let HirTypeDef::Class { methods, .. } = &self.types.get(class_id.0 as usize)?.1 else {
        return None;
    };
    let expected_suffix_len = 1 + method_name.len();    // sep + method
    methods.iter().copied().find(|&fid| {
        let Some(f) = self.functions.get(fid.0 as usize) else { return false };
        let n = f.name.len();
        if n < expected_suffix_len { return false; }
        // Check: name ends with ".{method_name}"
        f.name.as_bytes()[n - expected_suffix_len] == b'.'
            && &f.name[n - method_name.len()..] == method_name
    })
}
```

Zéro allocation, même complexité.

**Sévérité** : 🟡 Moyenne — hotpath potentiel, pas de bug de correction.

---

### 3.12 `HirProgram::intern_string` en O(n) par lookup

**Fichier** : `crates/axle_hir/src/program.rs`, lignes 208-215.

```rust
pub fn intern_string(&mut self, s: String) -> StringId {
    if let Some(i) = self.strings.iter().position(|x| x == &s) {     // O(n)
        return StringId::new(i as u32);
    }
    let id = StringId::new(self.strings.len() as u32);
    self.strings.push(s);
    id
}
```

Pour un programme de 10 000 string literals, chaque nouveau literal fait une comparaison linéaire sur la table existante — O(n²) total sur la session d'analyse.

**Fix** : maintenir `HashMap<String, StringId>` en parallèle de `Vec<String>` :

```rust
#[derive(Debug, Clone, Default)]
pub struct HirProgram {
    // ...
    pub strings: Vec<String>,
    /// Inverse index pour l'interning en O(1). Maintenu en lockstep
    /// avec `strings` — toute modification directe de `strings`
    /// invalide cette table.
    string_index: HashMap<String, StringId>,
}

impl HirProgram {
    pub fn intern_string(&mut self, s: String) -> StringId {
        if let Some(&id) = self.string_index.get(&s) {
            return id;
        }
        let id = StringId::new(self.strings.len() as u32);
        self.string_index.insert(s.clone(), id);
        self.strings.push(s);
        id
    }
}
```

Inconvénient : `String` clone à l'insertion. Acceptable parce que les string literals sont typiquement courts. Si le coût devient gênant, utiliser `Rc<str>` ou un `typed_arena`.

**Sévérité** : 🟡 Moyenne — scalabilité, pas de bug runtime.

---

### 3.13 `StdlibMetadata::lookup_*` scans O(M × F) par import utilisateur

**Fichier** : `crates/axle_hir/src/stdlib_metadata.rs`, lignes 132-162.

```rust
pub fn lookup_function(&self, module: &str, name: &str) -> Option<&HirFunctionExport> {
    let m = self.modules.iter().find(|m| m.path == module)?;        // O(M)
    m.hir.functions.iter().find(|f| f.name == name)                 // O(F)
}
```

Appelé depuis `stdlib_class::synthesize_free_function` et `register_methods` — donc **pour chaque `import { X }` dans chaque fichier utilisateur**. Avec 20 modules stdlib × 100 fonctions par module × 50 imports dans un projet moyen : 100 000 comparaisons de string.

Idem pour `lookup_type`, `lookup_class`, `find_class_any_module`.

**Fix** : indexer à la désérialisation. Un `HashMap<String, usize>` module_path → index, et un `HashMap<(usize, String), usize>` (module_idx, fn_name) → fn_idx. Reconstruits à chaque `Deserialize`, pas sérialisés sur disque pour éviter de figer le format.

Comme l'API publique est `&self`, on peut utiliser `OnceCell` pour lazy-init :

```rust
pub struct StdlibMetadata {
    pub schema_version: u32,
    pub modules: Vec<StdlibModule>,
    pub prelude: PreludeSpec,
    pub internal_functions: HashMap<InternalRole, QualifiedName>,
    #[serde(skip)]
    #[serde(default)]
    lookup_cache: OnceCell<LookupCache>,
}

struct LookupCache {
    modules_by_path: HashMap<String, usize>,
    functions_by_qn: HashMap<(usize, String), usize>,  // (mod_idx, fn_name)
    types_by_qn: HashMap<(usize, String), usize>,
    classes_by_qn: HashMap<(usize, String), usize>,
}
```

Ou plus simple : pas de cache, mais trier les `Vec` par nom à la désérialisation et utiliser `binary_search_by` pour O(log n).

**Sévérité** : 🟡 Moyenne — hotpath confirmé pour tout projet avec beaucoup d'imports.

---

### 3.14 Legacy modules sans call site actif : `CallGraph`, `FieldResolution`, `OwnershipMap`

**Fichiers** : `crates/axle_hir/src/call_graph.rs`, `field_resolution.rs`, `ownership_map.rs`.

Les trois modules sont déclarés legacy dans `axle_hir/src/lib.rs:57-59` (commentaire : _"Legacy contract modules (to be absorbed later)"_). `grep -rn "CallGraph\|FieldResolution\|OwnershipMap"` sur `axle_sema` + `axle_codegen` (hors tests) **retourne zéro call site**.

Les trois structures sont publiées, testées, re-exportées dans `lib.rs:98-101`, mais personne ne les consomme. Elles portent ~300 lignes de code + tests, polluent l'espace de noms public, font surface dans la doc. Un nouveau contributeur peut passer du temps à essayer de comprendre comment elles s'intègrent — en vain.

**Fix** : retirer les 3 modules, leurs re-exports dans `lib.rs`, et les tests associés. Si un jour `axle_sema` veut un vrai call graph, il émet un `HirVisit`-based walker qui construit sa propre table au moment voulu.

Si pour une raison non évidente (compat avec un fork externe ?) les types doivent survivre, au minimum :
- Marquer `#[deprecated]` avec un message qui explique le nouveau chemin.
- Retirer des re-exports publics pour cesser l'encouragement.
- Documenter dans `lib.rs` qu'aucune nouvelle pass ne doit les produire.

**Sévérité** : 🟡 Moyenne — dette lisibilité, pas de bug.

---

### 3.15 `NodeId` vs `HirIds` : convention d'encapsulation inverse

**Fichier** : `crates/axle_common/src/node_id.rs` vs `crates/axle_hir/src/ids.rs`.

```rust
// axle_common/src/node_id.rs
pub struct NodeId(u32);           // champ privé, getter .raw()

// axle_hir/src/ids.rs (TOUS les newtypes)
pub struct TypeId(pub u32);       // champ public
pub struct FunctionId(pub u32);
// etc.
```

Les call sites de `NodeId` utilisent `.raw()` ou `NodeId::new(n)`. Ceux de `TypeId` et al. utilisent `.0` directement. Deux styles coexistent dans le même projet.

Ni l'un ni l'autre n'est mauvais en soi, mais le **choix divergent** bloque :
- Une future évolution des HirIds vers `NonZeroU32` pour optimiser `Option<TypeId>` (actuellement 8 bytes → 4 bytes possibles si `0` est sentinelle).
- Une éventuelle validation au constructeur (ex. interdire les ids au-dessus d'un seuil).

**Fix** : uniformiser. Recommandation — adopter le pattern `NodeId` (champ privé + `new`/`raw()`) pour tous les HirIds, remplacer tous les `.0` par `.raw()`. C'est un refactor mécanique de ~200 sites, trivial à faire via `sed`/`rg --replace`.

Si le volume fait peur, l'inverse est aussi possible : rendre `NodeId` champ public `pub u32` pour coller au style HIR. Moins flexible pour le futur mais plus local.

**Sévérité** : 🟡 Moyenne — cohérence, pas de bug.

---

### 3.16 `compiler.rs` — pas d'injection de `StdlibMetadata` custom + 6× répétition d'idiome d'erreur

**Fichier** : `crates/axle_codegen/src/compiler.rs`.

**Problème 1** : les 4 entry points (`compile_hir_to_ir_str`, `compile_hir_to_binary`, `compile_hir_to_bitcode`, `link_with_stdlib`) appellent tous `compile_hir_to_module(hir, &context, &self.module_name)` — c'est-à-dire la variante **sans** metadata. Donc toutes les compilations via `Compiler` utilisent `StdlibMetadata::with_defaults()` figé.

L'API expose `compile_hir_to_module_with_meta` mais aucune méthode publique de `Compiler` ne permet de le piquer. Un utilisateur qui veut overrider `InternalRole::StringConcat` (par ex. pour une stdlib fork) ne peut pas le faire proprement — il doit court-circuiter `Compiler` entier.

**Fix** : ajouter `Compiler::with_stdlib(meta: StdlibMetadata) -> Self`, stocker dans un champ optionnel, consommer dans chaque entry point :

```rust
pub struct Compiler {
    module_name: String,
    target: Option<TargetSpec>,
    stdlib_meta: Option<StdlibMetadata>,
}

impl Compiler {
    pub fn with_stdlib(mut self, meta: StdlibMetadata) -> Self {
        self.stdlib_meta = Some(meta);
        self
    }

    fn compile_module<'ctx>(&self, ctx: &'ctx Context, hir: &HirProgram) -> Result<Module<'ctx>, Vec<CodegenError>> {
        let default;
        let meta = match &self.stdlib_meta {
            Some(m) => m,
            None => { default = StdlibMetadata::with_defaults(); &default }
        };
        crate::hir_codegen::compile_hir_to_module_with_meta(hir, ctx, &self.module_name, meta)
    }
    // ... tous les entry points appellent self.compile_module(...)
}
```

**Problème 2** : répétition 6× du pattern :

```rust
.map_err(|e| vec![CodegenError::LlvmError { message: format!("failed to ...: {}", e) }])
```

**Fix** : helper `fn codegen_err_vec(msg: impl Into<String>) -> Vec<CodegenError>` dans `error.rs`, puis :

```rust
.map_err(|e| codegen_err_vec(format!("failed to create {}: {}", parent.display(), e)))?;
```

**Sévérité** : 🟡 Moyenne — ergonomie API + dette DRY.

---

### 3.17 `span_index::smallest_enclosing` annoncé O(log n) mais implémenté O(n)

**Fichier** : `crates/axle_sema/src/span_index.rs`, lignes 62-83.

Doc (ligne 61) : _"Return the innermost HIR node whose span contains the `(source, byte_offset)` cursor position. O(log n) in the number of indexed nodes."_

Code (lignes 68-81) : boucle `for (&(src, start), bucket) in self.entries.range(..=(source, offset))` qui itère sur **tous les nodes** dont `start <= offset`. Pour un cursor en fin de fichier avec 10k expressions indexées, on scanne les 10k.

La complexité réelle est O(n) dans le pire cas, O(nb_nodes_enclosing) en moyenne — mais pas O(log n) comme annoncé.

**Fix** : soit corriger la doc pour refléter l'implémentation, soit changer l'implémentation pour respecter la doc. Pour un LSP qui répond à chaque keystroke, O(n) peut devenir perceptible sur de gros fichiers (~100ms+ sur 50k nodes).

**Vraie structure O(log n + k) = interval tree.** Mais complexe à implémenter. Compromis réaliste :
- Trier `entries` par `start` DESC (déjà le cas avec `BTreeMap`).
- Itérer `.rev()` depuis le cursor, sortir dès qu'on trouve le premier match (celui avec le `start` le plus proche du cursor ET `end > offset`).
- Dans la pratique c'est en O(nb_nodes_après_cursor + 1) qui est souvent petit.

```rust
for (&(src, start), bucket) in self.entries.range(..=(source, offset)).rev() {
    if src != source { continue; }
    for entry in bucket {
        if entry.end > offset && start <= offset {
            return Some(entry.node);  // retourne dès le premier hit
        }
    }
}
```

**Sévérité** : 🟡 Moyenne — doc trompeuse + hotpath LSP.

---

### 3.18 `target.rs` — `eprintln!` warning pour architecture non reconnue

**Fichier** : `crates/axle_codegen/src/target.rs`, lignes 59-62.

```rust
let arch = if cfg!(target_arch = "x86_64") {
    Arch::X86_64
} else if cfg!(target_arch = "aarch64") {
    Arch::Aarch64
} else {
    eprintln!(
        "warning: host architecture not recognized, defaulting to x86_64. \
         Consider adding support for this platform."
    );
    Arch::X86_64
};
```

Même pathologie que §3.8 : warning silencieux sans canal diag structuré, disparaît dans le stderr du build. Un utilisateur sur RISC-V ou PowerPC reçoit un binaire pour x86_64 sans s'en rendre compte.

**Fix** : retourner `Result<TargetSpec, TargetError>` au lieu de `Self` silencieux. Ou au minimum, `#[must_use]` + un flag `is_fallback: bool` sur le `TargetSpec` que l'appelant peut inspecter.

**Sévérité** : 🟡 Moyenne — dette UX.

---

## 4. Strings hardcodées et conventions à centraliser

Emplacements classés par gravité d'architecture (fragilité des invariants) et non par quantité.

### 4.1 Convention factory stdlib `<lowerFirst(name)>New`

**Fichier** : `crates/axle_sema/src/hir_builder/stdlib_class.rs`, ligne 241.

```rust
let factory_name = lower_first(class_name) + "New";
```

Cette convention — factory camelCase qui termine par `New` — est l'**ABI entre le build script stdlib** et la **synthèse de ctor sema**. Elle est hardcodée dans sema seulement. Si `axle_stdlib/build.rs` change le suffixe, sema continue de chercher `...New` et échoue en silence (parce que `lookup_function` retourne `None` et `register_synthetic_ctor` continue avec zéro arguments).

**Centralisation cible** : `axle_common::abi::stdlib_naming`.

```rust
// crates/axle_common/src/abi.rs — nouveau module
pub mod stdlib_naming {
    /// Suffixe ajouté au nom de classe (premier char en minuscule) pour
    /// construire le nom de la factory exposée par la stdlib compilée.
    /// Ex: `AtomicInteger` → factory `atomicIntegerNew`.
    pub const FACTORY_SUFFIX: &str = "New";

    /// Nom du ctor stdlib utilisé comme clé dans `method_tables`.
    /// Doit rester distinct de `naming::CTOR_NAME` ("__ctor") parce que
    /// les stdlib handle classes n'ont pas de `__ctor` mangled — seulement
    /// un `_new` natif.
    pub const CTOR_METHOD_KEY: &str = "new";

    /// Suffixe ajouté au nom de méthode pour obtenir le ctor mangled
    /// côté FFI natif. Ex: `__axle_stdlib_io_File_new`.
    pub const CTOR_METHOD_SUFFIX: &str = "_new";

    pub fn factory_name_for(class_name: &str) -> String {
        let mut chars = class_name.chars();
        let first = chars.next().unwrap_or_default();
        format!("{}{}{}", first.to_lowercase().next().unwrap_or(first),
                chars.as_str(), FACTORY_SUFFIX)
    }
}
```

### 4.2 Recherche ctor stdlib par suffixe `_new`

**Fichier** : `crates/axle_codegen/src/hir_codegen/allocation.rs`, lignes 116-126.

```rust
let new_fid = methods
    .iter()
    .copied()
    .find(|&fid| {
        cg.hir.functions.get(fid.0 as usize)
            .map(|f| f.name.ends_with("_new"))
            .unwrap_or(false)
    })
    ...
```

Double problème :
1. Convention `_new` hardcodée (à utiliser via `stdlib_naming::CTOR_METHOD_SUFFIX`).
2. **Recherche linéaire** au lieu d'une indexation par clé. Avec 50 méthodes sur une classe stdlib, c'est O(50) par `new Foo()`.

**Fix** : indexer le ctor dans `ctx.naming.method_tables[class_id]` avec la clé `stdlib_naming::CTOR_METHOD_KEY` (ce qui est d'ailleurs déjà fait à la ligne 294 de `stdlib_class.rs` — il suffit d'utiliser cette entrée depuis codegen).

### 4.3 Séparateur `Class.method` pour métadonnées stdlib

**Fichier** : `crates/axle_sema/src/hir_builder/stdlib_class.rs`, ligne 323.

```rust
let qualified = format!("{}.{}", class_name, method_name);
```

`axle_hir::naming::llvm_name(class, member)` fait déjà exactement ça via `LLVM_SEP = "."`. **Dupliqué**.

**Fix** : `let qualified = axle_hir::naming::llvm_name(class_name, method_name);`.

### 4.4 Prefix `__axle_spawn_thunk_` dans `labels.rs`

**Fichier** : `crates/axle_codegen/src/labels.rs`, ligne 230.

```rust
pub fn ll_spawn_thunk(i: u32) -> String {
    format!("__axle_spawn_thunk_{}", i)
}
```

C'est un **symbole ABI** (le thunk est une vraie fonction LLVM avec linkage `Internal`), pas un label. Son nom contient le préfixe `__axle_` réservé à la runtime ABI. `labels.rs` contient par ailleurs des vrais labels (`if.then`, `while.body`) qui n'apparaissent que dans les blocs basiques, pas comme symboles de lien.

**Fix** : déplacer vers `axle_common::abi::symbol` :

```rust
// axle_common/src/abi.rs, mod symbol
pub const SPAWN_THUNK_PREFIX: &str = "__axle_spawn_thunk_";
pub fn spawn_thunk_name(idx: u32) -> String {
    format!("{}{}", SPAWN_THUNK_PREFIX, idx)
}
```

### 4.5 Collision `LL_PRINT = "print"` vs `fn_name::PRINT = "print"`

**Fichier** : `crates/axle_codegen/src/labels.rs`, ligne 204.

```rust
pub const LL_PRINT: &str = "print";
```

Texte identique à `axle_common::abi::fn_name::PRINT`. Deux constantes différentes portent la même valeur mais ont des domaines disjoints (une pour le label LLVM du `build_call`, l'autre pour le nom du builtin côté HIR). Un renommage unilatéral (ex. `fn_name::PRINT = "io_print"`) passerait inaperçu — le label garderait l'ancien texte.

**Fix** : renommer le label vers `LL_PRINT_CALL` ou utiliser directement `fn_name::PRINT` comme label pour éliminer la constante dupliquée.

### 4.6 Format printf `"%d"` / `"%ld"` / `"%f"` / `"%c"` / `"%s"` hardcodés

**Fichier** : `crates/axle_codegen/src/hir_codegen/builtins.rs`, lignes 127-166.

```rust
let (fmt, sym, call_val): (&str, &str, BasicValueEnum) = match ty {
    HirType::I8 | HirType::I16 | HirType::I32 | HirType::Bool => { ...; ("%d", fn_name::PRINTF_D, v) }
    HirType::I64 => ("%ld", fn_name::PRINTF_LD, value),
    HirType::F32 => { ...; ("%f", fn_name::PRINTF_F, v) }
    HirType::F64 => ("%f", fn_name::PRINTF_F, value),
    HirType::Char => ("%c", fn_name::PRINTF_D, value),
    HirType::String => ("%s", fn_name::PRINTF_S, value),
    ...
};
```

`fn_name::PRINTF_*` sont centralisés en `axle_common::abi::fn_name`. Mais leur **format string associée** est éparpillée. L'invariant "chaque PRINTF_X attend sa fmt string spécifique" n'est pas exprimé — changer `PRINTF_D` pour accepter `%zd` au lieu de `%d` (par ex. pour `size_t`) nécessite de grep le fichier.

**Fix** : introduire un mapping unifié.

```rust
// crates/axle_common/src/abi.rs — extension au mod fn_name
pub struct PrintfSpec { pub fmt: &'static str, pub symbol: &'static str }

pub const PRINTF_D_SPEC: PrintfSpec = PrintfSpec { fmt: "%d", symbol: PRINTF_D };
pub const PRINTF_LD_SPEC: PrintfSpec = PrintfSpec { fmt: "%ld", symbol: PRINTF_LD };
pub const PRINTF_F_SPEC: PrintfSpec = PrintfSpec { fmt: "%f", symbol: PRINTF_F };
pub const PRINTF_S_SPEC: PrintfSpec = PrintfSpec { fmt: "%s", symbol: PRINTF_S };
pub const PRINTF_CHAR_SPEC: PrintfSpec = PrintfSpec { fmt: "%c", symbol: PRINTF_D };
```

Et côté codegen :

```rust
// builtins.rs
fn printf_spec_for(ty: &HirType) -> Option<&'static PrintfSpec> {
    use HirType::*;
    Some(match ty {
        I8 | I16 | I32 | Bool => &PRINTF_D_SPEC,
        I64 => &PRINTF_LD_SPEC,
        F32 | F64 => &PRINTF_F_SPEC,
        Char => &PRINTF_CHAR_SPEC,
        String => &PRINTF_S_SPEC,
        HeapOwned(_) | HeapShared(_) | Borrow(_) | Nullable(_) => &PRINTF_LD_SPEC,
        _ => return None,
    })
}
```

### 4.7 Duplication conventions dans sema

**Fichier** : `crates/axle_sema/src/hir_builder/expr/calls.rs`, lignes 94-99.

```rust
let name = match builtin {
    "print" => fn_name::PRINT,
    "println" => fn_name::PRINTLN,
    ...
};
```

Les noms sont dédoublonnés : `"print"` littéral et `fn_name::PRINT`. `axle_hir::builtins::name_for(BuiltinId)` existe déjà et renvoie le nom canonique — c'est ce que `classify()` utilise dans `codegen/builtins.rs:45`. Sema devrait faire pareil.

**Fix** : remplacer le match sur `&str` par un match sur `BuiltinId` résolu une seule fois, ou utiliser `axle_hir::builtins::id_for(name)`.

---

## 5. Incohérences architecturales

### 5.1 4 tables mirror dans `HirCodegen` redondantes avec `hir.types`

**Fichier** : `crates/axle_codegen/src/hir_codegen/mod.rs`, lignes 95-117.

`HirCodegen` carrie 4 champs dérivés de `HirProgram` :
- `constructors: HashMap<u32, usize>` — TypeId.0 → position du ctor dans `hir.functions`.
- `class_bases: HashMap<u32, Option<u32>>` — TypeId.0 → TypeId.0 de la classe parent.
- `current_class: Option<u32>` — classe englobante du corps en cours.
- `class_by_name: HashMap<String, u32>` — nom → TypeId.0.

Trois d'entre elles (`constructors`, `class_bases`, `class_by_name`) sont des **index dérivés** construits par un scan de `hir.types` à l'entrée de `compile()`. Elles sont immutables pendant la lowering. Audit V4 `R-08` a déjà retiré `method_tables` en explicitant que « callers now resolve methods via `cg.hir.types[class].methods[method]` directly ». Le même raisonnement s'applique aux trois autres.

**Cible** : factoriser dans une méthode `HirProgram::indices() -> TypeIndices` :

```rust
// axle_hir/src/indices.rs — nouveau module
pub struct TypeIndices<'hir> {
    pub constructors: HashMap<TypeId, FunctionId>,
    pub class_bases: HashMap<TypeId, Option<TypeId>>,
    pub class_by_name: HashMap<&'hir str, TypeId>,
}

impl HirProgram {
    pub fn compute_indices(&self) -> TypeIndices<'_> { ... }
}
```

Calculé une fois à l'entrée de `compile()`, stocké dans `HirCodegen` comme `indices: TypeIndices<'hir>`. La structure devient la source unique de vérité, et la sémantique d'invalidation (« les indices deviennent stales si on ajoute un type au HIR en cours de lowering ») est portée par le type lui-même.

### 5.2 Double API dans `SemanticError::*` — `&str` vs `impl fmt::Debug`

Voir §3.5. Les factories se divisent en deux populations :

- `&str` pré-formaté : `assignment_type_mismatch` (ligne 419), `bitwise_non_integer` (ligne 407), `array_index_not_integer` (ligne 460), `deref_non_pointer` (ligne 561), `refcount_non_shared` (ligne 570), `unary_invalid_operand` (ligne 582), `invalid_cast` (ligne 310), `throw_not_throwable` (ligne 346).
- `impl fmt::Debug` : toutes les autres (§3.5).

L'asymétrie laisse à la discrétion du call site d'appeler ou non `ctx.pretty_type` en amont. Résultat : qualité de diagnostic variable selon qui a écrit le site.

**Cible** : convention « toutes les factories prennent `&str` pré-formaté ». Pré-formatage obligatoire côté call site, d'où une économie : la factory n'a plus besoin d'être générique.

### 5.3 Asymétrie lecture/écriture lvalue de tableau

Voir §2.4. `mem::index` (lecture) dispatche proprement via `peel_to_array`, `assignment::index_lvalue_ptr` (écriture) tente deux GEP via `or_else`. Même opération conceptuelle, deux implémentations divergentes.

### 5.4 `HirType::Error` partiellement câblé

Introduit dans l'enum, absorbé correctement par `assignability::is_assignable_with_class_base` (ligne 153), et produit par `stdlib_class::lower_type_ref` (ligne 498). Mais **pas** produit par `types::resolve_type` qui est le chemin *principal* pour les types source (§3.4). Plus embarrassant, le codegen le rejette via `msg::HIR_TYPE_ERROR_REACHED_CODEGEN` — ce qui est correct, mais suppose que sema le détecte et bail out, or sema ne bail out que sur `has_errors()`, pas sur `contains_error_type()`. Si un `HirType::Error` se glisse dans une signature de fonction, le codegen crashe au lieu de remonter une erreur sema propre.

**Cible** : faire de `resolve_type` le seul site qui produit `HirType::Error`, et systématiser le test `ctx.has_errors() → return Err(...)` avant de remettre la main à codegen.

### 5.5 `class_def` re-lookup ce que `RegisterVisitor` vient de pousser

**Fichier** : `crates/axle_sema/src/hir_builder/type_def.rs`, lignes 90-146.

`RegisterVisitor` (`passes.rs`) pousse un `(qualified_key, fn_id)` dans `functions_by_name` pour chaque méthode / ctor / dtor. Puis `class_def` itère sur `decl.members`, refabrique la clé qualifiée, et relooke le même `fn_id`.

C'est **deux passes O(M)** là où une pourrait suffire : `RegisterVisitor` pourrait pousser dans une structure `pending_class_methods: HashMap<ClassId, Vec<MemberEntry>>` consommée directement par `class_def`.

### 5.6 `method_tables` retiré pour codegen mais survit en sema

Audit `R-08` a retiré `method_tables` du codegen au profit d'un accès direct `cg.hir.types[class].methods[method]`. Mais **sema** continue de maintenir `ctx.naming.method_tables: HashMap<TypeId, HashMap<String, MethodEntry>>` (vu dans `stdlib_class.rs:290-295`). Deux raisons :

- Le lookup par nom (`"new"`, `"get"`, etc.) reste nécessaire tant que le parser produit des appels `obj.method(...)` par nom textuel.
- Le codegen, lui, travaille sur des `HirCallTarget::Method { class, method: MethodId }` résolus — donc il n'a besoin que de l'index numérique.

Cette dualité est légitime et documentée — donc à conserver, mais **bien noter dans `axle_hir::naming`** pour qu'un futur contributeur ne tente pas de la retirer également.

### 5.7 `escape.rs` `stdlib_handle_classes.clone()` par fonction

**Fichier** : `crates/axle_sema/src/hir_builder/escape.rs`, lignes 42-49.

```rust
for f in &program.functions {
    let mut promoter = StackPromoter {
        stdlib_handle_classes: ctx.naming.stdlib_handle_classes.clone(),
        ...
    };
    // ...
}
```

Le `HashSet<TypeId>` est cloné à chaque fonction. Petit, mais gaspilleur et trompeur — ça suggère une mutation, alors que `StackPromoter` ne fait que des lookups.

**Fix** : passer `&HashSet<TypeId>` en référence. Zéro allocation, lifetimes compatibles avec la boucle.

---

## 6. Complexité algorithmique non tenable

Toutes O(N) ou O(N×M) avec N = nombre de fonctions / types du programme, appelées fréquemment en hot path.

| Site | Complexité | Impact réaliste | Fix |
|---|---|---|---|
| `hir_codegen/mod.rs:448` — `hir.functions.iter().position(|f| f.name == ctor_name)` | O(N) par classe | 100 classes × 1000 fonctions = 10⁵ strcmp | `HashMap<String, usize>` populé une fois |
| `hir_codegen/mod.rs:353-367` — `resolve_method` → `hir.types.iter().find(|(id,_)| *id == class)` | O(T) par appel de méthode | 100 classes × méthodes appelées = scan répété | Précalculer `HashMap<TypeId, &HirTypeDef>` dans `TypeIndices` |
| `allocation.rs:116-126` — `methods.iter().copied().find(...ends_with("_new"))` | O(M) par `new Foo()` | Chaque allocation parcourt la liste des méthodes | Lookup dans `method_tables` via clé constante |
| `stdlib_handle_new:107-109` — `cg.hir.types.get(ty.0 as usize)` | O(1) mais dépend de l'ordre d'insertion | Correct aujourd'hui parce que `types` est indexé par position, mais fragile si insertion future non séquentielle | Idem — `TypeIndices::by_id[ty]` |
| `scope.rs:107-129` — `type_of_local` / `type_of_param` scan LIFO des frames | O(F × S) par lookup | F = profondeur de scopes, S = variables par frame. Appelé depuis chaque `lvalue_type` | Table inversée `HashMap<LocalId, HirType>` maintenue en parallèle |
| `sema/hir_builder/type_def.rs:90-146` — `class_def` → `functions_by_name.get(qualified)` par membre | O(1) par membre mais après O(M) push par `RegisterVisitor` | Deux passes là où une suffirait | Voir §5.5 |
| `axle_hir/program.rs:293-303` — `method_fn_id` → `format!(".{}", name)` + `ends_with` | O(M) par appel + 1 alloc par itération | Chaque lookup méthode alloue M strings | Comparer via slices sans allocation (§3.11) |
| `axle_hir/program.rs:208-215` — `intern_string` → `strings.iter().position` | O(n) par literal | Programme 10k literals → 10⁸ comparaisons totales | `HashMap<String, StringId>` parallèle (§3.12) |
| `axle_hir/stdlib_metadata.rs:132-146` — `lookup_function/type/class` | O(M × F) par import | 20 modules × 100 fns × 50 imports = 10⁵ comparaisons | Cache `HashMap<(usize, String), usize>` lazy-init (§3.13) |
| `axle_hir/builtins.rs:16-18` — `id_for` → `BUILTIN_NAMES.iter().position` | O(b) avec b=5 | Négligeable aujourd'hui, dégradable si b croît | `HashMap` si b > 20 |
| `axle_sema/span_index.rs:62-83` — `smallest_enclosing` annoncé O(log n) mais O(n) effectif | O(n) par requête LSP | Sur 50k nodes, ~100ms par keystroke | Itération `.rev()` + break au premier hit (§3.17) |

Aucun n'est **individuellement** catastrophique, mais la combinaison fait du compilateur un emploi sub-linéaire du temps CPU même sur un programme de taille moyenne (~10k fonctions). Les fixer ensemble dans une passe d'indexation dédiée (`compute_indices` côté codegen + lazy cache dans `stdlib_metadata` + rev-indices dans `scope`) les résout tous en une seule intervention.

---

## 7. Refonte architecturale cible

Je décris la **structure visée** avec schémas ASCII, puis le **delta** par rapport à l'existant.

### 7.1 Pipeline global

```
                              ┌─────────────────┐
  source .axle files    ───►  │  axle_lexer     │  tokens
                              └─────────────────┘
                                      │
                                      ▼
                              ┌─────────────────┐
                              │  axle_parser    │  CST + AST
                              └─────────────────┘
                                      │
                                      ▼
                         ┌─────────────────────────┐
                         │  axle_sema::hir_builder │
                         │                         │
                         │  Phase 0 : imports      │  stdlib_class::synthesize
                         │  Phase 1 : RegisterPass │  passes::RegisterVisitor
                         │  Phase 2 : resolve      │  types::resolve_type
                         │  Phase 3 : convert      │  expr::* + stmt::*
                         │  Phase 4 : type_check   │  type_check::ReturnTypeChecker
                         │  Phase 5 : ownership    │  ownership_check
                         │  Phase 6 : exceptions   │  exception_check
                         │  Phase 7 : flow         │  flow::{Bool,BreakContinue}Checker
                         │  Phase 8 : escape       │  escape::StackPromoter
                         └─────────────────────────┘
                                      │
                                      │  HirProgram
                                      │  + SemaCtx.errors
                                      ▼
                         ┌─────────────────────────┐
                         │  axle_codegen           │
                         │                         │
                         │  Pass 0 : decl_types    │  LLVM struct decls
                         │  Pass 1 : declare fns   │  LLVM function signatures
                         │  Pass 2 : compute idx   │  TypeIndices::compute(hir)   ← NOUVEAU
                         │  Pass 3 : emit bodies   │  functions::emit_body
                         └─────────────────────────┘
                                      │
                                      ▼
                                 LLVM Module
                                      │
                                      ▼
                              ┌─────────────────┐
                              │  axle_codegen   │
                              │     binary      │  object / exec
                              └─────────────────┘
```

### 7.2 Zone sema — réorganisation proposée

État actuel :

```
axle_sema/src/
├── lib.rs
├── error.rs
├── assignability.rs               (canonical is_assignable)
├── span_index.rs
└── hir_builder/
    ├── mod.rs                     (top-level build_with_ctx)
    ├── ctx.rs                     (SemaCtx state)
    ├── scope.rs                   (ScopeEnv frames)
    ├── passes.rs                  (RegisterVisitor, pre-pass)
    ├── builtins.rs                (BUILTIN_NAMES, BuiltinId)
    ├── declaration_visitor.rs     (DeclarationVisitor pre-pass)
    ├── type_def.rs                (class/struct/interface)
    ├── types.rs                   (resolve_type)
    ├── type_check.rs              (ReturnTypeChecker)
    ├── flow.rs                    (BoolCondition, BreakContinue)
    ├── ownership_check.rs
    ├── exception_check.rs
    ├── escape.rs                  (StackPromoter)
    ├── function.rs                (convert_function)
    ├── function_builder.rs
    ├── stdlib_class.rs            (synthesize stdlib bindings)
    ├── expr/                      (20 files — 1 per AST variant)
    └── stmt/                      (9 files)
```

Cible — changements minimaux, ajouts et scissions :

```
axle_sema/src/
├── lib.rs
├── error.rs                       (factories : toutes en &str pré-formaté)
├── assignability.rs               (inchangé)
├── pretty.rs                      NOUVEAU    helpers pretty_type + pretty_fn_sig
├── span_index.rs
└── hir_builder/
    ├── mod.rs
    ├── ctx.rs                     (SemaCtx ; type_of_local en O(1) via table inverse)
    ├── scope.rs                   (ScopeEnv ; maintient rev-indices)
    ├── passes.rs                  (RegisterVisitor pousse pending_class_methods)
    ├── builtins.rs
    ├── declaration_visitor.rs
    ├── type_def.rs                (class_def consomme pending_class_methods)
    ├── types.rs                   (resolve_type : unknown → HirType::Error)
    ├── type_check.rs
    ├── flow.rs
    ├── ownership_check.rs
    ├── exception_check.rs
    ├── escape.rs                  (StackPromoter prend &HashSet, pas de clone)
    ├── function.rs
    ├── function_builder.rs
    ├── stdlib_class.rs            (utilise stdlib_naming::* ; warnings → SemanticError)
    ├── expr/
    │   ├── literals.rs            MODIFIÉ  int_literal accepte Option<&HirType> cible
    │   └── ...                    (reste inchangé côté API)
    └── stmt/
        ├── var_decl.rs            MODIFIÉ  propage decl.var_type au convert_expression
        └── ...
```

### 7.3 Zone codegen — réorganisation proposée

État actuel :

```
axle_codegen/src/
├── lib.rs
├── error.rs
├── labels.rs                      (mix labels LLVM + convention ABI)
├── abi_resolver.rs
├── compiler.rs
├── target.rs
├── binary/
├── runtime/
└── hir_codegen/
    ├── mod.rs                     (HirCodegen avec 4 mirror tables)
    ├── types.rs                   (HirTypeMapper)
    ├── decl_types.rs
    ├── functions.rs
    ├── stmt.rs                    (dispatcher stmt)
    ├── expr.rs                    (dispatcher expr)
    ├── loops.rs
    ├── control.rs                 (ternary, if_expr, block_expr)
    ├── ops.rs                     (arith, cmp, bit, unary — cmp NON coercé)
    ├── logic.rs                   (&& ||)
    ├── assignment.rs              (assign, compound, inc_dec, index_lvalue_ptr cassé)
    ├── allocation.rs              (heap/stack/arena/shared)
    ├── mem.rs                     (field, index en lecture, struct_init, malloc_array)
    ├── aggregates.rs              (tuple_init, array_init, this_expr, scoped_path)
    ├── match_expr.rs              (binding non-lié)
    ├── calls.rs
    ├── builtins.rs                (print/println/exit/sleep/now — fmt strings inline)
    ├── strings.rs                 (string_concat)
    ├── exceptions.rs              (throw, try_catch handlers ignorés)
    ├── synchronized.rs
    ├── concurrency.rs             (spawn, await thread-based)
    ├── runtime_call.rs            (RuntimeCall builder)
    ├── casts.rs
    ├── misc.rs                    (refcount, free, super_call)
    └── pending.rs                 (range_binary, async_block — Unsupported)
```

Cible :

```
axle_codegen/src/
├── lib.rs
├── error.rs                       MODIFIÉ  Internal/Unsupported portent un Span
├── labels.rs                      MODIFIÉ  ne contient QUE des labels LLVM
├── abi_resolver.rs
├── compiler.rs
├── target.rs
├── binary/
├── runtime/
└── hir_codegen/
    ├── mod.rs                     MODIFIÉ  HirCodegen carrie TypeIndices ; expose build_entry_alloca
    ├── indices.rs                 NOUVEAU  TypeIndices::compute(&HirProgram)
    ├── numeric.rs                 NOUVEAU  coerce_numeric (partagé arith + cmp)
    ├── types.rs
    ├── decl_types.rs
    ├── functions.rs
    ├── stmt.rs                    MODIFIÉ  ForOf intercepte Range
    ├── expr.rs                    MODIFIÉ  SafeField supporté
    ├── loops.rs                   MODIFIÉ  lower_for_of_range + lower_for_of_array
    ├── control.rs
    ├── ops.rs                     MODIFIÉ  cmp utilise coerce_numeric
    ├── logic.rs
    ├── assignment.rs              MODIFIÉ  index_lvalue_ptr → délégation à mem::compute_index_gep
    ├── allocation.rs              MODIFIÉ  utilise stdlib_naming::CTOR_METHOD_KEY
    ├── mem.rs                     MODIFIÉ  compute_index_gep public intra-module
    ├── aggregates.rs              MODIFIÉ  tuple_init / array_init via build_entry_alloca
    ├── match_expr.rs              MODIFIÉ  HirPattern::Binding lie le local
    ├── calls.rs
    ├── builtins.rs                MODIFIÉ  printf_spec_for(&HirType) unifié
    ├── strings.rs
    ├── exceptions.rs
    ├── synchronized.rs
    ├── concurrency.rs             MODIFIÉ  ll_spawn_thunk → symbol::spawn_thunk_name
    ├── runtime_call.rs
    ├── casts.rs
    ├── misc.rs
    └── pending.rs                 MODIFIÉ  range_binary rejeté en sema
```

### 7.4 Zone `axle_common::abi` — ajouts

```
axle_common/src/abi.rs

pub mod stdlib_symbol      (EXISTANT — mangle / mangle_method)
pub mod mod_path           (EXISTANT — IO / SYSTEM / COLLECTIONS / CONCURRENT)
pub mod fn_name            (EXISTANT — clés HIR Axle-visibles)
pub mod symbol             (EXISTANT — symboles LLVM)

pub mod stdlib_naming      NOUVEAU
    pub const FACTORY_SUFFIX      = "New"
    pub const CTOR_METHOD_KEY     = "new"
    pub const CTOR_METHOD_SUFFIX  = "_new"
    pub fn factory_name_for(class_name: &str) -> String

pub mod printf_spec        NOUVEAU
    pub struct PrintfSpec { fmt: &'static str, symbol: &'static str }
    pub const PRINTF_D_SPEC, PRINTF_LD_SPEC, PRINTF_F_SPEC, PRINTF_S_SPEC, PRINTF_CHAR_SPEC

pub mod symbol             EXTENSION
    pub const SPAWN_THUNK_PREFIX = "__axle_spawn_thunk_"
    pub fn spawn_thunk_name(idx: u32) -> String
```

### 7.5 `axle_hir::naming` — ajouts

```
axle_hir/src/naming.rs

(EXISTANT)
    pub const QUALIFIED_SEP = "::"
    pub const CTOR_SUFFIX = "::__ctor"
    pub const CTOR_NAME = "__ctor"
    pub const DTOR_SUFFIX = "::__dtor"
    pub const DTOR_NAME = "__dtor"
    pub const LLVM_SEP = "."
    pub const INTERNAL_PREFIX = "__"
    pub const SELF_PARAM_NAME = "self"
    pub fn ctor_of(class) / dtor_of(class) / qualify(class, member) / strip_qualifier / llvm_name / is_internal

(À AJOUTER)
    pub const STDLIB_META_SEP = "."                 // même valeur que LLVM_SEP mais sémantique distincte
    pub fn stdlib_meta_qualify(class, method) -> String    // alias vers llvm_name pour usage sema stdlib
```

---

## 8. Arbre d'appel sémantique nommé

Je donne la chaîne d'appels **que l'utilisateur a l'intention d'exécuter** sémantiquement, avec à chaque nœud le nom concret de la fonction Rust. Pour brevier, je ne détaille que la voie principale — les passes hors-route (ownership, flow, escape) s'exécutent en parallèle après `build_with_ctx`.

### 8.1 Sema : `source.axle` → `HirProgram`

```
compile_to_hir(ast, stdlib_meta)
│
├── hir_builder::mod::build_with_ctx(ast, ctx)
│   │
│   ├── [Phase 0] imports_to_stdlib_classes
│   │   └── for each import item
│   │       └── stdlib_class::synthesize(ctx, class_name, span)
│   │           ├── synthesize_free_function(ctx, name, span)        ← factories (ex. fileNew)
│   │           │   └── axle_common::abi::stdlib_symbol::mangle
│   │           ├── lower_fields(ctx, &class_export, span)
│   │           ├── register_methods(ctx, type_id, class_name, ...)
│   │           │   ├── naming::llvm_name(class, method)              ← cible : remplace format!("{}.{}")
│   │           │   └── synthesise_native_fn
│   │           │       └── make_native_params
│   │           │           └── naming::SELF_PARAM_NAME
│   │           └── register_synthetic_ctor
│   │               ├── stdlib_naming::factory_name_for(class_name)   ← NOUVEAU (remplace lower_first + "New")
│   │               ├── stdlib_naming::CTOR_METHOD_KEY                ← NOUVEAU (remplace "new" hardcodé)
│   │               └── abi::stdlib_symbol::mangle_method
│   │
│   ├── [Phase 1] passes::RegisterVisitor::visit_program
│   │   ├── for each top-level fn        → functions_by_name.insert(name, fn_id)
│   │   ├── for each class               → types_by_name.insert(name, type_id)
│   │   ├── for each class::method       → functions_by_name.insert(qualify(class, method), fn_id)
│   │   ├── for each class::__ctor       → functions_by_name.insert(ctor_of(class), fn_id)
│   │   └── NOUVEAU : pending_class_methods.insert(class_id, method_entries)
│   │
│   ├── [Phase 2] declaration_visitor + types::resolve_type
│   │   └── resolve_type(ctx, &AxleType) → HirType
│   │       └── Named(name) inconnu → HirType::Error          ← MODIFIÉ (était Unit)
│   │
│   ├── [Phase 3] convert phase
│   │   ├── for each top-level fn
│   │   │   └── function::convert_function(ctx, fn)
│   │   │       ├── function_builder::build_body
│   │   │       │   ├── stmt::lower(ctx, s) for each
│   │   │       │   │   ├── VariableDecl → stmt::var_decl::check
│   │   │       │   │   │   ├── ctx.resolve_type(&decl.var_type)        ← target type connu
│   │   │       │   │   │   └── expr::convert_expression_in_context(ctx, init, Some(&target))
│   │   │       │   │   │       └── literals::int_literal(ctx, v, Some(&target), span)
│   │   │       │   │   │           └── si v > i32::MAX → I64, sinon target ou I32
│   │   │       │   │   ├── ForOf / ForIn → stmt::loops::for_of_check
│   │   │       │   │   │   └── resolved iterable type propagé au binding
│   │   │       │   │   └── Return / If / While / etc.
│   │   │       │   └── block.result traitement final
│   │   │       └── assignability checks via ctx.is_assignable_in(ctx)
│   │   │
│   │   └── for each class
│   │       └── type_def::class_def(ctx, class_decl)
│   │           └── consomme pending_class_methods[class_id]         ← au lieu de re-lookup
│   │
│   ├── [Phase 4] type_check::ReturnTypeChecker::check_all
│   ├── [Phase 5] ownership_check::check_own_param_uses_all
│   ├── [Phase 6] exception_check::propagate_throws
│   ├── [Phase 7] flow::{BoolCondition,BreakContinue}Checker
│   └── [Phase 8] escape::stack_promote_locals(&mut program, &ctx.naming.stdlib_handle_classes)
│                                                                      ← &HashSet, pas clone
│
└── if ctx.errors.is_empty() → Ok(program) else Err(ctx.errors)
```

### 8.2 Codegen : `HirProgram` → `llvm_sys::LLVMModule`

```
compile_hir_to_module_with_meta(hir, llvm_ctx, name, meta)
│
├── HirCodegen::new(llvm_ctx, name, meta.clone(), hir)                ← clone à supprimer (§5.x)
│   ├── Target::initialize_native().map_err → CodegenError::Internal   ← MODIFIÉ (était .expect)
│   └── HirTypeMapper::new + set_stdlib_handle_classes(&hir.stdlib_handle_classes)
│
├── HirCodegen::compile(hir)
│   │
│   ├── [Pass 0] decl_types::declare_all(cg, hir)
│   │   ├── Phase 1 : opaque_struct_type pour chaque type_id
│   │   └── Phase 2 : set_body (resolve fields via type_mapper.map)
│   │
│   ├── [Pass 1] for each hir.functions → functions::declare(cg, f)
│   │   ├── type_mapper.function_type(&effective_return, &param_types)
│   │   └── module.add_function(&f.name, fn_ty, None)
│   │
│   ├── [Pass 2] cg.indices = TypeIndices::compute(hir)              ← NOUVEAU (remplace les 4 tables inline)
│   │   ├── constructors : TypeId → FunctionId
│   │   ├── class_bases : TypeId → Option<TypeId>
│   │   ├── class_by_name : &str → TypeId
│   │   └── class_defs : TypeId → &HirTypeDef (pour resolve_method O(1))
│   │
│   └── [Pass 3] for each (i, f) non-native → functions::emit_body(cg, i, f)
│       │
│       ├── cg.context.append_basic_block(llvm_fn, LL_ENTRY_BB)
│       ├── cg.builder.position_at_end(entry)
│       ├── cg.current_this = f.params.first().filter(p.name == SELF_PARAM_NAME)
│       ├── cg.current_class = naming::strip_qualifier(&f.name).and_then(|(c,_)| cg.indices.class_by_name.get(c))
│       ├── bind_parameters(cg, llvm_fn, &f.params)
│       │   └── cg.builder.build_alloca (en entry → OK sans build_entry_alloca)
│       │
│       ├── cg.defer_stack.push(Vec::new())
│       │
│       └── lower_body(cg, f)
│           ├── for each stmt → stmt::lower(cg, s)
│           │   │
│           │   ├── Expression(e) → expr::lower(cg, e)
│           │   │   │
│           │   │   ├── Literals → int_literal / float_literal / bool / char / string / null
│           │   │   ├── Local(id) → load_local via cg.locals.get(id)
│           │   │   ├── Param(id) → load_param via cg.params.get(id)
│           │   │   │
│           │   │   ├── ArithBinary(b) → ops::arith
│           │   │   │   ├── ops::coerce_numeric (partagé avec cmp)      ← déplacé vers numeric.rs
│           │   │   │   └── arith_int / arith_float
│           │   │   │
│           │   │   ├── CmpBinary(b) → ops::cmp                          ← MODIFIÉ
│           │   │   │   ├── promote_numeric(lhs.ty, rhs.ty)
│           │   │   │   ├── coerce_numeric sur les DEUX opérandes         ← NOUVEAU (fix §3.2)
│           │   │   │   └── build_int_compare / build_float_compare
│           │   │   │
│           │   │   ├── Call(c) → calls::lower_call
│           │   │   │   ├── Function(id) → resolve_function → build_call
│           │   │   │   ├── Method{class,method} → indices.resolve_method
│           │   │   │   ├── Builtin(id) → builtins::lower_builtin_call
│           │   │   │   │   ├── classify(id)
│           │   │   │   │   ├── emit_print / emit_stdlib_system_call
│           │   │   │   │   └── printf_spec_for(&arg.ty)                 ← NOUVEAU (unifié fmt+sym)
│           │   │   │   └── Constructor(ty) → allocation::heap_alloc
│           │   │   │
│           │   │   ├── HeapAlloc(a) → allocation::heap_alloc
│           │   │   │   ├── si stdlib_handle → stdlib_handle_new
│           │   │   │   │   └── lookup ctor via method_tables[class][CTOR_METHOD_KEY]
│           │   │   │   │                                                  ← au lieu de .ends_with("_new")
│           │   │   │   └── sinon build_alloc(Heap, ty, args)
│           │   │   │       ├── type_mapper.user_type(ty)
│           │   │   │       ├── build_malloc
│           │   │   │       ├── emit_memset_zero
│           │   │   │       └── invoke_ctor via indices.constructors[ty]
│           │   │   │
│           │   │   ├── StackAlloc → build_alloc(Stack, ..)
│           │   │   │   └── cg.build_entry_alloca(..)                    ← NOUVEAU (fix §2.3)
│           │   │   │
│           │   │   ├── Index(i) → mem::index
│           │   │   │   └── compute_index_gep                            ← extrait (partagé lecture/écriture)
│           │   │   │
│           │   │   ├── Field(f) → mem::field
│           │   │   ├── SafeField(f) → mem::safe_field                   ← NOUVEAU (fix §3.3)
│           │   │   │   └── diamant null-check avec phi
│           │   │   │
│           │   │   ├── Assign(a) → assignment::assign
│           │   │   │   └── si lvalue.kind == Index → mem::compute_index_gep  ← MODIFIÉ (fix §2.4)
│           │   │   │
│           │   │   ├── Match(m) → match_expr::match_expr
│           │   │   │   └── si pattern == Binding(local_id) → cg.locals.insert(local_id, slot)
│           │   │   │                                                      ← NOUVEAU (fix §3.1)
│           │   │   │
│           │   │   └── RangeBinary → NE DOIT PAS APPARAITRE en standalone (sema rejette)
│           │   │                                                          ← fix §3.6
│           │   │
│           │   ├── VariableDecl(v) → stmt::lower_variable_decl
│           │   │   └── cg.build_entry_alloca(..)                        ← NOUVEAU (fix §2.3)
│           │   │
│           │   ├── ForOf/ForIn → stmt::lower_for_of
│           │   │   ├── si iterable.ty == Range(T) → loops::lower_for_of_range  ← NOUVEAU (fix §2.2)
│           │   │   │   ├── cg.build_entry_alloca pour induction slot
│           │   │   │   ├── extract lo/hi from HirExprKind::RangeBinary
│           │   │   │   └── header → body (bind x = load induction) → update → exit
│           │   │   └── sinon loops::lower_for_of_generic
│           │   │
│           │   └── While / DoWhile / Loop / Break / Continue / Return / etc.
│           │
│           └── cg.flush_pending_defers → cg.builder.build_return
│
└── Ok(cg.into_module())
```

---

## 9. Plan de polish — helpers et constantes à créer

### 9.1 Helpers codegen

| Helper | Emplacement | But | Call sites à migrer |
|---|---|---|---|
| `cg.build_entry_alloca(ty, name)` | `hir_codegen/mod.rs` | Alloca toujours en bloc d'entrée | `stmt::lower_variable_decl`, `aggregates::tuple_init`, `aggregates::array_init`, `mem::struct_init`, `assignment::addr_of` fallback, `match_expr::match_expr` merge slot |
| `numeric::coerce(cg, v, target_ty)` | `hir_codegen/numeric.rs` (nouveau) | Widening / narrowing partagé arith + cmp + casts simples | `ops::arith` (migration), `ops::cmp` (ajout), `casts::lower` (partiel) |
| `mem::compute_index_gep(cg, recv, idx, label)` | `hir_codegen/mem.rs` | GEP tableau partagé lecture/écriture | `mem::index`, `assignment::index_lvalue_ptr` |
| `loops::lower_for_of_range(cg, binding, iterable, elem_ty, body)` | `hir_codegen/loops.rs` | Fast-path pour range-for | `stmt::lower_for_of` |
| `mem::safe_field(cg, receiver, index, origin, result_ty)` | `hir_codegen/mem.rs` | Lowering `x?.y` avec null-check | `expr::lower` sur `HirExprKind::SafeField` |

### 9.2 Helpers sema

| Helper | Emplacement | But | Call sites à migrer |
|---|---|---|---|
| `convert_expression_in_context(ctx, e, target: Option<&HirType>)` | `hir_builder/expr/mod.rs` | Propagation du type cible aux littéraux | `stmt::var_decl::check`, `expr::calls::check_args`, `expr::assignment` |
| `literals::int_literal(ctx, v, target, span)` | `hir_builder/expr/literals.rs` | Choisit le type du littéral selon contexte + valeur | Appelé uniquement depuis `convert_expression_in_context` |
| `ctx.pretty_types_pair(&a, &b) -> (String, String)` | `hir_builder/ctx.rs` | Pré-format pour les diagnostics bi-typés | 15+ sites dans `expr/ops.rs`, `expr/cmp_binary.rs`, etc. |
| `TypeIndices::compute(&HirProgram)` | `axle_hir/src/indices.rs` (nouveau) | Construit en une passe toutes les tables dérivées | `HirCodegen::compile`, futur `LSPCtx` éventuel |

### 9.3 Constantes à centraliser

| Constante | Depuis | Vers | Détail |
|---|---|---|---|
| `"new"` | `stdlib_class.rs:294` | `axle_common::abi::stdlib_naming::CTOR_METHOD_KEY` | Clé du ctor dans method_tables |
| `"_new"` | `allocation.rs:123` | `axle_common::abi::stdlib_naming::CTOR_METHOD_SUFFIX` | Suffixe symbole FFI ctor |
| `"New"` | `stdlib_class.rs:241` | `axle_common::abi::stdlib_naming::FACTORY_SUFFIX` | Suffixe factory camelCase |
| `"%d"` / `"%ld"` / `"%f"` / `"%c"` / `"%s"` | `builtins.rs:127-166` | `axle_common::abi::printf_spec::*_SPEC.fmt` | Couplés à leur symbole |
| `"__axle_spawn_thunk_"` | `labels.rs:230` | `axle_common::abi::symbol::SPAWN_THUNK_PREFIX` | Convention ABI |
| `"."` (sep metadata stdlib) | `stdlib_class.rs:323` | `axle_hir::naming::LLVM_SEP` via `naming::llvm_name` | Utilise le helper existant |

### 9.4 Dead code à retirer

| Site | Constat | Action |
|---|---|---|
| `types.rs:155` — `HirTypeMapper::_unused_sig_helper` | `#[allow(dead_code)]` + `FunctionSig` jamais utilisé | Supprimer |
| `error.rs:8` — `ErrorCode` — codes retirés E0007, E0010-E0012 | Commentaire "reservable" mais pas tracés | Ajouter dans une constante `RESERVED_CODES` ou supprimer totalement |
| `labels.rs:204` — `LL_PRINT` collision avec `fn_name::PRINT` | Valeur identique, domaine différent | Utiliser directement `fn_name::PRINT` ou renommer `LL_PRINT_CALL` |

### 9.5 Invariants à ajouter (tests debug-only)

- **assert_well_formed** (déjà évoqué dans audit X1) : après `build_with_ctx`, parcourir `program.types` et `program.functions` pour vérifier qu'aucun `HirType::Error` ne survit. Si oui → panic en debug (bug sema à diagnostiquer) ou `SemanticError::internal` en release.
- **no_alloca_outside_entry** : après `emit_body`, walker toutes les instructions LLVM et vérifier qu'aucun `alloca` n'apparaît hors du bloc d'entrée. Fait via `Function::get_basic_blocks()[1..].iter()` + inspection.
- **every_terminator_once** : chaque bloc a exactement 1 terminateur (cf. BUG-CG-03). LLVM `verify()` le fait déjà, mais un assert côté Rust donne un meilleur message.

---

## 10. Ordre d'exécution recommandé

Liste ordonnée de changements à appliquer. Chaque étape est indépendante et testable séparément.

### Phase A — Fondations (préserve la compat, permet les suivantes)

1. **Créer `axle_common::abi::stdlib_naming`** (constantes `FACTORY_SUFFIX`, `CTOR_METHOD_KEY`, `CTOR_METHOD_SUFFIX` + `factory_name_for`). Aucun callsite encore — juste les constantes.
2. **Créer `axle_common::abi::printf_spec`** (`PrintfSpec` struct + 5 constantes `*_SPEC`).
3. **Étendre `axle_common::abi::symbol`** avec `SPAWN_THUNK_PREFIX` + `spawn_thunk_name`.
4. **Créer `axle_hir::indices`** (`TypeIndices` + `compute`). Tests unitaires sur programmes HIR fabriqués à la main.
5. **Créer `HirCodegen::build_entry_alloca`** dans `hir_codegen/mod.rs`. Aucune migration encore — juste le helper.
6. **Créer `hir_codegen/numeric.rs`** avec `coerce` extrait de `ops.rs`. `ops::arith` migre vers `numeric::coerce` ; test de non-régression.

### Phase B — Fix des 7 bugs critiques

7. **BUG-CG-25 fix** : migrer tous les sites alloca hors entry vers `build_entry_alloca`. Test : sample `let_in_loop_no_overflow.axle` qui exécute réellement 100k itérations.
8. **BUG-CG-26 fix** : extraire `mem::compute_index_gep`, remplacer `assignment::index_lvalue_ptr` par un appel. Test : sample `array_index_write.axle`.
9. **BUG-CG-24 fix** : intercepter `ForOf` avec `iterable.ty == Range(_)` dans `stmt.rs`, créer `loops::lower_for_of_range`. Test : sample `for_of_range_iterates.axle`.
10. **Migration `HirPattern::Binding(String) → Binding(LocalId)` (§3.9)** : sema alloue le `LocalId` au moment de convertir le pattern AST ; `HirPattern::Binding(LocalId)` remplace `Binding(String)`. Prérequis du fix suivant.
11. **BUG-CG-27 fix (match binding)** : après §10, dans `match_expr`, détecter `HirPattern::Binding(local_id)` et allouer + stocker la scrutinee dans `cg.locals[local_id]`. Test : sample `match_with_binding.axle`.
12. **BUG-SEMA-24 fix** : signature `int_literal` + `convert_expression_in_context`. Migration des 3 call sites principaux (`var_decl`, `calls::args`, `assignment`). Test : sample `literal_i64_no_truncation.axle`.
13. **BUG-CG-cross-lib-suffix fix** (§2.5) : propager `target: &TargetSpec` à `find_axle_stdlib` / `find_axle_runtime` / `find_axle_lib`. Remplacer `cfg!(windows)` par `target.is_windows()`. Test cross-compile : `Compiler::with_target(Platform::Windows, …).compile_hir_to_binary` depuis un host Linux doit atteindre le linker.
14. **BUG-CG-28 fix (Downcast no-op)** (§2.6) : court-circuiter par `unsupported` à court terme ; planifier RTTI-tag complet. Test : sample `downcast_unsupported_yet.axle` vérifie le message d'erreur, un second sample `downcast_valid.axle` attend la Phase H pour passer.

### Phase C — Fix du bug cmp et des Unsupported

15. **cmp coercition (§3.2)** : `ops::cmp` appelle `numeric::coerce` sur les deux opérandes après `promote_numeric`. Test : sample `mixed_numeric_compare.axle` (`let x: i32 = 3; if x == 3.0 { ... }`).
16. **SafeField support (§3.3)** : implémenter `mem::safe_field` avec diamant null-check. Test : sample `safe_field_null.axle` et `safe_field_present.axle`.
17. **Range standalone reject (§3.6)** : ajouter en sema `E0020 "Range outside of for-of not yet supported"` pour `HirExprKind::RangeBinary` hors contexte `ForOf`. `pending::range_binary` devient inatteignable pour un programme sema-clean.

### Phase D — Réindexation et centralisation

18. **Centralisation conventions stdlib** : remplacer les 3 occurrences (`"new"`, `"_new"`, `"New"`) par les constantes de `stdlib_naming`. Remplacer `format!("{}.{}")` ligne 323 par `naming::llvm_name`.
19. **Stdlib ctor lookup** : `allocation::stdlib_handle_new` consulte `method_tables[class][CTOR_METHOD_KEY]` au lieu de `methods.iter().find(...ends_with("_new"))`. Profite du travail déjà fait par `register_synthetic_ctor`.
20. **TypeIndices dans HirCodegen** : remplacer les 4 champs mirror (`constructors`, `class_bases`, `current_class` reste, `class_by_name`) par un `indices: TypeIndices<'hir>`. Migrer `resolve_method` pour utiliser `indices.class_defs[class]` au lieu de `hir.types.iter().find`.
21. **printf unifié** : `builtins::emit_print_arg` utilise `printf_spec_for(&arg.ty)`. Format strings + symboles viennent de la même source.
22. **Spawn thunk dans abi::symbol** : `concurrency::build_thunk` appelle `symbol::spawn_thunk_name(cg.thunk_counter)` au lieu de `labels::ll_spawn_thunk`.
23. **`StdlibMetadata` lazy cache (§3.13)** : ajouter `OnceCell<LookupCache>` dans la struct, recomputé après `Deserialize`. `lookup_function/type/class` en O(1).
24. **`HirProgram::intern_string` O(1) (§3.12)** : ajouter `string_index: HashMap<String, StringId>` maintenue en parallèle.
25. **`program.rs::method_fn_id` zéro-alloc (§3.11)** : comparer par slices, utiliser `naming::LLVM_SEP`.
26. **`Compiler::with_stdlib` (§3.16)** : ajouter le builder method manquant + helper `codegen_err_vec`.

### Phase E — Qualité des diagnostics

27. **`HirType::Error` partout** : `types::resolve_type` fallback → `Error` au lieu de `Unit`. `assert_well_formed` ajouté pour vérifier qu'aucun `HirType::Error` ne survit.
28. **Factories d'erreur en `&str`** : migrer les 15 factories actuellement `impl fmt::Debug` pour prendre `&str` pré-formaté. Mettre à jour tous les call sites avec `ctx.pretty_type`.
29. **`eprintln!` → `SemanticError`** : dans `stdlib_class.rs`, `target.rs:59-62`, et `binary/mod.rs:110-114`, canal diag structuré avec level warning.
30. **`.expect("Failed to initialize native LLVM target")` → `CodegenError::Internal`** : remontée propre dans `hir_codegen::new`.
31. **LSP positions en UTF-16 (§3.10)** : fixer `SourceMap::locate` pour retourner des `character` en UTF-16 code units. Les tests LSP actuels sur texte ASCII-only ne détectent pas ça — ajouter un sample avec accent.
32. **`span_index::smallest_enclosing` (§3.17)** : soit fixer la doc (O(n)), soit fixer l'implémentation (itération `.rev()` + break).

### Phase F — Performance

33. **`ScopeEnv` rev-indices** : table `HashMap<LocalId, HirType>` maintenue en parallèle du stack de frames. `type_of_local` / `type_of_param` en O(1).
34. **`RegisterVisitor::pending_class_methods`** : stockage `HashMap<ClassId, Vec<MemberEntry>>` consommé par `class_def`. Élimine le re-lookup O(M) par classe.
35. **`meta.clone()` retiré** : `HirCodegen` carrie `&'hir StdlibMetadata` au lieu de le posséder. Lifetimes ajustés.
36. **`escape::stack_promote_locals`** prend `&HashSet<TypeId>` au lieu de cloner.

### Phase G — Hygiène du code

37. **Retrait legacy modules (§3.14)** : supprimer `CallGraph`, `FieldResolution`, `OwnershipMap` + tests + re-exports. Si impossible, marquer `#[deprecated]`.
38. **Unification `NodeId` vs `HirIds` (§3.15)** : choisir un style (champ privé `new`/`raw()` OU champ public `pub u32`), appliquer uniformément aux 11 types d'id.
39. **`LL_PRINT` → renommage ou suppression** : la constante duplique `fn_name::PRINT` (même valeur). Renommer en `LL_PRINT_CALL` ou utiliser `fn_name::PRINT` directement.
40. **Dead code** : `HirTypeMapper::_unused_sig_helper`, codes E0007/E0010-E0012 retirés.

### Phase H — Tests, features produit, validation finale

41. **Tests de régression par sample** : chaque fix a un `.axle` dans `tests/samples/compile_pass/` ou `tests/samples/compile_fail/` qui encode l'invariant.
42. **Test d'invariant `no_alloca_outside_entry`** (optionnel, debug-only) : post-emission LLVM walker.
43. **Implémentation RTTI pour Downcast (§2.6 Option B)** : ajouter tag TypeId dans le layout struct, check runtime + throw ClassCastException. Feature produit indépendante.
44. **Benchmark avant/après** : mesurer `cargo build` sur un projet de 10k fonctions. La combinaison Phase D + F devrait donner 20-40% de gain selon la proportion sema/codegen.

**Ordre de priorité absolue** : Phase A (fondations) + Phase B (7 bugs critiques). Phases C à H sont importantes mais peuvent être étalées sur plusieurs semaines sans bloquer la progression utilisateur.

---

## 11. Annexe — couverture exhaustive de l'audit

Cet audit a été mené en deux passes successives. La **passe 1** a couvert le cœur sema/codegen. La **passe 2** a complété les crates amont et les fichiers codegen périphériques. Au total, **chaque fichier Rust** des crates `axle_sema`, `axle_codegen`, `axle_hir`, `axle_common` a été inspecté au moins une fois.

### 11.1 Crates couverts exhaustivement

**`axle_sema`** (100% des fichiers `.rs` lus) :
- Top-level : `lib.rs`, `error.rs`, `assignability.rs`, `span_index.rs`.
- `hir_builder/` : `mod.rs`, `ctx.rs`, `scope.rs`, `passes.rs`, `builtins.rs`, `declaration_visitor.rs`, `type_def.rs`, `types.rs`, `type_check.rs`, `flow.rs`, `ownership_check.rs`, `exception_check.rs`, `escape.rs`, `function.rs`, `function_builder.rs`, `stdlib_class.rs`.
- `hir_builder/expr/` : 20 fichiers (literals, arith_binary, cmp_binary, bit_binary, logic_binary, unary, range_binary, assignment, lvalue, access, allocation, calls, collections, control, identifier, lambda, match_expr, pointer_ops, scoped_path, string_concat, this_expr, type_ops, mod.rs).
- `hir_builder/stmt/` : 9 fichiers (block, var_decl, if_stmt, loops, misc, return_stmt, switch, exceptions, mod.rs).

**`axle_codegen`** (100% des fichiers `.rs` lus) :
- Top-level : `lib.rs`, `error.rs`, `labels.rs`, `abi_resolver.rs`, `compiler.rs`, `target.rs`.
- Submodules : `binary/mod.rs`, `runtime/mod.rs`.
- `hir_codegen/` : 22 fichiers (mod, types, decl_types, functions, stmt, loops, expr, ops, logic, control, assignment, allocation, mem, aggregates, match_expr, calls, builtins, strings, exceptions, synchronized, concurrency, runtime_call, casts, misc, pending).

**`axle_hir`** (100% des fichiers `.rs` lus) :
- Nouveau HIR : `lib.rs`, `ids.rs`, `naming.rs`, `ty.rs`, `ops.rs`, `builtins.rs`, `pattern.rs`, `expr.rs`, `stmt.rs`, `program.rs`, `visitor.rs`.
- Legacy contract (à retirer — §3.14) : `call_graph.rs`, `field_resolution.rs`, `ownership_map.rs`, `stdlib_metadata.rs`.

**`axle_common`** (100% des fichiers `.rs` lus) :
- `lib.rs`, `abi.rs`, `span.rs`, `source.rs`, `node_id.rs`.

### 11.2 Crates non audités (hors scope explicite)

Les crates suivants n'ont pas été inspectés, conformément au scope "sema + codegen + conventions ABI" du prompt :
- `axle_ast` — AST source, en amont de sema. Aucune logique de lowering.
- `axle_lexer`, `axle_parser` — transformation texte → AST.
- `axle_cli` — frontend utilisateur.
- `axle_lsp` — serveur LSP (consommateur de `span_index` et `SourceMap`).
- `axle_stdlib` — sources `.axle` + build script générant `stdlib.bc`.
- `axle_runtime` — Rust FFI backing les symboles `__axle_*`.

Si ces crates entrent dans un périmètre d'audit ultérieur, les points d'attention déjà identifiés qui les concernent sont :
- `axle_lsp` : vérifier qu'il applique la conversion UTF-8 → UTF-16 avant d'envoyer des positions au client (ou que §3.10 est fixé côté `axle_common`).
- `axle_stdlib` : vérifier que son build script utilise bien `axle_common::abi::stdlib_symbol::mangle` pour produire les noms mangled, et non une convention parallèle.
- `axle_runtime` : vérifier que les symboles exportés matchent exactement les constantes `axle_common::abi::symbol::*` (un renommage unilatéral casserait le link).

### 11.3 Tests non exécutés

L'audit n'a **pas** exécuté la suite de tests du projet. Les affirmations de comportement (ex. "`let tmp` dans une boucle cause un overflow après ~60k itérations") sont déduites de la lecture du code source + du contexte historique documenté dans `.claude/roadmap/remaining.md`. Une phase de validation pre-fix consisterait à :

1. Produire le sample `.axle` proposé pour chaque bug.
2. Vérifier que le comportement observé correspond à la description.
3. Ensuite appliquer le fix et confirmer que le sample passe.

### 11.4 Non-objectifs de l'audit

L'audit a **exclu** :
- L'évaluation de la qualité du langage Axle lui-même (sémantique de haut niveau, productivité, ergonomie).
- La comparaison avec d'autres compilateurs (Rust, Swift, Zig, …).
- L'audit des tests existants pour leur couverture (nombre de paths, mutation testing).
- L'analyse de la qualité de l'IR LLVM produit (optimisabilité, taille du binaire).

---

## 12. Récapitulatif des 28 problèmes identifiés

| # | Section | Sévérité | Résumé |
|---|---|---|---|
| 1 | §2.1 BUG-SEMA-24 | 🔴 | Littéraux entiers tronqués à i32 avant widening |
| 2 | §2.2 BUG-CG-24 | 🔴 | `for-of range` exécuté 1× avec `x=0` |
| 3 | §2.3 BUG-CG-25 | 🔴 | `let` dans boucle → overflow de pile |
| 4 | §2.4 BUG-CG-26 | 🔴 | `arr[i] = v` segfault codegen (asymétrie lecture/écriture) |
| 5 | §2.5 Cross-lib-suffix | 🔴 | `find_axle_lib` utilise `cfg!(windows)` du host au lieu de target |
| 6 | §2.6 BUG-CG-28 | 🔴 | `CastKind::Downcast` no-op sans check runtime |
| 7 | §3.1 BUG-CG-27 | 🔴 | Pattern `Binding` matche mais ne lie rien |
| 8 | §3.2 cmp coercion | 🔴 | `cmp` n'applique pas `coerce_numeric`, crash sur mix i32/f64 |
| 9 | §3.3 SafeField | 🟠 | `x?.y` produit par sema, `Unsupported` en codegen |
| 10 | §3.4 `HirType::Error` résiduel | 🟡 | `resolve_type` fallback sur `Unit`, pas `Error` |
| 11 | §3.5 Factories `{:?}` | 🟡 | Factories sema affichent `HeapOwned(User(TypeId(4)))` au lieu de `shared<Counter>` |
| 12 | §3.6 Range standalone | 🟠 | `let r = 0..10` ne compile pas, message obscur |
| 13 | §3.7 `Target::initialize_native.expect` | 🟡 | Crash non-récupérable |
| 14 | §3.8 `eprintln!` stdlib_class | 🟡 | Warnings muets sans canal diag |
| 15 | §3.9 `HirPattern::Binding(String)` | 🟠 | Stocke le nom, pas l'id — prérequis pour fix §3.1 |
| 16 | §3.10 LSP UTF-8 vs UTF-16 | 🟠 | Positions décalées pour texte non-ASCII |
| 17 | §3.11 `method_fn_id` alloc-in-loop | 🟡 | `format!(".{}", name)` par itération |
| 18 | §3.12 `intern_string` O(n) | 🟡 | Scalabilité pour programmes avec beaucoup de literals |
| 19 | §3.13 `StdlibMetadata::lookup_*` | 🟡 | O(M×F) par import utilisateur |
| 20 | §3.14 Legacy modules morts | 🟡 | `CallGraph`, `FieldResolution`, `OwnershipMap` |
| 21 | §3.15 `NodeId` vs `HirIds` | 🟡 | Convention divergente (privé vs `pub u32`) |
| 22 | §3.16 `compiler.rs` | 🟡 | Pas d'injection de `StdlibMetadata` + 6× répétition |
| 23 | §3.17 `span_index` O(log n) annoncé | 🟡 | Implémentation O(n), hotpath LSP |
| 24 | §3.18 `target.rs` `eprintln!` | 🟡 | Warning silencieux architecture non reconnue |
| 25 | §5.1 Tables mirror `HirCodegen` | 🟡 | 4 champs dérivés de `hir.types` |
| 26 | §5.2 Double API factories | 🟡 | `&str` vs `impl Debug` mélangé |
| 27 | §5.6 `method_tables` asymétrique | 🟡 | Retiré codegen, survit en sema (légitime mais non documenté) |
| 28 | §5.7 `escape::clone()` par fn | 🟡 | `HashSet` cloné N fois |

**Distribution de sévérité** :
- 🔴 Critique : **8** (bugs silencieux ou blockers produit majeurs)
- 🟠 Élevée : **5** (features annoncées non fonctionnelles, dettes bloquantes)
- 🟡 Moyenne : **15** (dette architecture, perf, UX diagnostics)

---

## Conclusion

Le compilateur Axle est dans un état où **chaque problème isolé a une cause claire et un fix mécanique**. L'audit ne révèle aucune dette architecturale qui nécessiterait une refonte majeure : les passes sémantiques sont bien séparées, les conventions ABI en grande partie centralisées, la lowering HIR → LLVM directe et lisible. Les dysfonctionnements sont **locaux** — un `expect` qui devrait remonter, un alloca positionné au mauvais endroit, un dispatch qui tente aveuglément deux GEP, un `cfg!` évalué au mauvais moment. Tous se réparent en moins de 100 lignes par fix.

28 problèmes ont été recensés, dont 8 critiques. Aucun ne nécessite une refonte de plus de quelques centaines de lignes. La combinaison des Phases A + B de §10 (fondations + fix des 7 bugs critiques) livre un compilateur **sans bug silencieux connu** en 2 à 3 semaines de travail soutenu.

Les gains d'architecture les plus significatifs passent par trois mouvements :

1. **Propagation du type cible** dans la lowering des expressions (tue BUG-SEMA-24 et rend la lowering de littéraux prévisible).
2. **Indexation centralisée** (`TypeIndices` côté codegen, `LookupCache` lazy dans `StdlibMetadata`, rev-indices dans `ScopeEnv`, `HashMap` inverse dans `HirProgram::intern_string`) — élimine les scans O(N) et clarifie l'invalidation.
3. **Centralisation des conventions ABI** (`stdlib_naming`, `printf_spec`, `spawn_thunk` dans `symbol`) — un renommage unilatéral redevient une édition atomique, comme ça l'est déjà pour `naming::CTOR_SUFFIX` ou `stdlib_symbol::mangle`.

Au-delà de ces corrections, trois dettes méritent une attention produit, pas seulement technique :

- **`CastKind::Downcast` sans check runtime** (§2.6) — choisir entre interdire le downcast (safer) ou implémenter RTTI (plus expressif). La solution actuelle (no-op silencieux) est inacceptable pour un langage qui se vend comme safe.
- **Cross-compile partiellement cassé** (§2.5) — `find_axle_lib` a été oublié dans le fix `E9 / BUG-CG-12/13`. Promise produit non tenue jusqu'au fix.
- **LSP positions non conformes** (§3.10) — invisibles sur texte ASCII-only. Se manifestent dès qu'un utilisateur écrit du français, du japonais, ou toute langue avec des accents. À fixer avant toute démo grand public.

À échéance **trois à quatre semaines** de travail soutenu par un développeur connaissant le projet, l'intégralité de la Phase B peut être fermée avec un test de régression associé pour chacun des 7 items. Les Phases C à H s'étalent au rythme des priorités produit sans bloquer l'usage courant. Le projet sort de l'audit avec une feuille de route concrète, une couverture 100% des crates core, et un ordre d'exécution testable étape par étape.
