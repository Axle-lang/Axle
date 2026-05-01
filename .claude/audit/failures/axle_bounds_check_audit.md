# Axle — Audit Bounds Checking (Compile-Time Only)

> **Périmètre** : `axle_sema`, `axle_hir`, `axle_codegen/src/hir_codegen/mem.rs`  
> **Philosophie** : tout se prouve au sema — zéro check émis dans l'IR, zéro overhead à O0 comme à O3  
> **Règle d'or** : si le sema ne peut pas prouver qu'un accès est sûr → erreur de compilation

---

## Principe

Axle ne fait pas comme Rust (émettre des checks que LLVM supprime ensuite). Les checks sont une affaire du **sema**, pas du codegen. Si l'analyse sema ne peut pas prouver statiquement qu'un index est dans les bornes, la compilation échoue — l'utilisateur doit restructurer son code pour le rendre vérifiable.

```
Sema prouve l'accès sûr  →  codegen émet un GEP simple, zéro vérification
Sema ne peut pas prouver →  erreur de compilation, le programme ne compile pas
```

Pas de mode "je suppose que c'est ok". Pas de runtime check. Pas d'overhead.

---

## État actuel — deux problèmes

### Problème 1 — Aucune analyse de bornes dans le sema

`index_access` dans `collections.rs` ne vérifie rien au-delà du type de l'index :

```rust
// collections.rs — index_access (état actuel)
pub fn index_access(...) -> HirExpr {
    let receiver = convert_expression(ctx, object);
    let idx      = convert_expression(ctx, index);
    // ← seule vérification : idx doit être un entier
    // ← aucune analyse de borne
    ctx.make_expr(...)
}
```

### Problème 2 — `build_in_bounds_gep` ment à LLVM

```rust
// mem.rs — compute_index_gep (état actuel)
cg.builder.build_in_bounds_gep(arr_llvm, ptr, &[zero, idx_val], gep_label)?
```

`inbounds` dit à LLVM "je garantis que cet accès est dans les bornes". Ce n'est pas vrai. Résultat : undefined behavior silencieux que LLVM peut exploiter pour des optimisations incorrectes.

---

## Ce que le sema peut prouver

### Cas 1 — Index littéral ✅ Trivial

```axle
let arr : i32[3] = i32[3];
arr[0] = 1;   // ✅ 0 < 3 → prouvé
arr[2] = 1;   // ✅ 2 < 3 → prouvé
arr[3] = 1;   // ❌ E0293 : 3 >= 3
arr[-1] = 1;  // ❌ E0294 : index négatif
```

La taille est dans `ArraySize::Static(N)`, l'index est un `IntLiteral` → comparaison immédiate.

---

### Cas 2 — Variable de boucle `for-of` ✅ Prouvable

```axle
let arr : i32[10] = i32[10];

for (i of 0..10) {
    arr[i] = i;   // ✅ i ∈ [0, 10[ garanti par le range
}

for (i of 0..5) {
    arr[i] = i;   // ✅ i ∈ [0, 5[ ⊂ [0, 10[
}

for (i of 0..15) {
    arr[i] = i;   // ❌ E0293 : range [0, 15[ dépasse la taille 10
}
```

Le sema connaît le range exact de la variable d'induction d'un `for-of`. Il suffit de vérifier que `range.end <= array.size`.

---

### Cas 3 — Variable locale à valeur connue ✅ Propagation de constante

```axle
let arr : i32[5] = i32[5];
let i : i32 = 3;
arr[i] = 99;   // ✅ i == 3 < 5 → prouvé
```

Si la variable n'est jamais réassignée après sa déclaration et que la valeur initiale est un littéral, le sema peut substituer la valeur.

---

### Cas 4 — Index borné par un `if` explicite ✅ Propagation de contraintes

```axle
let arr : i32[10] = i32[10];
let i : i32 = readInput();

// Sans guard → ❌ E0295 : i inconnu
arr[i] = 99;

// Avec guard → ✅ le sema prouve que i ∈ [0, 10[ dans ce bloc
if (i >= 0 && i < 10) {
    arr[i] = 99;
}
```

