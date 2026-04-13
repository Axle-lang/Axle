# Proposition d'Architecture Nouvelle : Axle Sema & Codegen Restructurés

## 🎯 Vision

Remplacer un système fragmenté par une **pipeline claire à 5 étapes** avec des limites nettes, du contexte explicite, et des IDs stables.

```
Source Code
    ↓
[LEXER/PARSER] → AST
    ↓
┌──────────────────────────────────────┐
│ STAGE 1: DECLARATION INDEXING        │  ← NEW: Pass 0 rapide
│ (Linear scan, no inference)          │
└──────────────────────────────────────┘
    ↓ DeclarationIndex
┌──────────────────────────────────────┐
│ STAGE 2: SYMBOL RESOLUTION           │  ← Refactorisé
│ (Scope building, name binding)       │
└──────────────────────────────────────┘
    ↓ ResolvedSymbols
┌──────────────────────────────────────┐
│ STAGE 3: TYPE INFERENCE              │  ← Amélioré
│ (Full type inference, validation)    │
└──────────────────────────────────────┘
    ↓ TypedAST (IR Symbolique)
┌──────────────────────────────────────┐
│ STAGE 4: SEMANTIC VALIDATION         │  ← NEW
│ (Catch late-phase errors)            │
└──────────────────────────────────────┘
    ↓ ValidatedAST
┌──────────────────────────────────────┐
│ STAGE 5: LLVM CODE GENERATION        │  ← Utilise IR Symbolique
│ (Direct to IR via stable IDs)        │
└──────────────────────────────────────┘
    ↓ LLVM Module
```

---

## 📁 Nouvelle Structure de Fichiers

### **axle_sema (Refactorisée)**

```
crates/axle_sema/
├── src/
│   ├── lib.rs
│   │
│   ├── context.rs                    [NEW]
│   │   └── SemanticContext
│   │       ├── current_scope()
│   │       ├── push_scope()
│   │       ├── pop_scope()
│   │       └── lookup_symbol()
│   │
│   ├── declaration_index.rs          [NEW]
│   │   └── Pass 0: Fast declaration scan
│   │       ├── index_declarations()
│   │       ├── DeclarationIndex
│   │       └── get_declaration(name)
│   │
│   ├── symbol_resolution.rs          [REFACTORED]
│   │   └── Pass 1: Symbol binding
│   │       ├── resolve_symbols()
│   │       ├── ResolvedSymbols
│   │       ├── SymbolEntry
│   │       └── SymbolVisibility
│   │
│   ├── type_inference/               [RESTRUCTURED]
│   │   ├── mod.rs
│   │   │   └── Pass 2: Type inference
│   │   ├── literals.rs               [NEW - Split out]
│   │   │   └── infer_literal_type()
│   │   ├── identifiers.rs            [NEW - Split out]
│   │   │   └── infer_identifier_type()
│   │   ├── binary_ops.rs             [NEW - Split out]
│   │   │   └── infer_binary_op_type()
│   │   ├── calls.rs                  [NEW - Split out]
│   │   │   └── infer_call_type()
│   │   ├── field_access.rs           [NEW - Split out]
│   │   │   └── infer_field_type()
│   │   ├── assignments.rs            [NEW - Split out]
│   │   │   └── infer_assignment_type()
│   │   └── unifier.rs                [NEW - Type unification]
│   │       └── Type unification rules
│   │
│   ├── validation/                   [NEW - Pass 3]
│   │   ├── mod.rs
│   │   │   └── validate_types()
│   │   ├── return_types.rs
│   │   │   └── check_all_paths_return()
│   │   ├── null_safety.rs
│   │   │   └── check_null_dereference()
│   │   ├── initialization.rs
│   │   │   └── check_initialization()
│   │   └── bounds.rs
│   │       └── check_array_bounds()
│   │
│   ├── symbol_table.rs               [KEEP & REFACTOR]
│   │   └── SymbolTablev2
│   │       ├── lookup_by_id()        [NEW]
│   │       ├── lookup_in_scope()     [NEW]
│   │       ├── register_symbol()     [NEW]
│   │       └── field_lookup()        [NEW]
│   │
│   ├── node_registry.rs              [NEW - Critical]
│   │   └── NodeRegistry
│   │       ├── allocate_node_id()
│   │       ├── get_node_info(id)
│   │       ├── record_type(id, type)
│   │       ├── record_symbol(id)
│   │       └── Internal: Vec<NodeInfo>
│   │
│   ├── error.rs                      [EXPAND]
│   │   ├── SemanticError
│   │   ├── ErrorContext              [NEW]
│   │   ├── error_code enum
│   │   └── DiagnosticBuilder         [NEW]
│   │
│   ├── types.rs                      [KEEP]
│   │   └── TypeChecker utils
│   │
│   ├── ir/                           [NEW - IR Symbolique]
│   │   ├── mod.rs
│   │   │   └── TypedProgram v2
│   │   │       ├── node_registry
│   │   │       ├── typed_ast
│   │   │       ├── symbol_table
│   │   │       ├── callgraph
│   │   │       └── dependency_graph
│   │   │
│   │   ├── typed_ast.rs
│   │   │   └── Annotate AST avec node IDs
│   │   │
│   │   ├── callgraph.rs              [NEW]
│   │   │   └── Call graph analysis
│   │   │
│   │   └── dependency_graph.rs       [NEW]
│   │       └── Type dependency graph
│   │
│   └── stdlib_loader.rs              [KEEP]
│
├── tests/
│   ├── pass_1_symbol_resolution.rs   [NEW]
│   ├── pass_2_type_inference.rs      [NEW]
│   ├── pass_3_validation.rs          [NEW]
│   └── integration.rs
│
└── Cargo.toml
```

