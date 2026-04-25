//! Code generator that consumes [`HirProgram`] directly.
//!
//! Three passes:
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
/// The caller owns the [`Context`] so multiple modules can share one.
pub fn compile_hir_to_module<'ctx>(
    hir: &HirProgram,
    context: &'ctx Context,
    module_name: &str,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    compile_hir_to_module_with_meta(hir, context, module_name, &StdlibMetadata::with_defaults())
}

/// Like [`compile_hir_to_module`] but with explicit stdlib metadata
/// so the [`crate::abi_resolver::AbiResolver`] can route internal
/// roles through the metadata's `internal_functions` map.
pub fn compile_hir_to_module_with_meta<'ctx>(
    hir: &HirProgram,
    context: &'ctx Context,
    module_name: &str,
    meta: &StdlibMetadata,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    let mut cg = HirCodegen::new(context, module_name, meta.clone(), hir)
        .map_err(|e| vec![e])?;
    cg.compile(hir)?;
    Ok(cg.into_module())
}

/// Per-function ephemeral codegen state.
///
/// Vague 5 of the rearchitecture (`AXLE_REARCHITECTURE.md` §3.5 / F-03)
/// extracts these fields out of [`HirCodegen`] (the god-object) so
/// that:
///
/// 1. `emit_function` resets them through a single `Default::default()`
///    swap rather than reaching into half a dozen scattered fields.
/// 2. The state shape is named, documented, and constructible in
///    isolation — useful for unit-testing helpers that depend on it.
/// 3. P-35 ("`current_class` / `current_this` duplicated") is closed
///    by lifecycle: nothing per-function exists outside this struct.
///
/// `EmitState` is held as a sub-field of `HirCodegen` (`cg.state`) so
/// downstream call sites read `cg.state.locals` etc. The eventual
/// stricter form keeps `EmitState<'ctx, 'ef>` parameterised by a
/// shorter `'ef` ("emit-fn") lifetime that the borrow checker would
/// reject as outliving any single body — that finalisation is queued.
#[derive(Default)]
pub(crate) struct EmitState<'ctx> {
    /// `TypeId.0` of the class whose method/ctor/dtor body is being
    /// lowered, or `None` for a free function. Set from
    /// `f.kind.class()` at the start of `emit_body` (vague 5 / F-37).
    pub(crate) current_class: Option<u32>,
    /// `ParamId.0` of the implicit `self`, `None` outside methods.
    /// Consumed by `aggregates::this_expr` — keeps lowering free of
    /// the hardcoded `ParamId(0)` assumption.
    pub(crate) current_this: Option<u32>,
    /// `LocalId.0` → alloca pointer.
    pub(crate) locals: HashMap<u32, PointerValue<'ctx>>,
    /// `ParamId.0` → alloca pointer.
    pub(crate) params: HashMap<u32, PointerValue<'ctx>>,
    /// Stack of loop contexts for `break` / `continue` resolution.
    pub(crate) loop_stack: Vec<LoopContext<'ctx>>,
    /// LIFO stack of statements registered by `defer stmt;`. Each
    /// `emit_body` pushes a fresh frame; `flush_pending_defers` pops
    /// the top before each terminator.
    pub(crate) defer_stack: Vec<Vec<axle_hir::HirStmt>>,
}

