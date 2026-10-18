//! Pass 2: register the LLVM function signature for each
//! `HirFunction`. Signature only — bodies are emitted in pass 3 via
//! [`super::emit_body`]. (Pass 1 declares the user struct types — see
//! [`crate::hir_codegen::decl_types`].)

use axle_common::abi::runtime_fn::def_for_symbol;
use axle_hir::{HirFunction, HirParameter, HirType};

use axle_codegen_kernel::annotate::{AttrKind, FnAttrPlan};
use axle_codegen_kernel::ir::Function;
use axle_codegen_kernel::module::Linkage;
use axle_codegen_kernel::types::FnRepr;
use axle_codegen_kernel::{annotate, module};

use super::return_policy::signature_return_type;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::attrs::{self, call_conv, memory_effect};
use crate::hir_codegen::optimization::{inline_hint, param_attrs, return_attrs, runtime_attrs};
use crate::hir_codegen::types::FailShape;
use crate::hir_codegen::{read, ProgramCodegen};
use crate::units::BodyRole;

/// Register the LLVM function for a `HirFunction`. Stores the
/// resulting `Function` in `ProgramCodegen.functions`, indexed by
/// the same position `HirProgram.functions` uses.
///
/// Every native binding of one external symbol shares one declaration:
/// `add_function` under a used name renames (`malloc.1`, an unresolvable
/// twin), and `declare_named` dedups by name, so whichever site came first
/// would hand its undecorated declaration to the rest. A catalogued native is
/// declared through its `abi::runtime_fn` row; an uncatalogued one through
/// [`native_declaration`], which shares a declaration at one signature and
/// lets a second signature — a stdlib overload — take the suffixed name its
/// definition carries. A native has no body, so it is never replicated and
/// never takes `internal` linkage: the kernel door's external declaration is
/// the one it would get anyway.
///
/// Which parameter claims a shared symbol's declaration may carry is sema's
/// decision (`hir_analyses::param_abi_attrs`): a native that does not speak
/// for its symbol alone has its parameters stamped with none, so the plan
/// below attaches what it reads for every declaration alike.
pub(in crate::hir_codegen) fn declare<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    index: usize,
    f: &'hir HirFunction,
) -> Result<(), CodegenError> {
    let effective_return = signature_return_type(f);
    // Which parameters the signature carries is the receiver's ABI contract,
    // declared by the sema pass that gave the function its receiver, not
    // recoverable from the symbol's spelling. `read::function::abi_params` is
    // the single answer, shared with the body's parameter binding.
    let effective_params = read::function::abi_params(f);
    let param_types: Vec<&HirType> = effective_params.iter().map(|p| &p.ty).collect();
    // A function-value target (`closure_env.is_some()`) takes the closure
    // convention `ret (params…, ptr env)`: the env trails, so user parameters
    // keep their LLVM slots and the param-position stamps below need no offset.
    let fn_ty = if read::function::closure_env(f).is_some() {
        cg.mcg
            .type_mapper
            .closure_code_fn_type(&effective_return, &param_types)?
    } else {
        cg.mcg.type_mapper.function_type(
            &effective_return,
            &param_types,
            read::function::fail_shape(cg, f),
        )?
    };
    // An `extern "C"` **export** exists so something outside can call it, and a
    // symbol the linker cannot see is not one; `main` is the same case. A
    // replicated body is defined in every codegen unit, so `internal` keeps K
    // copies from being K definitions of one symbol.
    let replicated = cg.opts.unit.bodies.role(index) == BodyRole::Replicated;
    let linkage = if replicated
        || (cg.opts.internal_linkage_default
            && !read::function::is_native(f)
            && !read::function::c_export(f)
            && !f.is_program_entry())
    {
        Some(Linkage::Internal)
    } else {
        None
    };
    // `@link(symbol = "X")` overrides the LLVM symbol name: the system linker
    // resolves it against an external (libc / libm) export, not the
    // `__axle_stdlib_*` mangling, so ignoring it would call the bare name.
    let llvm_name = f.linked_symbol();
    // A catalogued native (`libc_malloc` → `malloc`) goes through the row so
    // it keeps `noalias` / `allocsize` / `alloc-family`; see the doc above.
    let is_catalogued_native = read::function::is_native(f) && def_for_symbol(llvm_name).is_some();
    let llvm_fn = if is_catalogued_native {
        let catalogued = cg.declare_runtime(llvm_name)?;
        if catalogued.repr() != fn_ty {
            return Err(internal_err(msg::runtime_signature_conflict(
                llvm_name,
                catalogued.repr(),
                fn_ty,
            )));
        }
        catalogued
    } else if read::function::is_native(f) {
        native_declaration(cg, llvm_name, fn_ty, linkage)
    } else {
        cg.mcg.module.declare_function(llvm_name, fn_ty, linkage)
    };
    // Every attribute this declaration earns is filed into one plan and
    // screened whole before its first attribute lands — all-or-nothing, never
    // half-applied — so a test compares the positions as values.
    let plan = FnAttrPlan::default()
        .with_target(cg)
        .with_inline_hint(cg, f)
        .with_unwind()
        .with_purity(cg, f)
        .with_cold(cg, f)
        .with_call_conv(cg, f)
        .with_return(cg, f, &effective_return)
        .with_params(cg, llvm_fn, effective_params)?;
    annotate::apply_fn_plan(cg.types(), llvm_fn, &plan)?;
    apply_native_readonly_query(cg, llvm_fn, f, llvm_name)?;
    cg.mcg.declare_function(llvm_fn);
    Ok(())
}

