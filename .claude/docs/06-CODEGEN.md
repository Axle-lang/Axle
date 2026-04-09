# 06 — CODEGEN LLVM IR (axle_codegen)

> **Destinataire** : Agent Claude Code
> **Objectif** : Traduire l'AST annoté en LLVM IR via inkwell — guide complet d'implémentation.
> **Prérequis** : Safety analysis (05) complétée
> **Crate** : `crates/axle_codegen/`
> **Layer** : L3 — Generation
> **Dépendances** : `axle_common` (SafeProgram, ABI), `axle_ast`, `inkwell`
> **Estimation** : 12-15 heures (Claude Code)

---

## SOMMAIRE

1. [Architecture et état actuel](#1-architecture)
2. [Mapping types Axle → LLVM](#2-mapping-types)
3. [Codegen des fonctions](#3-codegen-fonctions)
4. [Codegen des expressions](#4-codegen-expressions)
5. [Codegen des statements](#5-codegen-statements)
6. [Codegen mémoire et runtime](#6-codegen-mémoire)
7. [Codegen strings](#7-codegen-strings)
8. [Codegen classes et vtable](#8-codegen-classes)
9. [Patterns et meilleures pratiques](#9-patterns)
10. [Ordre d'implémentation et tests](#10-ordre-et-tests)

---

## 1. Architecture

### État actuel

```
✅ COMPLET
  - Orchestration multi-pass (4 passes: runtime → types → signatures → bodies)
  - TypeMapper (Axle → LLVM)
  - ScopeStack (variables + shadowing)
  - DeferStack (cleanup LIFO)
  - LoopContext (break/continue targets)
  - Skeletons des modules

⏳ À IMPLÉMENTER
  - Expressions : 70% vides (littéraux OK, ops manquants)
  - Statements : 50% vides (variable decl OK, control flow manquant)
  - Types : 100% vides (struct/class/vtable)
  - Memory : 50% OK (string dedup existe, malloc/free appels manquent)
```

### Structure principale

```rust
//! Layer: L3 — Generation
//! Crate axle_codegen — Génération LLVM IR pour Axle.
//!
//! Depends on: axle_common (SafeProgram, TypedProgram, ABI constants), axle_ast
//! JAMAIS axle_sema, axle_parser, axle_lexer

use axle_common::{SafeProgram, abi};
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::builder::Builder;

pub struct Codegen<'ctx> {
    pub context:          &'ctx Context,
    pub module:           Module<'ctx>,
    pub builder:          Builder<'ctx>,
    pub type_mapper:      TypeMapper<'ctx>,
    scope:                ScopeStack<'ctx>,
    functions:            HashMap<String, FunctionValue<'ctx>>,
    runtime_fns:          HashMap<String, FunctionValue<'ctx>>,
    string_constants:     HashMap<String, GlobalValue<'ctx>>,
    type_map:             HashMap<NodeKey, AxleType>,
    current_function:     Option<FunctionValue<'ctx>>,
    loop_context:         Vec<LoopContext<'ctx>>,
    defer_stack:          Vec<Vec<DeferAction<'ctx>>>,
}

struct LoopContext<'ctx> {
    continue_block: BasicBlock<'ctx>,
    break_block:    BasicBlock<'ctx>,
}

struct DeferAction<'ctx> {
    kind:  DeferKind,
    value: PointerValue<'ctx>,
}

enum DeferKind { Free, Destructor, FunctionCall(String) }

pub fn generate(program: &SafeProgram, module_name: &str) -> Result<Module, CodegenError> {
    let context = Context::create();
    let mut cg  = Codegen::new(&context, module_name, &program.typed.type_map);
    cg.compile(&program.typed.program)?;
    Ok(cg.module)
}
```

### Stratégie multi-passes (ordre strict)

```
1. declare_runtime_functions()  — malloc, free, print, spawn, … (noms depuis axle_common::abi)
2. declare_types()              — struct/class LLVM types
3. declare_functions()          — signatures LLVM
4. codegen_function_bodies()    — corps des fonctions
```

---

## 2. Mapping Types Axle → LLVM

```
Axle        → LLVM IR             Taille
─────────────────────────────────────────────
i8          → i8                   8 bits
i16         → i16                  16 bits
i32         → i32                  32 bits (par défaut)
i64         → i64                  64 bits
f32         → float (f32)          32 bits
f64         → double (f64)         64 bits (par défaut)
boolean     → i1                   1 bit LLVM, 1 byte mémoire
char        → i32                  32 bits (codepoint Unicode)
string      → { ptr, i64 }         struct { ptr<i8> data, i64 length }
void        → void
ptr<T>      → ptr (opaque, LLVM17+) 64 bits
T | null    → { i1, T }            struct { has_value, T }
Future<T>   → ptr (opaque handle)
```

```rust
pub struct TypeMapper<'ctx> {
    context:     &'ctx Context,
    named_types: HashMap<String, StructType<'ctx>>,
}

impl<'ctx> TypeMapper<'ctx> {
    pub fn map_type(&self, ty: &AxleType) -> Result<BasicTypeEnum<'ctx>, CodegenError> {
        match ty {
            AxleType::I8      => Ok(self.context.i8_type().into()),
            AxleType::I16     => Ok(self.context.i16_type().into()),
            AxleType::I32     => Ok(self.context.i32_type().into()),
            AxleType::I64     => Ok(self.context.i64_type().into()),
            AxleType::F32     => Ok(self.context.f32_type().into()),
            AxleType::F64     => Ok(self.context.f64_type().into()),
            AxleType::Boolean => Ok(self.context.bool_type().into()),
            AxleType::Char    => Ok(self.context.i32_type().into()),

            // string → { ptr<i8>, i64 }
            AxleType::StringType => {
                let ptr = self.context.ptr_type(AddressSpace::default());
                let i64 = self.context.i64_type();
                Ok(self.context.struct_type(&[ptr.into(), i64.into()], false).into())
            }

            // ptr<T> → opaque pointer
            AxleType::Pointer(_) => {
                Ok(self.context.ptr_type(AddressSpace::default()).into())
            }

            // T[N] → array type ; T[] → ptr
            AxleType::Array { element_type, size: Some(n) } => {
                let elem = self.map_type(element_type)?;
                Ok(elem.array_type(*n as u32).into())
            }
            AxleType::Array { .. } => {
                Ok(self.context.ptr_type(AddressSpace::default()).into())
            }

            // Nullable ptr reste un ptr (nullptr = null)
            AxleType::Nullable(inner) if matches!(inner.as_ref(), AxleType::Pointer(_)) => {
                Ok(self.context.ptr_type(AddressSpace::default()).into())
            }
            // Nullable T → { i1 has_value, T }
            AxleType::Nullable(inner) => {
                let inner_llvm = self.map_type(inner)?;
                Ok(self.context.struct_type(
                    &[self.context.bool_type().into(), inner_llvm], false
                ).into())
            }

            // Future<T> et AsyncFuture<T> → opaque handle
            AxleType::Future(_) | AxleType::AsyncFuture(_) => {
                Ok(self.context.ptr_type(AddressSpace::default()).into())
            }

            // Type nommé (struct/class déclaré)
            AxleType::Named { name, .. } => {
                self.named_types.get(name)
                    .map(|t| (*t).into())
                    .ok_or_else(|| CodegenError::UnknownType { name: name.clone() })
            }

            AxleType::Void              => Err(CodegenError::CannotMapVoid),
            AxleType::Inferred | AxleType::Error => Err(CodegenError::UnresolvedType),
            _ => Err(CodegenError::UnknownType { name: format!("{:?}", ty) }),
        }
    }

    pub fn map_return_type(&self, ty: &AxleType) -> Result<AnyTypeEnum<'ctx>, CodegenError> {
        if matches!(ty, AxleType::Void) {
            Ok(self.context.void_type().into())
        } else {
            Ok(self.map_type(ty)?.into())
        }
    }
}
```

---

## 3. Codegen des Fonctions

### Déclaration (Pass 3)

```rust
fn declare_function(&mut self, func: &FunctionDecl) -> Result<(), CodegenError> {
    let param_types: Vec<BasicMetadataTypeEnum> = func.params.iter()
        .map(|p| Ok(self.type_mapper.map_type(&p.param_type)?.into()))
        .collect::<Result<_, CodegenError>>()?;

    let fn_type = if matches!(func.return_type, AxleType::Void) {
        self.context.void_type().fn_type(&param_types, false)
    } else {
        self.type_mapper.map_type(&func.return_type)?
            .fn_type(&param_types, false)
    };

    let function = self.module.add_function(&func.name, fn_type, None);
    self.functions.insert(func.name.clone(), function);
    Ok(())
}
```

### Corps de fonction (Pass 4)

```rust
fn codegen_function(&mut self, func: &FunctionDecl) -> Result<(), CodegenError> {
    let function = *self.functions.get(&func.name)
        .ok_or_else(|| CodegenError::UndeclaredFunction { name: func.name.clone() })?;

    self.current_function = Some(function);
    self.defer_stack.push(Vec::new());

    let entry = self.context.append_basic_block(function, "entry");
    self.builder.position_at_end(entry);

    // Allouer les paramètres dans le bloc d'entrée
    self.scope.push();
    for (i, param) in func.params.iter().enumerate() {
        let param_value = function.get_nth_param(i as u32).unwrap();
        let alloca = self.create_alloca_at_entry(&param.name, &param.param_type)?;
        self.builder.build_store(alloca, param_value).map_err(CodegenError::from)?;
        self.scope.define(param.name.clone(), alloca);
    }

    self.codegen_block(&func.body)?;

    // void → ret void si pas de terminateur
    if matches!(func.return_type, AxleType::Void) {
        if let Some(block) = self.builder.get_insert_block() {
            if block.get_terminator().is_none() {
                self.emit_defers()?;
                self.builder.build_return(None).map_err(CodegenError::from)?;
            }
        }
    }

    self.scope.pop();
    self.defer_stack.pop();
    self.current_function = None;
    Ok(())
}

/// RÈGLE LLVM : toutes les allocas dans le bloc d'entrée → mem2reg peut les optimiser.
fn create_alloca_at_entry(&self, name: &str, ty: &AxleType) -> Result<PointerValue<'ctx>, CodegenError> {
    let function = self.current_function.unwrap();
    let entry    = function.get_first_basic_block().unwrap();

    let tmp = self.context.create_builder();
    match entry.get_first_instruction() {
        Some(first) => tmp.position_before(&first),
        None        => tmp.position_at_end(entry),
    }

    let llvm_type = self.type_mapper.map_type(ty)?;
    Ok(tmp.build_alloca(llvm_type, name).map_err(CodegenError::from)?)
}

### Arena Allocation (NEW - Ownership System)

**Objective** : Automatically transform `new ClassName(...)` allocations in request-scoped functions to use arena allocation instead of malloc.

#### Context Detection

Arena allocation applies to:
- Functions called from HTTP handlers or within request scope
- Objects that don't escape scope (not stored in long-lived collections)
- Non-FFI classes

Non-arena allocation (malloc) applies to:
- Objects stored in `cache`, `HashMap`, `ArrayList` (collections)
- Objects marked with `@malloc` annotation
- FFI pointers

#### Codegen Strategy

**Phase 1: AST Annotation (Sema responsibility)**

The semantic analyzer marks each `new` expression:
- `Expression::New` if escapes scope → codegen as malloc
- `Expression::ArenaAllocate` if request-scoped → codegen as arena allocation

**Phase 2: Codegen Implementation**

```rust
fn codegen_arena_allocate(
    &mut self,
    class_name: &str,
    args: &[Expression],
) -> Result<PointerValue<'ctx>, CodegenError> {
    // 1. Get arena pointer (thread-local global)
    let arena_ptr = self.get_or_declare_arena_global()?;
    
    // 2. Call arena.allocate(sizeof(ClassName))
    let class_type = self.type_mapper.map_type(&AxleType::Named {
        name: class_name.to_string(),
        generic_args: vec![],
    })?;
    
    let size = self.context.i64_type().const_int(
        self.get_type_size(class_type), false
    );
    
    let allocate_fn = self.runtime_fns.get("arena_allocate")
        .ok_or_else(|| CodegenError::UndeclaredFunction {
            name: "arena_allocate".to_string()
        })?;
    
    let raw_ptr = self.builder.build_call(*allocate_fn, &[size.into()], "alloc")
        .map_err(CodegenError::from)?
        .try_as_basic_value()
        .left()
        .ok_or(CodegenError::UnexpectedVoidReturn)?;
    
    // 3. Cast to class pointer
    let class_ptr = self.builder.build_bitcast(
        raw_ptr,
        class_type.ptr_type(AddressSpace::default()),
        class_name
    ).into_pointer_value();
    
    // 4. Call constructor (if exists)
    self.call_constructor(class_ptr, class_name, args)?;
    
    Ok(class_ptr)
}

fn codegen_refcount_increment(
    &mut self,
    value: PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    // Load refcount block from object
    let refcount_fn = self.runtime_fns.get("refcount_increment")
        .ok_or_else(|| CodegenError::UndeclaredFunction {
            name: "refcount_increment".to_string()
        })?;
    
    self.builder.build_call(*refcount_fn, &[value.into()], "rc_inc")
        .map_err(CodegenError::from)?;
    Ok(())
}

fn codegen_refcount_decrement(
    &mut self,
    value: PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    let refcount_fn = self.runtime_fns.get("refcount_decrement")
        .ok_or_else(|| CodegenError::UndeclaredFunction {
            name: "refcount_decrement".to_string()
        })?;
    
    self.builder.build_call(*refcount_fn, &[value.into()], "rc_dec")
        .map_err(CodegenError::from)?;
    Ok(())
}
```

#### Arena Reset (Request Cleanup)

At the end of request-scoped async functions:

```rust
// Insert at end of request handler
fn insert_arena_reset(&mut self) -> Result<(), CodegenError> {
    let reset_fn = self.runtime_fns.get("arena_reset")
        .ok_or_else(|| CodegenError::UndeclaredFunction {
            name: "arena_reset".to_string()
        })?;
    
    self.builder.build_call(*reset_fn, &[], "arena_cleanup")
        .map_err(CodegenError::from)?;
    Ok(())
}
```

#### Thread-Local Arena Declaration

In `declare_runtime_functions()`:

```rust
// Declare thread-local arena storage
let arena_type = self.context.struct_type(&[
    self.context.ptr_type(AddressSpace::default()).into(),  // buffer
    self.context.i64_type().into(),                         // offset
    self.context.i64_type().into(),                         // capacity
], false);

self.module.add_global(arena_type, Some(AddressSpace::default()), "__thread_arena");
```

### Ownership-Aware Code Generation (NEW)

**Objective** : Handle ownership qualifiers in function parameters to control visibility and cleanup.

#### Parameter Ownership Rules

```rust
fn process(user: User)           // Borrowed: read-only access, object exists after
fn modify(user: mut<User>)       // Mutable: can modify, object exists after
fn delete(user: own<User>)       // Owned: function consumes, cannot use after
cache.users.add(user)            // Implicit shared<User>: auto-wrapped
```

#### Codegen Translation

All parameters are passed as pointers (no change in ABI), but ownership is codegen metadata:

```rust
// In codegen_function() parameter setup:
for (i, param) in func.params.iter().enumerate() {
    let param_value = function.get_nth_param(i as u32).unwrap();
    let alloca = self.create_alloca_at_entry(&param.name, &param.param_type)?;
    self.builder.build_store(alloca, param_value).map_err(CodegenError::from)?;
    
    // Register parameter with ownership kind
    self.scope.define_with_ownership(
        param.name.clone(),
        alloca,
        param.ownership  // NEW: OwnershipKind
    );
    
    // For owned parameters: track for cleanup
    if param.ownership == OwnershipKind::Owned {
        self.defer_stack.last_mut().unwrap().push(
            DeferAction::Destructor(alloca)
        );
    }
}
```

#### Mutable vs Immutable

- `User` (borrowed) → pointer to immutable data (can't call mutating methods)
- `mut<User>` (mutable) → pointer to mutable data (can call mutating methods)
- `own<User>` (owned) → pointer, cleanup at scope end

In codegen, both are pointers; semantic analyzer enforces mutation rules.

#### Shared<T> in Collections

When `ArrayList<shared<User>>` receives a `User`:

1. **Insertion in sema**: `refcount_increment(user)`
2. **Removal in sema**: `refcount_decrement(user)`
3. **Cleanup in codegen**: at collection drop, decrement all held refs

```rust
// When storing in collection:
// ArrayList.add(user) with ArrayList<shared<User>>
let user_ptr = // ... value
self.codegen_refcount_increment(user_ptr)?;  // rc++ (arc clone)
self.builder.build_call(
    array_add_fn,
    &[array_ptr.into(), user_ptr.into()],
    "add"
)?;
```
```
```

---

## 4. Codegen des Expressions

### Point d'entrée

```rust
fn codegen_expression(&mut self, expr: &Expression) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match &expr.kind {
```

### 4.1 Littéraux

```rust
        ExpressionKind::IntLiteral(v)   => Ok(self.context.i32_type().const_int(*v as u64, true).into()),
        ExpressionKind::FloatLiteral(v) => Ok(self.context.f64_type().const_float(*v).into()),
        ExpressionKind::BoolLiteral(v)  => Ok(self.context.bool_type().const_int(*v as u64, false).into()),
        ExpressionKind::CharLiteral(c)  => Ok(self.context.i32_type().const_int(*c as u32 as u64, false).into()),
        ExpressionKind::NullLiteral     => {
            let ty = expr.resolved_type.as_ref().ok_or(CodegenError::UnresolvedType)?;
            match ty {
                AxleType::Pointer(_) | AxleType::Future(_) => {
                    Ok(self.context.ptr_type(AddressSpace::default()).const_null().into())
                }
                AxleType::Nullable(_) => {
                    let nullable_type = self.type_mapper.map_type(ty)?.into_struct_type();
                    let false_val = self.context.bool_type().const_int(0, false);
                    Ok(nullable_type.const_named_struct(&[false_val.into()]).into())
                }
                _ => Err(CodegenError::CannotNullifyType { ty: format!("{:?}", ty) })
            }
        }
        ExpressionKind::StringLiteral(s)          => self.codegen_string_literal(s),
        ExpressionKind::StringInterpolation(parts) => self.codegen_string_interpolation(parts),
```

### 4.2 Identifiants

```rust
        ExpressionKind::Identifier(name) => {
            let ptr = self.scope.lookup(name)
                .ok_or_else(|| CodegenError::UndefinedVariable { name: name.clone() })?;
            let ty  = expr.resolved_type.as_ref().ok_or(CodegenError::UnresolvedType)?;
            let llvm_type = self.type_mapper.map_type(ty)?;
            Ok(self.builder.build_load(llvm_type, ptr, name).map_err(CodegenError::from)?)
        }
```

### 4.3 Opérations binaires

**RÈGLE CRITIQUE** : dispatcher sur le type via `type_map`.

```rust
        ExpressionKind::Binary { left, op, right } => {
            let lhs = self.codegen_expression(left)?;
            let rhs = self.codegen_expression(right)?;
            let ty  = expr.resolved_type.as_ref().unwrap_or(&AxleType::I32);
            self.codegen_binary_op(lhs, op, rhs, ty)
        }

// ─── impl codegen_binary_op ───
fn codegen_binary_op(
    &mut self,
    lhs: BasicValueEnum<'ctx>,
    op:  &BinaryOp,
    rhs: BasicValueEnum<'ctx>,
    ty:  &AxleType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let is_int   = ty.is_integer();
    let is_float = ty.is_float();

    match op {
        BinaryOp::Add => {
            if is_int   { Ok(self.builder.build_int_add(lhs.into_int_value(), rhs.into_int_value(), "add")?.into()) }
            else if is_float { Ok(self.builder.build_float_add(lhs.into_float_value(), rhs.into_float_value(), "fadd")?.into()) }
            else { Err(CodegenError::CannotAdd { ty: format!("{:?}", ty) }) }
        }
        BinaryOp::Sub => {
            if is_int   { Ok(self.builder.build_int_sub(lhs.into_int_value(), rhs.into_int_value(), "sub")?.into()) }
            else if is_float { Ok(self.builder.build_float_sub(lhs.into_float_value(), rhs.into_float_value(), "fsub")?.into()) }
            else { Err(CodegenError::CannotSub { ty: format!("{:?}", ty) }) }
        }
        BinaryOp::Mul => {
            if is_int   { Ok(self.builder.build_int_mul(lhs.into_int_value(), rhs.into_int_value(), "mul")?.into()) }
            else if is_float { Ok(self.builder.build_float_mul(lhs.into_float_value(), rhs.into_float_value(), "fmul")?.into()) }
            else { Err(CodegenError::CannotMul { ty: format!("{:?}", ty) }) }
        }
        BinaryOp::Div => {
            if is_int   { Ok(self.builder.build_int_signed_div(lhs.into_int_value(), rhs.into_int_value(), "div")?.into()) }
            else if is_float { Ok(self.builder.build_float_div(lhs.into_float_value(), rhs.into_float_value(), "fdiv")?.into()) }
            else { Err(CodegenError::CannotDiv { ty: format!("{:?}", ty) }) }
        }
        BinaryOp::Mod => {
            if is_int { Ok(self.builder.build_int_signed_rem(lhs.into_int_value(), rhs.into_int_value(), "rem")?.into()) }
            else { Err(CodegenError::CannotMod { ty: format!("{:?}", ty) }) }
        }
        BinaryOp::Eq => {
            let cmp = if is_int {
                self.builder.build_int_compare(IntPredicate::EQ, lhs.into_int_value(), rhs.into_int_value(), "eq")?
            } else {
                self.builder.build_float_compare(FloatPredicate::OEQ, lhs.into_float_value(), rhs.into_float_value(), "feq")?
            };
            Ok(cmp.into())
        }
        BinaryOp::Ne => {
            let cmp = if is_int {
                self.builder.build_int_compare(IntPredicate::NE, lhs.into_int_value(), rhs.into_int_value(), "ne")?
            } else {
                self.builder.build_float_compare(FloatPredicate::ONE, lhs.into_float_value(), rhs.into_float_value(), "fne")?
            };
            Ok(cmp.into())
        }
        BinaryOp::Lt  => { let c = if is_int { self.builder.build_int_compare(IntPredicate::SLT, lhs.into_int_value(), rhs.into_int_value(), "lt")? } else { self.builder.build_float_compare(FloatPredicate::OLT, lhs.into_float_value(), rhs.into_float_value(), "flt")? }; Ok(c.into()) }
        BinaryOp::Gt  => { let c = if is_int { self.builder.build_int_compare(IntPredicate::SGT, lhs.into_int_value(), rhs.into_int_value(), "gt")? } else { self.builder.build_float_compare(FloatPredicate::OGT, lhs.into_float_value(), rhs.into_float_value(), "fgt")? }; Ok(c.into()) }
        BinaryOp::Lte => { let c = if is_int { self.builder.build_int_compare(IntPredicate::SLE, lhs.into_int_value(), rhs.into_int_value(), "lte")? } else { self.builder.build_float_compare(FloatPredicate::OLE, lhs.into_float_value(), rhs.into_float_value(), "flte")? }; Ok(c.into()) }
        BinaryOp::Gte => { let c = if is_int { self.builder.build_int_compare(IntPredicate::SGE, lhs.into_int_value(), rhs.into_int_value(), "gte")? } else { self.builder.build_float_compare(FloatPredicate::OGE, lhs.into_float_value(), rhs.into_float_value(), "fgte")? }; Ok(c.into()) }

        BinaryOp::And    => Ok(self.builder.build_and(lhs.into_int_value(), rhs.into_int_value(), "and")?.into()),
        BinaryOp::Or     => Ok(self.builder.build_or(lhs.into_int_value(), rhs.into_int_value(), "or")?.into()),
        BinaryOp::BitAnd => Ok(self.builder.build_and(lhs.into_int_value(), rhs.into_int_value(), "band")?.into()),
        BinaryOp::BitOr  => Ok(self.builder.build_or(lhs.into_int_value(), rhs.into_int_value(), "bor")?.into()),
        BinaryOp::BitXor => Ok(self.builder.build_xor(lhs.into_int_value(), rhs.into_int_value(), "xor")?.into()),
        BinaryOp::Shl    => Ok(self.builder.build_left_shift(lhs.into_int_value(), rhs.into_int_value(), "shl")?.into()),
        BinaryOp::Shr    => Ok(self.builder.build_right_shift(lhs.into_int_value(), rhs.into_int_value(), true, "shr")?.into()),

        _ => Err(CodegenError::Internal { message: format!("Unimplemented binary op: {:?}", op) })
    }
}
```

### 4.4 Opérations unaires

```rust
        ExpressionKind::Unary { op, operand } => {
            let val = self.codegen_expression(operand)?;
            match op {
                UnaryOp::Neg    => Ok(self.builder.build_int_neg(val.into_int_value(), "neg")?.into()),
                UnaryOp::Not    => Ok(self.builder.build_not(val.into_int_value(), "not")?.into()),
                UnaryOp::BitNot => Ok(self.builder.build_not(val.into_int_value(), "bnot")?.into()),
                UnaryOp::Deref  => {
                    let operand_ty = operand.resolved_type.as_ref().ok_or(CodegenError::UnresolvedType)?;
                    let inner_ty = match operand_ty {
                        AxleType::Pointer(inner) => inner.as_ref(),
                        _ => return Err(CodegenError::CannotDereference { ty: format!("{:?}", operand_ty) }),
                    };
                    let llvm_type = self.type_mapper.map_type(inner_ty)?;
                    Ok(self.builder.build_load(llvm_type, val.into_pointer_value(), "deref")?.into())
                }
                UnaryOp::AddressOf => {
                    if let ExpressionKind::Identifier(name) = &operand.kind {
                        Ok(self.scope.lookup(name)
                            .ok_or_else(|| CodegenError::UndefinedVariable { name: name.clone() })?
                            .into())
                    } else {
                        Err(CodegenError::Internal { message: "Address-of only works on identifiers".into() })
                    }
                }
            }
        }
```

### 4.5 Incrémentation (post/pre)

```rust
        ExpressionKind::PostIncrement(operand) | ExpressionKind::PostDecrement(operand) => {
            let is_inc = matches!(&expr.kind, ExpressionKind::PostIncrement(_));
            if let ExpressionKind::Identifier(name) = &operand.kind {
                let ptr = self.scope.lookup(name).ok_or_else(|| CodegenError::UndefinedVariable { name: name.clone() })?;
                let ty  = operand.resolved_type.as_ref().ok_or(CodegenError::UnresolvedType)?;
                let old = self.builder.build_load(self.type_mapper.map_type(ty)?, ptr, name)?;
                let one = self.context.i32_type().const_int(1, false);
                let new = if is_inc {
                    self.builder.build_int_add(old.into_int_value(), one, "postinc")?
                } else {
                    self.builder.build_int_sub(old.into_int_value(), one, "postdec")?
                };
                self.builder.build_store(ptr, new)?;
                Ok(old) // Post → retourne l'ancienne valeur
            } else {
                Err(CodegenError::Internal { message: "Post-inc/dec only on identifiers".into() })
            }
        }

        ExpressionKind::PreIncrement(operand) | ExpressionKind::PreDecrement(operand) => {
            let is_inc = matches!(&expr.kind, ExpressionKind::PreIncrement(_));
            if let ExpressionKind::Identifier(name) = &operand.kind {
                let ptr = self.scope.lookup(name).ok_or_else(|| CodegenError::UndefinedVariable { name: name.clone() })?;
                let ty  = operand.resolved_type.as_ref().ok_or(CodegenError::UnresolvedType)?;
                let val = self.builder.build_load(self.type_mapper.map_type(ty)?, ptr, name)?;
                let one = self.context.i32_type().const_int(1, false);
                let new = if is_inc {
                    self.builder.build_int_add(val.into_int_value(), one, "preinc")?
                } else {
                    self.builder.build_int_sub(val.into_int_value(), one, "predec")?
                };
                self.builder.build_store(ptr, new)?;
                Ok(new.into()) // Pre → retourne la nouvelle valeur
            } else {
                Err(CodegenError::Internal { message: "Pre-inc/dec only on identifiers".into() })
            }
        }
```

### 4.6 Appel de fonction

```rust
        ExpressionKind::FunctionCall { callee, args, .. } => {
            if let ExpressionKind::Identifier(name) = &callee.kind {
                let function = *self.functions.get(name.as_str())
                    .ok_or_else(|| CodegenError::UndeclaredFunction { name: name.clone() })?;
                let arg_values: Vec<BasicMetadataValueEnum> = args.iter()
                    .map(|a| self.codegen_expression(a).map(|v| v.into()))
                    .collect::<Result<_, _>>()?;
                let call = self.builder.build_call(function, &arg_values, "call")?;
                Ok(call.try_as_basic_value().left()
                    .unwrap_or_else(|| self.context.bool_type().const_zero().into()))
            } else {
                Err(CodegenError::IndirectCallNotSupported)
            }
        }
```

### 4.7 Assignation

```rust
        ExpressionKind::Assignment { target, value } => {
            let target_ptr = self.codegen_lvalue(target)?;
            let val        = self.codegen_expression(value)?;
            self.builder.build_store(target_ptr, val)?;
            Ok(val)
        }

        ExpressionKind::CompoundAssignment { target, op, value } => {
            let target_ptr = self.codegen_lvalue(target)?;
            let ty = target.resolved_type.as_ref().ok_or(CodegenError::UnresolvedType)?;
            let lhs = self.builder.build_load(self.type_mapper.map_type(ty)?, target_ptr, "lhs")?;
            let rhs = self.codegen_expression(value)?;
            let result = self.codegen_binary_op(lhs, op, rhs, ty)?;
            self.builder.build_store(target_ptr, result)?;
            Ok(result)
        }
```

### 4.8 Accès de champ et indexing

```rust
        ExpressionKind::FieldAccess { object, field } => {
            let obj_ptr   = self.codegen_lvalue(object)?;
            let obj_ty    = object.resolved_type.as_ref().ok_or(CodegenError::UnresolvedType)?;
            let field_idx = self.get_field_index(obj_ty, field)?;
            let struct_ty = self.type_mapper.map_type(obj_ty)?.into_struct_type();
            let field_ptr = self.builder.build_struct_gep(struct_ty, obj_ptr, field_idx, field)?;
            let field_ty  = expr.resolved_type.as_ref().ok_or(CodegenError::UnresolvedType)?;
            Ok(self.builder.build_load(self.type_mapper.map_type(field_ty)?, field_ptr, field)?.into())
        }

        ExpressionKind::IndexAccess { object, index } => {
            let arr_ptr  = self.codegen_expression(object)?.into_pointer_value();
            let idx      = self.codegen_expression(index)?.into_int_value();
            let elem_ty  = match object.resolved_type.as_ref().ok_or(CodegenError::UnresolvedType)? {
                AxleType::Array { element_type, .. } => element_type.as_ref().clone(),
                _ => return Err(CodegenError::Internal { message: "index on non-array".into() }),
            };
            let elem_llvm = self.type_mapper.map_type(&elem_ty)?;
            let elem_ptr  = unsafe { self.builder.build_gep(elem_llvm, arr_ptr, &[idx], "elem_ptr")? };
            Ok(self.builder.build_load(elem_llvm, elem_ptr, "elem")?.into())
        }
```

### 4.9 Ternaire

```rust
        ExpressionKind::Ternary { condition, then_expr, else_expr } => {
            let cond      = self.codegen_expression(condition)?.into_int_value();
            let then_val  = self.codegen_expression(then_expr)?;
            let else_val  = self.codegen_expression(else_expr)?;
            Ok(self.builder.build_select(cond, then_val, else_val, "ternary")?.into())
        }
```

### 4.10 spawn, await, malloc, new

```rust
        ExpressionKind::Spawn(inner) => {
            let fn_ptr   = self.codegen_function_pointer(inner)?;
            let spawn_fn = self.runtime_fns.get(abi::ABI_SPAWN)
                .ok_or(CodegenError::MissingRuntimeFn { name: abi::ABI_SPAWN })?;
            Ok(self.builder.build_call(*spawn_fn, &[fn_ptr.into()], "future")?
                .try_as_basic_value().left().unwrap())
        }

        ExpressionKind::FutureGet { future, timeout_ms } => {
            let future_val = self.codegen_expression(future)?;
            let abi_name   = if timeout_ms.is_some() { abi::ABI_FUTURE_GET_TIMEOUT } else { abi::ABI_FUTURE_GET };
            let get_fn     = self.runtime_fns.get(abi_name).ok_or(CodegenError::MissingRuntimeFn { name: abi_name })?;
            let mut args: Vec<BasicMetadataValueEnum> = vec![future_val.into()];
            if let Some(t) = timeout_ms { args.push(self.codegen_expression(t)?.into()); }
            Ok(self.builder.build_call(*get_fn, &args, "result")?.try_as_basic_value().left().unwrap())
        }

        ExpressionKind::Malloc { element_type, count } => {
            let size_of_t = self.size_of_type(element_type)?;
            let count_val = self.codegen_expression(count)?.into_int_value();
            let total     = self.builder.build_int_mul(
                count_val, self.context.i64_type().const_int(size_of_t, false), "malloc_size"
            )?;
            let malloc_fn = self.runtime_fns.get(abi::ABI_MALLOC)
                .ok_or(CodegenError::MissingRuntimeFn { name: abi::ABI_MALLOC })?;
            Ok(self.builder.build_call(*malloc_fn, &[total.into()], "ptr")?
                .try_as_basic_value().left().unwrap())
        }

        ExpressionKind::New { class_name, args, .. } => {
            // Long-lived allocation (malloc + refcount)
            let ty       = AxleType::Named { name: class_name.clone(), generic_args: vec![] };
            let llvm_ty  = self.type_mapper.map_type(&ty)?;
            let size     = self.module.get_data_layout().get_store_size(&llvm_ty);
            let malloc_fn = self.runtime_fns.get(abi::ABI_MALLOC)
                .ok_or(CodegenError::MissingRuntimeFn { name: abi::ABI_MALLOC })?;
            let size_val = self.context.i64_type().const_int(size, false);
            let ptr      = self.builder.build_call(*malloc_fn, &[size_val.into()], "new")?
                .try_as_basic_value().left().unwrap().into_pointer_value();
            // TODO: appeler le constructeur
            Ok(ptr.into())
        }

        /// NEW: Arena allocation (request-scoped objects)
        /// Compiled from `new` in arena context to arena.allocate(sizeof(T))
        ExpressionKind::ArenaAllocate { class_name, args, .. } => {
            self.codegen_arena_allocate(class_name, args)
        }

        /// NEW: Refcount increment (when storing in collections)
        /// Called by semantic analyzer when object stored in ArrayList/HashMap
        ExpressionKind::RefcountIncrement(value_expr) => {
            let value = self.codegen_expression(value_expr)?.into_pointer_value();
            self.codegen_refcount_increment(value)?;
            Ok(value.into())
        }

        /// NEW: Refcount decrement (when removing from collections)
        /// Called by semantic analyzer and at scope end for shared<T>
        ExpressionKind::RefcountDecrement(value_expr) => {
            let value = self.codegen_expression(value_expr)?.into_pointer_value();
            self.codegen_refcount_decrement(value)?;
            Ok(value.into())
        }
```

### LValue helper

```rust
fn codegen_lvalue(&mut self, expr: &Expression) -> Result<PointerValue<'ctx>, CodegenError> {
    match &expr.kind {
        ExpressionKind::Identifier(name) => {
            self.scope.lookup(name).ok_or_else(|| CodegenError::UndefinedVariable { name: name.clone() })
        }
        ExpressionKind::FieldAccess { object, field } => {
            let obj_ptr   = self.codegen_lvalue(object)?;
            let obj_ty    = object.resolved_type.as_ref().ok_or(CodegenError::UnresolvedType)?;
            let field_idx = self.get_field_index(obj_ty, field)?;
            let struct_ty = self.type_mapper.map_type(obj_ty)?.into_struct_type();
            Ok(self.builder.build_struct_gep(struct_ty, obj_ptr, field_idx, "field_ptr")?)
        }
        ExpressionKind::IndexAccess { object, index } => {
            let arr_ptr  = self.codegen_expression(object)?.into_pointer_value();
            let idx      = self.codegen_expression(index)?.into_int_value();
            let elem_ty  = match object.resolved_type.as_ref().ok_or(CodegenError::UnresolvedType)? {
                AxleType::Array { element_type, .. } => element_type.as_ref().clone(),
                _ => return Err(CodegenError::Internal { message: "index on non-array".into() }),
            };
            let elem_llvm = self.type_mapper.map_type(&elem_ty)?;
            Ok(unsafe { self.builder.build_gep(elem_llvm, arr_ptr, &[idx], "index_ptr")? })
        }
        _ => Err(CodegenError::Internal { message: format!("Not an lvalue: {:?}", expr.kind) })
    }
}
```

---

## 5. Codegen des Statements

### Variable déclaration

```rust
fn codegen_variable_decl(&mut self, var: &VariableDecl) -> Result<(), CodegenError> {
    let alloca = self.create_alloca_at_entry(&var.name, &var.var_type)?;
    if let Some(init) = &var.initializer {
        let value = self.codegen_expression(init)?;
        self.builder.build_store(alloca, value)?;
    }
    self.scope.define(var.name.clone(), alloca);
    Ok(())
}
```

### If-Else

```rust
fn codegen_if(
    &mut self,
    condition:  &Expression,
    then_block: &Block,
    else_block: Option<&Block>,
    else_if:    Option<&Statement>,
) -> Result<(), CodegenError> {
    let cond     = self.codegen_expression(condition)?.into_int_value();
    let function = self.current_function.ok_or(CodegenError::Internal { message: "if outside fn".into() })?;

    let then_bb  = self.context.append_basic_block(function, "then");
    let else_bb  = self.context.append_basic_block(function, "else");
    let merge_bb = self.context.append_basic_block(function, "merge");

    self.builder.build_conditional_branch(cond, then_bb, else_bb)?;

    // Then
    self.builder.position_at_end(then_bb);
    self.scope.push();
    self.codegen_block(then_block)?;
    self.scope.pop();
    if self.builder.get_insert_block().unwrap().get_terminator().is_none() {
        self.builder.build_unconditional_branch(merge_bb)?;
    }

    // Else
    self.builder.position_at_end(else_bb);
    if let Some(eb) = else_block {
        self.scope.push(); self.codegen_block(eb)?; self.scope.pop();
    } else if let Some(ei) = else_if {
        self.codegen_statement(ei)?;
    }
    if self.builder.get_insert_block().unwrap().get_terminator().is_none() {
        self.builder.build_unconditional_branch(merge_bb)?;
    }

    self.builder.position_at_end(merge_bb);
    Ok(())
}
```

### While

```rust
fn codegen_while(&mut self, condition: &Expression, body: &Block) -> Result<(), CodegenError> {
    let function = self.current_function.ok_or(CodegenError::Internal { message: "while outside fn".into() })?;
    let cond_bb  = self.context.append_basic_block(function, "while_cond");
    let body_bb  = self.context.append_basic_block(function, "while_body");
    let end_bb   = self.context.append_basic_block(function, "while_end");

    self.builder.build_unconditional_branch(cond_bb)?;
    self.builder.position_at_end(cond_bb);
    let cond = self.codegen_expression(condition)?.into_int_value();
    self.builder.build_conditional_branch(cond, body_bb, end_bb)?;

    self.builder.position_at_end(body_bb);
    self.scope.push();
    self.loop_context.push(LoopContext { continue_block: cond_bb, break_block: end_bb });
    self.codegen_block(body)?;
    self.loop_context.pop();
    self.scope.pop();

    if self.builder.get_insert_block().unwrap().get_terminator().is_none() {
        self.builder.build_unconditional_branch(cond_bb)?;
    }
    self.builder.position_at_end(end_bb);
    Ok(())
}
```

### For classique

```rust
fn codegen_for(
    &mut self,
    init:      Option<&Statement>,
    condition: Option<&Expression>,
    update:    Option<&Expression>,
    body:      &Block,
) -> Result<(), CodegenError> {
    let function  = self.current_function.ok_or(CodegenError::Internal { message: "for outside fn".into() })?;
    self.scope.push();
    if let Some(s) = init { self.codegen_statement(s)?; }

    let cond_bb   = self.context.append_basic_block(function, "for_cond");
    let body_bb   = self.context.append_basic_block(function, "for_body");
    let update_bb = self.context.append_basic_block(function, "for_update");
    let end_bb    = self.context.append_basic_block(function, "for_end");

    self.builder.build_unconditional_branch(cond_bb)?;
    self.builder.position_at_end(cond_bb);
    if let Some(cond) = condition {
        let cond_val = self.codegen_expression(cond)?.into_int_value();
        self.builder.build_conditional_branch(cond_val, body_bb, end_bb)?;
    } else {
        self.builder.build_unconditional_branch(body_bb)?;
    }

    self.builder.position_at_end(body_bb);
    self.loop_context.push(LoopContext { continue_block: update_bb, break_block: end_bb });
    self.codegen_block(body)?;
    self.loop_context.pop();

    if self.builder.get_insert_block().unwrap().get_terminator().is_none() {
        self.builder.build_unconditional_branch(update_bb)?;
    }

    self.builder.position_at_end(update_bb);
    if let Some(upd) = update { self.codegen_expression(upd)?; }
    self.builder.build_unconditional_branch(cond_bb)?;

    self.builder.position_at_end(end_bb);
    self.scope.pop();
    Ok(())
}
```

### Break / Continue / Return / Defer / Free

```rust
fn codegen_break(&mut self) -> Result<(), CodegenError> {
    let ctx = self.loop_context.last().ok_or(CodegenError::Internal { message: "break outside loop".into() })?;
    self.builder.build_unconditional_branch(ctx.break_block)?;
    Ok(())
}

fn codegen_continue(&mut self) -> Result<(), CodegenError> {
    let ctx = self.loop_context.last().ok_or(CodegenError::Internal { message: "continue outside loop".into() })?;
    self.builder.build_unconditional_branch(ctx.continue_block)?;
    Ok(())
}

fn codegen_return(&mut self, expr: Option<&Expression>) -> Result<(), CodegenError> {
    self.emit_defers()?;
    if let Some(e) = expr {
        let val = self.codegen_expression(e)?;
        self.builder.build_return(Some(&val))?;
    } else {
        self.builder.build_return(None)?;
    }
    Ok(())
}

fn emit_defers(&mut self) -> Result<(), CodegenError> {
    if let Some(defers) = self.defer_stack.last().cloned() {
        let free_fn = self.runtime_fns.get(abi::ABI_FREE)
            .ok_or(CodegenError::MissingRuntimeFn { name: abi::ABI_FREE })?;
        for action in defers.iter().rev() {
            self.builder.build_call(*free_fn, &[action.value.into()], "").ok();
        }
    }
    Ok(())
}
```

---

## 6. Codegen Mémoire et Runtime

### Déclaration des fonctions runtime

Tous les noms viennent de `axle_common::abi` — jamais en dur.

```rust
fn declare_runtime_functions(&mut self) {
    let ptr  = self.context.ptr_type(AddressSpace::default());
    let i64  = self.context.i64_type();
    let void = self.context.void_type();

    let decls: &[(&str, FunctionType)] = &[
        (abi::ABI_MALLOC,             ptr.fn_type(&[i64.into()], false)),
        (abi::ABI_FREE,               void.fn_type(&[ptr.into()], false)),
        (abi::ABI_PRINT,              void.fn_type(&[ptr.into(), i64.into()], false)),
        (abi::ABI_SPAWN,              ptr.fn_type(&[ptr.into()], false)),
        (abi::ABI_FUTURE_GET,         ptr.fn_type(&[ptr.into()], false)),
        (abi::ABI_FUTURE_GET_TIMEOUT, ptr.fn_type(&[ptr.into(), i64.into()], false)),
        (abi::ABI_FUTURE_FREE,        void.fn_type(&[ptr.into()], false)),
        (abi::ABI_MUTEX_LOCK,         void.fn_type(&[ptr.into()], false)),
        (abi::ABI_MUTEX_UNLOCK,       void.fn_type(&[ptr.into()], false)),
        (abi::ABI_RUNTIME_INIT,       void.fn_type(&[], false)),
        (abi::ABI_RUNTIME_SHUTDOWN,   void.fn_type(&[], false)),
        (abi::ABI_ASYNC_WAKE,         void.fn_type(&[ptr.into()], false)),
    ];

    for (name, fn_type) in decls {
        let func = self.module.add_function(name, *fn_type, Some(Linkage::External));
        self.runtime_fns.insert(name.to_string(), func);
    }
}
```

---

## 7. Codegen Strings

### Littéraux avec déduplication

```rust
fn codegen_string_literal(&mut self, s: &str) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Déduplication : même contenu → même global
    if let Some(global) = self.string_constants.get(s) {
        return Ok(self.build_string_struct(global.as_pointer_value(), s.len()));
    }

    // Nouvelle constante globale (null-terminated)
    let bytes        = s.as_bytes();
    let array_type   = self.context.i8_type().array_type(bytes.len() as u32 + 1);
    let global_name  = format!(".str.{}", self.string_constants.len());
    let global       = self.module.add_global(array_type, None, &global_name);
    global.set_initializer(&self.context.const_string(bytes, true));
    global.set_constant(true);
    global.set_linkage(Linkage::Private);
    self.string_constants.insert(s.to_string(), global);

    Ok(self.build_string_struct(global.as_pointer_value(), s.len()))
}

fn build_string_struct(&self, ptr: PointerValue<'ctx>, len: usize) -> BasicValueEnum<'ctx> {
    let str_type = self.context.struct_type(&[
        self.context.ptr_type(AddressSpace::default()).into(),
        self.context.i64_type().into(),
    ], false);
    let len_val = self.context.i64_type().const_int(len as u64, false);
    str_type.const_named_struct(&[ptr.into(), len_val.into()]).into()
}
```

---

## 8. Codegen Classes et VTable

```
Objet en mémoire :
┌──────────────┐
│ vtable_ptr   │  → pointe vers la VTable de la classe
├──────────────┤
│ field_1      │
│ field_2      │
└──────────────┘

VTable :
┌──────────────┐
│ destructor   │  → fn ptr vers ~()
│ method_1     │  → fn ptr
└──────────────┘
```

```rust
fn declare_class_type(&mut self, class: &ClassDecl) -> Result<(), CodegenError> {
    let mut field_types: Vec<BasicTypeEnum> = Vec::new();

    // Premier champ : vtable pointer
    field_types.push(self.context.ptr_type(AddressSpace::default()).into());

    // Fields de la classe (depuis ClassMember::Field)
    for member in &class.members {
        if let ClassMember::Field(f) = member {
            field_types.push(self.type_mapper.map_type(&f.field_type)?);
        }
    }

    let struct_type = self.context.opaque_struct_type(&class.name);
    struct_type.set_body(&field_types, false);
    self.type_mapper.named_types.insert(class.name.clone(), struct_type);

    self.declare_vtable(class)?;
    Ok(())
}

fn declare_struct_type(&mut self, s: &StructDecl) -> Result<(), CodegenError> {
    let field_types: Vec<BasicTypeEnum> = s.fields.iter()
        .map(|f| self.type_mapper.map_type(&f.field_type))
        .collect::<Result<_, _>>()?;

    let struct_type = self.context.opaque_struct_type(&s.name);
    struct_type.set_body(&field_types, false);
    self.type_mapper.named_types.insert(s.name.clone(), struct_type);
    Ok(())
}
```

---

## 9. Patterns et Meilleures Pratiques

### Jamais de unwrap()

```rust
// ❌ MAUVAIS
let val = self.codegen_expression(expr).unwrap();

// ✅ BON
let val = self.codegen_expression(expr)?;
```

### Nommage explicite des valeurs LLVM

```rust
// ✅ Les noms apparaissent dans l'IR — indispensable pour le debug
let result = self.builder.build_int_add(a, b, "add")?;
let cond   = self.builder.build_int_compare(IntPredicate::SLT, a, b, "less_than")?;
```

### CFG bien formé — chaque bloc doit avoir un terminateur

```rust
// ✅ Vérifier avant d'insérer un branch
if self.builder.get_insert_block().unwrap().get_terminator().is_none() {
    self.builder.build_unconditional_branch(merge_bb)?;
}
```

### Scope géré en RAII

```rust
// ✅ Toujours push/pop en paires
self.scope.push();
// ... codegen ...
self.scope.pop();
```

### Type safety via type_map

```rust
// ✅ TOUJOURS utiliser type_map ou resolved_type pour dispatcher
let ty = expr.resolved_type.as_ref().ok_or(CodegenError::UnresolvedType)?;
if ty.is_integer() { /* int ops */ } else if ty.is_float() { /* float ops */ }
```

---

## 10. Ordre d'Implémentation et Tests

### Ordre strict (dépendances réelles)

```
1. TypeMapper → cargo test -p axle_codegen types::tests
2. Littéraux  → cargo test -p axle_codegen expressions::test_literals
3. Variables et scope → cargo test -p axle_codegen statements::test_variable_decl
4. Binary ops → cargo test -p axle_codegen expressions::test_binary_ops
5. Appels de fonction → cargo test -p axle_codegen expressions::test_function_call
6. Control flow → cargo test -p axle_codegen statements::test_if_statement
7. Boucles → cargo test -p axle_codegen statements::test_while_loop
8. Strings → cargo test -p axle_codegen expressions::test_string_literal
9. Structs/Classes → cargo test -p axle_codegen statements::test_struct_type
10. Defer/Memory → cargo test -p axle_codegen statements::test_defer
11. End-to-end → axle build samples/hello.axle -o /tmp/hello && /tmp/hello
```

### Checklist finale

#### Core Codegen
- [ ] Tous les littéraux (i32, i64, f32, f64, boolean, char, string, null)
- [ ] Variables déclarées, assignées, et lookup correctement
- [ ] Opérations binaires (arithmétique, comparaison, logique, bit-à-bit)
- [ ] Opérations unaires (neg, not, deref, address-of, pre/post-inc/dec)
- [ ] Appels de fonction avec arguments et retour
- [ ] If/else genère le bon CFG LLVM
- [ ] For classique, while, break, continue
- [ ] Strings dédupliquées comme `{ ptr, i64 }`
- [ ] Structs et field access fonctionnent
- [ ] Classes avec vtable déclarées
- [ ] malloc/free appelés correctement
- [ ] defer exécutés en LIFO avant return
- [ ] spawn appelle `__axle_spawn`

#### Ownership & Arena (NEW)
- [ ] `ExpressionKind::New` → malloc + optional constructor call
- [ ] `ExpressionKind::ArenaAllocate` → arena.allocate(sizeof(T))
- [ ] `ExpressionKind::RefcountIncrement` → atomic refcount++ call
- [ ] `ExpressionKind::RefcountDecrement` → atomic refcount-- call
- [ ] Thread-local arena global declared and accessible
- [ ] `arena_allocate(size)` runtime function declared
- [ ] `arena_reset()` runtime function declared
- [ ] `refcount_increment(ptr)` runtime function declared
- [ ] `refcount_decrement(ptr)` runtime function declared
- [ ] Arena cleanup inserted at end of request-scoped functions
- [ ] Parameter ownership kinds (Borrowed, Mutable, Owned, Shared) tracked
- [ ] Mutable parameters allow method calls, immutable do not

#### Architecture
- [ ] Module LLVM se vérifie (`module.verify()`)
- [ ] Code émis en object file (.o)
- [ ] Object file linké en exécutable
- [ ] `samples/hello.axle` compile et tourne sans segfault
- [ ] Zéro dépendance vers axle_sema, axle_parser, axle_lexer
- [ ] Tous les noms ABI depuis `axle_common::abi`

---

## 11. Ownership & Arena Allocation Pipeline (NEW)

### End-to-End Flow

```
┌──────────────────────────────────────────────────────────────────┐
│ Phase 1: Parser (01-LEXER → 02-AST)                              │
│ Output: Program with default OwnershipKind::Borrowed on params   │
└──────────────────────────────────────────────────────────────────┘
                              ↓
┌──────────────────────────────────────────────────────────────────┐
│ Phase 2: Semantic Analyzer (04-SEMA)                             │
│ - Infer OwnershipKind from mut<T>, own<T> syntax                 │
│ - Detect request-scoped vs long-lived objects                    │
│ - Mark new → Expression::New (malloc) or ArenaAllocate (arena)    │
│ - Auto-wrap collection values in shared<T>                       │
│ - Insert RefcountIncrement/Decrement nodes                       │
│ Output: TypedProgram with ownership info + arena expressions     │
└──────────────────────────────────────────────────────────────────┘
                              ↓
┌──────────────────────────────────────────────────────────────────┐
│ Phase 3: Codegen (06-CODEGEN)                                    │
│ - ExpressionKind::New → call malloc + constructor                │
│ - ExpressionKind::ArenaAllocate → call arena.allocate            │
│ - ExpressionKind::RefcountIncrement → call refcount_increment    │
│ - ExpressionKind::RefcountDecrement → call refcount_decrement    │
│ - Own<T> parameters: insert destructors in defer stack           │
│ - Request end: insert arena_reset() call                         │
│ Output: LLVM IR with malloc/arena/refcount operations            │
└──────────────────────────────────────────────────────────────────┘
                              ↓
┌──────────────────────────────────────────────────────────────────┐
│ Phase 4: LLVM Optimization & Linking                             │
│ - mem2reg optimizes allocas to registers                         │
│ - Inline optimization removes small function calls               │
│ Output: Native code (executable or shared library)               │
└──────────────────────────────────────────────────────────────────┘
```

### Example Transformation

**User code:**
```axle
async fn handleRequest(req: Request): Response {
    let user = new User(req.name)
    cache.users.add(user)
    println(user.name)
}
```

**After sema (TypedProgram with ownership):**
```
Declaration {
    Function {
        params: [Parameter { name: "req", type: Request, ownership: Borrowed }]
        body: Block {
            Stmt: VariableDecl {
                name: "user"
                initializer: Expression::ArenaAllocate {
                    class_name: "User"
                    args: [Expression::FieldAccess { ... }]
                }
            }
            Stmt: Expression {
                Expression::MethodCall {
                    object: cache.users
                    method: "add"
                    args: [Expression::RefcountIncrement(user)]
                }
            }
            Stmt: Expression { println(...) }
        }
    }
}
```

**After codegen (LLVM IR pseudocode):**
```llvm
define void @handleRequest(%Request* %req) {
  entry:
    %arena = load %Arena* @__thread_arena
    
    ; ArenaAllocate
    %size = 152  ; sizeof(User)
    %user_ptr = call i8* @arena_allocate(i64 %size)
    %user = bitcast i8* %user_ptr to %User*
    
    ; Call User constructor
    call void @User_constructor(%User* %user, i8* %name)
    
    ; RefcountIncrement
    call void @refcount_increment(i8* %user_ptr)
    
    ; cache.users.add
    call void @ArrayList_add(%ArrayList* @cache_users, i8* %user_ptr)
    
    ; println
    call void @println(i8* %user_ptr)
    
    ; cleanup (defer stack)
    call void @arena_reset()
    
    ret void
}
```

### Key Responsibilities by Phase

| Phase | Responsible For |
|-------|-----------------|
| **Lexer (01)** | Tokens: `mut`, `own`, `shared` |
| **Parser (02)** | AST: `OwnershipKind` field on `Parameter`, `Expression::New` variant |
| **Sema (04)** | Ownership inference, arena detection, expression transformation |
| **Codegen (06)** | Runtime calls: `arena_allocate`, `arena_reset`, `refcount_*` |

---

**Prochaine étape** → [07-CLI-BUILD.md](07-CLI-BUILD.md)

---

*Last Updated : 2026-04-07*
