# Diagrammes et Schémas : Nouvelle Architecture Axle

## 1. Pipeline Compilation Complète

```
┌────────────────────────────────────────────────────────────────────────────┐
│                         COMPILATION PIPELINE v2                            │
└────────────────────────────────────────────────────────────────────────────┘

INPUT: "fn main() { let p : Point = ...; let x = p.x; }"
  │
  ├─ [LEXER] ──→ Tokens
  │               "fn", "main", "(", ")", "{", ...
  │
  ├─ [PARSER] ──→ AST (raw)
  │               Program {
  │                 declarations: [
  │                   FunctionDecl { name: "main", ... }
  │                 ]
  │               }
  │
  ├─────────────────────────────────────────────────────────────────────────┐
  │                     [PHASE 04: SEMANTIC ANALYSIS]                       │
  ├─────────────────────────────────────────────────────────────────────────┤
  │                                                                          │
  │  ┌──────────────────────────────────────────────────────────────────┐  │
  │  │ PASS 0: DECLARATION INDEXING (NEW)                              │  │
  │  ├──────────────────────────────────────────────────────────────────┤  │
  │  │  INPUT: AST                                                      │  │
  │  │  ACTION: Linear scan, registrer all top-level declarations       │  │
  │  │  OUTPUT: DeclarationIndex                                        │  │
  │  │                                                                   │  │
  │  │  DeclarationIndex {                                              │  │
  │  │    functions: ["main", "foo", ...],                              │  │
  │  │    structs: ["Point", "Color", ...],                             │  │
  │  │    classes: [...],                                               │  │
  │  │    enums: [...],                                                 │  │
  │  │    global_vars: [...],                                           │  │
  │  │  }                                                               │  │
  │  │                                                                   │  │
  │  │  ✓ No type inference, no resolution yet                          │  │
  │  │  ✓ O(n) linear, deterministic                                    │  │
  │  │  ✓ Early detection of duplicate declarations                     │  │
  │  └──────────────────────────────────────────────────────────────────┘  │
  │                               │                                         │
  │                               ↓                                         │
  │  ┌──────────────────────────────────────────────────────────────────┐  │
  │  │ PASS 1: SYMBOL RESOLUTION                                        │  │
  │  ├──────────────────────────────────────────────────────────────────┤  │
  │  │  INPUT: AST + DeclarationIndex                                   │  │
  │  │  ACTION:                                                          │  │
  │  │    1. Build scope hierarchy                                       │  │
  │  │    2. Register all symbols with types known                       │  │
  │  │    3. Resolve imports                                             │  │
  │  │    4. Build call graph                                            │  │
  │  │  OUTPUT: ResolvedSymbols                                          │  │
  │  │                                                                   │  │
  │  │  ResolvedSymbols {                                               │  │
  │  │    symbol_table: SymbolTablev2 {                                 │  │
  │  │      scopes: {                                                    │  │
  │  │        global: {                                                  │  │
  │  │          "main": Fn { params: [], ret: void },                    │  │
  │  │          "Point": Struct { fields: [("x", i32), ("y", i32)] },    │  │
  │  │        },                                                          │  │
  │  │        function_main: {                                           │  │
  │  │          "p": Var { type: Named("Point") },                       │  │
  │  │          "x": Var { type: ??? },  ← to be inferred               │  │
  │  │        },                                                          │  │
  │  │      }                                                             │  │
  │  │    },                                                              │  │
  │  │    call_graph: CallGraph { ... },                                 │  │
  │  │    import_map: HashMap<String, Module>,                           │  │
  │  │    visibility_map: HashMap<NodeId, Visibility>,                   │  │
  │  │  }                                                                │  │
  │  │                                                                   │  │
  │  │  ✓ All symbols known and validated                               │  │
  │  │  ✓ No Inferred types at declaration level                        │  │
  │  │  ✓ Visibility rules enforced                                     │  │
  │  └──────────────────────────────────────────────────────────────────┘  │
  │                               │                                         │
  │                               ↓                                         │
  │  ┌──────────────────────────────────────────────────────────────────┐  │
  │  │ PASS 2: TYPE INFERENCE                                           │  │
  │  ├──────────────────────────────────────────────────────────────────┤  │
  │  │  INPUT: AST + ResolvedSymbols                                    │  │
  │  │  ACTION:                                                          │  │
  │  │    1. Walk all expressions                                        │  │
  │  │    2. Infer types with full unification                           │  │
  │  │    3. Allocate stable NodeIds                                     │  │
  │  │    4. Handle implicit conversions                                 │  │
  │  │  OUTPUT: TypedAst                                                 │  │
  │  │                                                                   │  │
  │  │  TypedAst {                                                       │  │
  │  │    program: Program { ... },  ← unchanged AST                    │  │
  │  │    node_registry: NodeRegistry {                                  │  │
  │  │      entries: [                                                   │  │
  │  │        NodeInfo { id: 0, kind: Identifier("p"), type: Point },    │  │
  │  │        NodeInfo { id: 1, kind: FieldAccess("x"), type: i32 },     │  │
  │  │        ...                                                        │  │
  │  │      ]                                                             │  │
  │  │    },                                                              │  │
  │  │  }                                                                │  │
  │  │                                                                   │  │
  │  │  ✓ NEVER have Inferred in type field                             │  │
  │  │  ✓ Stable NodeIds for all expressions                            │  │
  │  │  ✓ Complete type information                                      │  │
  │  └──────────────────────────────────────────────────────────────────┘  │
  │                               │                                         │
  │                               ↓                                         │
  │  ┌──────────────────────────────────────────────────────────────────┐  │
  │  │ PASS 3: SEMANTIC VALIDATION                                      │  │
  │  ├──────────────────────────────────────────────────────────────────┤  │
  │  │  INPUT: TypedAst + ResolvedSymbols                               │  │
  │  │  ACTION:                                                          │  │
  │  │    1. Check all paths return correctly                            │  │
  │  │    2. Validate null safety                                        │  │
  │  │    3. Check variable initialization                               │  │
  │  │    4. Verify array bounds (when statically possible)              │  │
  │  │  OUTPUT: ValidatedAst (type alias, validation passed)             │  │
  │  │                                                                   │  │
  │  │  ✓ All cross-cutting concerns validated                          │  │
  │  │  ✓ Safe to proceed to code generation                            │  │
  │  └──────────────────────────────────────────────────────────────────┘  │
  │                                                                          │
  ├─────────────────────────────────────────────────────────────────────────┤
  │                 IF ANY ERROR: ✗ Return all errors, STOP                 │
  ├─────────────────────────────────────────────────────────────────────────┤
  │                                                                          │
  ├─ OUTPUT: ValidatedAst (IR Symbolique Intermédiaire)                      │
  │                                                                          │
  ├─────────────────────────────────────────────────────────────────────────┐
  │                    [PHASE 05: CODE GENERATION]                          │
  ├─────────────────────────────────────────────────────────────────────────┤
  │                                                                          │
  │  Codegen::from_typed_ast(ValidatedAst) {                                │
  │    Pass 0: Declare FFI imports                                          │
  │    Pass 1: Declare types (via node_registry)                            │
  │    Pass 2: Declare function signatures                                  │
  │    Pass 3: Generate function bodies (traverse via NodeIds)              │
  │                          ↓                                              │
  │                    emit_expr(node_id) {                                 │
  │                      info = registry.get(node_id)                       │
  │                      type = info.inferred_type  ← NEVER Inferred        │
  │                      match info.kind:                                   │
  │                        FieldAccess → accurate struct layout             │
  │                        FunctionCall → verify exists & types             │
  │                        ... all cases covered with guarantees            │
  │                    }                                                    │
  │  }                                                                      │
  │                                                                          │
  ├─────────────────────────────────────────────────────────────────────────┤
  │                                                                          │
  ├─ OUTPUT: LLVM Module                                                     │
  │                                                                          │
  └─ [LLVM Backend] → Binary / Object File ────────────────────────────────┘
```

