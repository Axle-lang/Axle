# Axle — Audit Sema & Bug i64

> **Périmètre** : `axle_sema`, `axle_codegen/src/hir_codegen/assignment.rs`, `axle_codegen/src/hir_codegen/ops.rs`  
> **Ce document** : root cause du bug i64 + lacunes sema identifiées, chacune avec fichier exact et fix concret

---

## Partie 1 — Root cause du bug i64

### 1.1 `assign` en codegen — aucune coercition de type avant `build_store`

**Fichier** : `crates/axle_codegen/src/hir_codegen/assignment.rs`

```rust
// assignment.rs — assign()
pub(super) fn assign<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    value: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = lvalue_ptr(cg, target)?;
    let v = cg.lower_expr(value)?;
    cg.builder.build_store(ptr, v)?;  // ← store i32 dans un slot i64 → UB silencieux
    Ok(v)
}
```

Quand sema émet `let n : i64 = start` où `start` est un paramètre `i32`, le HIR a `ty: I64`, `init: I32_expr`. Codegen appelle `lower_expr(init)` → `i32` LLVM, puis tente `build_store(ptr_i64, i32_val)`. LLVM accepte ça silencieusement dans certaines configurations et produit du code qui lit des bits incorrects. La variable `n` contient alors une valeur tronquée/corrompue, et toute arithmétique ou comparaison dessus est fausse.

**Fix** : dans `lower_variable_decl` et dans `assign`, coercer la valeur à la largeur du slot cible avant le store :

```rust
// assignment.rs — assign() corrigé
pub(super) fn assign<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirLValue,
    value: &HirExpr,
    target_ty: &HirType,  // ← ajouter le type cible
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let ptr = lvalue_ptr(cg, target)?;
    let v = cg.lower_expr(value)?;
    // Coercer la valeur à la largeur du slot avant store
    let v = super::numeric::coerce_numeric(cg, v, target_ty)?;
    cg.builder.build_store(ptr, v)?;
    Ok(v)
}
```

Et dans `lower_variable_decl` (dans `stmt.rs`) :

```rust
// stmt.rs — lower_variable_decl
fn lower_variable_decl<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    local: u32,
    name: &str,
    ty: &HirType,
    init: Option<&HirExpr>,
) -> Result<(), CodegenError> {
    let llvm_ty = cg.type_mapper.map(ty)?;
    let ptr = cg.build_entry_alloca(llvm_ty, name)?;
    cg.state.locals.insert(local, ptr);
    if let Some(init_expr) = init {
        let v = cg.lower_expr(init_expr)?;
        let v = super::numeric::coerce_numeric(cg, v, ty)?;  // ← sext/trunc si besoin
        cg.builder.build_store(ptr, v)?;
    }
    Ok(())
}
```

---

### 1.2 `compound` en codegen — `l` et `r` pas alignés en largeur

**Fichier** : `crates/axle_codegen/src/hir_codegen/assignment.rs`

```rust
// assignment.rs — compound()
let l = current.into_int_value();   // ← i64 si la variable est i64
let r = rhs.into_int_value();       // ← i32 si le RHS est un littéral
let out: IntValue<'ctx> = match op {
    ArithOp::Div => b.build_int_signed_div(l, r, labels::LL_CPD)?,  // i64 sdiv i32 → CRASH
    ArithOp::Mod => b.build_int_signed_rem(l, r, labels::LL_CPD)?,  // idem
    ...
};
```

`build_int_signed_div` et `build_int_signed_rem` requièrent deux opérandes de même largeur. `i64 sdiv i32` est invalide LLVM IR — selon la version, inkwell crash ou émet de l'IR malformé qui produit un comportement indéfini à l'exécution.

**Fix** : aligner les largeurs avant l'opération, miroir de `ops::arith_int` :

