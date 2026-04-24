//! Code generator that consumes [`HirProgram`] directly.
//!
//! This module is the sole LLVM IR emitter since the AST codegen was
//! retired at commit `dcab07e` (C.HIR.13b). It performs three passes:
//!   1. Declare LLVM struct types for every user type (see
//!      [`decl_types`]).
//!   2. Declare the LLVM signature of every `HirFunction`.
//!   3. Emit each function body — expression and statement dispatchers
//!      are exhaustive over every `HirExprKind` / `HirStmtKind`.
//!
//! Runtime symbols (`__axle_throw`, arena/refcount helpers, stdlib
//! `__axle_stdlib_*` externs) are declared lazily on first use by
//! the lowerers — see [`misc`] and [`builtins`].

pub mod aggregates;
pub mod allocation;
pub mod assignment;
pub mod builtins;
pub mod calls;
pub mod casts;
pub mod concurrency;
pub mod control;
pub mod decl_types;
pub mod exceptions;
pub mod expr;
pub mod functions;
pub mod logic;
pub mod loops;
pub mod match_expr;
pub mod mem;
pub mod misc;
pub mod numeric;
pub mod ops;
pub mod pending;
pub mod runtime_call;
pub mod stmt;
pub mod strings;
pub mod synchronized;
pub mod types;

use crate::error::{internal_err, msg, CodegenError};
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::HirProgram;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::basic_block::BasicBlock;
use inkwell::targets::{InitializationConfig, Target, TargetMachine};
use inkwell::values::{GlobalValue, PointerValue};
use std::collections::HashMap;

/// Break/continue targets for the currently-enclosing loop.
#[derive(Clone, Copy)]
pub(crate) struct LoopContext<'ctx> {
    pub(crate) continue_block: BasicBlock<'ctx>,
    pub(crate) break_block: BasicBlock<'ctx>,
}

/// Compile an HIR program into a fresh LLVM module (empty stdlib metadata).
///
/// The caller owns the [`Context`] so multiple modules can share
/// one context (matching the AST codegen's contract).
pub fn compile_hir_to_module<'ctx, 'hir>(
    hir: &HirProgram,
    context: &'ctx Context,
    module_name: &str,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    compile_hir_to_module_with_meta(hir, context, module_name, &StdlibMetadata::with_defaults())
}

/// Like [`compile_hir_to_module`] but with explicit stdlib metadata so the
/// [`crate::abi_resolver::AbiResolver`] can route internal roles through the
/// metadata's `internal_functions` map (audit V3 Phase 4).
pub fn compile_hir_to_module_with_meta<'ctx, 'hir>(
    hir: &'hir HirProgram,
    context: &'ctx Context,
    module_name: &str,
    meta: &StdlibMetadata,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    let mut cg = HirCodegen::new(context, module_name, meta.clone(), hir)
        .map_err(|e| vec![e])?;
    cg.compile(hir)?;
    Ok(cg.into_module())
}