---

## 2. Comparaison : Node Lookup (Avant vs Après)

```
╔════════════════════════════════════════════════════════════════════════════╗
║                        LOOKUP: AVANT vs APRÈS                              ║
╚════════════════════════════════════════════════════════════════════════════╝

┌─ AVANT (Problématique) ─────────────────────────────────────────────────┐
│                                                                         │
│  HashMap<NodeKey, AxleType> où NodeKey = span.start                    │
│                                                                         │
│  Expression: p.x                                                        │
│  ├─ span.start = 150  ← Binary op (.)                                  │
│  ├─ span.end = 153                                                      │
│  │                                                                      │
│  │  lookup(150) in type_map                                             │
│  │  ├─ Miss? Codegen returns Inferred silencieusement                   │
│  │  ├─ Collision? Type écrasé par expression précédente                 │
│  │  └─ Out of bounds? Crash subtle                                     │
│  │                                                                      │
│  │  Result: Sometimes works, sometimes doesn't ✗ UNRELIABLE            │
│  │                                                                      │
│  └─────────────────────────────────────────────────────────────────────┘

┌─ APRÈS (Robuste) ───────────────────────────────────────────────────────┐
│                                                                         │
│  NodeRegistry(Vec<NodeInfo>) indexed by NodeId                          │
│                                                                         │
│  Expression: p.x                                                        │
│  ├─ Allocate NodeId(42)  ← Unique, never reused                        │
│  │                                                                      │
│  │  NodeInfo {                                                          │
│  │    id: 42,                                                           │
│  │    kind: FieldAccess { struct: 41, field: "x" },                     │
│  │    inferred_type: i32,  ← NEVER Inferred                            │
│  │    span: 150:153,                                                     │
│  │    parent_id: Some(43),                                              │
│  │  }                                                                    │
│  │                                                                      │
│  │  registry.get(NodeId(42))                                            │
│  │  ├─ Return: Some(NodeInfo) ✓                                        │
│  │  ├─ Type: i32 ✓ KNOWN                                               │
│  │  └─ No collisions, no fallback ✓ RELIABLE                           │
│  │                                                                      │
│  │  Result: Always correct ✓ RELIABLE                                  │
│  │                                                                      │
│  └─────────────────────────────────────────────────────────────────────┘

KEY IMPROVEMENT:
  • Spans (150) → many-to-many (collisions, fallback)
  • NodeIds (unique, allocated in sequence) → one-to-one (no collision)
```