### **axle_codegen (Refactorisée)**

```
crates/axle_codegen/
├── src/
│   ├── lib.rs
│   │
│   ├── ir_consumer/                  [NEW]
│   │   └── Consomme l'IR Symbolique
│   │       ├── mod.rs
│   │       ├── node_visitor.rs       [NEW]
│   │       │   └── Visit typed AST via node IDs
│   │       ├── type_resolver.rs      [NEW]
│   │       │   └── Résout types via node registry
│   │       └── symbol_resolver.rs    [NEW]
│   │           └── Résout symbols via registry
│   │
│   ├── llvm_context.rs               [NEW - Wrapper]
│   │   └── LlvmCodegenContext
│   │       ├── context
│   │       ├── builder
│   │       ├── module
│   │       ├── current_function
│   │       ├── scope_stack
│   │       └── helpers
│   │
│   ├── codegen.rs                    [REFACTORED]
│   │   └── Codegen<'ctx>
│   │       ├── compile_program()
│   │       ├── Pass 0: Declare FFI
│   │       ├── Pass 1: Declare types
│   │       ├── Pass 2: Declare functions
│   │       └── Pass 3: Generate bodies
│   │
│   ├── emit/                         [REORGANIZED]
│   │   ├── mod.rs
│   │   ├── expressions.rs            [EXPANDED & REFACTORED]
│   │   │   ├── emit_expr()           [utilise node IDs]
│   │   │   ├── emit_literal()
│   │   │   ├── emit_identifier()     [lookup via node registry]
│   │   │   ├── emit_binary_op()
│   │   │   ├── emit_call()
│   │   │   ├── emit_field_access()   [FIXED]
│   │   │   └── emit_array_access()   [NEW]
│   │   │
│   │   ├── statements.rs
│   │   │   ├── emit_stmt()
│   │   │   ├── emit_if()
│   │   │   ├── emit_loop()
│   │   │   ├── emit_return()
│   │   │   └── emit_assignment()
│   │   │
│   │   ├── declarations.rs
│   │   │   ├── emit_function()
│   │   │   ├── emit_struct()
│   │   │   ├── emit_class()
│   │   │   └── emit_enum()
│   │   │
│   │   └── types.rs
│   │       └── emit_type()
│   │
│   ├── scope/
│   │   ├── mod.rs
│   │   ├── scope_stack.rs            [KEEP & FIX]
│   │   ├── variable_entry.rs         [NEW]
│   │   └── debug.rs                  [NEW]
│   │
│   ├── types.rs                      [KEEP]
│   │   └── TypeMapper<'ctx>
│   │
│   ├── runtime/
│   │   ├── mod.rs
│   │   ├── functions.rs              [KEEP]
│   │   ├── stdlib_ffi.rs             [KEEP]
│   │   └── stdlib_bindings.rs        [NEW]
│   │
│   ├── target.rs                     [KEEP]
│   │
│   ├── error.rs                      [EXPAND]
│   │   ├── CodegenError
│   │   ├── DiagnosticBuilder         [NEW]
│   │   └── error recovery
│   │
│   ├── debug_info.rs                 [NEW]
│   │   └── Generate DWARF debug info
│   │
│   └── optimization.rs               [NEW]
│       ├── dead_code_elimination
│       └── constant_folding
│
├── tests/
│   ├── emit_expressions.rs           [NEW]
│   ├── emit_statements.rs            [NEW]
│   ├── emit_types.rs                 [NEW]
│   └── integration.rs
│
└── Cargo.toml
```