/// Carrier for the HIR-driven compilation state.
///
/// Program-wide fields (context, module, hir, indices, type_mapper,
/// stdlib_meta, string_globals, functions table, thunk counter) live
/// here. Per-function ephemeral fields live in [`EmitState`].
pub(crate) struct HirCodegen<'ctx, 'hir> {
    pub(crate) context: &'ctx Context,
    pub(crate) module: Module<'ctx>,
    pub(crate) builder: inkwell::builder::Builder<'ctx>,
    pub(crate) type_mapper: types::HirTypeMapper<'ctx>,
    /// The `HirProgram` currently being lowered. Borrowed from the
    /// caller so sub-emitters can query type / method / base-class
    /// relationships directly instead of maintaining redundant
    /// mirror maps.
    pub(crate) hir: &'hir HirProgram,
    pub(crate) functions: Vec<inkwell::values::FunctionValue<'ctx>>,
    /// Pre-computed indices over `hir` — ctor map, base-class
    /// chain, name ↔ TypeId reverse index, plus the full
    /// `TypeId → &HirTypeDef` map for O(1) method resolution.
    /// Populated in `compile`; immutable afterwards.
    pub(crate) indices: axle_hir::TypeIndices<'hir>,
    /// Lazily-allocated LLVM globals backing string literals,
    /// keyed by `StringId.0`. The literal bodies themselves live on
    /// `HirProgram::strings` and are read via `cg.hir.strings[id]`.
    pub(crate) string_globals: HashMap<u32, GlobalValue<'ctx>>,
    /// Stdlib metadata used by [`crate::abi_resolver::AbiResolver`] to
    /// resolve internal roles to LLVM symbol names.
    pub(crate) stdlib_meta: StdlibMetadata,
    /// Monotonic counter for synthesising unique LLVM thunk names
    /// (`__axle_spawn_thunk_<n>`). Bumped by `concurrency::spawn_expr`
    /// every time it emits a thunk.
    pub(crate) thunk_counter: u32,
    /// Per-function ephemeral state. Reset by
    /// [`HirCodegen::reset_per_function_state`] at the start of every
    /// `emit_body`.
    pub(crate) state: EmitState<'ctx>,
}

/// Phase-3 codegen carrier alias.
///
/// Resolves to [`HirCodegen`] today — vague 5 will substitute a real
/// struct that distinguishes immutable program-wide state (the current
/// `context`/`module`/`hir`/`indices` fields) from per-function
/// ephemeral state. The alias gives downstream call sites a stable
/// name to migrate towards without churning during the transition.
#[allow(dead_code)]
pub(crate) type LlvmCtx<'ctx, 'hir> = HirCodegen<'ctx, 'hir>;