/// The declaration a native binding calls through.
///
/// Two bindings of one symbol at one signature — two names for the same C
/// function — share a declaration, so the attributes each earns land on the
/// function both calls reach. Two at *different* signatures are overloads of a
/// stdlib method, which share a mangled stem and are told apart by declaration
/// order: the module suffixes the second (`.1`), as the stdlib's own build did
/// when it defined them. Refusing that pair would refuse the stdlib.
fn native_declaration<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    llvm_name: &str,
    fn_ty: FnRepr<'ctx>,
    linkage: Option<Linkage>,
) -> Function<'ctx> {
    match cg.mcg.module.function(llvm_name) {
        Some(existing) if existing.repr() == fn_ty => existing,
        _ => cg.mcg.module.declare_function(llvm_name, fn_ty, linkage),
    }
}

/// What one declaration's attribute plan takes in, one source of evidence at a
/// time.
///
/// Methods on the plan because the plan is what they mutate; `cg` is the
/// environment the facts are read through (CONV-010). Each hands the plan back,
/// so the whole set is one expression. [`Self::with_params`] is the only
/// fallible one and closes the chain.
///
/// An extension trait because [`FnAttrPlan`] is the kernel's, which may name
/// none of the Axle types these read.
trait DeclaredAttrs {
    /// `"target-cpu"` / `"target-features"` from the build's options — `None`
    /// at `-O0`, so neither is filed there. The stack probe is not filed here:
    /// it covers bodies no declaration plan sees, so it is stamped once on the
    /// finished module (`post_link::stamp_stack_probes`).
    fn with_target(self, cg: &ProgramCodegen<'_, '_>) -> Self;