---

## 3. Node Registry: Allocation & Lookup

```
┌─ NodeRegistry Internals ──────────────────────────────────────────────┐
│                                                                       │
│  pub struct NodeRegistry {                                            │
│      entries: Vec<NodeInfo>,          ← O(1) lookup                  │
│      expr_to_id: HashMap<ExprKey, NodeId>,  ← Dedup                 │
│  }                                                                    │
│                                                                       │
│  Allocation Sequence:                                                 │
│  ─────────────────────────                                            │
│                                                                       │
│  1. Expression: let x = 1 + 2                                         │
│     registry.allocate(                                                │
│       ExprKey::Literal { value: "1", type_hint: i32 },               │
│       NodeInfo { kind: IntLiteral(1), ... }                           │
│     ) → NodeId(0)                                                     │
│                                                                       │
│  2. Expression: 1 + 2                                                 │
│     NodeId(1) for IntLiteral(2)                                       │
│     NodeId(2) for BinaryOp { left: 0, op: Plus, right: 1 }            │
│                                                                       │
│  3. Variable declaration: let x                                       │
│     NodeId(3) for VariableDecl { name: "x" }                          │
│                                                                       │
│  Lookup:                                                              │
│  ──────                                                               │
│                                                                       │
│  codegen.emit_expr(NodeId(2)) {                                       │
│    info = registry.entries[2]                                         │
│      ↓                                                                │
│    NodeInfo {                                                         │
│      kind: BinaryOp { left: 0, op: Plus, right: 1 },                 │
│      inferred_type: i32,  ← Type KNOWN                                │
│      ...                                                              │
│    }                                                                   │
│      ↓                                                                │
│    emit_left = codegen.emit_expr(0)   → emit IntLiteral(1)           │
│    emit_right = codegen.emit_expr(1)  → emit IntLiteral(2)           │
│    result = builder.build_add(emit_left, emit_right)                 │
│      ↓                                                                │
│    Return: LLVM value (i32 + i32 = i32) ✓                            │
│  }                                                                    │
│                                                                       │
│  Guarantees:                                                          │
│  ───────────                                                          │
│  ✓ Every expression has a unique NodeId                              │
│  ✓ Every NodeId maps to exactly one NodeInfo                         │
│  ✓ inferred_type is NEVER Inferred                                   │
│  ✓ Lookup is O(1)                                                     │
│  ✓ No collisions, no fallbacks                                        │
│                                                                       │
└─────────────────────────────────────────────────────────────────────────┘
```