impl<'ctx, 'hir> HirCodegen<'ctx, 'hir> {
    pub(crate) fn new(
        context: &'ctx Context,
        module_name: &str,
        stdlib_meta: StdlibMetadata,
        hir: &'hir HirProgram,
    ) -> Result<Self, CodegenError> {
        // Initialize the native target so the module carries a valid
        // triple for `binary::compile_module_to_object`. Propagate
        // failures as internal codegen errors rather than panicking —
        // LLVM built without the host backend (CI, minimal Docker
        // images) would otherwise crash the whole process.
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
            string_globals: HashMap::new(),
            stdlib_meta,
            thunk_counter: 0,
            state: EmitState::default(),
        })
    }

    pub(crate) fn into_module(self) -> Module<'ctx> {
        self.module
    }

    /// Reset all per-function ("EmitState"-shape) fields to their
    /// fresh-function defaults.
    ///
    /// Vague 5 of the rearchitecture (`AXLE_REARCHITECTURE.md` §3.5 /
    /// F-03) plans to lift these fields into a dedicated
    /// `EmitState<'ctx, 'ef>` struct whose lifetime makes leakage
    /// across function bodies a compile error. Until that lands, this
    /// method centralises the reset logic so `emit_body` can't
    /// accidentally forget one of the per-function fields and let
    /// state leak from an earlier body — the failure mode behind P-35.
    ///
    /// In debug builds, the `assert!`s below also trip if a previous
    /// body left a non-empty `loop_stack` / `defer_stack`, surfacing
    /// the bug at the boundary instead of letting it produce IR
    /// against the wrong scope.
    pub(crate) fn reset_per_function_state(&mut self) {
        // The previous per-function state must have left both stacks
        // drained — `loop_stack` by exiting every loop scope it
        // pushed, `defer_stack` by `flush_pending_defers` before the
        // terminator. Trip a debug-assert if either leaked so the bug
        // surfaces at the function boundary instead of producing IR
        // against the wrong scope.
        debug_assert!(
            self.state.loop_stack.is_empty(),
            "loop_stack leaked across functions: {} frame(s) still pending",
            self.state.loop_stack.len(),
        );
        debug_assert!(
            self.state.defer_stack.is_empty(),
            "defer_stack leaked across functions: {} frame(s) still pending",
            self.state.defer_stack.len(),
        );
        self.state = EmitState::default();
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
    /// The spill alloca is placed in the function's entry BB so
    /// repeat calls in a loop don't leak one stack slot per
    /// iteration.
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
    /// Thin method wrapper over [`expr::lower`] so call sites read
    /// `cg.lower_expr(e)` instead of `expr::lower(cg, e)`.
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
    /// Drains from the back — each `pop()` yields the most-recently-
    /// deferred statement, and anything the lowering adds during its
    /// own emission lands in the same frame and is picked up on the
    /// next iteration. Callers:
    ///   - `return_stmt::lower` — before `build_return`.
    ///   - `functions::emit_body` fallback — before the default
    ///     terminator.
    pub(crate) fn flush_pending_defers(&mut self) -> Result<(), CodegenError> {
        // ★ KEY FIX (P-32, AXLE_REARCHITECTURE.md §2.9 / F-32): if
        // `stmt::lower` returns Err, the popped stmt would be lost.
        // We restore it on the failure path so the defer stack stays
        // coherent — a later retry can resume from the same point
        // instead of silently dropping the deferred statement.
        loop {
            let Some(stmt) = self
                .state
                .defer_stack
                .last_mut()
                .and_then(|frame| frame.pop())
            else {
                return Ok(());
            };
            if let Err(e) = stmt::lower(self, &stmt) {
                if let Some(frame) = self.state.defer_stack.last_mut() {
                    frame.push(stmt);
                }
                return Err(e);
            }
        }
    }

    /// `true` iff the builder's current insertion block already carries
    /// a terminator (`ret`, `br`, `unreachable`, …). Callers consult this
    /// before emitting a fall-through branch that LLVM would reject on a
    /// block that is already sealed.
    pub(crate) fn current_block_is_terminated(&self) -> bool {
        self.builder
            .get_insert_block()
            .and_then(|b| b.get_terminator())
            .is_some()
    }

    /// The default opaque LLVM pointer type (`ptr` in textual IR).
    /// Centralises the `self.context.ptr_type(AddressSpace::default())`
    /// chain so every site that just wants "a pointer" reads the same.
    pub(crate) fn opaque_ptr_type(&self) -> inkwell::types::PointerType<'ctx> {
        self.context.ptr_type(inkwell::AddressSpace::default())
    }

    /// The canonical placeholder value for `HirType::Unit`. Unit is
    /// size-1 at the HIR level (to keep expression slots populated),
    /// so any site that needs "a zero of Unit" uses an `i8 0`.
    pub(crate) fn unit_placeholder(&self) -> inkwell::values::BasicValueEnum<'ctx> {
        self.context.i8_type().const_zero().into()
    }

    /// LLVM `i1` constant for a bool literal.
    pub(crate) fn const_bool(&self, b: bool) -> inkwell::values::IntValue<'ctx> {
        self.context.bool_type().const_int(b as u64, false)
    }

    /// LLVM `i32 0` — the first GEP index on array / struct address
    /// computations.
    pub(crate) fn const_i32_zero(&self) -> inkwell::values::IntValue<'ctx> {
        self.context.i32_type().const_zero()
    }

    /// Extract the basic value returned by a runtime / user call,
    /// escalating to `CodegenError::Internal(msg)` when the callee
    /// actually returned `void`.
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
    /// pattern.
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
    /// by reading the class's method list via `TypeIndices.class_defs`
    /// — O(1).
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
    /// a programming error, not a user-facing one.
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
    /// stack. Every site must use this helper rather than
    /// `self.builder.build_alloca` directly.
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
    /// Returns the existing `FunctionValue` if one is already bound
    /// to `symbol`, otherwise adds it with the provided type.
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
    /// Used by all four alloc paths before invoking the constructor.
    pub(crate) fn emit_memset_zero(
        &mut self,
        ptr: PointerValue<'ctx>,
        st: inkwell::types::StructType<'ctx>,
    ) -> Result<(), CodegenError> {
        self.builder.build_store(ptr, st.const_zero())?;
        Ok(())
    }

    /// Three-pass compilation:
    /// 1. declare user types.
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

        // Populate the derived TypeIndices in one shot.
        self.indices = axle_hir::TypeIndices::compute(hir);

        for (i, f) in hir.functions.iter().enumerate() {
            // `native fn` bodies are extern declarations — the
            // real implementation ships as a Rust `#[axle_native]`
            // symbol, matched at link time through the mangled
            // name. Emitting a placeholder body here would either
            // duplicate the symbol or shadow the FFI impl.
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