    /// The inlining attribute sema's stamp earns at the level being built, if any.
    fn with_inline_hint(self, cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> Self;

    /// File LLVM's `nounwind` function attribute. Without it every
    /// call site downstream must assume the callee may unwind —
    /// blocking inlining decisions, fold-across-call CSE, and
    /// unwind-table elision.
    ///
    /// Every function is `nounwind`, whatever it may *throw*: "may throw" is a
    /// language fact and "may unwind" an ABI one, and in Axle the second is
    /// always false.
    ///
    /// - **Axle fns** — a throw stashes a thread-local and **returns
    ///   normally** (the polling model, see `exceptions::post_call_check`);
    ///   `program.may_throw` decides where the poll goes, never whether the
    ///   stack unwinds. No `invoke` or `landingpad` is ever emitted.
    /// - **Native FFI fns** — `#[axle_native]` and the runtime expand to plain
    ///   `extern "C"` fns, and since Rust 1.81 a `panic!` inside one
    ///   **aborts** the process: it cannot unwind out across the boundary, in
    ///   any build profile.
    /// - **User C bindings** (`@link(symbol = …)`) — C has no unwinding, and a C++
    ///   library letting an exception escape through its C ABI is undefined
    ///   behaviour at that boundary before it reaches an Axle frame.
    ///
    /// Under LLVM-native EH the throwing functions would have to lose it; that
    /// model is not this one.
    fn with_unwind(self) -> Self;

    /// File `nofree` / `nosync`, the typed LLVM 18 `memory(...)` summary,
    /// and `mustprogress` on the
    /// functions `hir_analyses::purity` classified (plus the call-graph
    /// `nofree` `hir_analyses::nofree` raises). The `memory_effect` field
    /// carries `None` / `ReadOnly` / `WriteOnly` / `ArgMem*` — each packed
    /// directly by `add_fn_memory_effect`. Conservatively silent when the
    /// analysis has no entry for this function (default = full read/write).
    ///
    /// A **native** (`@link(symbol = …)`) declaration is stamped only when the purity
    /// pass's per-symbol whitelist vouched for its effects (a catalogued pure
    /// libm op or string reader); every other native has no `purity` entry, so
    /// the `let Some(info) else return` below leaves it with just the
    /// `nounwind` stamped upstream.
    fn with_purity(self, cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> Self;

    /// File the LLVM `cold` attribute for a user function whose body
    /// exits via `throw` on every path (an error-reporting helper that
    /// never returns normally). Read off `HirProgram::cold_functions`,
    /// populated by sema's `hir_analyses::cold_fn`. The optimiser then
    /// sinks the function out of line and weights branches reaching it as
    /// unlikely. Native fns never carry it — they have no analysed body.
    fn with_cold(self, cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> Self;

    /// `fastcc` on an internal, non-address-taken free function. The plan
    /// carries it and every direct call site (`expr::calls`) reads the same
    /// `is_fastcc_eligible` predicate: a decl↔call convention mismatch is
    /// undefined behaviour, so both sides answer from one place.
    fn with_call_conv(self, cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> Self;

    /// Every parameter-position attribute, one entry per slot.
    ///
    /// # Errors
    /// [`CodegenError`] when a parameter has no matching LLVM slot.
    fn with_params<'ctx>(
        self,
        cg: &ProgramCodegen<'ctx, '_>,
        llvm_fn: Function<'ctx>,
        params: &[HirParameter],
    ) -> Result<Self, CodegenError>
    where
        Self: Sized;

    /// The return position — nothing for a native body, whose nullness and
    /// freshness are the FFI author's contract rather than facts codegen may
    /// assert.
    fn with_return(self, cg: &ProgramCodegen<'_, '_>, f: &HirFunction, ret: &HirType) -> Self;
}

impl DeclaredAttrs for FnAttrPlan {
    fn with_target(mut self, cg: &ProgramCodegen<'_, '_>) -> Self {
        for (key, value) in [
            (module::LL_ATTR_TARGET_CPU, &cg.opts.target_cpu),
            (module::LL_ATTR_TARGET_FEATURES, &cg.opts.target_features),
        ] {
            if let Some(v) = value {
                self.strings.push((key.to_string(), v.clone()));
            }
        }
        self
    }

    fn with_inline_hint(mut self, cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> Self {
        self.fn_attrs.extend(inline_hint::attr(cg, f));
        self
    }

    fn with_call_conv(mut self, cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> Self {
        self.call_conv = call_conv::decl_conv(cg, f);
        self
    }

    fn with_unwind(mut self) -> Self {
        self.fn_attrs.push(AttrKind::Nounwind);
        self
    }

    fn with_purity(mut self, cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> Self {
        let Some(info) = read::function::purity(cg, f.id) else {
            return self;
        };
        self.fn_attrs.extend(attrs::holding([
            (info.no_free, AttrKind::Nofree),
            (info.no_sync, AttrKind::Nosync),
        ]));
        // Project the typed `memory(...)` summary onto LLVM's structured
        // `memory` attribute: the `readnone` / `readonly` fn-level enums
        // were rejected from LLVM 16 onwards. `InaccessibleMem` / `Unknown`
        // no-op (default = full r/w, the conservative shape).
        self.memory = memory_effect::memory_effect_spec(info.memory_effect);
        // `mustprogress` is withheld from a function that writes no memory: LLVM
        // reads `mustprogress` on such a function as `willreturn`, whatever its
        // body calls, and a call it then judges dead is deleted along with the
        // trap on its error path. A function that may write keeps the attribute,
        // since LLVM infers `willreturn` itself only where no trap is reachable.
        if let Some(term) = read::function::termination(cg, f.id) {
            if term.must_progress && !info.memory_effect.writes_nothing() {
                self.fn_attrs.push(AttrKind::Mustprogress);
            }
        }
        self
    }

    fn with_cold(mut self, cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> Self {
        // The entry point is never `cold`: `cold` sinks a function out of the
        // hot text, and `main` is where the program spends its time. A body
        // that always throws is cold; an entry point that does is still the
        // entry point. `normalize_module_attrs` holds the same invariant on
        // the finished module, where LLVM's inference could otherwise reassert
        // it after this plan was screened.
        let is_cold = !read::function::is_native(f) && read::function::is_cold(cg, f.id);
        if is_cold && !f.is_program_entry() {
            self.fn_attrs.push(AttrKind::Cold);
        }
        self
    }

    fn with_params<'ctx>(
        mut self,
        cg: &ProgramCodegen<'ctx, '_>,
        llvm_fn: Function<'ctx>,
        params: &[HirParameter],
    ) -> Result<Self, CodegenError> {
        param_attrs::contribute(cg, &mut self, llvm_fn, params)?;
        Ok(self)
    }

    fn with_return(mut self, cg: &ProgramCodegen<'_, '_>, f: &HirFunction, ret: &HirType) -> Self {
        // A tagged declaration's return position holds the pair, not the value
        // those facts describe — and LLVM refuses the pointer ones on an
        // aggregate (`noalias applied to incompatible type`).
        if !read::function::is_native(f) && read::function::fail_shape(cg, f) == FailShape::None {
            self.ret = return_attrs::plan(cg, ret, f);
        }
        self
    }
}

/// Re-confirm the read-only / producer summary on a *native* (`@link(symbol = …)`)
/// declaration whose linked symbol is a catalogued row.
///
/// A native FFI fn has no analysed body, so the plan's `with_purity`
/// (which reads `hir.purity`) is silent on it. A catalogued native was already
/// declared through `ProgramCodegen::declare_runtime`, which attached the
/// row's full set, so this repeat is idempotent; it stamps function-level
/// facts only, never a per-parameter one (CONV-005/007).
fn apply_native_readonly_query<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    llvm_fn: Function<'ctx>,
    f: &HirFunction,
    llvm_name: &str,
) -> Result<(), CodegenError> {
    if !read::function::is_native(f) {
        return Ok(());
    }
    runtime_attrs::apply_if_readonly_query(cg.types(), llvm_name, llvm_fn)?;
    // Same catalogue, allocating side: a native stdlib string producer
    // (`__stringRepeat` / `__txtFormatDecimal`) earns its `noalias` / `nofree`
    // / `willreturn` here — its bodyless declaration is silent to the sema
    // purity pass, so only `nounwind` was stamped upstream.
    runtime_attrs::apply_if_native_producer(cg.types(), llvm_name, llvm_fn)
}