/// Carrier for the HIR-driven compilation state. Analogous to
/// [`crate::codegen::Codegen`] but scoped to HIR consumption.
pub(crate) struct HirCodegen<'ctx, 'hir> {
    pub(crate) context: &'ctx Context,
    pub(crate) module: Module<'ctx>,
    pub(crate) builder: inkwell::builder::Builder<'ctx>,
    pub(crate) type_mapper: types::HirTypeMapper<'ctx>,
    /// The `HirProgram` currently being lowered. Borrowed from the
    /// caller so sub-emitters can query type / method / base-class
    /// relationships directly instead of maintaining redundant
    /// mirror maps (audit V4 R-08).
    pub(crate) hir: &'hir HirProgram,
    pub(crate) functions: Vec<inkwell::values::FunctionValue<'ctx>>,
    /// Pre-computed indices over `hir` — ctor map, base-class
    /// chain, name ↔ TypeId reverse index, plus the full
    /// `TypeId → &HirTypeDef` map for O(1) method resolution.
    /// Audit §5.1 / §6: replaces the four inline mirror tables
    /// (`constructors`, `class_bases`, `class_by_name`, plus the
    /// ad-hoc `hir.types.iter().find` calls in `resolve_method`)
    /// with one struct whose invariants live next to its
    /// definition in `axle_hir::indices`. Populated in `compile`;
    /// immutable afterwards.
    pub(crate) indices: axle_hir::TypeIndices<'hir>,
    /// `TypeId.0` of the class whose method/ctor body we're currently
    /// lowering. Set by `functions::emit_body` when the function name
    /// matches `ClassName::method` / `ClassName::__ctor`; consumed by
    /// `misc::super_call` to resolve the parent ctor.
    pub(crate) current_class: Option<u32>,
    // method_tables retired (audit V4 R-08 / this commit) — callers
    // now resolve methods via `cg.hir.types[class].methods[method]`
    // directly. See `calls::lower_call`.
    /// Lazily-allocated LLVM globals backing string literals,
    /// keyed by `StringId.0`. The literal bodies themselves live on
    /// `HirProgram::strings` and are read via `cg.hir.strings[id]`
    /// (audit X1 / E15 / BUG-CG-22 — the old `cg.strings` clone was
    /// redundant with the always-borrowed `&HirProgram`).
    pub(crate) string_globals: HashMap<u32, GlobalValue<'ctx>>,
    /// `LocalId.0` → alloca pointer, populated per-function.
    pub(crate) locals: HashMap<u32, PointerValue<'ctx>>,
    /// `ParamId.0` → alloca pointer, populated at function entry.
    pub(crate) params: HashMap<u32, PointerValue<'ctx>>,
    /// Stack of loop contexts for `break` / `continue` resolution.
    pub(crate) loop_stack: Vec<LoopContext<'ctx>>,
    /// Stdlib metadata used by [`crate::abi_resolver::AbiResolver`] to
    /// resolve internal roles to LLVM symbol names (audit V3 Phase 4).
    pub(crate) stdlib_meta: StdlibMetadata,
    /// `ParamId` of `self` within the current method, `None` outside
    /// methods. Set by `functions::emit_body` and consumed by
    /// `aggregates::this_expr` (audit §7.5 — eliminates the
    /// hardcoded `ParamId(0)` assumption).
    pub(crate) current_this: Option<u32>,
    /// LIFO stack of statements registered by `defer stmt;` during the
    /// current function's lowering. Each `emit_body` pushes a fresh
    /// frame, every `HirStmtKind::Defer(s)` appends `s` to the top
    /// frame, and `lower_return` / `emit_default_return` flush the
    /// frame in reverse order before emitting the terminator
    /// (audit V4 §18 Phase H.1).
    pub(crate) defer_stack: Vec<Vec<axle_hir::HirStmt>>,
    /// Monotonic counter for synthesising unique LLVM thunk names
    /// (`__axle_spawn_thunk_<n>`). Bumped by `concurrency::spawn_expr`
    /// every time it emits a thunk.
    pub(crate) thunk_counter: u32,
}

impl<'ctx, 'hir> HirCodegen<'ctx, 'hir> {
    pub(crate) fn new(
        context: &'ctx Context,
        module_name: &str,
        stdlib_meta: StdlibMetadata,
        hir: &'hir HirProgram,
    ) -> Result<Self, CodegenError> {
        // Initialize the native target so the module carries a valid
        // triple for `binary::compile_module_to_object`. Audit §3.7 /
        // BUG-CG-30: the old implementation crashed the whole process
        // via `.expect(...)` when LLVM was built without the host
        // backend (CI, minimal Docker images). Propagate as an
        // internal codegen error so the caller can report it
        // cleanly.
        Target::initialize_native(&InitializationConfig::default())
            .map_err(|e| internal_err(format!("LLVM native target init failed: {}", e)))?;
        let module = context.create_module(module_name);
        module.set_triple(&TargetMachine::get_default_triple());
        let builder = context.create_builder();
        let mut type_mapper = types::HirTypeMapper::new(context);
        type_mapper.set_stdlib_handle_classes(&hir.stdlib_handle_classes);
        Ok(Self {
            context,
            module,
            builder,
            type_mapper,
            hir,
            functions: Vec::new(),
            indices: axle_hir::TypeIndices::default(),
            current_class: None,
            string_globals: HashMap::new(),
            locals: HashMap::new(),
            params: HashMap::new(),
            loop_stack: Vec::new(),
            stdlib_meta,
            current_this: None,
            defer_stack: Vec::new(),
            thunk_counter: 0,
        })
    }