Le sema analyse les conditions `if` pour propager les contraintes sur les variables dans le bloc then.

---

### Cas 5 — Expression arithmétique sur range connu ✅ Partiellement prouvable

```axle
let arr : i32[10] = i32[10];

for (i of 0..5) {
    arr[i * 2] = i;       // ✅ i ∈ [0, 5[ → i*2 ∈ [0, 10[ → prouvé
    arr[i * 2 + 1] = i;   // ❌ i ∈ [0, 5[ → i*2+1 ∈ [1, 11[ → 11 > 10
}
```

Pour une expression linéaire `a*i + b` avec `i` dont le range est connu, le sema calcule le range de l'expression.

---

### Cas 6 — Index arbitraire ❌ Non prouvable → erreur de compilation

```axle
let arr : i32[10] = i32[10];
let i : i32 = complexComputation();
arr[i] = 99;   // ❌ E0295 : impossible de prouver que i ∈ [0, 10[
               //  → wrap dans if (i >= 0 && i < 10) { ... }
```

Le programme ne compile pas. L'utilisateur doit soit utiliser un guard `if`, soit restructurer.

---

## Architecture de l'analyseur de bornes

### Nouveau module : `axle_sema/src/hir_builder/bounds/`

```
axle_sema/src/hir_builder/bounds/
  mod.rs          ← IntRange, BoundsScope
  infer.rs        ← inférer le range d'une expression HIR
  propagate.rs    ← propager les contraintes depuis les conditions if
```

### Type central : `IntRange`

```rust
// bounds/mod.rs
/// Range entier connu statiquement [lo, hi[ (exclusif en hi).
/// None sur une borne = inconnue.
#[derive(Debug, Clone, PartialEq)]
pub struct IntRange {
    pub lo: Option<i64>,
    pub hi: Option<i64>,
}

impl IntRange {
    pub fn exact(v: i64) -> Self {
        Self { lo: Some(v), hi: Some(v + 1) }
    }

    pub fn from_range(lo: i64, hi: i64) -> Self {
        Self { lo: Some(lo), hi: Some(hi) }
    }

    pub fn unknown() -> Self {
        Self { lo: None, hi: None }
    }

    /// Est-ce que ce range est entièrement contenu dans [0, len[ ?
    pub fn is_valid_index(&self, len: u64) -> bool {
        match (self.lo, self.hi) {
            (Some(lo), Some(hi)) => lo >= 0 && hi <= len as i64,
            _ => false,
        }
    }
}
```

---

### Inférence de range (`infer.rs`)

```rust
// bounds/infer.rs
pub fn infer_range(expr: &HirExpr, scope: &BoundsScope) -> IntRange {
    match &expr.kind {

        // Littéral → range exact
        HirExprKind::IntLiteral(v) => IntRange::exact(*v),

        // Variable locale → chercher dans le scope
        HirExprKind::Local(id) => {
            scope.range_of(*id).unwrap_or_else(IntRange::unknown)
        }

        // Arithmétique → propager sur les ranges
        HirExprKind::ArithBinary(ab) => {
            let l = infer_range(&ab.lhs, scope);
            let r = infer_range(&ab.rhs, scope);
            apply_arith(ab.op, &l, &r)
        }

        _ => IntRange::unknown(),
    }
}

fn apply_arith(op: ArithOp, l: &IntRange, r: &IntRange) -> IntRange {
    match (op, l.lo, l.hi, r.lo, r.hi) {
        (ArithOp::Add, Some(llo), Some(lhi), Some(rlo), Some(rhi)) =>
            IntRange::from_range(llo + rlo, lhi - 1 + rhi - 1 + 1),

        (ArithOp::Mul, Some(llo), Some(lhi), Some(rlo), Some(rhi))
            if llo >= 0 && rlo >= 0 =>
            IntRange::from_range(llo * rlo, (lhi - 1) * (rhi - 1) + 1),

        (ArithOp::Sub, Some(llo), Some(lhi), Some(rlo), Some(rhi)) =>
            IntRange::from_range(llo - (rhi - 1), lhi - rlo),

        _ => IntRange::unknown(),
    }
}
```

---

### Propagation depuis les conditions (`propagate.rs`)

