# 06 — CODEGEN LLVM IR (axle_codegen)

> **Destinataire** : Agent Claude Code
> **Objectif** : Traduire l'AST annoté en LLVM IR via inkwell.
> **Prérequis** : Safety analysis (05) complétée
> **Crate** : `crates/axle_codegen/`
> **Layer** : L3 — Generation
> **Dépendances** : `axle_common` (SafeProgram, ABI), `axle_ast`, `inkwell`
> **Estimation** : 4-6 semaines

---

## SOMMAIRE

1. [Architecture du codegen](#1-architecture)
2. [Mapping types Axle → LLVM](#2-mapping-types)
3. [Codegen des fonctions](#3-codegen-fonctions)
4. [Codegen des expressions](#4-codegen-expressions)
5. [Codegen des statements](#5-codegen-statements)
6. [Codegen mémoire](#6-codegen-mémoire)
7. [Codegen strings](#7-codegen-strings)
8. [Codegen classes et vtable](#8-codegen-classes)
9. [Critères de validation](#9-critères-de-validation)

---

## 1. Architecture

### Structure principale

```rust
//! Layer: L3 — Generation
//! Crate axle_codegen — Génération LLVM IR pour Axle.
//!
//! Depends on: axle_common (SafeProgram, TypedProgram, ABI constants), axle_ast

use axle_common::{SafeProgram, abi};
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::builder::Builder;

pub struct Codegen<'ctx> {
    pub context:         &'ctx Context,
    pub module:          Module<'ctx>,
    pub builder:         Builder<'ctx>,
    pub type_mapper:     TypeMapper<'ctx>,

    // Scope des variables locales (alloca ptrs)
    scope:           ScopeStack<'ctx>,
    // Fonctions déclarées
    functions:       HashMap<String, FunctionValue<'ctx>>,
    // Fonctions runtime (depuis axle_common::abi)
    runtime_fns:     HashMap<String, FunctionValue<'ctx>>,
    // Constantes string globales (déduplication)
    string_constants: HashMap<String, GlobalValue<'ctx>>,
    // Map des types résolus (depuis TypedProgram)
    type_map:        HashMap<NodeKey, AxleType>,

    current_function: Option<FunctionValue<'ctx>>,
    loop_context:    Vec<LoopContext<'ctx>>,
    defer_stack:     Vec<Vec<DeferAction<'ctx>>>,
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
    let mut cg = Codegen::new(&context, module_name, &program.typed.type_map);
    cg.compile(&program.typed.program)?;
    Ok(cg.module)
}
```

### Stratégie multi-passes

```
1. declare_runtime_functions()  — déclarer malloc, free, print, spawn, etc. (noms depuis axle_common::abi)
2. declare_types()              — déclarer les struct/class LLVM types
3. declare_functions()          — déclarer les signatures LLVM de chaque fonction
4. codegen_function_bodies()    — générer le corps de chaque fonction
```

---

## 2. Mapping Types Axle → LLVM

**RÈGLE CRITIQUE** : Les types Java-style d'Axle se mappent directement sur des types LLVM précis.

```
Axle        → LLVM                    Taille
─────────────────────────────────────────────
int         → i32_type()              32 bits
long        → i64_type()              64 bits
short       → i16_type()              16 bits
float       → f32_type()              32 bits
double      → f64_type()              64 bits
boolean     → bool_type() (i1)        1 bit LLVM, 1 byte en mémoire
char        → i32_type()              32 bits (codepoint Unicode)
string      → { ptr<i8>, i64 }        struct {data, length}
void        → void_type()
ptr<T>      → ptr_type(opaque)        64 bits (opaque ptr LLVM 17+)
T?          → { i1 has_value, T }     struct nullable
Future<T>   → ptr_type(opaque)        opaque handle runtime
```

```rust
pub struct TypeMapper<'ctx> {
    context:     &'ctx Context,
    named_types: HashMap<String, StructType<'ctx>>,
}

impl<'ctx> TypeMapper<'ctx> {
    pub fn map_type(&self, ty: &AxleType) -> Result<BasicTypeEnum<'ctx>, CodegenError> {
        match ty {
            // ─── Primitifs Java-style ───
            AxleType::Int    => Ok(self.context.i32_type().into()),
            AxleType::Long   => Ok(self.context.i64_type().into()),
            AxleType::Short  => Ok(self.context.i16_type().into()),
            AxleType::Float  => Ok(self.context.f32_type().into()),
            AxleType::Double => Ok(self.context.f64_type().into()),
            AxleType::Boolean => Ok(self.context.bool_type().into()),
            AxleType::Char   => Ok(self.context.i32_type().into()), // codepoint Unicode

            // ─── String : { ptr<i8>, i64 length } ───
            AxleType::StringType => {
                let ptr = self.context.ptr_type(AddressSpace::default());
                let i64 = self.context.i64_type();
                Ok(self.context.struct_type(&[ptr.into(), i64.into()], false).into())
            }

            // ─── Pointeur (opaque ptr LLVM 17+) ───
            AxleType::Pointer(_) => {
                Ok(self.context.ptr_type(AddressSpace::default()).into())
            }

            // ─── Tableau statique ───
            AxleType::Array { element_type, size: Some(n) } => {
                let elem = self.map_type(element_type)?;
                Ok(elem.array_type(*n as u32).into())
            }
            // Tableau dynamique → pointer
            AxleType::Array { .. } => {
                Ok(self.context.ptr_type(AddressSpace::default()).into())
            }

            // ─── Nullable : { i1 has_value, T } ───
            // Exception : nullable pointer reste juste un ptr (null = nullptr)
            AxleType::Nullable(inner) if matches!(inner.as_ref(), AxleType::Pointer(_)) => {
                Ok(self.context.ptr_type(AddressSpace::default()).into())
            }
            AxleType::Nullable(inner) => {
                let inner_llvm = self.map_type(inner)?;
                Ok(self.context.struct_type(
                    &[self.context.bool_type().into(), inner_llvm],
                    false,
                ).into())
            }

            // ─── Future<T> et AsyncFuture<T> → handle opaque ───
            AxleType::Future(_) | AxleType::AsyncFuture(_) => {
                Ok(self.context.ptr_type(AddressSpace::default()).into())
            }

            // ─── Type nommé (struct/class) ───
            AxleType::Named { name, .. } => {
                self.named_types.get(name)
                    .map(|t| (*t).into())
                    .ok_or_else(|| CodegenError::UnknownType { name: name.clone() })
            }

            AxleType::Void => Err(CodegenError::CannotMapVoid),
            AxleType::Inferred | AxleType::Error => Err(CodegenError::UnresolvedType),
            _ => Err(CodegenError::UnknownType { name: format!("{:?}", ty) }),
        }
    }

    /// Convertit un AxleType en type de retour de fonction LLVM.
    pub fn map_return_type(&self, ty: &AxleType)
        -> Result<AnyTypeEnum<'ctx>, CodegenError>
    {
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
        let ret = self.type_mapper.map_type(&func.return_type)?;
        ret.fn_type(&param_types, false)
    };

    let function = self.module.add_function(&func.name, fn_type, None);
    self.functions.insert(func.name.clone(), function);
    Ok(())
}
```

### Génération du corps (Pass 4)

```rust
fn codegen_function(&mut self, func: &FunctionDecl) -> Result<(), CodegenError> {
    let function = *self.functions.get(&func.name)
        .ok_or_else(|| CodegenError::UndeclaredFunction { name: func.name.clone() })?;

    self.current_function = Some(function);
    self.defer_stack.push(Vec::new());

    // Bloc d'entrée
    let entry = self.context.append_basic_block(function, "entry");
    self.builder.position_at_end(entry);

    // Allouer les paramètres (alloca dans le bloc d'entrée, convention LLVM)
    self.scope.push();
    for (i, param) in func.params.iter().enumerate() {
        let param_value = function.get_nth_param(i as u32).unwrap();
        let alloca = self.create_alloca_at_entry(&param.name, &param.param_type)?;
        self.builder.build_store(alloca, param_value)
            .map_err(CodegenError::from)?;
        self.scope.define(param.name.clone(), alloca);
    }

    // Insérer les auto-defers (depuis SafeProgram.defers_to_insert)
    for defer in &self.defers_for_function(&func.name) {
        // Sera émis en fin de scope
    }

    // Générer le body
    self.codegen_block(&func.body)?;

    // Si void et pas de terminateur → ret void
    if matches!(func.return_type, AxleType::Void) {
        if let Some(block) = self.builder.get_insert_block() {
            if block.get_terminator().is_none() {
                self.emit_defers();
                self.builder.build_return(None).map_err(CodegenError::from)?;
            }
        }
    }

    self.scope.pop();
    self.defer_stack.pop();
    self.current_function = None;
    Ok(())
}

/// Crée une alloca dans le bloc d'entrée de la fonction courante.
/// Convention LLVM : toutes les allocas doivent être dans le bloc d'entrée
/// pour que mem2reg puisse les promouvoir en registres.
fn create_alloca_at_entry(&self, name: &str, ty: &AxleType) -> Result<PointerValue<'ctx>, CodegenError> {
    let function = self.current_function.unwrap();
    let entry = function.get_first_basic_block().unwrap();

    let tmp_builder = self.context.create_builder();
    match entry.get_first_instruction() {
        Some(first) => tmp_builder.position_before(&first),
        None        => tmp_builder.position_at_end(entry),
    }

    let llvm_type = self.type_mapper.map_type(ty)?;
    Ok(tmp_builder.build_alloca(llvm_type, name).map_err(CodegenError::from)?)
}
```

---

## 4. Codegen des Expressions

```rust
fn codegen_expression(&mut self, expr: &Expression) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match &expr.kind {
        // ─── Littéraux primitifs ───
        ExpressionKind::IntLiteral(v) => {
            Ok(self.context.i32_type().const_int(*v as u64, true).into())
        }
        ExpressionKind::FloatLiteral(v) => {
            Ok(self.context.f64_type().const_float(*v).into())
        }
        ExpressionKind::BoolLiteral(v) => {
            Ok(self.context.bool_type().const_int(*v as u64, false).into())
        }
        ExpressionKind::CharLiteral(c) => {
            Ok(self.context.i32_type().const_int(*c as u64, false).into())
        }
        ExpressionKind::NullLiteral => {
            Ok(self.context.ptr_type(AddressSpace::default()).const_null().into())
        }
        ExpressionKind::StringLiteral(s) => {
            self.codegen_string_literal(s)
        }
        ExpressionKind::StringInterpolation(parts) => {
            self.codegen_string_interpolation(parts)
        }

        // ─── Identifiant → load depuis alloca ───
        ExpressionKind::Identifier(name) => {
            let ptr = self.scope.lookup(name)
                .ok_or_else(|| CodegenError::UndefinedVariable { name: name.clone() })?;
            let resolved_type = expr.resolved_type.as_ref()
                .ok_or(CodegenError::UnresolvedType)?;
            let llvm_type = self.type_mapper.map_type(resolved_type)?;
            Ok(self.builder.build_load(llvm_type, ptr, name)
                .map_err(CodegenError::from)?)
        }

        // ─── Opérateur binaire ───
        ExpressionKind::Binary { left, op, right } => {
            let lhs = self.codegen_expression(left)?;
            let rhs = self.codegen_expression(right)?;
            self.codegen_binary_op(lhs, op, rhs,
                expr.resolved_type.as_ref().unwrap_or(&AxleType::Int))
        }

        // ─── Appel de fonction ───
        ExpressionKind::FunctionCall { callee, args, .. } => {
            if let ExpressionKind::Identifier(name) = &callee.kind {
                let function = self.functions.get(name)
                    .ok_or_else(|| CodegenError::UndeclaredFunction { name: name.clone() })?;
                let arg_values: Vec<BasicMetadataValueEnum> = args.iter()
                    .map(|a| self.codegen_expression(a).map(|v| v.into()))
                    .collect::<Result<_, _>>()?;
                let call = self.builder.build_call(*function, &arg_values, "call")
                    .map_err(CodegenError::from)?;
                Ok(call.try_as_basic_value().left()
                    .unwrap_or_else(|| self.context.bool_type().const_zero().into()))
            } else {
                Err(CodegenError::IndirectCallNotSupported)
            }
        }

        // ─── spawn expr → appelle __axle_spawn ───
        ExpressionKind::Spawn(inner) => {
            // Créer un pointeur de fonction pour inner
            let fn_ptr = self.codegen_function_pointer(inner)?;
            let spawn_fn = self.runtime_fns.get(abi::ABI_SPAWN)
                .ok_or(CodegenError::MissingRuntimeFn { name: abi::ABI_SPAWN })?;
            let result = self.builder.build_call(*spawn_fn, &[fn_ptr.into()], "future")
                .map_err(CodegenError::from)?;
            Ok(result.try_as_basic_value().left().unwrap())
        }

        // ─── future.get() → appelle __axle_future_get ───
        ExpressionKind::FutureGet { future, timeout_ms } => {
            let future_val = self.codegen_expression(future)?;
            let abi_name = if timeout_ms.is_some() {
                abi::ABI_FUTURE_GET_TIMEOUT
            } else {
                abi::ABI_FUTURE_GET
            };
            let get_fn = self.runtime_fns.get(abi_name)
                .ok_or(CodegenError::MissingRuntimeFn { name: abi_name })?;
            let mut args: Vec<BasicMetadataValueEnum> = vec![future_val.into()];
            if let Some(timeout) = timeout_ms {
                args.push(self.codegen_expression(timeout)?.into());
            }
            let result = self.builder.build_call(*get_fn, &args, "result")
                .map_err(CodegenError::from)?;
            Ok(result.try_as_basic_value().left().unwrap())
        }

        // ─── malloc<T>(n) ───
        ExpressionKind::Malloc { target_type, count } => {
            let size_of_t = self.size_of_type(target_type)?;
            let count_val = self.codegen_expression(count)?;
            // Calculer size = count * sizeof(T)
            let total_size = self.builder.build_int_mul(
                count_val.into_int_value(),
                self.context.i64_type().const_int(size_of_t, false),
                "malloc_size",
            ).map_err(CodegenError::from)?;
            let malloc_fn = self.runtime_fns.get(abi::ABI_MALLOC)
                .ok_or(CodegenError::MissingRuntimeFn { name: abi::ABI_MALLOC })?;
            let ptr = self.builder.build_call(*malloc_fn, &[total_size.into()], "ptr")
                .map_err(CodegenError::from)?;
            Ok(ptr.try_as_basic_value().left().unwrap())
        }

        // ─── Accès de champ ───
        ExpressionKind::FieldAccess { object, field } => {
            let obj_ptr = self.codegen_lvalue(object)?;
            let field_idx = self.get_field_index(
                object.resolved_type.as_ref().unwrap(), field)?;
            let field_ptr = self.builder.build_struct_gep(
                self.type_mapper.map_type(object.resolved_type.as_ref().unwrap())?,
                obj_ptr, field_idx as u32, field,
            ).map_err(CodegenError::from)?;
            let field_type = self.type_mapper.map_type(
                expr.resolved_type.as_ref().unwrap())?;
            Ok(self.builder.build_load(field_type, field_ptr, field)
                .map_err(CodegenError::from)?)
        }

        // ─── Accès tableau ───
        ExpressionKind::IndexAccess { object, index } => {
            let arr_ptr = self.codegen_lvalue(object)?;
            let idx_val = self.codegen_expression(index)?;
            let elem_type = match object.resolved_type.as_ref().unwrap() {
                AxleType::Array { element_type, .. } => {
                    self.type_mapper.map_type(element_type)?
                }
                _ => return Err(CodegenError::IndexNonArray),
            };
            let elem_ptr = unsafe {
                self.builder.build_gep(elem_type, arr_ptr, &[idx_val.into_int_value()], "elem")
                    .map_err(CodegenError::from)?
            };
            Ok(self.builder.build_load(elem_type, elem_ptr, "elem_val")
                .map_err(CodegenError::from)?)
        }

        // ─── Cast (expr as Type) ───
        ExpressionKind::Cast { expr: inner, target_type } => {
            let val = self.codegen_expression(inner)?;
            let src_type = inner.resolved_type.as_ref().unwrap();
            self.codegen_cast(val, src_type, target_type)
        }

        // ─── new ClassName(args) ───
        ExpressionKind::New { class_name, args, .. } => {
            let struct_type = self.type_mapper.named_types.get(class_name)
                .ok_or_else(|| CodegenError::UnknownType { name: class_name.clone() })?;
            // Allouer sur le heap
            let size = struct_type.size_of()
                .ok_or(CodegenError::ZeroSizeType)?;
            let malloc_fn = self.runtime_fns.get(abi::ABI_MALLOC).unwrap();
            let ptr = self.builder.build_call(*malloc_fn, &[size.into()], "obj_ptr")
                .map_err(CodegenError::from)?
                .try_as_basic_value().left().unwrap();
            // Appeler le constructeur
            let ctor_name = format!("{}_constructor", class_name);
            if let Some(ctor) = self.functions.get(&ctor_name) {
                let mut ctor_args: Vec<BasicMetadataValueEnum> = vec![ptr.into()];
                for arg in args {
                    ctor_args.push(self.codegen_expression(arg)?.into());
                }
                self.builder.build_call(*ctor, &ctor_args, "")
                    .map_err(CodegenError::from)?;
            }
            Ok(ptr)
        }

        _ => Err(CodegenError::Unimplemented { kind: format!("{:?}", expr.kind) }),
    }
}

fn codegen_binary_op(
    &mut self,
    lhs: BasicValueEnum<'ctx>,
    op: &BinaryOp,
    rhs: BasicValueEnum<'ctx>,
    result_type: &AxleType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let is_float = result_type.is_float();
    let b = &self.builder;

    match op {
        BinaryOp::Add => Ok(if is_float {
            b.build_float_add(lhs.into_float_value(), rhs.into_float_value(), "fadd")
                .map(|v| v.into()).map_err(CodegenError::from)?
        } else {
            b.build_int_add(lhs.into_int_value(), rhs.into_int_value(), "iadd")
                .map(|v| v.into()).map_err(CodegenError::from)?
        }),
        BinaryOp::Sub => Ok(if is_float {
            b.build_float_sub(lhs.into_float_value(), rhs.into_float_value(), "fsub")
                .map(|v| v.into()).map_err(CodegenError::from)?
        } else {
            b.build_int_sub(lhs.into_int_value(), rhs.into_int_value(), "isub")
                .map(|v| v.into()).map_err(CodegenError::from)?
        }),
        BinaryOp::Mul => Ok(if is_float {
            b.build_float_mul(lhs.into_float_value(), rhs.into_float_value(), "fmul")
                .map(|v| v.into()).map_err(CodegenError::from)?
        } else {
            b.build_int_mul(lhs.into_int_value(), rhs.into_int_value(), "imul")
                .map(|v| v.into()).map_err(CodegenError::from)?
        }),
        BinaryOp::Eq => Ok(if is_float {
            b.build_float_compare(inkwell::FloatPredicate::OEQ,
                lhs.into_float_value(), rhs.into_float_value(), "feq")
                .map(|v| v.into()).map_err(CodegenError::from)?
        } else {
            b.build_int_compare(inkwell::IntPredicate::EQ,
                lhs.into_int_value(), rhs.into_int_value(), "ieq")
                .map(|v| v.into()).map_err(CodegenError::from)?
        }),
        BinaryOp::Less => Ok(b.build_int_compare(
            inkwell::IntPredicate::SLT,
            lhs.into_int_value(), rhs.into_int_value(), "lt")
            .map(|v| v.into()).map_err(CodegenError::from)?),
        BinaryOp::And => Ok(b.build_and(
            lhs.into_int_value(), rhs.into_int_value(), "and")
            .map(|v| v.into()).map_err(CodegenError::from)?),
        BinaryOp::Or  => Ok(b.build_or(
            lhs.into_int_value(), rhs.into_int_value(), "or")
            .map(|v| v.into()).map_err(CodegenError::from)?),
        _ => Err(CodegenError::Unimplemented { kind: format!("{:?}", op) }),
    }
}
```

---

## 5. Codegen des Statements

```rust
fn codegen_statement(&mut self, stmt: &Statement) -> Result<(), CodegenError> {
    match &stmt.kind {
        // ─── Déclaration de variable ───
        StatementKind::VariableDecl(var) => {
            let llvm_type = self.type_mapper.map_type(&var.var_type)?;
            let alloca = self.create_alloca_at_entry(&var.name, &var.var_type)?;
            if let Some(init) = &var.initializer {
                let val = self.codegen_expression(init)?;
                self.builder.build_store(alloca, val).map_err(CodegenError::from)?;
            }
            self.scope.define(var.name.clone(), alloca);
        }

        // ─── Return ───
        StatementKind::Return(Some(expr)) => {
            let val = self.codegen_expression(expr)?;
            self.emit_defers();
            self.builder.build_return(Some(&val)).map_err(CodegenError::from)?;
        }
        StatementKind::Return(None) => {
            self.emit_defers();
            self.builder.build_return(None).map_err(CodegenError::from)?;
        }

        // ─── If / else ───
        StatementKind::If { condition, then_block, else_block, else_if } => {
            let func = self.current_function.unwrap();
            let cond_val = self.codegen_expression(condition)?
                .into_int_value();

            let then_b  = self.context.append_basic_block(func, "then");
            let else_b  = self.context.append_basic_block(func, "else");
            let merge_b = self.context.append_basic_block(func, "merge");

            let else_target = if else_block.is_some() || else_if.is_some() { else_b } else { merge_b };
            self.builder.build_conditional_branch(cond_val, then_b, else_target)
                .map_err(CodegenError::from)?;

            // Then
            self.builder.position_at_end(then_b);
            self.codegen_block(then_block)?;
            if then_b.get_terminator().is_none() {
                self.builder.build_unconditional_branch(merge_b).map_err(CodegenError::from)?;
            }

            // Else
            self.builder.position_at_end(else_b);
            if let Some(else_blk) = else_block {
                self.codegen_block(else_blk)?;
            } else if let Some(else_if_stmt) = else_if {
                self.codegen_statement(else_if_stmt)?;
            }
            if else_b.get_terminator().is_none() {
                self.builder.build_unconditional_branch(merge_b).map_err(CodegenError::from)?;
            }

            self.builder.position_at_end(merge_b);
        }

        // ─── For loop ───
        StatementKind::ForLoop { init, condition, update, body } => {
            let func = self.current_function.unwrap();
            let cond_b = self.context.append_basic_block(func, "for_cond");
            let body_b = self.context.append_basic_block(func, "for_body");
            let incr_b = self.context.append_basic_block(func, "for_incr");
            let exit_b = self.context.append_basic_block(func, "for_exit");

            // Init
            if let Some(init_stmt) = init {
                self.codegen_statement(init_stmt)?;
            }
            self.builder.build_unconditional_branch(cond_b).map_err(CodegenError::from)?;

            // Condition
            self.builder.position_at_end(cond_b);
            if let Some(cond_expr) = condition {
                let cond_val = self.codegen_expression(cond_expr)?.into_int_value();
                self.builder.build_conditional_branch(cond_val, body_b, exit_b)
                    .map_err(CodegenError::from)?;
            } else {
                self.builder.build_unconditional_branch(body_b).map_err(CodegenError::from)?;
            }

            // Body
            self.builder.position_at_end(body_b);
            self.loop_context.push(LoopContext { continue_block: incr_b, break_block: exit_b });
            self.codegen_block(body)?;
            self.loop_context.pop();
            if body_b.get_terminator().is_none() {
                self.builder.build_unconditional_branch(incr_b).map_err(CodegenError::from)?;
            }

            // Incrémentation
            self.builder.position_at_end(incr_b);
            if let Some(upd) = update {
                self.codegen_expression(upd)?;
            }
            self.builder.build_unconditional_branch(cond_b).map_err(CodegenError::from)?;

            self.builder.position_at_end(exit_b);
        }

        // ─── For-each (of) ─── appel de méthode iterator
        StatementKind::ForEach { variable, var_type, iterable, body } => {
            // Générer un appel à iterable.size() + iterable.get(i) pattern
            // En pratique : générer un for classique i de 0 à size()-1
            // avec variable = iterable.get(i)
            self.codegen_foreach(variable, var_type, iterable, body)?;
        }

        // ─── While ───
        StatementKind::While { condition, body } => {
            let func = self.current_function.unwrap();
            let cond_b = self.context.append_basic_block(func, "while_cond");
            let body_b = self.context.append_basic_block(func, "while_body");
            let exit_b = self.context.append_basic_block(func, "while_exit");

            self.builder.build_unconditional_branch(cond_b).map_err(CodegenError::from)?;
            self.builder.position_at_end(cond_b);
            let cond_val = self.codegen_expression(condition)?.into_int_value();
            self.builder.build_conditional_branch(cond_val, body_b, exit_b)
                .map_err(CodegenError::from)?;

            self.builder.position_at_end(body_b);
            self.loop_context.push(LoopContext { continue_block: cond_b, break_block: exit_b });
            self.codegen_block(body)?;
            self.loop_context.pop();
            if body_b.get_terminator().is_none() {
                self.builder.build_unconditional_branch(cond_b).map_err(CodegenError::from)?;
            }

            self.builder.position_at_end(exit_b);
        }

        // ─── Break / Continue ───
        StatementKind::Break => {
            if let Some(ctx) = self.loop_context.last() {
                self.builder.build_unconditional_branch(ctx.break_block)
                    .map_err(CodegenError::from)?;
            }
        }
        StatementKind::Continue => {
            if let Some(ctx) = self.loop_context.last() {
                self.builder.build_unconditional_branch(ctx.continue_block)
                    .map_err(CodegenError::from)?;
            }
        }

        // ─── Defer ───
        StatementKind::Defer(inner_stmt) => {
            // Enregistrer l'action pour l'émettre en fin de scope
            if let StatementKind::Free(expr) = &inner_stmt.kind {
                let ptr = self.codegen_lvalue(expr)?;
                if let Some(defers) = self.defer_stack.last_mut() {
                    defers.push(DeferAction { kind: DeferKind::Free, value: ptr });
                }
            }
        }

        // ─── Free ───
        StatementKind::Free(expr) => {
            let ptr = self.codegen_expression(expr)?;
            let free_fn = self.runtime_fns.get(abi::ABI_FREE).unwrap();
            self.builder.build_call(*free_fn, &[ptr.into()], "")
                .map_err(CodegenError::from)?;
        }

        // ─── Expression statement ───
        StatementKind::Expression(expr) => {
            self.codegen_expression(expr)?;
        }

        StatementKind::Block(block) => {
            self.codegen_block(block)?;
        }

        _ => {
            // TODO: switch, match, try/catch, synchronized, throw
        }
    }
    Ok(())
}

/// Émet tous les defers du scope courant en ordre LIFO.
fn emit_defers(&mut self) {
    if let Some(defers) = self.defer_stack.last() {
        let defers = defers.clone();
        for action in defers.iter().rev() {
            match &action.kind {
                DeferKind::Free => {
                    let free_fn = self.runtime_fns.get(abi::ABI_FREE).unwrap();
                    self.builder.build_call(*free_fn, &[action.value.into()], "").ok();
                }
                DeferKind::FunctionCall(name) => {
                    if let Some(func) = self.functions.get(name) {
                        self.builder.build_call(*func, &[], "").ok();
                    }
                }
                DeferKind::Destructor => {
                    // TODO: appeler le destructeur de la classe
                }
            }
        }
    }
}
```

---

## 6. Codegen Mémoire

### Déclaration des fonctions runtime

Tous les noms sont des constantes depuis `axle_common::abi`.

```rust
fn declare_runtime_functions(&mut self) {
    let ptr_t  = self.context.ptr_type(AddressSpace::default());
    let i64_t  = self.context.i64_type();
    let i32_t  = self.context.i32_type();
    let void_t = self.context.void_type();
    let bool_t = self.context.bool_type();

    let decls: &[(&str, inkwell::types::FunctionType)] = &[
        // Mémoire
        (abi::ABI_MALLOC, ptr_t.fn_type(&[i64_t.into()], false)),
        (abi::ABI_FREE,   void_t.fn_type(&[ptr_t.into()], false)),
        // I/O
        (abi::ABI_PRINT,  void_t.fn_type(&[ptr_t.into(), i64_t.into()], false)),
        // Threads (spawn)
        (abi::ABI_SPAWN,  ptr_t.fn_type(&[ptr_t.into()], false)),
        // Future
        (abi::ABI_FUTURE_GET,         ptr_t.fn_type(&[ptr_t.into()], false)),
        (abi::ABI_FUTURE_GET_TIMEOUT, ptr_t.fn_type(&[ptr_t.into(), i64_t.into()], false)),
        (abi::ABI_FUTURE_FREE,        void_t.fn_type(&[ptr_t.into()], false)),
        // Temps
        (abi::ABI_SLEEP,  void_t.fn_type(&[i64_t.into()], false)),
        (abi::ABI_NOW_MS, i64_t.fn_type(&[], false)),
        // Async runtime
        (abi::ABI_ASYNC_SPAWN, ptr_t.fn_type(&[ptr_t.into()], false)),
    ];

    for (name, fn_type) in decls {
        let func = self.module.add_function(name, *fn_type, Some(Linkage::External));
        self.runtime_fns.insert(name.to_string(), func);
    }
}
```

---

## 7. Codegen Strings

### Représentation mémoire

```
String (struct { ptr<i8> data, i64 length })
```

### Littéraux string

```rust
fn codegen_string_literal(&mut self, s: &str) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Déduplication : même string → même global
    if let Some(global) = self.string_constants.get(s) {
        let ptr = global.as_pointer_value();
        let len = self.context.i64_type().const_int(s.len() as u64, false);
        let str_struct = self.context.struct_type(
            &[self.context.ptr_type(AddressSpace::default()).into(),
              self.context.i64_type().into()],
            false,
        );
        return Ok(str_struct.const_named_struct(&[ptr.into(), len.into()]).into());
    }

    // Créer une constante globale pour les bytes
    let bytes = s.as_bytes();
    let array_type = self.context.i8_type().array_type(bytes.len() as u32 + 1); // +1 null terminator
    let global_name = format!(".str.{}", self.string_constants.len());
    let global = self.module.add_global(array_type, None, &global_name);
    global.set_initializer(&self.context.const_string(bytes, true));
    global.set_constant(true);
    global.set_linkage(Linkage::Private);

    self.string_constants.insert(s.to_string(), global);

    let ptr = global.as_pointer_value();
    let len = self.context.i64_type().const_int(s.len() as u64, false);

    let str_struct = self.context.struct_type(
        &[self.context.ptr_type(AddressSpace::default()).into(),
          self.context.i64_type().into()],
        false,
    );
    Ok(str_struct.const_named_struct(&[ptr.into(), len.into()]).into())
}
```

---

## 8. Codegen Classes et VTable

### Layout mémoire

```
Objet en mémoire :
┌──────────────┐
│ vtable_ptr   │  → pointe vers la VTable de la classe (méthodes virtuelles)
├──────────────┤
│ field_1      │
│ field_2      │
│ ...          │
└──────────────┘

VTable :
┌──────────────┐
│ destructor   │  → fn ptr vers ~destructor()
│ method_1     │  → fn ptr vers method_1()
│ ...          │
└──────────────┘
```

```rust
fn declare_class_type(&mut self, class: &ClassDecl) -> Result<(), CodegenError> {
    let mut field_types: Vec<BasicTypeEnum> = Vec::new();

    // Premier champ : vtable pointer
    field_types.push(self.context.ptr_type(AddressSpace::default()).into());

    // Champs de la classe
    for member in &class.members {
        if let ClassMember::Field(f) = member {
            field_types.push(self.type_mapper.map_type(&f.field_type)?);
        }
    }

    let struct_type = self.context.opaque_struct_type(&class.name);
    struct_type.set_body(&field_types, false);
    self.type_mapper.named_types.insert(class.name.clone(), struct_type);

    // Créer la VTable globale
    self.declare_vtable(class)?;

    Ok(())
}
```

---

## 9. Critères de Validation

- [ ] `axle build hello.axle -o hello && ./hello` affiche "Hello, Axle!"
- [ ] Variables `int`, `long`, `double`, `boolean`, `string` fonctionnent
- [ ] Fonctions avec paramètres et retour fonctionnent
- [ ] `if/else` génère le bon branching LLVM
- [ ] `for` classique génère les boucles correctes
- [ ] `for...of` sur ArrayList appelle `.size()` et `.get(i)`
- [ ] `malloc`/`free` génèrent les bons appels ABI
- [ ] `defer free()` s'exécute en fin de scope (LIFO)
- [ ] `spawn` appelle `__axle_spawn` avec un fn ptr
- [ ] Strings littérales dédupliquées et représentées comme `{ ptr, i64 }`
- [ ] Optimisations LLVM appliquées avec `--optimize`
- [ ] Zéro dépendance vers `axle_sema`, `axle_parser`, `axle_lexer`
- [ ] Tous les noms ABI proviennent de `axle_common::abi`

**Prochaine étape** → [07-CLI-BUILD.md](07-CLI-BUILD.md)