---

## 4. Type Inference Flow Detail

```
┌─ Type Inference: Detailed Flow ───────────────────────────────────────┐
│                                                                       │
│  Input: Program AST                                                   │
│  ├─ fn main() {                                                       │
│  │   let p : Point = ...;                                             │
│  │   let x = p.x;  ← Infer type of `x`                                │
│  │ }                                                                  │
│  │                                                                    │
│                                                                       │
│  TypeInferenceContext {                                               │
│    symbols: &ResolvedSymbols,                                         │
│    registry: &mut NodeRegistry,                                       │
│    typed_ast: &mut TypedAst,                                          │
│  }                                                                    │
│                                                                       │
│  Walk statements:                                                     │
│  ────────────────                                                     │
│                                                                       │
│  1. VariableDecl { name: "p", type_annotation: Point, init: ... }    │
│     ├─ inferred_type = Point (from annotation)                        │
│     ├─ record in registry                                             │
│     └─ continue                                                       │
│                                                                       │
│  2. VariableDecl { name: "x", type_annotation: None, init: p.x }      │
│     ├─ No annotation, infer from initializer                          │
│     │                                                                 │
│     ├─ Infer expression type of `p.x`:                                │
│     │                                                                 │
│     │  2a. Lookup "p" in symbol table                                 │
│     │      └─ Found: Var { type: Named("Point") }                    │
│     │         ├─ Allocate NodeId(0) for Identifier("p")               │
│     │         ├─ Record type: Point                                   │
│     │         └─ Continue                                             │
│     │                                                                 │
│     │  2b. Infer FieldAccess { struct: p, field: "x" }               │
│     │      ├─ Look up struct_type = Point                             │
│     │      ├─ Lookup field "x" in Point                               │
│     │      │  └─ symbols.lookup_struct("Point")                       │
│     │      │     └─ Found: Struct { fields: [("x", i32), ("y", i32)] }│
│     │      ├─ Find field "x"                                          │
│     │      │  └─ Found: i32 ✓                                         │
│     │      ├─ Allocate NodeId(1) for FieldAccess                      │
│     │      └─ Record type: i32                                        │
│     │                                                                 │
│     ├─ inferred_type of `p.x` = i32                                   │
│     ├─ Apply to variable `x`                                          │
│     ├─ Allocate NodeId(2) for VariableDecl("x")                       │
│     └─ Record type: i32                                               │
│                                                                       │
│  Result: TypedAst                                                     │
│  ──────                                                               │
│                                                                       │
│  NodeRegistry {                                                       │
│    entries: [                                                         │
│      NodeInfo {                                                       │
│        id: NodeId(0),                                                 │
│        kind: Identifier("p"),                                         │
│        inferred_type: Named("Point"),                                 │
│        span: 50:51,                                                    │
│      },                                                                │
│      NodeInfo {                                                       │
│        id: NodeId(1),                                                 │
│        kind: FieldAccess { struct: NodeId(0), field: "x" },           │
│        inferred_type: i32,  ← GUARANTEED NOT Inferred                 │
│        span: 50:53,                                                    │
│      },                                                                │
│      NodeInfo {                                                       │
│        id: NodeId(2),                                                 │
│        kind: VariableDecl { name: "x" },                              │
│        inferred_type: i32,  ← Inferred from init                      │
│        span: 56:57,                                                    │
│      },                                                                │
│    ]                                                                  │
│  }                                                                    │
│                                                                       │
│  ✓ All expressions have types                                         │
│  ✓ Field access type is correct                                       │
│  ✓ No Inferred in the registry                                        │
│                                                                       │
└─────────────────────────────────────────────────────────────────────────┘
```