```rust
// bounds/propagate.rs
pub fn propagate_from_condition(cond: &HirExpr, scope: &mut BoundsScope) {
    match &cond.kind {
        // `a && b` → propager les deux
        HirExprKind::LogicBinary(lb) if lb.op == LogicOp::And => {
            propagate_from_condition(&lb.lhs, scope);
            propagate_from_condition(&lb.rhs, scope);
        }

        HirExprKind::CmpBinary(cb) => {
            match cb.op {
                // `i < N` → borne haute
                CmpOp::Less => {
                    if let (HirExprKind::Local(id), HirExprKind::IntLiteral(n)) =
                        (&cb.lhs.kind, &cb.rhs.kind)
                    {
                        scope.constrain_hi(*id, *n);
                    }
                }
                // `i <= N` → borne haute inclusive
                CmpOp::LessEq => {
                    if let (HirExprKind::Local(id), HirExprKind::IntLiteral(n)) =
                        (&cb.lhs.kind, &cb.rhs.kind)
                    {
                        scope.constrain_hi(*id, *n + 1);
                    }
                }
                // `i >= N` → borne basse
                CmpOp::GreaterEq => {
                    if let (HirExprKind::Local(id), HirExprKind::IntLiteral(n)) =
                        (&cb.lhs.kind, &cb.rhs.kind)
                    {
                        scope.constrain_lo(*id, *n);
                    }
                }
                // `i > N` → borne basse exclusive
                CmpOp::Greater => {
                    if let (HirExprKind::Local(id), HirExprKind::IntLiteral(n)) =
                        (&cb.lhs.kind, &cb.rhs.kind)
                    {
                        scope.constrain_lo(*id, *n + 1);
                    }
                }
                _ => {}
            }
        }
        _ => {}
    }
}
```

---

### `BoundsScope`

```rust
// bounds/mod.rs
pub struct BoundsScope {
    frames: Vec<HashMap<u32, IntRange>>,  // stacké comme le scope de variables
}

impl BoundsScope {
    pub fn new() -> Self { Self { frames: vec![HashMap::new()] } }
    pub fn push(&mut self) { self.frames.push(HashMap::new()); }
    pub fn pop(&mut self) { self.frames.pop(); }

    pub fn bind_local(&mut self, id: LocalId, range: IntRange) {
        self.frames.last_mut().unwrap().insert(id.0, range);
    }

    pub fn constrain_hi(&mut self, id: LocalId, hi: i64) {
        // chercher dans tous les frames, du plus récent au plus ancien
        for frame in self.frames.iter_mut().rev() {
            if let Some(r) = frame.get_mut(&id.0) {
                r.hi = Some(r.hi.map(|e| e.min(hi)).unwrap_or(hi));
                return;
            }
        }
        // variable pas encore dans le scope de bornes → l'ajouter
        self.frames.last_mut().unwrap().insert(id.0, IntRange { lo: None, hi: Some(hi) });
    }

    pub fn constrain_lo(&mut self, id: LocalId, lo: i64) { /* symétrique */ }

    pub fn range_of(&self, id: LocalId) -> Option<IntRange> {
        for frame in self.frames.iter().rev() {
            if let Some(r) = frame.get(&id.0) { return Some(r.clone()); }
        }
        None
    }
}
```

---

## Intégration dans le sema existant

### `index_access`

**Fichier** : `crates/axle_sema/src/hir_builder/expr/collections.rs`