```rust
// assignment.rs — compound() corrigé
let llvm_ty = cg.type_mapper.map(result_ty)?;
let current = cg.builder.build_load(llvm_ty, ptr, labels::LL_CPD_LOAD)?;
let rhs_v = cg.lower_expr(value)?;
// Aligner les deux opérandes sur result_ty
let current = super::numeric::coerce_numeric(cg, current, result_ty)?;
let rhs_v   = super::numeric::coerce_numeric(cg, rhs_v,   result_ty)?;
let l = current.into_int_value();
let r = rhs_v.into_int_value();
// ... suite inchangée
```

---

### 1.3 Guard de sécurité dans `ops::arith_int` et `ops::cmp`

**Fichier** : `crates/axle_codegen/src/hir_codegen/ops.rs`

Même si `coerce_numeric` est appelé en amont, ajouter un guard défensif qui détecte un mismatch de largeur et émet un `sext` plutôt que de laisser inkwell planter :

```rust
// ops.rs — arith_int() avec guard
fn arith_int<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    op: ArithOp,
    mut l: IntValue<'ctx>,
    mut r: IntValue<'ctx>,
) -> Result<IntValue<'ctx>, CodegenError> {
    // Guard : aligner les largeurs si coerce_numeric n'a pas suffi
    let b = &cg.builder;
    if l.get_type().get_bit_width() < r.get_type().get_bit_width() {
        l = b.build_int_s_extend(l, r.get_type(), "sext.guard")?;
    } else if r.get_type().get_bit_width() < l.get_type().get_bit_width() {
        r = b.build_int_s_extend(r, l.get_type(), "sext.guard")?;
    }
    Ok(match op {
        ArithOp::Add => b.build_int_add(l, r, labels::LL_ADD)?,
        ArithOp::Sub => b.build_int_sub(l, r, labels::LL_SUB)?,
        ArithOp::Mul => b.build_int_mul(l, r, labels::LL_MUL)?,
        ArithOp::Div => b.build_int_signed_div(l, r, labels::LL_SDIV)?,
        ArithOp::Mod => b.build_int_signed_rem(l, r, labels::LL_SREM)?,
    })
}
```

Appliquer le même guard dans `cmp` pour `build_int_compare`.

---

## Partie 2 — Lacunes du sema

### 2.1 Mutation d'une variable `const` non vérifiée

**Fichier** : `crates/axle_codegen/src/hir_codegen/assignment.rs` + `crates/axle_sema/src/hir_builder/expr/lvalue.rs`

Le champ `mutability: Mutability` existe sur `Symbol` dans le scope, mais `lvalue::convert` ne vérifie jamais si la cible est `Mutability::Immutable` avant d'émettre un `HirLValue`.

```rust
// lvalue.rs — chemin Local actuel
ExpressionKind::Identifier(name) => {
    let sym = ctx.scope.lookup(name)?;
    match sym.kind {
        SymbolKind::Local(id) => HirLValue::Local(id),  // ← mutability jamais vérifiée
        ...
    }
}
```

**Code qui devrait être rejeté** :
```axle
fn main() : void {
    const x : i32 = 5;
    x = 10;   // ← compile aujourd'hui — devrait être E0004
}
```

**Fix** : dans `lvalue::convert`, vérifier `sym.mutability` avant d'émettre :

```rust
// lvalue.rs — après lookup
if sym.mutability == Mutability::Immutable {
    ctx.err(SemanticError::new(
        ErrorCode::E0004,
        format!("Cannot assign to immutable variable `{}`", name),
        span,
    ));
}
```

---

### 2.2 Division par zéro littérale non détectée

**Fichier** : `crates/axle_sema/src/hir_builder/expr/arith_binary.rs`

Quand les deux opérandes sont des littéraux entiers et que le RHS est `0` avec `Div` ou `Mod`, sema ne dit rien. Le binaire produit un `sdiv i32 5, 0` → crash à l'exécution avec SIGFPE.

```axle
fn main() : void {
    let x : i32 = 5 / 0;   // ← compile, crash à l'exécution
}
```

**Fix** : dans `arith_binary::check`, après avoir résolu les opérandes, détecter le cas zéro littéral :