---

## 5. Code Generation: emit_expr with NodeIds

```
┌─ Code Generation: emit_expr Flow ─────────────────────────────────────┐
│                                                                       │
│  Input: NodeId(1) [FieldAccess { struct: 0, field: "x" }]             │
│  Goal: Emit LLVM code to read field x from struct p                   │
│                                                                       │
│  emit_expr(node_id: NodeId) → LLVM BasicValueEnum {                   │
│    ┌─ Lookup node in registry                                         │
│    │  info = registry.get(node_id)?                                   │
│    │  ├─ NodeInfo {                                                   │
│    │  │   kind: FieldAccess { struct: 0, field: "x" },                │
│    │  │   inferred_type: i32,                                         │
│    │  │   ...                                                         │
│    │  │ }                                                              │
│    │  └─ Type is i32 ✓ (never Inferred)                               │
│    │                                                                  │
│    ├─ Dispatch on kind                                                │
│    │  match &info.kind {                                              │
│    │    FieldAccess { struct, field } => {                            │
│    │      ┌─ Emit struct expression                                   │
│    │      │  struct_value = emit_expr(struct)?  ← Recursion           │
│    │      │  // Returns LLVM pointer to Point                         │
│    │      │                                                           │
│    │      ├─ Lookup struct type                                       │
│    │      │  struct_type = registry.get(struct)?.inferred_type        │
│    │      │  // = Named("Point")                                      │
│    │      │                                                           │
│    │      ├─ Lookup struct definition                                 │
│    │      │  struct_def = symbol_table.lookup_struct("Point")?        │
│    │      │  // = Struct { fields: [("x", i32), ("y", i32)] }         │
│    │      │                                                           │
│    │      ├─ Find field offset                                        │
│    │      │  offset = struct_def.field_index("x")?  // = 0            │
│    │      │                                                           │
│    │      ├─ Compute field pointer (GEP)                              │
│    │      │  field_ptr = builder.build_struct_gep(                    │
│    │      │    struct_value,  ← pointer to Point                      │
│    │      │    offset,        ← 0 for first field                     │
│    │      │    "x_ptr"                                                │
│    │      │  )?                                                        │
│    │      │  // field_ptr is pointer to i32                           │
│    │      │                                                           │
│    │      ├─ Load value from pointer                                  │
│    │      │  llvm_type = type_mapper.to_llvm(i32)  ← i32              │
│    │      │  value = builder.build_load(                              │
│    │      │    llvm_type,      ← i32                                  │
│    │      │    field_ptr,      ← &i32                                 │
│    │      │    "x_val"                                                │
│    │      │  )?                                                        │
│    │      │  // value is LLVM i32                                     │
│    │      │                                                           │
│    │      └─ Return                                                   │
│    │         Ok(value)                                                │
│    │    }                                                              │
│    │    ... other cases ...                                           │
│    │  }                                                                │
│    │                                                                  │
│    └─ Return LLVM value                                               │
│       BasicValueEnum::IntValue(LLVM i32)                              │
│  }                                                                    │
│                                                                       │
│  GUARANTEES:                                                          │
│  ───────────                                                          │
│  ✓ Type is known (i32) → Correct LLVM type                            │
│  ✓ Struct type resolved → Correct layout                              │
│  ✓ Field exists → No undefined behavior                               │
│  ✓ Offset is correct → Memory safety                                  │
│  ✓ No fallbacks or Inferred                                           │
│                                                                       │
│  GENERATED LLVM (simplified):                                         │
│  ────────────────────────────                                         │
│                                                                       │
│  %struct.Point = type { i32, i32 }                                    │
│                                                                       │
│  define void @main() {                                                │
│    %p = alloca %struct.Point                                          │
│    ; ... initialize Point ...                                         │
│    %p.x_ptr = getelementptr %struct.Point,                            │
│                         %struct.Point* %p,                            │
│                         i32 0,  ← struct ptr                          │
│                         i32 0   ← field 0 (x)                         │
│    %p.x = load i32, i32* %p.x_ptr                                     │
│    ret void                                                           │
│  }                                                                    │
│                                                                       │
└─────────────────────────────────────────────────────────────────────────┘
```