```rust
pub fn index_access(ctx: &mut LowerCtx, object: &AstExpression, index: &AstExpression, span: Span) -> HirExpr {
    let receiver = convert_expression(ctx, object);
    let idx      = convert_expression(ctx, index);

    if !idx.ty.is_integer() && !matches!(idx.ty, HirType::Unit | HirType::Error) {
        ctx.err(SemanticError::array_index_not_integer(&ctx.pretty_type(&idx.ty), span));
    }

    if let HirType::Array { size: ArraySize::Static(n), .. } = &receiver.ty {
        let idx_range = bounds::infer::infer_range(&idx, &ctx.bounds_scope);

        if !idx_range.is_valid_index(*n) {
            match (idx_range.lo, idx_range.hi) {
                (Some(lo), Some(hi)) => {
                    ctx.err(SemanticError::new(
                        ErrorCode::E0293,
                        format!("Index out of bounds: range [{}..{}[ exceeds array length {}", lo, hi, n),
                        span,
                    ));
                }
                _ => {
                    ctx.err(SemanticError::new(
                        ErrorCode::E0295,
                        format!(
                            "Cannot prove index is in bounds for array of length {}. \
                             Wrap in `if (i >= 0 && i < {})` to prove it.",
                            n, n
                        ),
                        span,
                    ));
                }
            }
        }
    }

    let ty = peel_indexable(&receiver.ty);
    ctx.make_expr(span, ty, HirExprKind::Index(HirIndexExpr {
        receiver: Box::new(receiver),
        idx: Box::new(idx),
    }))
}
```

### `for_of` — enregistrer le range de la variable d'induction

**Fichier** : `crates/axle_sema/src/hir_builder/stmt/loops.rs`

```rust
pub fn for_of(ctx: &mut LowerCtx, pattern: &ForPattern, iterable: &AstExpression, body: &AstBlock, span: Span) -> HirStmt {
    let iter_hir = expr::convert_expression(ctx, iterable);
    let elem_ty  = element_type_of(&iter_hir.ty);

    ctx.scope.push();
    ctx.bounds_scope.push();

    // Si l'iterable est un Range littéral → enregistrer les bornes
    if let HirExprKind::Range(range_expr) = &iter_hir.kind {
        if let (
            HirExprKind::IntLiteral(lo),
            HirExprKind::IntLiteral(hi),
            ForPattern::Identifier(name),
        ) = (&range_expr.start.kind, &range_expr.end.kind, pattern) {
            let id = peek_next_local_id(ctx);
            ctx.bounds_scope.bind_local(id, IntRange::from_range(*lo, *hi));
        }
    }

    let hir_pat  = bind_pattern(ctx, pattern, &elem_ty);
    let body_hir = lower_body_same_scope(ctx, body);

    ctx.bounds_scope.pop();
    ctx.scope.pop();
    ...
}
```

### `if_stmt` — propager les contraintes dans le bloc then

**Fichier** : `crates/axle_sema/src/hir_builder/stmt/if_stmt.rs`

```rust
pub fn if_stmt(ctx: &mut LowerCtx, condition: &AstExpression, then_block: &AstBlock, else_block: ...) {
    let cond_hir = expr::convert_expression(ctx, condition);

    ctx.bounds_scope.push();
    bounds::propagate::propagate_from_condition(&cond_hir, &mut ctx.bounds_scope);
    let then_hir = block::convert(ctx, then_block);
    ctx.bounds_scope.pop();

    // else branch — contraintes inverses (non implémenté en phase 1)
    ...
}
```

### `var_decl` — enregistrer le range des constantes locales

**Fichier** : `crates/axle_sema/src/hir_builder/stmt/var_decl.rs`

```rust
// Après avoir lowered l'initialiseur et alloué le local_id :
if let Some(init_expr) = &init {
    let range = bounds::infer::infer_range(init_expr, &ctx.bounds_scope);
    if range != IntRange::unknown() {
        ctx.bounds_scope.bind_local(local, range);
    }
}
```

### `LowerCtx` — ajouter le champ `bounds_scope`

**Fichier** : `crates/axle_sema/src/hir_builder/ctx.rs`

```rust
pub struct LowerCtx {
    // ... champs existants ...
    pub bounds_scope: BoundsScope,   // ← nouveau
}

impl LowerCtx {
    pub fn new() -> Self {
        Self {
            // ...
            bounds_scope: BoundsScope::new(),
        }
    }
}
```

---

## Fix `mem.rs`

Une fois le sema qui garantit la correction, `build_in_bounds_gep` devient une assertion **vraie** — plus un mensonge. Aucun changement de code nécessaire dans `mem.rs`. Le `inbounds` est maintenant légitime et aide LLVM à optimiser correctement.

---

## Nouveaux codes d'erreur

**Fichier** : `crates/axle_sema/src/error.rs`

