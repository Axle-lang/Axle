# Guide Pratique de Migration : De l'Ancienne à la Nouvelle Architecture

## 📋 Table des Matières

1. [Overview rapide](#overview)
2. [Migration Phase-by-Phase](#phases)
3. [Code Examples](#examples)
4. [Testing Strategy](#testing)
5. [Debugging Guide](#debugging)
6. [Rollback Plan](#rollback)

---

## <a name="overview"></a> Overview Rapide

### Ce qui Change

| Avant | Après |
|-------|-------|
| `HashMap<NodeKey, AxleType>` | `Vec<NodeInfo> + NodeId` |
| Span-based lookup | Node ID lookup |
| 3 passes + stub | 4 passes structurées |
| Sema state fragmenté | SemanticContext unifié |
| Duplication sema/codegen | Une seule IR intermédiaire |

### Ce qui Reste

- ✓ AST structure (parse output)
- ✓ LLVM IR generation
- ✓ Type system (AxleType)
- ✓ Error codes et diagnostics

---

## <a name="phases"></a> Migration Phase-by-Phase

### PHASE 1: Infrastructure (1-2 semaines)

**Goal:** Introduire `NodeRegistry` sans casser l'existant

#### 1.1 Créer `node_registry.rs`

```rust
// crates/axle_sema/src/node_registry.rs

use std::collections::HashMap;
use axle_ast::Span;

/// Unique identifier for each expression/statement node
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId(pub u32);

impl NodeId {
    pub fn new(id: u32) -> Self {
        NodeId(id)
    }
}

/// Stable key for deduplication (independent of spans)
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ExprKey {
    IntLiteral { value: i64 },
    FloatLiteral { bits: u64 },  // Use bits to avoid f64 comparison issues
    StringLiteral { value: String },
    BoolLiteral { value: bool },
    CharLiteral { value: char },
    NullLiteral,
    Identifier { name: String, depth: usize },  // depth = scope nesting
    FunctionCall { name: String, arg_count: usize },
    FieldAccess { struct_name: String, field_name: String },
    ArrayAccess { array_expr: Box<ExprKey>, index_expr: Box<ExprKey> },
    BinaryOp { left: Box<ExprKey>, op: String, right: Box<ExprKey> },
    UnaryOp { op: String, operand: Box<ExprKey> },
    TernaryOp { branches: usize },
    Assignment { target: String },
}

/// Information about a single node in the program
#[derive(Debug, Clone)]
pub struct NodeInfo {
    pub id: NodeId,
    pub expr_key: ExprKey,
    pub inferred_type: axle_ast::AxleType,
    pub span: Span,
    pub parent_id: Option<NodeId>,
}

/// Registry maintaining all nodes and their types
pub struct NodeRegistry {
    entries: Vec<NodeInfo>,
    expr_to_id: HashMap<ExprKey, NodeId>,
    next_id: u32,
}

impl NodeRegistry {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            expr_to_id: HashMap::new(),
            next_id: 0,
        }
    }

    /// Allocate a new node (or return existing if duplicate key)
    pub fn allocate(
        &mut self,
        expr_key: ExprKey,
        ty: axle_ast::AxleType,
        span: Span,
        parent_id: Option<NodeId>,
    ) -> NodeId {
        // Check if we've seen this expression key before
        if let Some(&existing_id) = self.expr_to_id.get(&expr_key) {
            return existing_id;  // Deduplicate
        }

        let id = NodeId(self.next_id);
        self.next_id += 1;

        let info = NodeInfo {
            id,
            expr_key: expr_key.clone(),
            inferred_type: ty,
            span,
            parent_id,
        };

        self.entries.push(info);
        self.expr_to_id.insert(expr_key, id);

        id
    }

    /// Get node info by ID
    pub fn get(&self, id: NodeId) -> Option<&NodeInfo> {
        self.entries.get(id.0 as usize)
    }

    /// Get type for a node (NEVER returns Inferred from registry)
    pub fn get_type(&self, id: NodeId) -> Option<&axle_ast::AxleType> {
        self.get(id).map(|info| &info.inferred_type)
    }

    /// Update type for a node (useful for refinement passes)
    pub fn set_type(&mut self, id: NodeId, ty: axle_ast::AxleType) -> Result<(), String> {
        if let Some(entry) = self.entries.get_mut(id.0 as usize) {
            entry.inferred_type = ty;
            Ok(())
        } else {
            Err(format!("Node {:?} not found", id))
        }
    }

    /// All nodes
    pub fn all(&self) -> &[NodeInfo] {
        &self.entries
    }

    /// Debug: print registry
    pub fn dump(&self) {
        for info in &self.entries {
            println!("Node {:?}: {:?} = {}", info.id, info.expr_key, info.inferred_type);
        }
    }
}

impl Default for NodeRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::AxleType;

    #[test]
    fn test_allocate_unique() {
        let mut registry = NodeRegistry::new();
        let key = ExprKey::IntLiteral { value: 42 };
        let id1 = registry.allocate(key.clone(), AxleType::I32, Span::dummy(), None);
        let id2 = registry.allocate(key, AxleType::I32, Span::dummy(), None);
        
        // Same key should return same ID (dedup)
        assert_eq!(id1, id2);
        assert_eq!(registry.entries.len(), 1);
    }

    #[test]
    fn test_type_preservation() {
        let mut registry = NodeRegistry::new();
        let key = ExprKey::StringLiteral { value: "hello".to_string() };
        let id = registry.allocate(key, AxleType::String, Span::dummy(), None);
        
        let retrieved = registry.get_type(id).unwrap();
        assert_eq!(*retrieved, AxleType::String);
    }
}
```

**Tests:**
```bash
cd crates/axle_sema
cargo test node_registry --lib
```

#### 1.2 Créer `SemanticContext` wrapper

```rust
// crates/axle_sema/src/context.rs

use crate::{SymbolTable, NodeRegistry};
use crate::error::SemanticError;

/// Unified context for all semantic analysis passes
pub struct SemanticContext {
    pub symbol_table: SymbolTable,
    pub node_registry: NodeRegistry,
    pub errors: Vec<SemanticError>,
}

impl SemanticContext {
    pub fn new() -> Self {
        Self {
            symbol_table: SymbolTable::new(),
            node_registry: NodeRegistry::new(),
            errors: Vec::new(),
        }
    }

    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    pub fn add_error(&mut self, error: SemanticError) {
        self.errors.push(error);
    }

    pub fn take_errors(&mut self) -> Vec<SemanticError> {
        std::mem::take(&mut self.errors)
    }
}

impl Default for SemanticContext {
    fn default() -> Self {
        Self::new()
    }
}
```

#### 1.3 Créer la nouvelle `TypedProgram` IR

```rust
// crates/axle_sema/src/ir/mod.rs

use crate::NodeRegistry;
use axle_ast::Program;

/// Symbolic Intermediate Representation (IR)
/// Output of semantic analysis, input to codegen
#[derive(Debug, Clone)]
pub struct TypedProgram {
    /// Original AST (unchanged from parser)
    pub program: Program,
    
    /// All node type information
    pub node_registry: NodeRegistry,
    
    /// Semantic analysis errors (empty if success)
    pub errors: Vec<crate::SemanticError>,
}

impl TypedProgram {
    pub fn new(program: Program, node_registry: NodeRegistry) -> Self {
        Self {
            program,
            node_registry,
            errors: Vec::new(),
        }
    }

    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }
}
```

**Integration with lib.rs:**
```rust
// crates/axle_sema/src/lib.rs

pub mod node_registry;
pub mod context;
pub mod ir;

pub use context::SemanticContext;
pub use node_registry::{NodeRegistry, NodeId, ExprKey};
pub use ir::TypedProgram;
```

#### 1.4 Tests pour Phase 1

```rust
// crates/axle_sema/tests/phase_0_infrastructure.rs

#[cfg(test)]
mod infrastructure_tests {
    use axle_sema::{NodeRegistry, NodeId, ExprKey, SemanticContext};
    use axle_ast::{AxleType, Span};

    #[test]
    fn test_node_registry_creation() {
        let registry = NodeRegistry::new();
        assert_eq!(registry.all().len(), 0);
    }

    #[test]
    fn test_semantic_context_creation() {
        let ctx = SemanticContext::new();
        assert!(!ctx.has_errors());
    }

    #[test]
    fn test_typed_program_creation() {
        use axle_ast::Program;
        let program = Program { declarations: vec![] };
        let registry = NodeRegistry::new();
        let typed = axle_sema::TypedProgram::new(program, registry);
        assert!(typed.is_valid());
    }
}
```

**Run:**
```bash
cd crates/axle_sema
cargo test infrastructure_tests
```

---

### PHASE 2: Pass 0 & 1 (1 semaine)

#### 2.1 Créer `declaration_index.rs`

```rust
// crates/axle_sema/src/declaration_index.rs

use axle_ast::{Program, Declaration, DeclarationKind, Span};
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct DeclLocation {
    pub name: String,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct DeclarationIndex {
    pub functions: HashMap<String, DeclLocation>,
    pub structs: HashMap<String, DeclLocation>,
    pub classes: HashMap<String, DeclLocation>,
    pub enums: HashMap<String, DeclLocation>,
    pub global_vars: HashMap<String, DeclLocation>,
}

impl DeclarationIndex {
    pub fn build(program: &Program) -> crate::SemanticResult<Self> {
        let mut index = Self {
            functions: HashMap::new(),
            structs: HashMap::new(),
            classes: HashMap::new(),
            enums: HashMap::new(),
            global_vars: HashMap::new(),
        };

        for decl in &program.declarations {
            match &decl.kind {
                DeclarationKind::Function(f) => {
                    let loc = DeclLocation { name: f.name.clone(), span: decl.span };
                    if index.functions.insert(f.name.clone(), loc).is_some() {
                        return Err(vec![crate::SemanticError::duplicate_declaration(
                            &f.name,
                            decl.span,
                        )]);
                    }
                }
                DeclarationKind::Struct(s) => {
                    let loc = DeclLocation { name: s.name.clone(), span: decl.span };
                    if index.structs.insert(s.name.clone(), loc).is_some() {
                        return Err(vec![crate::SemanticError::duplicate_declaration(
                            &s.name,
                            decl.span,
                        )]);
                    }
                }
                DeclarationKind::Class(c) => {
                    let loc = DeclLocation { name: c.name.clone(), span: decl.span };
                    if index.classes.insert(c.name.clone(), loc).is_some() {
                        return Err(vec![crate::SemanticError::duplicate_declaration(
                            &c.name,
                            decl.span,
                        )]);
                    }
                }
                DeclarationKind::Enum(e) => {
                    let loc = DeclLocation { name: e.name.clone(), span: decl.span };
                    if index.enums.insert(e.name.clone(), loc).is_some() {
                        return Err(vec![crate::SemanticError::duplicate_declaration(
                            &e.name,
                            decl.span,
                        )]);
                    }
                }
                DeclarationKind::Variable(v) => {
                    let loc = DeclLocation { name: v.name.clone(), span: decl.span };
                    if index.global_vars.insert(v.name.clone(), loc).is_some() {
                        return Err(vec![crate::SemanticError::duplicate_declaration(
                            &v.name,
                            decl.span,
                        )]);
                    }
                }
                _ => {}
            }
        }

        Ok(index)
    }

    pub fn get_all_names(&self) -> Vec<String> {
        self.functions.keys()
            .chain(self.structs.keys())
            .chain(self.classes.keys())
            .chain(self.enums.keys())
            .chain(self.global_vars.keys())
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_index_functions() {
        let program = axle_ast::Program {
            declarations: vec![],  // Simplified for test
        };
        let index = DeclarationIndex::build(&program).unwrap();
        assert_eq!(index.functions.len(), 0);
    }
}
```

#### 2.2 Refactoriser `analyze()` pour utiliser les passes

```rust
// crates/axle_sema/src/lib.rs

pub fn analyze(program: &Program) -> SemanticResult<TypedProgram> {
    // PASS 0: Declaration Indexing
    let index = crate::declaration_index::DeclarationIndex::build(program)?;

    // PASS 1: Symbol Resolution
    let symbols = symbol_resolution::resolve_symbols(program, &index)?;

    // PASS 2: Type Inference
    let typed_ast = type_inference::infer_types(program, &symbols)?;

    // PASS 3: Validation
    let validated = validation::validate_types(&typed_ast, &symbols)?;

    Ok(TypedProgram::new(program.clone(), typed_ast.node_registry))
}
```

**Tests:**
```bash
cargo test phase_2_passes
```

---

### PHASE 3: Type Inference Refactoring (2 semaines)

**FOCUS: Field Access - la plus grosse source de bugs**

#### 3.1 Créer `type_inference/field_access.rs`

```rust
// crates/axle_sema/src/type_inference/field_access.rs

use crate::{SemanticError, SemanticResult, symbol_resolution::ResolvedSymbols};
use axle_ast::{AxleType, Expression, ExpressionKind, Span};

/// Infer type of field access expression: obj.field
pub fn infer_field_type(
    struct_ref: &Expression,
    field_name: &str,
    struct_type: &AxleType,
    symbols: &ResolvedSymbols,
    span: Span,
) -> SemanticResult<AxleType> {
    // Step 1: Normalize type
    let struct_type = crate::types::TypeChecker::normalize(struct_type);

    // Step 2: Resolve to named type
    let struct_name = match &struct_type {
        AxleType::Named { name, .. } => name.clone(),
        AxleType::Pointer(inner) => match inner.as_ref() {
            AxleType::Named { name, .. } => name.clone(),
            _ => return Err(vec![SemanticError::type_mismatch(
                format!("Cannot access field on non-struct type: {:?}", struct_type),
                span,
            )]),
        },
        _ => return Err(vec![SemanticError::type_mismatch(
            format!("Cannot access field on non-struct type: {:?}", struct_type),
            span,
        )]),
    };

    // Step 3: Lookup struct definition in symbol table
    let struct_symbol = symbols
        .symbol_table
        .lookup(&struct_name)
        .ok_or_else(|| {
            vec![SemanticError::new(
                crate::error::ErrorCode::E0002,
                format!("Struct '{}' not found", struct_name),
                span,
            )]
        })?;

    // Step 4: Extract fields
    let fields = match &struct_symbol.kind {
        crate::SymbolKind::Struct { fields } => fields.clone(),
        _ => return Err(vec![SemanticError::type_mismatch(
            format!("'{}' is not a struct", struct_name),
            span,
        )]),
    };

    // Step 5: Find field
    fields
        .iter()
        .find(|(fname, _)| fname == field_name)
        .map(|(_, ftype)| ftype.clone())
        .ok_or_else(|| {
            vec![SemanticError::new(
                crate::error::ErrorCode::E0002,
                format!("Field '{}' not found in struct '{}'", field_name, struct_name),
                span,
            )]
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_field_access_valid() {
        // TODO: Create test with proper symbol table
    }

    #[test]
    fn test_field_not_found() {
        // TODO: Create test for error case
    }
}
```

#### 3.2 Mettre à jour `type_infer.rs` pour utiliser le nouveau module

```rust
// Dans type_infer.rs, remplacer l'ancien code par:

use crate::type_inference::field_access;

fn infer_field_expr(&mut self, obj: &Expression, field: &str, expr_span: Span) 
    -> SemanticResult<AxleType> 
{
    let obj_type = self.infer_expr_type(obj)?;
    
    field_access::infer_field_type(
        obj,
        field,
        &obj_type,
        &self.symbols,  // NEW: needs to pass symbols
        expr_span,
    )
}
```

#### 3.3 Tests Spécifiques

```rust
// crates/axle_sema/tests/field_access_tests.rs

#[cfg(test)]
mod field_access_tests {
    use axle_lexer::tokenize;
    use axle_parser::parse;
    use axle_sema::analyze;

    #[test]
    fn test_valid_field_access() {
        let source = r#"
            struct Point { x : i32, y : i32 }
            fn main() : void {
                let p : Point = ...;
                let x = p.x;
            }
        "#;
        let tokens = tokenize(source).unwrap();
        let program = parse(tokens).unwrap();
        let result = analyze(&program);
        
        assert!(result.is_ok(), "Valid field access should compile");
    }

    #[test]
    fn test_undefined_field() {
        let source = r#"
            struct Point { x : i32 }
            fn main() : void {
                let p : Point = ...;
                let z = p.z;  // ERROR: z doesn't exist
            }
        "#;
        let tokens = tokenize(source).unwrap();
        let program = parse(tokens).unwrap();
        let result = analyze(&program);
        
        assert!(result.is_err(), "Undefined field should error");
        let errors = result.unwrap_err();
        assert!(errors[0].message.contains("not found"));
    }

    #[test]
    fn test_field_on_non_struct() {
        let source = r#"
            fn main() : void {
                let x : i32 = 42;
                let y = x.foo;  // ERROR: i32 has no fields
            }
        "#;
        let tokens = tokenize(source).unwrap();
        let program = parse(tokens).unwrap();
        let result = analyze(&program);
        
        assert!(result.is_err(), "Field access on non-struct should error");
    }
}
```

**Run & Iterate:**
```bash
cd crates/axle_sema
cargo test field_access_tests
```

---

### PHASE 4: Validation (1 semaine)

#### 4.1 Créer `validation/mod.rs`

```rust
// crates/axle_sema/src/validation/mod.rs

use crate::{SemanticResult, SemanticError, NodeRegistry};
use axle_ast::Program;

pub mod return_types;
pub mod null_safety;
pub mod initialization;

pub struct Validator {
    node_registry: NodeRegistry,
}

impl Validator {
    pub fn new(registry: NodeRegistry) -> Self {
        Self { node_registry: registry }
    }

    /// Run all validations
    pub fn validate(&self, program: &Program) -> SemanticResult<()> {
        // Verify no node has Inferred type
        self.check_no_inferred()?;

        // Check all paths return
        return_types::check_all_paths_return(program)?;

        // Check null safety
        null_safety::check_null_safety(program)?;

        // Check initialization
        initialization::check_initialization(program)?;

        Ok(())
    }

    fn check_no_inferred(&self) -> SemanticResult<()> {
        for node_info in self.node_registry.all() {
            if matches!(node_info.inferred_type, axle_ast::AxleType::Inferred) {
                return Err(vec![SemanticError::new(
                    crate::error::ErrorCode::E0007,
                    format!("Internal error: Node {:?} has Inferred type", node_info.id),
                    node_info.span,
                )]);
            }
        }
        Ok(())
    }
}
```

---

### PHASE 5: Codegen Integration (2 semaines)

#### 5.1 Adapter Codegen pour NodeRegistry

```rust
// crates/axle_codegen/src/ir_consumer/node_visitor.rs

use axle_sema::{NodeRegistry, NodeId};
use axle_ast::AxleType;
use inkwell::values::BasicValueEnum;

pub trait NodeVisitor<'ctx> {
    fn visit_expression(&mut self, node_id: NodeId) -> Result<BasicValueEnum<'ctx>, String>;
}

// In codegen.rs:
impl<'ctx> Codegen<'ctx> {
    pub fn emit_expr_by_id(&mut self, node_id: NodeId) -> CodegenResult<BasicValueEnum<'ctx>> {
        // Lookup node in registry
        let node_info = self.node_registry
            .get(node_id)
            .ok_or_else(|| CodegenError::missing_node(node_id))?;

        let ty = &node_info.inferred_type;
        
        // GUARANTEE: type is never Inferred
        if matches!(ty, AxleType::Inferred) {
            return Err(CodegenError::inferred_type_in_codegen(node_id));
        }

        // Dispatch on kind
        match &node_info.expr_key {
            ExprKey::FieldAccess { struct_name, field_name } => {
                self.emit_field_access_by_id(node_id, struct_name, field_name, ty)
            }
            ExprKey::FunctionCall { name, arg_count } => {
                self.emit_function_call_by_id(node_id, name, *arg_count, ty)
            }
            // ... other cases
        }
    }

    fn emit_field_access_by_id(
        &mut self,
        node_id: NodeId,
        struct_name: &str,
        field_name: &str,
        field_type: &AxleType,
    ) -> CodegenResult<BasicValueEnum<'ctx>> {
        // Lookup struct definition
        let struct_def = self.symbol_table
            .lookup_struct(struct_name)?;

        // Get field offset
        let offset = struct_def.field_offset(field_name)?;

        // Get struct value (from parent node)
        let parent_id = self.node_registry
            .get(node_id)?
            .parent_id
            .ok_or_else(|| CodegenError::orphan_node(node_id))?;

        let struct_value = self.emit_expr_by_id(parent_id)?;

        // Emit GEP
        let field_ptr = self.builder.build_struct_gep(
            struct_value.into_pointer_value(),
            offset,
            field_name,
        )?;

        // Load
        let llvm_type = self.type_mapper.to_llvm(field_type);
        let loaded = self.builder.build_load(llvm_type, field_ptr, field_name);

        Ok(loaded)
    }
}
```

---

### PHASE 6: Cleanup & Testing (1 semaine)

#### 6.1 Supprimer ancien code

- Archiver ancien `type_map` code
- Supprimer fallbacks `Inferred`
- Nettoyer les deux implementations parallèles

#### 6.2 Full Integration Test

```rust
// crates/axle_sema/tests/integration_new_architecture.rs

#[cfg(test)]
mod integration_tests {
    use axle_lexer::tokenize;
    use axle_parser::parse;
    use axle_sema::analyze;

    #[test]
    fn test_full_pipeline_struct_field_access() {
        let source = r#"
            struct Point {
                x : i32,
                y : i32
            }
            
            fn distance(p1 : Point, p2 : Point) : f64 {
                return 0.0;
            }
            
            fn main() : void {
                let a : Point = ...;
                let b : Point = ...;
                let d = distance(a, b);
            }
        "#;

        let tokens = tokenize(source).expect("Lexer failed");
        let program = parse(tokens).expect("Parser failed");
        let typed_program = analyze(&program).expect("Semantic analysis failed");

        // Verify structure
        assert!(!typed_program.node_registry.all().is_empty());

        // Verify no Inferred types
        for node in typed_program.node_registry.all() {
            assert!(!matches!(
                node.inferred_type,
                axle_ast::AxleType::Inferred
            ));
        }
    }
}
```

---

## <a name="examples"></a> Code Examples: Avant/Après

### Example 1: Field Access Type Inference

#### AVANT (Problématique)
```rust
// OLD: type_infer.rs
ExpressionKind::FieldAccess { object, field } => {
    let obj_type = self.infer_expr_type(object)?;
    match obj_type {
        AxleType::Named { name, .. } => {
            if let Some(symbol) = self.symbol_table.lookup(&name) {
                if let SymbolKind::Struct { fields } = &symbol.kind {
                    return fields.iter()
                        .find(|(fname, _)| fname == field)
                        .map(|(_, ty)| ty.clone())
                        .ok_or_else(|| vec![SemanticError::...]);
                }
            }
            // Silencieux fallback!
            Ok(AxleType::Inferred)
        }
        _ => Ok(AxleType::Inferred)  // Also silent
    }
}
```

#### APRÈS (Robuste)
```rust
// NEW: type_inference/field_access.rs
pub fn infer_field_type(
    struct_ref: &Expression,
    field_name: &str,
    struct_type: &AxleType,
    symbols: &ResolvedSymbols,
    span: Span,
) -> SemanticResult<AxleType> {
    let struct_type = TypeChecker::normalize(struct_type);
    
    let struct_name = match &struct_type {
        AxleType::Named { name, .. } => name.clone(),
        _ => return Err(vec![SemanticError::type_mismatch(
            format!("Cannot access field on {:?}", struct_type),
            span,
        )]),
    };

    let struct_symbol = symbols.symbol_table
        .lookup(&struct_name)
        .ok_or_else(|| vec![SemanticError::undefined_struct(&struct_name, span)])?;

    let fields = match &struct_symbol.kind {
        SymbolKind::Struct { fields } => fields.clone(),
        _ => return Err(vec![SemanticError::not_a_struct(&struct_name, span)]),
    };

    fields.iter()
        .find(|(fname, _)| fname == field_name)
        .map(|(_, ftype)| ftype.clone())
        .ok_or_else(|| {
            vec![SemanticError::field_not_found(field_name, &struct_name, span)]
        })
}
```

**Difference clé :**
- ❌ AVANT : Fallback silencieux à `Inferred`
- ✓ APRÈS : Erreur explicite ou type connu

---

## <a name="testing"></a> Testing Strategy

### Test Pyramid

```
                    /\
                   /  \
                  / E2E \  ← Integration tests (5%)
                 /────────\
                /          \
               /   Sema    \  ← Unit tests per module (75%)
              /   Module    \
             /────────────────\
            /  Infrastructure \  ← Foundation tests (20%)
           /──────────────────────\
```

### Test Organization

```
crates/axle_sema/tests/
├── infrastructure/
│   ├── node_registry_tests.rs
│   ├── semantic_context_tests.rs
│   └── declaration_index_tests.rs
│
├── pass_1_symbol_resolution.rs
├── pass_2_type_inference.rs
│   └── field_access_detailed_tests.rs
├── pass_3_validation.rs
└── integration/
    └── full_pipeline_tests.rs
```

### Running Tests

```bash
# All tests
cargo test --lib --test '*'

# Infrastructure only
cargo test infrastructure

# Specific module
cargo test field_access

# With output
cargo test -- --nocapture
```

---

## <a name="debugging"></a> Debugging Guide

### Debug Output

```rust
// In semantic analysis:
if std::env::var("DEBUG_SEMA").is_ok() {
    eprintln!("=== Node Registry ===");
    node_registry.dump();
    
    eprintln!("=== Symbol Table ===");
    symbol_table.dump();
}
```

**Usage:**
```bash
DEBUG_SEMA=1 cargo test test_field_access -- --nocapture
```

### Common Issues & Solutions

#### Issue 1: "Node not found in registry"
```rust
// Problem: emit_expr called with invalid NodeId
// Solution: Trace back where NodeId was allocated
// Check: Parent/child relationships in AST

// Debug:
if let None = registry.get(node_id) {
    eprintln!("MISSING NODE: {:?}", node_id);
    registry.dump();
    panic!("Node not found");
}
```

#### Issue 2: "Type is Inferred in codegen"
```rust
// Problem: Sema passed Inferred type to codegen
// Solution: Check type_inference module - missed a case

// Prevention: Validation pass checks this
if matches!(ty, AxleType::Inferred) {
    panic!("BUG: Inferred type reached codegen");
}
```

#### Issue 3: Field access still failing
```rust
// Problem: Old code still being called
// Solution: Verify feature flags and module paths

// In lib.rs:
pub mod type_inference;
pub use type_inference::field_access;

// In type_check.rs:
use crate::type_inference::field_access;  // ← Correct path
```

---

## <a name="rollback"></a> Rollback Plan

### If Migration Breaks

1. **Commit checkpoint before each phase**
   ```bash
   git commit -m "Phase 1: Infrastructure checkpoint"
   ```

2. **Maintain branch for old code**
   ```bash
   git branch old-architecture
   git checkout old-architecture
   ```

3. **Rollback if needed**
   ```bash
   git reset --hard <checkpoint>
   ```

### Fallback to Old System

If new architecture causes regressions:
1. Both systems can run in parallel temporarily
2. Use feature flags to switch:
   ```toml
   [features]
   new_architecture = []
   ```

3. Gradually migrate as features stabilize

---

## Timeline Summary

```
Week 1-2:  Phase 1 (Infrastructure)     │ 0% → 20% complete
Week 3:    Phase 2 (Passes 0&1)         │ 20% → 35% complete  
Week 4-5:  Phase 3 (Type Inference)     │ 35% → 65% complete [FOCUS]
Week 6:    Phase 4 (Validation)         │ 65% → 75% complete
Week 7-8:  Phase 5 (Codegen Integration)│ 75% → 95% complete
Week 9:    Phase 6 (Cleanup)            │ 95% → 100% complete

Total: ~9 weeks for COMPLETE migration with full testing
```

---

## Checkpoints de Réussite

- ✓ Phase 1: `cargo test` passes for infrastructure
- ✓ Phase 2: Old tests pass with new passes
- ✓ Phase 3: Field access tests 100% pass
- ✓ Phase 4: No Inferred types in valid programs
- ✓ Phase 5: Codegen produces correct LLVM
- ✓ Phase 6: All original tests still pass

