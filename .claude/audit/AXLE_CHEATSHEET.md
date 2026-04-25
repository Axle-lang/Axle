# Axle — Migration Cheatsheet

> Référence courte. Pour les détails, voir
> `AXLE_REARCHITECTURE.md` (rapport complet) et
> `AXLE_PROTOTYPE_CODE.md` (code Rust prototype).

## TL;DR

40 problèmes catalogués (8 S1, 19 S2, 13 S3). Cause racine
unique : **god objects mutables** (`SemaCtx`, `HirCodegen`)
dont les invariants sont *documentés* mais pas *typés*.

Solution : faire encoder par le compilateur Rust ce qui est
aujourd'hui une convention orale.

## Les 8 problèmes critiques (S1)

| ID    | Problème                                                | Fix                                       |
| ----- | ------------------------------------------------------- | ----------------------------------------- |
| P-08  | Forward references silencieusement bugées               | `IdTable + SignatureTable` typés          |
| P-12  | `Span` indistinct (réel/hérité/synthétique)             | Enum `Source` / `Inherited` / `RuntimeSynth` |
| P-13  | Span composé hérité du parent au lieu d'être calculé    | `lhs.span.merge(rhs.span)` systematique   |
| P-14  | Span `self` synthétique sans rattachement utilisable    | `Span::Inherited { reason: SelfInjection }` |
| P-15  | Span synthétique en codegen → erreur internal sans source | `Span::RuntimeSynth { function }` toujours rattaché |
| P-17  | `mut<T>` purement cosmétique                            | Check transitif côté caller                |
| P-18  | `own<T>` non transitif aux call sites                   | Flow-sensitive ownership tracker           |
| P-29  | ~25 unwrap/expect en code de prod                       | Clippy custom lint + `?` partout           |
| P-38  | `CastKind::Reinterpret` fallback silencieux             | Erreur explicite si type-mismatch          |

## Les 6 vagues de migration

| Vague | Durée    | Quoi                                       | Backstop                                   |
| ----- | -------- | ------------------------------------------ | ------------------------------------------ |
| 1     | 2-3 j    | `axle_diagnostics`, `Span` enum            | Tests workspace                            |
| 2     | 4-5 j    | Découplage `SemaCtx` → contextes typés     | Snapshot HIR `insta`                       |
| 3     | 3-4 j    | Split thématiques (string/arith, flow×4)   | Coverage table                             |
| 4     | 5-7 j    | Ownership dur (own transitif, free balance) | Nouveaux samples + tests legacy verts     |
| 5     | 3-4 j    | Découplage `HirCodegen` → LlvmCtx + EmitState | Binaire-equivalence                     |
| 6     | 1-2 j   | Layer enforcement + doc sync               | Doc-test                                   |

**Total** : ~3-4 semaines.

## Règles d'or à enforcer dès la vague 1

```bash
# Aucun Span::dummy() en prod
! grep -rn 'Span::dummy()' --include='*.rs' \
    crates/axle_{codegen,sema}/src | grep -v test

# Aucun {:?} sur un type en diagnostics
! grep -rn 'format!("{:?}".*\(\.ty\|return_type\|expected\)' \
    --include='*.rs' crates/axle_{codegen,sema}/src | grep -v test

# Codegen ne dépend pas de axle_ast / axle_sema
tools/check_layers.sh
```

## Pattern « avant / après » pour les sites typiques

### Span dans un nœud composé

```rust
// AVANT (dans expr/arith_binary.rs)
ctx.make_expr(span, ty, HirExprKind::ArithBinary { … })
//            ^^^^ span hérité du Binary AST

// APRÈS
let span = lhs.span.merge(rhs.span);   // ★ calculé
HirExpr::new(ctx.alloc_node_id(), span, ty, kind)
```

### Span synthétique en codegen

```rust
// AVANT (concurrency.rs)
HirStmt::new(HirStmtKind::Return(Some(and)), Span::dummy())
//                                            ^^^^^^^^^^^^

// APRÈS
HirStmt::new(
    HirStmtKind::Return(Some(and)),
    Span::RuntimeSynth { function: state.current_fn_span },
)
```