---

## 6. Error Handling: Unified Pipeline

```
┌─ Error Handling: Unified Approach ────────────────────────────────────┐
│                                                                       │
│  Each pass returns: SemanticResult<T> = Result<T, Vec<Error>>        │
│                                                                       │
│  ┌─ Pass 0: Declaration Index ─┐                                     │
│  │  Err(vec![                  │                                      │
│  │    "Duplicate 'Point'",     │                                      │
│  │    "Duplicate 'main'",      │                                      │
│  │  ])                         │                                      │
│  └─────────────────────────────┘                                      │
│            │                                                          │
│            ├─ Error? → Abort here, report                             │
│            │                                                          │
│            └─ OK? Continue                                            │
│                    ↓                                                  │
│  ┌─ Pass 1: Symbol Resolution ──┐                                    │
│  │  Err(vec![                   │                                     │
│  │    "Undefined symbol 'foo'", │                                     │
│  │    "Type 'Color' not found",  │                                     │
│  │  ])                          │                                     │
│  └──────────────────────────────┘                                     │
│            │                                                          │
│            ├─ Error? → Abort here, report                             │
│            │                                                          │
│            └─ OK? Continue                                            │
│                    ↓                                                  │
│  ┌─ Pass 2: Type Inference ──────┐                                    │
│  │  Err(vec![                    │                                    │
│  │    "Type mismatch: i32 vs f64",│                                    │
│  │    "Field 'z' not found",      │                                    │
│  │  ])                           │                                    │
│  └────────────────────────────────┘                                   │
│            │                                                          │
│            ├─ Error? → Abort here, report                             │
│            │                                                          │
│            └─ OK? Continue                                            │
│                    ↓                                                  │
│  ┌─ Pass 3: Validation ──────────┐                                    │
│  │  Err(vec![                    │                                    │
│  │    "Not all paths return",    │                                    │
│  │    "Potential null deref",    │                                    │
│  │  ])                           │                                    │
│  └────────────────────────────────┘                                   │
│            │                                                          │
│            ├─ Error? → Abort here, report                             │
│            │                                                          │
│            └─ OK? Continue                                            │
│                    ↓                                                  │
│  ┌─ Pass 4: Code Generation ─────┐                                    │
│  │  Err(vec![                    │                                    │
│  │    "Unknown LLVM type",       │                                    │
│  │  ])                           │                                    │
│  └────────────────────────────────┘                                   │
│            │                                                          │
│            ├─ Error? → Report and abort                               │
│            │                                                          │
│            └─ OK? Done ✓                                              │
│                    ↓                                                  │
│            Output: LLVM Module                                        │
│                                                                       │
│  Benefits:                                                            │
│  ─────────                                                            │
│  ✓ Each pass either succeeds completely or fails cleanly              │
│  ✓ No partial state passed to next pass                               │
│  ✓ All errors in a pass collected & reported together                 │
│  ✓ Checkpoint between passes                                          │
│  ✓ Easy to debug (clear which pass failed)                            │
│                                                                       │
└─────────────────────────────────────────────────────────────────────────┘
```