```rust
// arith_binary.rs — check()
if matches!(op, ArithOp::Div | ArithOp::Mod) {
    if let HirExprKind::IntLiteral(0) = &rhs.kind {
        ctx.err(SemanticError::new(
            ErrorCode::E0001,
            "Division by zero".to_string(),
            span,
        ));
    }
    if let HirExprKind::FloatLiteral(v) = &rhs.kind {
        if *v == 0.0 {
            ctx.err(SemanticError::new(
                ErrorCode::E0001,
                "Division by zero".to_string(),
                span,
            ));
        }
    }
}
```

---

### 2.3 Code mort après `return` non signalé

**Fichier** : `crates/axle_sema/src/hir_builder/stmt/block.rs`

Le codegen détecte `current_block_is_terminated()` et arrête l'émission silencieusement. Mais sema ne walk pas les statements après un `Return` pour signaler à l'utilisateur que son code ne s'exécutera pas.

```axle
fn compute(x : i32) : i32 {
    return x * 2;
    let y : i32 = x + 1;   // ← jamais exécuté, aucun warning
    return y;
}
```

**Fix** : dans `block::convert`, après avoir rencontré un `Return` / `Throw` / `Break` / `Continue`, signaler les statements suivants avec un warning :

```rust
// block.rs — convert()
let mut terminated = false;
for stmt in &block.statements {
    if terminated {
        ctx.warn(SemanticWarning::unreachable_code(stmt.span));
        // continuer de lower pour accumuler d'autres erreurs
    }
    let hir_stmt = convert_statement(ctx, stmt);
    if is_terminator(&hir_stmt) {
        terminated = true;
    }
    stmts.push(hir_stmt);
}
```

---

### 2.4 Variable d'itération `for-of` déclarée mutable alors qu'elle ne devrait pas l'être

**Fichier** : `crates/axle_sema/src/hir_builder/stmt/loops.rs`

Dans `bind_pattern`, la variable de boucle est déclarée `Mutability::Mutable` :

```rust
// loops.rs — bind_pattern
ctx.scope.declare(
    name.clone(),
    Symbol {
        kind: SymbolKind::Local(id),
        ty: elem_ty.clone(),
        mutability: axle_ast::Mutability::Mutable,  // ← devrait être Immutable
    },
);
```