---

## 🔄 Workflow Détaillé (New Architecture)

### **PASS 0: Declaration Indexing**

```rust
// declaration_index.rs
pub struct DeclarationIndex {
    pub functions: HashMap<String, DeclLocation>,
    pub structs: HashMap<String, DeclLocation>,
    pub classes: HashMap<String, DeclLocation>,
    pub enums: HashMap<String, DeclLocation>,
    pub global_vars: HashMap<String, DeclLocation>,
}

impl DeclarationIndex {
    pub fn build(program: &Program) -> Self {
        // LINEAR SCAN: O(n), pas d'inférence
        // Juste collectionner les noms et leurs positions
    }
}
```

**Sortie :** DeclarationIndex rapide et complet

**Avantages :**
- ✓ Séparation nette avec résolution
- ✓ Erreurs de déclaration détectées tôt
- ✓ Pas de couplage à la résolution de noms

---

### **PASS 1: Symbol Resolution**

```rust
// symbol_resolution.rs

pub struct ResolvedSymbols {
    pub symbol_table: SymbolTablev2,
    pub call_graph: CallGraph,
    pub import_map: HashMap<String, Module>,
    pub visibility_map: HashMap<NodeId, Visibility>,
}

pub fn resolve_symbols(
    program: &Program,
    index: &DeclarationIndex,
) -> SemanticResult<ResolvedSymbols> {
    let mut context = SemanticContext::new();
    
    // Étape 1: Bâtir la symbol table
    for decl in &program.declarations {
        context.register_declaration(decl)?;
    }
    
    // Étape 2: Résoudre les imports
    for decl in &program.declarations {
        if let Import { source, .. } = decl.kind {
            context.resolve_import(source)?;
        }
    }
    
    // Étape 3: Bâtir call graph
    for decl in &program.declarations {
        if let FunctionDecl { body, .. } = &decl.kind {
            context.collect_calls(body)?;
        }
    }
    
    Ok(ResolvedSymbols {
        symbol_table: context.symbol_table,
        call_graph: context.call_graph,
        import_map: context.imports,
        visibility_map: context.visibility,
    })
}
```

**Sortie :** ResolvedSymbols structuré

**Invariants :**
- ✓ Tous les symboles sont connus
- ✓ Aucun `Inferred` à ce stade
- ✓ Imports sont validés
- ✓ Visibility est respectée

---

### **PASS 2: Type Inference**

```rust
// type_inference/mod.rs

pub struct TypedAst {
    pub program: Program,
    pub node_registry: NodeRegistry,
    pub expr_types: HashMap<NodeId, AxleType>,
    pub implicit_conversions: HashMap<NodeId, Conversion>,
}

pub fn infer_types(
    program: &Program,
    symbols: &ResolvedSymbols,
) -> SemanticResult<TypedAst> {
    let mut ctx = TypeInferenceContext::new(symbols.clone());
    let mut typed_ast = TypedAst::new();
    
    // Inférence COMPLÈTE pour chaque expression
    for stmt in traverse_statements(program) {
        ctx.infer_statement(&stmt, &mut typed_ast)?;
    }
    
    // Vérifier les types TOUS les chemins de fonction
    for decl in &program.declarations {
        if let FunctionDecl { return_type, body, .. } = &decl.kind {
            ctx.check_all_paths_return(body, return_type)?;
        }
    }
    
    Ok(typed_ast)
}
```

**Clé : NodeRegistry**

```rust
// node_registry.rs

pub struct NodeRegistry {
    entries: Vec<NodeInfo>,
    expr_to_id: HashMap<ExprKey, NodeId>,  // NEW: clés stables
}

pub struct NodeInfo {
    pub id: NodeId,
    pub kind: NodeKind,
    pub inferred_type: AxleType,
    pub span: Span,
    pub parent_id: Option<NodeId>,
}

impl NodeRegistry {
    pub fn allocate(&mut self, key: ExprKey, info: NodeInfo) -> NodeId {
        let id = NodeId(self.entries.len() as u32);
        self.entries.push(info);
        self.expr_to_id.insert(key, id);
        id
    }
    
    pub fn get_type(&self, id: NodeId) -> Option<&AxleType> {
        self.entries.get(id.0 as usize).map(|e| &e.inferred_type)
    }
}
```