---

## 7. Symbol Table v2: Hierarchical Structure

```
┌─ SymbolTablev2: Improved Architecture ────────────────────────────────┐
│                                                                       │
│  pub struct SymbolTablev2 {                                           │
│    scopes: Vec<Scope>,                                                │
│    current_scope_idx: usize,                                          │
│                                                                       │
│    // NEW: Fast lookups by category                                   │
│    function_index: HashMap<String, usize>,   ← Scope id              │
│    struct_index: HashMap<String, (usize, usize)>,  ← (scope, id)     │
│    class_index: HashMap<String, (usize, usize)>,                      │
│  }                                                                    │
│                                                                       │
│  Scope {                                                              │
│    parent: Option<usize>,                                             │
│    symbols: HashMap<String, Symbol>,                                  │
│    kind: ScopeKind,  ← Global | Function | Block | Class | Loop      │
│    function_name: Option<String>,                                     │
│  }                                                                    │
│                                                                       │
│  Symbol {                                                             │
│    id: SymbolId,  ← NEW: Stable ID                                    │
│    name: String,                                                      │
│    kind: SymbolKind,  ← Variable | Function | Struct | Class | Enum   │
│    type_: AxleType,  ← KNOWN after Pass 1                            │
│    span: Span,                                                        │
│    visibility: Visibility,  ← NEW: Public | Private | Internal        │
│    is_initialized: bool,                                              │
│  }                                                                    │
│                                                                       │
│  Lookup operations:                                                   │
│  ──────────────────                                                   │
│                                                                       │
│  1. lookup_function(name) → Option<FunctionDef>                       │
│     └─ Fast lookup via function_index                                 │
│        └─ O(1) instead of O(n)                                        │
│                                                                       │
│  2. lookup_struct(name) → Option<StructDef>                           │
│     ├─ Fast lookup via struct_index                                   │
│     ├─ Returns fields with offsets pre-computed                       │
│     └─ O(1) + O(fields) for layout                                    │
│                                                                       │
│  3. lookup_field(struct_name, field_name) → Option<(offset, type)>    │
│     ├─ Two-level lookup: struct → field                               │
│     └─ O(1) + O(1) worst case                                         │
│                                                                       │
│  4. lookup_in_scope(name) → Option<Symbol>                            │
│     └─ Current scope only                                             │
│        └─ O(1) with HashMap                                           │
│                                                                       │
│  5. lookup(name) → Option<Symbol>                                     │
│     ├─ Walk up scope chain                                            │
│     └─ O(d) where d = scope depth (usually small)                     │
│                                                                       │
│  Hierarchical Structure:                                              │
│  ────────────────────────                                             │
│                                                                       │
│  ┌─ Global Scope ─────────────────────┐                              │
│  │ Functions:                          │                              │
│  │  - main (scope_id: 1)               │                              │
│  │  - print (scope_id: 2)              │                              │
│  │ Structs:                            │                              │
│  │  - Point { x: i32, y: i32 }         │                              │
│  │  - Color { r: f32, g: f32, b: f32 }│                              │
│  │ Global vars:                        │                              │
│  │  - MAGIC_NUMBER: i32 = 42           │                              │
│  │                                     │                              │
│  │ ┌─ Function Scope (main) ───────────┤                              │
│  │ │ Parameters:                       │                              │
│  │ │  - args: [String]                 │                              │
│  │ │ Local vars:                       │                              │
│  │ │  - p: Point                       │                              │
│  │ │  - x: i32                         │                              │
│  │ │                                   │                              │
│  │ │ ┌─ Block Scope (if) ──────────────┤                              │
│  │ │ │ Local vars:                     │                              │
│  │ │ │  - temp: f64                    │                              │
│  │ │ └────────────────────────────────┘                               │
│  │ │                                   │                              │
│  │ │ ┌─ Loop Scope (for) ───────────────┤                              │
│  │ │ │ Local vars:                     │                              │
│  │ │ │  - i: i32  (loop var)           │                              │
│  │ │ └────────────────────────────────┘                               │
│  │ └────────────────────────────────────┘                              │
│  │                                                                     │
│  │ ┌─ Function Scope (print) ──────────┤                              │
│  │ │ Parameters:                       │                              │
│  │ │  - msg: String                    │                              │
│  │ └────────────────────────────────────┘                              │
│  └─────────────────────────────────────────────────────────────────────┘
│                                                                       │
│  Benefits of v2:                                                      │
│  ───────────────                                                      │
│  ✓ Indexed lookups: O(1) for types, functions, etc.                   │
│  ✓ Type information complete (never None after Pass 1)                │
│  ✓ Visibility tracking for access control                             │
│  ✓ Field offsets pre-computed for codegen                             │
│  ✓ Scope hierarchy clear and traceable                                │
│                                                                       │
└─────────────────────────────────────────────────────────────────────────┘
```