```rust
E0293,  // Index littéral ou range prouvé hors bornes
E0294,  // Index négatif prouvé
E0295,  // Index non prouvable — demander un guard if
```

### Messages

```
error[E0293]: index out of bounds
  --> prog.axle:4:5
   |
 4 |     arr[5] = 99;
   |     ^^^^^^^^^^^ index 5 is not in 0..3 (array has length 3)

error[E0293]: index range exceeds array bounds
  --> prog.axle:7:9
   |
 7 |     arr[i] = i;
   |     ^^^^^^^^^^ loop range [0..15[ exceeds array length 10

error[E0295]: cannot prove index is in bounds
  --> prog.axle:11:5
   |
11 |     arr[i] = 99;
   |     ^^^^^^^^^^^ cannot prove `i` is in 0..10
   |
   = help: wrap the access in `if (i >= 0 && i < 10) { arr[i] = ...; }`
```

---

## Ce que l'utilisateur écrit

```axle
let arr : i32[10] = i32[10];

// ✅ for-of avec range ≤ taille
for (i of 0..10) { arr[i] = i; }

// ✅ index littéral valide
arr[0] = 1;
arr[9] = 1;

// ✅ variable locale constante
let idx : i32 = 7;
arr[idx] = 42;

// ✅ garde explicite
let i : i32 = readInput();
if (i >= 0 && i < 10) {
    arr[i] = 99;
}

// ✅ arithmétique prouvable
for (i of 0..5) { arr[i * 2] = i; }   // [0, 10[ ok

// ❌ E0293 — littéral hors bornes
arr[10] = 1;

// ❌ E0293 — range trop grand
for (i of 0..15) { arr[i] = i; }

// ❌ E0295 — index inconnu sans guard
let i : i32 = readInput();
arr[i] = 99;

// ❌ E0293 — arithmétique hors bornes
for (i of 0..5) { arr[i * 2 + 1] = i; }  // [1, 11[ dépasse 10
```

---

## Checklist d'implémentation

### Phase 1 — Infrastructure bounds (~3h)

- [ ] `axle_sema/src/hir_builder/bounds/mod.rs` — `IntRange`, `BoundsScope`
- [ ] `axle_sema/src/hir_builder/bounds/infer.rs` — `infer_range` : IntLiteral, Local, ArithBinary (Add, Mul, Sub)
- [ ] `axle_sema/src/hir_builder/bounds/propagate.rs` — `propagate_from_condition` : Lt, LtEq, Gt, GtEq, And
- [ ] `axle_sema/src/hir_builder/ctx.rs` — ajouter `bounds_scope: BoundsScope` sur `LowerCtx`
- [ ] `axle_sema/src/error.rs` — codes E0293, E0294, E0295

### Phase 2 — Intégration (~3h)

- [ ] `collections.rs` — `index_access` : infer + rejeter si non prouvable
- [ ] `loops.rs` — `for_of` : enregistrer le range de la variable d'induction
- [ ] `if_stmt.rs` — ouvrir un bounds_scope enrichi pour le bloc then
- [ ] `var_decl.rs` — enregistrer le range des locales à valeur littérale

### Phase 3 — Tests

- [ ] `arr[5]` sur `i32[3]` → E0293
- [ ] `arr[-1]` → E0294
- [ ] `for (i of 0..10) arr[i]` sur `i32[10]` → OK
- [ ] `for (i of 0..15) arr[i]` sur `i32[10]` → E0293
- [ ] `let i = readInput(); arr[i]` → E0295
- [ ] `if (i >= 0 && i < 10) { arr[i] = x; }` → OK
- [ ] `let i : i32 = 7; arr[i]` sur `i32[10]` → OK
- [ ] `for (i of 0..5) arr[i * 2]` sur `i32[10]` → OK
- [ ] `for (i of 0..5) arr[i * 2 + 1]` sur `i32[10]` → E0293

---

## Ce que ça garantit

À O0 comme à O3 : **zéro instruction de vérification dans le binaire final**. Le sema a prouvé la correction avant même que LLVM soit impliqué. `build_in_bounds_gep` est une assertion vraie. Le binaire est à la fois sûr et optimal — sans compromis entre les deux.