### Diagnostic avec type

```rust
// AVANT
ctx.err(SemanticError::return_expr_type_mismatch(
    &format!("{:?}", self.expected),
    &format!("{:?}", e.ty),
    e.span,
));
// ^ donne : "expected HeapOwned(User(TypeId(3))) found I32"

// APRÈS
let exp = ctx.pretty_type(self.expected);
let got = ctx.pretty_type(&e.ty);
ctx.diag.push(Diagnostic::error(
    ErrorCode::E0109,
    format!("Return type mismatch: expected `{exp}`, got `{got}`"),
    e.span,
));
// ^ donne : "Return type mismatch: expected `Point*`, got `i32`"
```

### `current_class` save-restore non-RAII

```rust
// AVANT (function_builder.rs)
let prev = pin_class.map(|c| ctx.current_class.replace(c));
let body = block::convert(ctx, body);
if let Some(p) = prev { ctx.current_class = p; }
// ^ si block::convert retourne ? sans restaurer = bug latent

// APRÈS — `class` vit dans LowerCtx, pas mutation de ctx
let inner = LowerCtx { class: pin_class, ..ctx.fork() };
let body  = block::convert(&mut inner, body);
// inner.class est dropped à la fin — pas de fuite possible
```

### Fallback silencieux dans cast

```rust
// AVANT (casts.rs Reinterpret)
CastKind::Reinterpret => match (v, target_ty) {
    (Int, Int) | (Float, Float) => bitcast(v, target_ty),
    _ => v,   // ★ silencieux, possiblement UB
},

// APRÈS
CastKind::Reinterpret => match (v, target_ty) {
    (Int(_), Int(_)) | (Float(_), Float(_)) => bitcast(v, target_ty),
    (Ptr(_), Ptr(_)) => v,   // pointeurs opaques post-LLVM 15
    _ => return Err(internal_err(msg::reinterpret_type_mismatch(v, target_ty))),
},
```

## Re-numérotation des codes d'erreur

| Ancien | Nouveau | Sens                                  |
| ------ | ------- | ------------------------------------- |
| E0001  | E0101   | Type mismatch                         |
| E0002  | E0102   | Undefined variable                    |
| E0003  | E0201   | Duplicate declaration                 |
| E0004  | E0202   | Cannot assign to immutable            |
| E0005  | E0401   | Unhandled exception                   |
| E0006  | E0108   | Wrong argument count                  |
| E0008  | E0301   | Break outside loop                    |
| E0009  | E0109   | Return type mismatch                  |
| E0013  | E0302   | Continue outside loop                 |
| E0014  | E0103   | Undefined type                        |
| E0015  | E0106   | Method not found                      |
| E0016  | E0107   | Field not found                       |
| E0017  | E0104   | Undefined namespace                   |
| E0018  | E0105   | Callee not callable                   |
| E0280  | E0501   | own<T> consumed multiple times        |
| E0281  | E0502   | mut<T> never mutated                  |
| E0282  | E0503   | Refcount on non-refcounted            |