---

## 8. Key Data Structure Relationships

```
┌─────────────────────────────────────────────────────────────────────────┐
│                     DATA STRUCTURE RELATIONSHIPS                        │
└─────────────────────────────────────────────────────────────────────────┘

TypedProgram (INPUT to Codegen)
│
├─→ program: Program                    ← Original AST (unchanged)
│   ├─ declarations: Vec<Declaration>
│   └─ ...
│
├─→ node_registry: NodeRegistry         ← Core mapping
│   ├─ entries: Vec<NodeInfo>
│   │  ├─ [0]: NodeInfo { id, kind: Identifier, type: Point, ... }
│   │  ├─ [1]: NodeInfo { id, kind: FieldAccess, type: i32, ... }
│   │  └─ ...
│   │
│   └─ expr_to_id: HashMap<ExprKey, NodeId>  ← Dedup
│      ├─ ExprKey::Identifier("p") → NodeId(0)
│      ├─ ExprKey::FieldAccess(...) → NodeId(1)
│      └─ ...
│
├─→ symbol_table: SymbolTablev2        ← Symbol resolution
│   ├─ scopes: Vec<Scope>
│   ├─ function_index: HashMap
│   ├─ struct_index: HashMap
│   └─ class_index: HashMap
│
└─→ errors: Vec<SemanticError>          ← Empty if success

CODEGEN USES:
  • node_registry: For every expression lookup
  • symbol_table: For type definitions, field offsets, visibility
  • program.ast: For structure traversal
  
NO MORE:
  • Span-based lookups
  • HashMap<span.start, Type>
  • Fallback to Inferred
  • Silent failures
```

---

## Conclusion Visuelle

```
┌─────────────────────────────────────────────────────────────────────────┐
│                                                                         │
│  ANCIEN SYSTÈME:                          NOUVEAU SYSTÈME:              │
│  ────────────────                         ──────────────                │
│                                                                         │
│  HashMap<span, Type>                      Vec<NodeInfo>                │
│      ↓                                         ↓                        │
│  Fragile (collisions)          Robust (unique IDs)                     │
│  Silent fallbacks              Explicit errors                         │
│  Type = Inferred possible      Type = Always known                     │
│  Hard to debug                 Easy to trace                           │
│  Codegen guesses               Codegen verifies                        │
│                                                                         │
│  RESULT: Bugs → Runtime        RESULT: Errors → Compile-time ✓         │
│                                                                         │
└─────────────────────────────────────────────────────────────────────────┘
```