**ExprKey = Clé Stable**

```rust
pub enum ExprKey {
    FunctionCall { name: String, arg_count: usize },
    FieldAccess { struct_name: String, field_name: String },
    ArrayAccess { array_expr_key: Box<ExprKey>, index_type: AxleType },
    BinaryOp { left_key: Box<ExprKey>, op: BinaryOp, right_key: Box<ExprKey> },
    Identifier { name: String, scope_level: usize },
    Literal { value: String, type_hint: AxleType },
}
```

**Sortie :** TypedAst avec NodeRegistry exhaustif

---

### **PASS 3: Semantic Validation**

```rust
// validation/mod.rs

pub fn validate_types(
    typed_ast: &TypedAst,
    symbols: &ResolvedSymbols,
) -> SemanticResult<ValidatedAst> {
    let mut validator = Validator::new(typed_ast, symbols);
    
    // Vérifier les chemins de retour
    for func_id in validator.all_functions() {
        validator.check_return_paths(func_id)?;
    }
    
    // Vérifier null safety
    validator.check_null_safety()?;
    
    // Vérifier initialization
    validator.check_initialization()?;
    
    // Vérifier bounds (si possible statiquement)
    validator.check_array_bounds()?;
    
    Ok(ValidatedAst { typed_ast: typed_ast.clone() })
}
```

**Sortie :** ValidatedAst (signataire que tout est correct)

---

### **PASS 4: Code Generation**

```rust
// codegen.rs

impl<'ctx> Codegen<'ctx> {
    pub fn from_typed_ast(
        context: &'ctx Context,
        typed_ast: &ValidatedAst,
    ) -> Self {
        let mut codegen = Codegen::new(context, "main");
        codegen.typed_ast = typed_ast.clone();
        codegen.node_registry = typed_ast.node_registry.clone();
        codegen
    }
    
    pub fn compile_program(&mut self) -> CodegenResult<Module<'ctx>> {
        // Pass 0: FFI declarations
        self.declare_ffi_imports()?;
        
        // Pass 1: Type declarations
        for node_id in self.node_registry.all_type_nodes() {
            self.emit_type_decl(node_id)?;
        }
        
        // Pass 2: Function signatures
        for node_id in self.node_registry.all_function_nodes() {
            self.emit_function_signature(node_id)?;
        }
        
        // Pass 3: Function bodies
        for node_id in self.node_registry.all_function_nodes() {
            self.emit_function_body(node_id)?;
        }
        
        Ok(self.module.clone())
    }
}
```

**Utilisation de NodeRegistry**

```rust
// ir_consumer/node_visitor.rs

impl<'ctx> NodeVisitor<'ctx> for Codegen<'ctx> {
    fn visit_expression(&mut self, node_id: NodeId) -> CodegenResult<BasicValueEnum<'ctx>> {
        // LOOKUP ROBUSTE via node ID
        let info = self.node_registry.get(node_id)
            .ok_or(CodegenError::missing_node(node_id))?;
        
        let inferred_type = &info.inferred_type;  // JAMAIS Inferred !
        
        match &info.kind {
            NodeKind::FunctionCall { name, args } => {
                self.emit_call(name, args, inferred_type)
            }
            NodeKind::FieldAccess { struct_ref, field_name } => {
                self.emit_field_access(struct_ref, field_name, inferred_type)
            }
            // ... tous les autres cas
        }
    }
}
```

---

## 🎯 Transformation d'Accès aux Fields (FIXED)

### Avant (Problématique)
```rust
// type_infer.rs (ancien)
ExpressionKind::FieldAccess { object, field } => {
    let obj_type = self.infer_expr_type(object)?;
    match obj_type {
        AxleType::Named { name, .. } => {
            let symbol = self.symbol_table.lookup(&name)?;  // Fragile!
            if let SymbolKind::Struct { fields } = &symbol.kind {
                fields.iter()
                    .find(|(fname, _)| fname == field)
                    .map(|(_, ty)| ty.clone())
                    .ok_or_else(|| /* error */)
            } else {
                Ok(AxleType::Inferred)  // SILENCIEUX !
            }
        }
        _ => Ok(AxleType::Inferred)  // SILENCIEUX !
    }
}
```