Ajouts :
- E0110 : non-bool condition (extrait de l'ex-E0001)
- E0203 : visibility violation
- E0303-E0305 : missing return / range outside for-of
- E0402-E0403 : throw on non-throwable / catch on non-class
- E0504-E0508 : nouveaux checks ownership
- W0101-W0103 : warnings (unreachable, unused, dead)

## Fichiers à éliminer en fin de migration

```
crates/axle_sema/src/hir_builder/
├── ctx.rs                    → ctx/{collect,resolve,lower,check}.rs
├── passes.rs                 → collect/, resolve/, lower/
├── declaration_visitor.rs    → split par phase
├── flow.rs                   → 4 fichiers sous check/flow/
├── return_type.rs            → check/types/return_expr.rs
├── range_check.rs            → check/range.rs
└── stdlib_class.rs           → 4 fichiers sous resolve/

crates/axle_codegen/src/hir_codegen/
├── mod.rs::HirCodegen        → ctx::{LlvmCtx, EmitState}
└── pending.rs                → vide les variants déplacés en sema
```

## Un fichier = une responsabilité

Règle : chaque fichier .rs sous `lower/expr/`, `lower/stmt/`,
`emit/expr/`, `emit/stmt/`, `check/*` ne contient **qu'un seul
thème**.

| Fichier                    | Contenu autorisé                            |
| -------------------------- | ------------------------------------------- |
| `lower/expr/arith.rs`      | `+ - * / %` (numériques uniquement)         |
| `lower/expr/string.rs`     | `concat`, `interpolation`                    |
| `lower/expr/cmp.rs`        | `== != < <= > >=`                            |
| `lower/expr/logic.rs`      | `&& \|\|`                                    |
| `lower/expr/bit.rs`        | `& \| ^ << >>`                               |
| `lower/expr/range.rs`      | `..` `..=`                                   |
| `lower/expr/access.rs`     | `.field`, `?.field`, `[idx]`, `&`, `*`       |
| `lower/expr/concurrency.rs`| `spawn`, `await`, `async`                    |
| `lower/expr/calls.rs`      | function call, method call                   |
| `lower/expr/allocation.rs` | `new`, arena, malloc, struct init            |
| `lower/expr/control.rs`    | `block`, `ternary`, `if-as-expr`             |
| `lower/expr/match_.rs`     | `match`                                      |
| `lower/expr/lambda.rs`     | `fn(x) -> y`                                 |
| `check/flow/break.rs`      | E0301 break                                  |
| `check/flow/continue_.rs`  | E0302 continue                               |
| `check/flow/return_.rs`    | E0303 missing return / E0304 missing value   |
| `check/flow/unreachable.rs`| W0101                                         |
| `check/types/assign.rs`    | E0101 type mismatch dans var_decl/assign     |
| `check/types/cond.rs`      | E0110 non-bool                               |
| `check/types/call.rs`      | E0101 type mismatch dans args                |
| `check/types/return_.rs`   | E0109 return expr type                       |
| `check/ownership/consume.rs` | E0501                                      |
| `check/ownership/mutate.rs`  | E0502                                      |
| `check/ownership/transit.rs` | E0504                                      |
| `check/ownership/free.rs`    | E0506 / E0507                              |
| `check/ownership/refcount.rs`| E0503 / E0508                              |

## Tests à imposer en CI

```
cargo build --workspace
cargo test --workspace
cargo clippy --workspace -- -D warnings
cargo fmt --check
tools/check_layers.sh
tools/check_no_dummy_span.sh
tools/check_no_debug_format_in_diag.sh
cargo test snapshot_hir       # nouveau, dès vague 2
cargo test integration_samples # existant, ne doit jamais régresser
cargo test compile_fail_codes  # nouveau, vérifie que chaque sample compile_fail
                                # produit le bon code d'erreur
```

## Anti-patterns à proscrire (linter custom)

1. `panic!()` / `unwrap()` / `expect()` en code non-test → `?` ou `Diagnostic`.
2. `Span::dummy()` → variant explicite `Source` / `Inherited` / `RuntimeSynth`.
3. `format!("{:?}", ty)` dans diagnostic → `pretty_type`.
4. `_ => …` dans un dispatcher AST/HIR → arm explicite par variant.
5. Multi-line `format!(` dans `Diagnostic::error/...` → factory dédiée.
6. `cg.builder.build_alloca` → `cg.build_entry_alloca` (sauf en
   prélude entry block, déjà couvert par le helper).
7. Mutation de `ctx.current_class` save/restore → recréer un
   `LowerCtx` enfant.
8. Lecture d'une signature via `program.functions[fid].return_type`
   pendant la phase 3 → utiliser `sig_table.fn_return_types[fid]`.
   (Une seule source de vérité par phase.)

## Quand commencer ?

Vague 1 demain. C'est la moins risquée et donne immédiatement
la meilleure UX (spans propres + diagnostics lisibles), donc le
plus haut signal/effort.