    pub(crate) fn into_module(self) -> Module<'ctx> {
        self.module
    }

    /// Return the zero / null constant for `ty`.
    pub(crate) fn zero_of(
        &self,
        ty: inkwell::types::BasicTypeEnum<'ctx>,
    ) -> inkwell::values::BasicValueEnum<'ctx> {
        match ty {
            inkwell::types::BasicTypeEnum::IntType(it) => it.const_zero().into(),
            inkwell::types::BasicTypeEnum::FloatType(ft) => ft.const_zero().into(),
            inkwell::types::BasicTypeEnum::PointerType(pt) => pt.const_null().into(),
            inkwell::types::BasicTypeEnum::ArrayType(at) => at.const_zero().into(),
            inkwell::types::BasicTypeEnum::StructType(st) => st.const_zero().into(),
            inkwell::types::BasicTypeEnum::VectorType(vt) => vt.const_zero().into(),
        }
    }

    /// Return `val` as a pointer, spilling into a fresh alloca if it is a
    /// non-pointer value (e.g. a struct value from `StructInit`).
    ///
    /// The spill alloca is placed in the function's entry BB so repeat
    /// calls in a loop don't leak one stack slot per iteration — same
    /// invariant as every other alloca in this crate since the
    /// BUG-CG-25 fix.
    pub(crate) fn as_ptr_or_spill(
        &mut self,
        val: inkwell::values::BasicValueEnum<'ctx>,
        label: &str,
    ) -> Result<inkwell::values::PointerValue<'ctx>, crate::error::CodegenError> {
        match val {
            inkwell::values::BasicValueEnum::PointerValue(p) => Ok(p),
            other => {
                let ty = other.get_type();
                let tmp = self.build_entry_alloca(ty, label)?;
                self.builder.build_store(tmp, other)?;
                Ok(tmp)
            }
        }
    }

    /// Lower a [`HirExpr`] to its LLVM [`BasicValueEnum`].
    ///
    /// Thin method wrapper over [`expr::lower`] so call sites can read
    /// `cg.lower_expr(e)` instead of `expr::lower(cg, e)` — audit V4
    /// §11.6 "1-line dispatcher arms".
    pub(crate) fn lower_expr(
        &mut self,
        expr: &axle_hir::HirExpr,
    ) -> Result<inkwell::values::BasicValueEnum<'ctx>, CodegenError> {
        expr::lower(self, expr)
    }

    /// Emit any deferred statements registered in the current function
    /// frame in LIFO order, without popping the frame itself (`return`
    /// may be the first of several terminators in a body). Returns
    /// early on the first error so partial emission stays consistent.
    ///
    /// Audit E14 / BUG-CG-21: the old implementation cloned the
    /// frame, so if any deferred body pushed another defer onto the
    /// same frame mid-flush, that nested statement was silently
    /// dropped. Drain from the back instead — each `pop()` yields the
    /// most-recently-deferred statement, and anything the lowering
    /// adds during its own emission lands in the same frame and is
    /// picked up by the next iteration.
    ///
    /// Callers:
    ///   - `return_stmt::lower` — before `build_return`.
    ///   - `functions::emit_body` fallback — before the default
    ///     terminator.
    /// Audit V4 §18 Phase H.1.
    pub(crate) fn flush_pending_defers(&mut self) -> Result<(), CodegenError> {
        loop {
            let Some(frame) = self.defer_stack.last_mut() else {
                return Ok(());
            };
            let Some(stmt) = frame.pop() else {
                return Ok(());
            };
            stmt::lower(self, &stmt)?;
        }
    }

    /// `true` iff the builder's current insertion block already carries
    /// a terminator (`ret`, `br`, `unreachable`, …). Callers consult this
    /// before emitting a fall-through branch that LLVM would reject on a
    /// block that is already sealed (audit V4 §14.1).
    pub(crate) fn current_block_is_terminated(&self) -> bool {
        self.builder
            .get_insert_block()
            .and_then(|b| b.get_terminator())
            .is_some()
    }

    /// The default opaque LLVM pointer type (`ptr` in the LLVM
    /// textual IR since the opaque-pointer migration). Centralises
    /// the `self.context.ptr_type(AddressSpace::default())` chain
    /// so every site that just wants "a pointer" reads the same.
    /// Audit X2.
    pub(crate) fn opaque_ptr_type(&self) -> inkwell::types::PointerType<'ctx> {
        self.context.ptr_type(inkwell::AddressSpace::default())
    }

    /// The canonical placeholder value for `HirType::Unit`. Unit is
    /// size-1 at the HIR level (to keep expression slots populated),
    /// so any site that needs "a zero of Unit" uses an `i8 0`. The
    /// helper replaces the `self.context.i8_type().const_zero().into()`
    /// chain that appears wherever a void-returning builtin or
    /// fall-through expression still owes the caller a value (audit X5).
    pub(crate) fn unit_placeholder(&self) -> inkwell::values::BasicValueEnum<'ctx> {
        self.context.i8_type().const_zero().into()
    }

    /// LLVM `i1` constant for a bool literal. Replaces the
    /// `self.context.bool_type().const_int(b as u64, false)` chain
    /// in logic / match_expr / loops (audit X6).
    pub(crate) fn const_bool(&self, b: bool) -> inkwell::values::IntValue<'ctx> {
        self.context.bool_type().const_int(b as u64, false)
    }

    /// LLVM `i32 0` — repeated as the first GEP index on array /
    /// struct address computations, so give it a name (audit X6).
    pub(crate) fn const_i32_zero(&self) -> inkwell::values::IntValue<'ctx> {
        self.context.i32_type().const_zero()
    }

    /// Extract the basic value returned by a runtime / user call,
    /// escalating to `CodegenError::Internal(msg)` when the callee
    /// actually returned `void`. Replaces the
    /// `site.try_as_basic_value().left().ok_or_else(|| internal_err(…))`
    /// chain scattered across concurrency / allocation / builtins.
    /// Audit X2.
    pub(crate) fn call_basic_value(
        &self,
        site: inkwell::values::CallSiteValue<'ctx>,
        msg: impl Into<String>,
    ) -> Result<inkwell::values::BasicValueEnum<'ctx>, CodegenError> {
        site.try_as_basic_value()
            .left()
            .ok_or_else(|| internal_err(msg))
    }

    /// Resolve a top-level `FunctionId` to its LLVM `FunctionValue`.
    /// Single source of truth so call-sites can stop duplicating the
    /// bounds-checked `self.functions.get(id.0 as usize).copied()`
    /// pattern. Audit v5 §18.2.
    pub(crate) fn resolve_function(
        &self,
        id: axle_hir::FunctionId,
    ) -> Result<inkwell::values::FunctionValue<'ctx>, CodegenError> {
        self.functions
            .get(id.0 as usize)
            .copied()
            .ok_or_else(|| internal_err(msg::function_not_registered(id)))
    }

    /// Resolve `(class TypeId, MethodId)` to its LLVM `FunctionValue`
    /// by reading the class's method list on the HIR program via the
    /// pre-computed `TypeIndices.class_defs` map — O(1). The old
    /// implementation walked `self.hir.types.iter().find(…)` on every
    /// method call, so a 100-class program paid O(T) per dispatch
    /// (audit §5.1 / §6).
    pub(crate) fn resolve_method(
        &self,
        class: axle_hir::TypeId,
        method: axle_hir::MethodId,
    ) -> Result<inkwell::values::FunctionValue<'ctx>, CodegenError> {
        let def = self
            .indices
            .class_defs
            .get(&class)
            .copied()
            .ok_or_else(|| internal_err(msg::class_type_not_found(class)))?;
        let methods = match def {
            axle_hir::HirTypeDef::Class { methods, .. } => methods,
            _ => return Err(internal_err(msg::type_id_not_class(class))),
        };
        let fn_id = methods
            .get(method.0 as usize)
            .copied()
            .ok_or_else(|| internal_err(msg::method_out_of_range(method, class)))?;
        self.resolve_function(fn_id)
    }

    /// The LLVM `FunctionValue` of the block currently being lowered.
    /// Fails with `CodegenError::Internal` if no block is positioned —
    /// a programming error, not a user-facing one. Audit v5 §18.2.
    pub(crate) fn current_function(
        &self,
    ) -> Result<inkwell::values::FunctionValue<'ctx>, CodegenError> {
        self.builder
            .get_insert_block()
            .and_then(|b| b.get_parent())
            .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))
    }

    /// Emit an `alloca` in the **entry block** of the current function
    /// and restore the builder to its previous insertion point.
    ///
    /// LLVM's canonical idiom: every `alloca` lives in the function's
    /// entry BB so `mem2reg` can promote it to SSA. Dropping an alloca
    /// inside a loop body would re-allocate a new stack slot per
    /// iteration — after ~60k iterations the process overflows its
    /// stack. Fixes BUG-CG-25 when every site that used
    /// `self.builder.build_alloca` directly migrates to this helper.
    /// Audit `AXLE_AUDIT.md` §2.3 / §9.1.
    pub(crate) fn build_entry_alloca(
        &self,
        ty: inkwell::types::BasicTypeEnum<'ctx>,
        name: &str,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        let saved = self
            .builder
            .get_insert_block()
            .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
        let function = saved
            .get_parent()
            .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
        let entry = function
            .get_first_basic_block()
            .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
        match entry.get_first_instruction() {
            Some(first) => self.builder.position_before(&first),
            None => self.builder.position_at_end(entry),
        }
        let alloca = self.builder.build_alloca(ty, name)?;
        self.builder.position_at_end(saved);
        Ok(alloca)
    }

    /// Idempotently declare a runtime function on the current module.
    /// Returns the existing `FunctionValue` if one is already bound to
    /// `symbol`, otherwise adds it with the provided type. Audit v5
    /// §18.2 / §16.4.
    pub(crate) fn declare_runtime_fn(
        &mut self,
        symbol: &str,
        fn_ty: inkwell::types::FunctionType<'ctx>,
    ) -> inkwell::values::FunctionValue<'ctx> {
        if let Some(f) = self.module.get_function(symbol) {
            return f;
        }
        self.module.add_function(symbol, fn_ty, None)
    }

    /// Zero-initialise a pointer target via a single `store`.
    /// Equivalent to `memset(ptr, 0, sizeof(*ptr))` for LLVM structs.
    /// Used by all four alloc paths before invoking the constructor
    /// (audit §22.4 — centralise the pattern).
    pub(crate) fn emit_memset_zero(
        &mut self,
        ptr: PointerValue<'ctx>,
        st: inkwell::types::StructType<'ctx>,
    ) -> Result<(), CodegenError> {
        self.builder.build_store(ptr, st.const_zero())?;
        Ok(())
    }

    /// Three-pass compilation mirroring the AST codegen's shape:
    /// 1. (future) declare user types.
    /// 2. declare every function signature.
    /// 3. emit bodies.
    pub(crate) fn compile(&mut self, hir: &'hir HirProgram) -> Result<(), Vec<CodegenError>> {
        let mut errors = Vec::new();

        // Pass 0 — declare LLVM struct types for every user type.
        if let Err(e) = decl_types::declare_all(self, hir) {
            errors.push(e);
            return Err(errors);
        }

        for f in &hir.functions {
            if let Err(e) = functions::declare(self, f) {
                errors.push(e);
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }

        // Populate the derived TypeIndices in one shot. Audit §5.1:
        // replaces the three inline mirror HashMaps
        // (`constructors`, `class_bases`, `class_by_name`) with a
        // single pre-computed struct whose invariants live in
        // `axle_hir::indices`.
        self.indices = axle_hir::TypeIndices::compute(hir);

        for (i, f) in hir.functions.iter().enumerate() {
            // `native fn` bodies are extern declarations — the
            // real implementation ships as a Rust `#[axle_native]`
            // symbol, matched at link time through the mangled
            // name (audit §14 + §7). Emitting a placeholder body
            // here would either duplicate the symbol or shadow
            // the FFI impl.
            if f.is_native {
                continue;
            }
            if let Err(e) = functions::emit_body(self, i, f) {
                errors.push(e);
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::HirProgram;

    #[test]
    fn compile_empty_program_produces_empty_module() {
        let context = Context::create();
        let hir = HirProgram::new();
        let module = compile_hir_to_module(&hir, &context, "empty").expect("must compile");
        // Module verifies as valid LLVM IR.
        module
            .verify()
            .expect("empty module must verify as valid LLVM IR");
        // No functions emitted.
        assert!(module.get_first_function().is_none());
    }
}