Cela permet d'écrire `iter = 999` dans le corps de `for (iter of 0..10)` sans aucune erreur, ce qui est trompeur — la valeur écrite est perdue à l'itération suivante (l'induction variable LLVM est dans un registre phi, pas dans la variable de boucle).

**Fix** : déclarer la variable d'itération `Immutable` et laisser E0004 rejeter toute tentative de modification.

---

### 2.5 Overflow silencieux sur arithmétique littérale

**Fichier** : `crates/axle_sema/src/hir_builder/expr/arith_binary.rs`

Les littéraux individuels sont rangechecked (`E0001` si `let x : i8 = 1000`), mais leur combinaison ne l'est pas :

```axle
let x : i8 = 100 + 100;   // 100 tient dans i8, mais 200 ne tient pas → compile, overflow silencieux
```

**Fix** : dans `arith_binary::check`, quand les deux opérandes sont des `IntLiteral`, évaluer le résultat et le valider contre la `result_ty` cible (si connue via le contexte de déclaration) :

```rust
// arith_binary.rs — check(), ajout après la construction du nœud HIR
if let (HirExprKind::IntLiteral(l), HirExprKind::IntLiteral(r)) = (&lhs.kind, &rhs.kind) {
    if let Some(result_val) = eval_const_int(op, *l, *r) {
        if let Some(range) = sized_int_range(&ty) {
            if result_val < range.0 || result_val > range.1 {
                ctx.err(SemanticError::new(
                    ErrorCode::E0001,
                    format!("Constant expression {} overflows type {}", result_val, pretty_type(&ty)),
                    span,
                ));
            }
        }
    }
}
```

---

### 2.6 Paramètre dupliqué : diagnostic émis mais compilation continue

**Fichier** : `crates/axle_sema/src/hir_builder/function.rs`

```rust
// function.rs — lower_param()
if ctx.scope.has_in_top_frame(&p.name) {
    ctx.err(SemanticError::duplicate_parameter(&p.name, p.span));
}
// … puis on enregistre quand même le paramètre en double
ctx.scope.declare(p.name.clone(), Symbol { ... });
```

Le paramètre en double est déclaré malgré l'erreur, écrasant le premier. Les références au nom dans le corps résolvent vers le deuxième param, qui peut avoir un `ParamId` différent. Si codegen accède au premier par son `ParamId`, le slot n'existe pas → `internal_err`.

**Fix** : après `ctx.err(...)`, ne pas appeler `ctx.scope.declare` pour le paramètre dupliqué. Retourner un `HirParameter` avec un `ParamId` invalide sentinel, ou skipper entièrement l'enregistrement :

```rust
if ctx.scope.has_in_top_frame(&p.name) {
    ctx.err(SemanticError::duplicate_parameter(&p.name, p.span));
    // Ne pas déclarer dans le scope — le premier param reste visible
    return HirParameter { id: ctx.alloc_param_id(), name: p.name.clone(), ty, ownership: p.ownership, span: p.span };
}
ctx.scope.declare(p.name.clone(), Symbol { ... });
```

---

### 2.7 `bool_condition` ne couvre pas `for-of` et `switch`

**Fichier** : `crates/axle_sema/src/hir_builder/flow/bool_condition.rs`

```rust
// bool_condition.rs — BoolConditionChecker::visit_stmt
HirStmtKind::If(i)     => require_bool(&i.condition, "if", ...),
HirStmtKind::While(w)  => require_bool(&w.condition, "while", ...),
HirStmtKind::DoWhile(dw) => require_bool(&dw.condition, "do-while", ...),
HirStmtKind::ForLoop(fl) => { if let Some(c) = &fl.condition { require_bool(c, "for", ...) } }
// ← ForOf et Switch absents
```

Le checker ignore `ForOf` (dont l'iterable n'est pas une condition bool, mais les sous-expressions du corps peuvent contenir des conditions non-bool) et `Switch` (dont la valeur matchée n'est pas vérifiée).

**Fix** : ajouter les arms manquants et recurser explicitement dans les corps `ForOf` et `ForIn` :

```rust
HirStmtKind::ForOf(s) => {
    // La condition n'est pas booléenne ici mais on recurse dans le corps
    walk_hir_block(self, &s.body);
    return;  // éviter le walk_hir_stmt qui redescend dedans
}
```

---

## Ordre d'implémentation recommandé

```
1. §1.1 — coerce_numeric dans lower_variable_decl   (~30 min, bloque bug i64)
2. §1.2 — aligner largeurs dans compound            (~30 min, bloque bug i64)
3. §1.3 — guard dans arith_int + cmp               (~20 min, défense en profondeur)
4. §2.1 — vérifier mutability dans lvalue::convert  (~45 min, correctness)
5. §2.2 — division par zéro littérale              (~30 min, UX)
6. §2.6 — param dupliqué ne pas re-déclarer        (~20 min, correctness)
7. §2.3 — unreachable code warning                 (~1h)
8. §2.4 — for-of var immutable                     (~20 min)
9. §2.5 — overflow literal arithmetic              (~1h)
10. §2.7 — bool_condition ForOf + Switch           (~30 min)
```

---

## Test minimal pour valider §1.1 + §1.2

```axle
fn collatz(start : i32) : i32 {
    let n : i64 = start;
    let steps : i32 = 0;
    let two  : i64 = 2;
    let three : i64 = 3;
    let one  : i64 = 1;
    while (n != one) {
        if (n % two == 0) {
            n = n / two;
        } else {
            n = n * three + one;
        }
        steps = steps + 1;
    }
    return steps;
}

fn main() : void {
    println(collatz(27));    // attendu : 111
    println(collatz(871));   // attendu : 178
    println(collatz(6171));  // attendu : 261
}
```

Si ces trois valeurs sont correctes, les bugs i64 `%`, `/`, `!=` sont résolus.
