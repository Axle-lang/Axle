# 02 — AST (`axle_ast`)

> **Layer** : L1 — Domain (types purs, zéro side-effect).
> **Crate** : `crates/axle_ast/`.
> **Dépendances** : `axle_common` (pour `NodeId`, `VectorizeHint`), `axle_diagnostics` (pour `Span`).
> **Pas de dépendance** : `axle_lexer` (R-07) ni aucune autre crate L2/L3/L4.

L'AST décrit la syntaxe parsée d'un programme Axle. Il est produit par `axle_parser` et consommé par `axle_sema` (qui le transforme en HIR — `axle_codegen` ne touche **jamais** l'AST). Toutes les structures sont `#[derive(Debug, Clone)]`.

---

## 1. Surface publique

`lib.rs` réexporte uniquement les types AST publics ; les modules internes (`declaration::function`, `expression::operators`, …) restent privés. Re-exports clés :

- Top-level : `Program`.
- Déclarations : `Declaration`, `DeclarationKind`, `FunctionDecl`, `VariableDecl`, `StructDecl`, `ClassDecl`, `InterfaceDecl`, `EnumDecl`, `TypeAliasDecl`, `ImplBlockDecl`, `Annotation`, `Visibility`, `Mutability`, `OwnershipKind`, `Parameter`, `GenericParam`, `StructField`, `ConstructorDecl`, `ClassMember`, `EnumVariant`, `InterfaceMethod`, `AnnotationArg`.
- Statements : `Statement`, `StatementKind`, `Block`, `MatchArm`, `SwitchCase`, `CatchClause`, `ResourceDecl`.
- Expressions : `Expression`, `ExpressionKind`, `BinaryOp`, `UnaryOp`, `FieldInit`, `LambdaBody`, `LambdaParam`, `StringPart`.
- Patterns : `Pattern`, `ForPattern`.
- Types : `AxleType`.
- Visiteur : `AstVisitor` + helpers `walk_*`.

Re-exports utilitaires depuis L1 : `NodeId`, `VectorizeHint` (depuis `axle_common`), `Span` (depuis `axle_diagnostics`).

> Les `Token` ne sont **pas** réexportés : faire dépendre `axle_ast` (L1) de `axle_lexer` (L2) violerait la couche. Les consommateurs qui ont besoin de tokens importent directement depuis `axle_lexer`.

---

## 2. Layout du crate

```
crates/axle_ast/src/
├── lib.rs                        # re-exports
├── program.rs                    # Program (root)
├── statement.rs                  # Statement / StatementKind / Block / MatchArm / SwitchCase / CatchClause / ResourceDecl
├── pattern.rs                    # Pattern / ForPattern
├── types.rs                      # AxleType + helpers (is_primitive, is_numeric, …)
├── declaration/
│   ├── mod.rs                    # Declaration, DeclarationKind, Visibility
│   ├── function.rs               # FunctionDecl, Parameter, GenericParam
│   ├── variable.rs               # VariableDecl, Mutability, OwnershipKind
│   ├── struct_decl.rs            # StructDecl, StructField
│   ├── class.rs                  # ClassDecl, ClassMember, ConstructorDecl
│   ├── interface.rs              # InterfaceDecl, InterfaceMethod
│   ├── enum_decl.rs              # EnumDecl, EnumVariant
│   ├── type_alias.rs             # TypeAliasDecl
│   ├── use_decl.rs               # UseDecl, UseTree, UseItem, PathSegment
│   ├── impl_block.rs             # ImplBlockDecl
│   └── annotation.rs             # Annotation, AnnotationArg
├── expression/
│   ├── mod.rs                    # Expression, ExpressionKind
│   ├── operators.rs              # BinaryOp, UnaryOp
│   ├── parts.rs                  # FieldInit, StringPart
│   └── lambda.rs                 # LambdaParam, LambdaBody
└── visitor/
    ├── mod.rs                    # trait AstVisitor + re-exports walk_*
    ├── walk_declarations.rs
    ├── walk_expressions.rs
    └── walk_statements.rs        # inclut StatementVisitor (helper finer-grained)
```

---

## 3. Invariants des nœuds

Tous les nœuds porteurs d'identité partagent trois champs canoniques :

| Champ | Type | Source |
|-------|------|--------|
| `span` | `Span` | rempli par le parser à partir des tokens |
| `id` | `NodeId` | alloué par le parser de manière monotone |
| `kind` | enum `*Kind` | shape sémantique |

**`NodeId` est unique par programme.** Le parser garantit cette unicité ; sema / codegen s'en servent comme clé pour les side-tables (types résolus, escape-info, …).

`Expression` porte en plus `resolved_type: Option<AxleType>` rempli **par sema** (None à la sortie du parser, Some après HIR-builder). Ce champ existe pour faciliter le surlignage LSP sur l'AST avant lowering ; le HIR a son propre champ de type.

`Declaration` porte `annotations: Vec<Annotation>` (ex : `@vectorize`, `@inline`, …). Les annotations attachées aux loops (`@vectorize`) vivent directement sur `StatementKind::ForLoop / ForOf / ForIn / While / DoWhile` via `vectorize_hint: Option<VectorizeHint>`.

---

## 4. Hiérarchie

### `Program`

```rust
struct Program { declarations: Vec<Declaration>, span: Span }
```

Racine. Pas de `NodeId` au top-level (le programme entier n'est pas adressable).

### `Declaration` / `DeclarationKind`

`DeclarationKind` est une enum exhaustive sur :

`Function | Variable | Struct | Class | Interface | Enum | TypeAlias | Use | ImplBlock`.

Chaque variante encapsule sa struct dédiée (`FunctionDecl`, `ClassDecl`, …). Détails clés :

- **`FunctionDecl`** : nom, params, return type, generics, `throws: Vec<AxleType>`, modifiers (`is_async`, `is_inline`, `is_static`, `is_native`, `visibility`), body `Option<Block>` (None = abstract / native).
- **`VariableDecl`** : nom, type optionnel, `Mutability` (`Const` / `Let`), `OwnershipKind` (`Owned`, `Shared`, `Borrowed`, `Auto`), `initializer: Option<Expression>`.
- **`StructDecl` / `ClassDecl`** : la différence clé est que `class` autorise constructeurs, méthodes, héritage simple (`extends`), interfaces multiples (`implements`), modificateurs (`abstract`, `final`). `struct` est plain-data.
- **`UseDecl`** : import path-based à la Rust (`use a::b::{X, Y as Z};`). `UseTree` modélise les sous-arbres.
- **`ImplBlockDecl`** : `impl TypeName { methods }` — méthodes attachées hors-class (utilisé pour étendre des types stdlib ou des structs).

### `Statement` / `StatementKind`

Variants (cf. `statement.rs`) : `VariableDecl`, `Expression`, `Return`, `If`, `ForLoop`, `ForOf`, `ForIn`, `While`, `DoWhile`, `Switch`, `Break`, `Continue`, `Defer`, `Unset`, `Free`, `Throw`, `SuperCall`, `TryCatch`, `TryResources`, `Synchronized`, `Block`, `Declaration` (declaration imbriquée).

> `match` n'est **pas** un `StatementKind` : c'est un `ExpressionKind::Match`. Une expression `match` au niveau statement est embarquée via `StatementKind::Expression(ExpressionKind::Match { … })`. Voir le commentaire de `ExpressionKind::Match`.

`Block { statements: Vec<Statement>, span }` — pas de `NodeId` (le bloc lui-même n'est pas adressable, ses enfants le sont).

### `Expression` / `ExpressionKind`

Catégories (cf. `expression/mod.rs`) :

- **Littéraux** : `IntLiteral`, `FloatLiteral`, `StringLiteral`, `CharLiteral`, `BoolLiteral`, `NullLiteral`, `StringInterpolation(Vec<StringPart>)`.
- **Identifiers** : `Identifier`, `This`.
- **Opérateurs** : `Binary`, `Unary` — `BinaryOp` / `UnaryOp` dans `operators.rs`.
- **Accès** : `FieldAccess`, `SafeFieldAccess` (`?.`), `IndexAccess`, `ScopedPath` (`A::B`).
- **Calls** : `FunctionCall { callee, args, generic_args }`, `MethodCall { object, method, args, generic_args }`.
- **Allocation** : `Malloc { target_type, count }`, `New { class_name, args, generic_args }`.
- **Compiler-inserted** (produits par sema, jamais par parser) : `ArenaAllocate`, `RefcountIncrement`, `RefcountDecrement`. Ces variantes existent pour préserver le shape AST quand sema réécrit `New` en allocation arena ou injecte des inc/dec de refcount.
- **Concurrency** : `Spawn(Expression)`, `AsyncBlock(Block)`, `Await { future, timeout }`.
- **Init** : `StructInit { name, fields: Vec<FieldInit> }`, `ArrayInit(Vec<Expression>)`, `ArrayRepeat { value, count }`, `TupleInit(Vec<Expression>)`.
- **Pointers** : `AddressOf`, `Dereference`.
- **Type ops** : `Cast { expr, target_type }`, `TypeCheck { expr, check_type }` — `!is` est encodé `Unary(LogicalNot, TypeCheck(...))`.
- **Ternary** : `Ternary { condition, then_expr, else_expr }`.
- **Lambda** : `Lambda { params: Vec<LambdaParam>, body: LambdaBody, is_async }`. `LambdaBody` est `Expr(Box<Expression>) | Block(Block)`.
- **Assignment** : `Assignment`, `CompoundAssignment { target, op, value }`, `PostIncrement` / `PostDecrement` / `PreIncrement` / `PreDecrement`.
- **`Match { value, arms: Vec<MatchArm> }`** : match-expression style Rust (avec `arms` comportant `pattern`, `guard: Option<Expression>`, `body: Expression`).
- **`Block(Block)`** : block-expression (pour bodies de match arm, etc.).
- **`Error`** : placeholder émis par le parser en mode recovery.

### `Pattern` / `ForPattern`

`Pattern` (utilisé par `MatchArm`) : `Variant { name, bindings }`, `Literal(Expression)`, `Binding(String)`, `Wildcard`, `Or(Vec<Pattern>)`, `Range { start, end, inclusive }`, `Struct { name, fields: Vec<(String, Pattern)> }`.

> `Pattern` ne dérive **pas** `PartialEq` (parce que `Pattern::Literal(Expression)` peut contenir `f64`). C'est intentionnel ; ne pas l'ajouter sans wrapper ordered-float.

`ForPattern` (utilisé par `ForOf` / `ForIn`) : `Identifier(String)` ou `Destructure(Vec<String>)` (ex : `for [k, v] of map.entries() { … }`).

### `AxleType`

Représentation **non-résolue** des types tels qu'écrits dans la source. Variants : `I8 | I16 | I32 | I64 | F32 | F64 | Boolean | Char | String | Void`, `Named { name, generic_args }`, `Pointer(Box<AxleType>)`, `Array { element_type, size: Option<u64> }`, `Nullable(Box<AxleType>)`, `Tuple(Vec<AxleType>)`, `Future(Box<AxleType>)`, `AsyncFuture(Box<AxleType>)`, `Range(Box<AxleType>)`, `Function { params, return_type, is_async, is_variadic }`, `Inferred`, `Error`.

Helpers `is_void`, `is_primitive`, `is_builtin`, `is_numeric`, `is_integer`, `is_float`, `is_future`, `as_future`. La résolution (lookup de `Named`, vérification de generics, etc.) est faite par sema.

`AxleType` implémente `Display` pour rendu humain dans les diagnostics.

### Ownership au niveau AST

Chaque `VariableDecl` / `Parameter` porte un `OwnershipKind` à 4 variantes : `Owned` (consommation, `own<T>`), `Shared` (refcount, `shared<T>`), `Borrowed` (lecture seule, défaut implicite des paramètres), `Default` (placeholder pré-résolution). Le parser le remplit à partir des modifiers placés *avant* le `: Type` (cf. `03-PARSER.md`). Sema propage la valeur dans le HIR (`HirParam.ownership`, `HirBinding.ownership`) où les walkers ownership (E0280 / E0281 / E0501–E0508) opèrent. Le modèle complet — interactions stack / arena / heap / shared, escape promotion — vit dans [`09-MEMORY.md`](09-MEMORY.md).

---

## 5. Visiteur

```rust
trait AstVisitor {
    fn visit_program(&mut self, program: &Program);
    fn visit_declaration(&mut self, decl: &Declaration);
    fn visit_function(&mut self, func: &FunctionDecl);
    fn visit_class(&mut self, _class: &ClassDecl) {}
    fn visit_struct(&mut self, _strct: &StructDecl) {}
    fn visit_interface(&mut self, _iface: &InterfaceDecl) {}
    fn visit_enum(&mut self, _enum_decl: &EnumDecl) {}
    fn visit_impl_block(&mut self, _impl_block: &ImplBlockDecl) {}
    fn visit_use(&mut self, _use_decl: &UseDecl) {}
    fn visit_statement(&mut self, stmt: &Statement);
    fn visit_expression(&mut self, expr: &Expression);
    fn visit_type(&mut self, ty: &AxleType);
    fn visit_block(&mut self, block: &Block);
    fn visit_pattern(&mut self, _pattern: &Pattern) {}
    fn visit_annotation(&mut self, _annotation: &Annotation) {}
}
```

Helpers libres dans `visitor/walk_*.rs` :

- `walk_program`, `walk_declaration`, `walk_function`, `walk_class`, `walk_struct`, `walk_interface`, `walk_enum`, `walk_impl_block`, `walk_annotation`.
- `walk_statement`, `walk_block`, `walk_pattern`, `walk_stmt_tree`, `walk_stmt_tree_with_recursion`.
- `walk_expression`, `walk_type`.

Le module `walk_statements` expose aussi `StatementVisitor`, un trait plus fin pour les passes qui ne s'intéressent qu'aux statements (utilisé par certains analyseurs sema legacy en cours de retrait).

> AST visitors ne sont **pas** mutables ; leur usage en sema est limité à la collecte d'erreurs et au build du HIR. Les transformations vivent dans le HIR (cf. `axle_hir::HirVisitMut`).

---

## 6. Intégration avec le pipeline

```
Vec<SpannedToken>  ── axle_parser::parse ──▶  Program (AST)
                                                   │
                                                   ▼
                                       axle_sema::analyze(&Program, &[Declaration])
                                                   │
                                                   ▼
                                              HirProgram
                                                   │
                                                   ▼
                                       axle_codegen::compile_hir_to_binary
```

- Le **parser** alloue les `NodeId` et remplit les `span`.
- **Sema** lit l'AST + un slice de `Declaration` stdlib pré-parsées, produit un `HirProgram`. Il peut renseigner `Expression::resolved_type` au passage (utile pour LSP).
- **Codegen** ne consomme que le HIR. R-06 : aucune dépendance Cargo `axle_ast`.

---

## 7. Tests

Chaque module porte ses propres tests `#[cfg(test)]` :

- `program.rs`, `statement.rs`, `pattern.rs`, `types.rs` (smoke tests sur les helpers).
- `expression/tests.rs`, `declaration/tests.rs` (assemblage d'AST).

Les tests d'intégration AST → parser vivent dans `crates/axle_parser/`. L'AST en lui-même n'a pas besoin de fixtures lourdes : c'est un type, pas un comportement.

---

## 8. Critères de validation

- [ ] `cargo build -p axle_ast` sans erreur.
- [ ] `cargo test -p axle_ast` passe.
- [ ] `Cargo.toml` ne déclare que `axle_common` + `axle_diagnostics` (R-01).
- [ ] Aucun `Token` réexporté ni importé (R-07 — `axle_ast` reste L1).
- [ ] Tous les `*Kind` sont exhaustifs : ajouter une variante doit casser la compilation des walkers.
- [ ] Tout nouveau nœud porteur d'identité expose `span: Span` + `id: NodeId`.

---

**Suite** → [03-PARSER.md](03-PARSER.md).