### Après (Corrigé)
```rust
// type_inference/field_access.rs (nouveau)
pub fn infer_field_type(
    struct_ref: &Expression,
    field_name: &str,
    typed_ast: &TypedAst,
    symbols: &ResolvedSymbols,
) -> SemanticResult<AxleType> {
    // Étape 1: Obtenir le type de l'objet
    let struct_node_id = typed_ast.expr_to_node_id(struct_ref)?;
    let struct_type = typed_ast.node_registry.get_type(struct_node_id)?;
    
    // Étape 2: Résoudre le type nommé
    let struct_info = symbols.symbol_table.lookup_struct_info(struct_type)?;
    
    // Étape 3: Chercher le field
    let field_type = struct_info.fields
        .iter()
        .find(|(fname, _)| fname == field_name)
        .ok_or_else(|| {
            SemanticError::undefined_field(field_name, struct_type, struct_ref.span)
        })?
        .1
        .clone();
    
    Ok(field_type)  // JAMAIS Inferred !
}
```

**Avantages :**
- ✓ Erreur explicite si field manquant
- ✓ Pas de fallback silencieux
- ✓ Type est TOUJOURS connu
- ✓ Codegen peut vérifier à la compilation

---

## 📊 Diagrammes des Dépendances

### **Entre Passes**

```
Declaration Index
    ↓
    ├─→ Symbol Resolution
    │       ↓
    │       ├─→ Type Inference
    │       │       ↓
    │       │       ├─→ Validation
    │       │       │       ↓
    │       │       │       └─→ Code Generation
    │       │       │
    │       │       └─→ (ERROR) ← stop here
    │       │
    │       └─→ (ERROR) ← stop here
    │
    └─→ (ERROR) ← stop here
```

### **Au sein du Code Generation**

```
Codegen Context
    ├─→ Node Registry (lookup)
    ├─→ Symbol Table (symbols)
    ├─→ Type Mapper (LLVM types)
    └─→ Scope Stack (variables locales)
        
EMIT Expression
    ↓
lookup node_id → NodeInfo
    ↓
Check inferred_type (never Inferred!)
    ↓
Dispatch per kind
    ├─→ FunctionCall
    │   ├─→ lookup function via symbol table
    │   ├─→ emit arguments
    │   └─→ emit LLVM call
    │
    ├─→ FieldAccess
    │   ├─→ lookup struct type in registry
    │   ├─→ compute field offset
    │   └─→ emit GEP + load
    │
    ├─→ ArrayAccess
    │   ├─→ verify array type
    │   ├─→ emit bounds check (optional)
    │   └─→ emit pointer arithmetic
    │
    └─→ ... (all other cases)
        ↓
        Return LLVM BasicValueEnum
```

---

## 🛡️ Garanties Apportées par Nouvelle Architecture

| Avant | Après |
|-------|-------|
| `null` type avec `Inferred` inner → runtime crash | Types sont **toujours connus** |
| Accès field non existant → `Inferred` silencieux | Field non existant → **erreur explicite** |
| Binary op type mismatch accumule mais génère quand même | Type mismatch → **bloque compilation** |
| Span.start collisions écrasent types | Node IDs **stables et uniques** |
| Deux symbol tables parallèles (sema + codegen) | **Une seule source de truth** |
| Inférence de type trop permissive | Type inference **complète** → pas d'Inferred |
| Erreurs en cascade d'une passe à la suivante | **Checkpoints clairs** entre passes |
| Messages d'erreur pointent au mauvais endroit | **Source location** précise via node info |

---

## 📋 Checklist de Migration

### Phase 1: Infrastructure (1-2 semaines)
- [ ] Créer `node_registry.rs` avec NodeId et NodeInfo
- [ ] Implémenter `ExprKey` et hashing stable
- [ ] Créer `SemanticContext` wrapper
- [ ] Ajouter tests pour node allocation

### Phase 2: Pass 0 & 1 (1 semaine)
- [ ] Implémenter `declaration_index.rs`
- [ ] Refactoriser `symbol_resolution.rs`
- [ ] Connecter à nouvelle symbol table
- [ ] Tests intégration passes 0+1

### Phase 3: Type Inference (2 semaines)
- [ ] Splitter type_infer.rs
  - [ ] literals.rs
  - [ ] identifiers.rs
  - [ ] binary_ops.rs
  - [ ] calls.rs
  - [ ] field_access.rs (FOCUS)
  - [ ] assignments.rs
  - [ ] unifier.rs
- [ ] Tests pour chaque module
- [ ] Tester sur samples existants

### Phase 4: Validation (1 semaine)
- [ ] Créer dossier validation/
- [ ] Implémenter return_types.rs
- [ ] Implémenter null_safety.rs
- [ ] Tests pour validation

### Phase 5: Codegen Integration (2 semaines)
- [ ] Créer `ir_consumer/`
- [ ] Adapter `emit/expressions.rs` pour node IDs
- [ ] Tester field access FIXED
- [ ] Integration end-to-end

### Phase 6: Cleanup (1 semaine)
- [ ] Supprimer ancien code
- [ ] Mettre à jour tests
- [ ] Documentation finale

---

## 🔍 Exemple Complet : Tracer un Field Access

### Source Axle
```axle
struct Point { x : i32, y : i32 }
fn main() : void {
    let p : Point = ...;
    let xval = p.x;
}
```

### Pass 0: Declaration Index
```
DeclarationIndex {
    structs: { "Point": DeclLocation { ... } },
    functions: { "main": DeclLocation { ... } },
    global_vars: { }
}
```

### Pass 1: Symbol Resolution
```
ResolvedSymbols {
    symbol_table: {
        global: {
            "Point": Symbol { kind: Struct { fields: [("x", i32), ("y", i32)] } },
            "main": Symbol { kind: Function { ... } },
        },
        function_main: {
            "p": Symbol { kind: Variable { type: Named("Point") } },
            "xval": Symbol { kind: Variable { type: Inferred } },  ← À inférer
        },
    },
    ...
}
```

### Pass 2: Type Inference
```
// Lors du traitement de: let xval = p.x;

// 1. Allocate node pour "p.x"
node_id = registry.allocate(
    ExprKey::FieldAccess {
        struct_name: "Point",
        field_name: "x",
    },
    NodeInfo { ... }
)?;

// 2. Infer type
field_type = infer_field_type(
    &expr_p_dot_x,
    symbols,
    &registry
)?;
// field_type = i32 ✓

// 3. Record in registry
registry.set_type(node_id, i32);

// 4. Record in TypedAst
typed_ast.expr_types.insert(node_id, i32);
```

### Pass 3: Validation
```
// Validateur vérifie que tous les nodes ont un type valide
for (node_id, info) in registry.all_entries() {
    let ty = &info.inferred_type;
    assert!(!matches!(ty, AxleType::Inferred),
        "Node {} inferred as Inferred!", node_id);
}
✓ Pass
```

### Pass 4: Code Generation
```rust
// emit_expr(node_id, context):
let info = node_registry.get(node_id)?;  // NodeInfo avec type = i32

match &info.kind {
    NodeKind::FieldAccess { struct_ref_id, field_name } => {
        // 1. Lookup struct type from parent
        let parent_info = node_registry.get(struct_ref_id)?;
        let struct_type = &parent_info.inferred_type;
        // struct_type = Named("Point") ✓
        
        // 2. Lookup in symbol table
        let struct_def = symbol_table.lookup_struct(struct_type)?;
        let field_offset = struct_def.field_offset("x")?;  // 0
        
        // 3. Emit GEP
        let ptr = self.emit_expr(struct_ref_id)?;  // Load p
        let field_ptr = self.builder
            .build_struct_gep(ptr, 0, "field_x")?;
        
        // 4. Load with correct LLVM type
        let llvm_type = self.type_mapper.to_llvm(AxleType::I32);
        let loaded = self.builder
            .build_load(llvm_type, field_ptr, "x_val");
        
        Ok(loaded) ✓
    }
}
```

### Result
```
%struct.Point = type { i32, i32 }

define void @main() {
  ...
  %p = ... (allocate Point)
  %field_ptr = getelementptr %struct.Point, %struct.Point* %p, i32 0, i32 0
  %xval = load i32, i32* %field_ptr
  ...
}
```

**Aucune perte d'information, pas de fallback silencieux ! ✓**

---

## 🎓 Conclusion

Cette architecture :
1. **Élimine les clés span-based** → Node IDs stables
2. **Sépare clairement les passes** → Checkpoints explicites
3. **Centralise l'inférence de type** → Pas d'Inferred qui échappe
4. **Unifie error handling** → Propagation cohérente
5. **Réduit la duplication** → Une seule symbol table
6. **Facilite le débuggage** → Chaque node tracé
7. **Garantit la complétude** → Impossible d'avoir Inferred en codegen

Migration estimée : **8-10 semaines** pour refactoring complet avec bonne couverture de tests.
