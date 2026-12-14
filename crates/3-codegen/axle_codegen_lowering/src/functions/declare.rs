//! Pass 2: registers the LLVM function signature of each [`HirFunction`];
//! bodies are emitted in pass 3 by [`super::emit_body()`]. Pass 1 declares the
//! user struct types ([`crate::decl_types`]).

use axle_common::abi::runtime_fn::def_for_symbol;
use axle_common::target::features;

use axle_hir::program::{HirFunction, HirParameter, TargetTier};

use axle_codegen_llvm_kernel::annotate::{AttrKind, FnAttrPlan};
use axle_codegen_llvm_kernel::calls::CallShape;
use axle_codegen_llvm_kernel::ir::Function;
use axle_codegen_llvm_kernel::module::Linkage;
use axle_codegen_llvm_kernel::types::FnRepr;
use axle_codegen_llvm_kernel::{annotate, module};

use super::return_policy::signature_return_type;
use crate::error::{internal_err, msg, CodegenError};
use crate::optimization::attrs::value_window::WindowClaim;
use crate::optimization::attrs::{self, call_conv, memory_effect};
use crate::optimization::{inline_hint, param_attrs, return_attrs, runtime_attrs};
use crate::types::{AbiParam, FailShape};
use crate::units::BodyRole;
use crate::{read, ProgramCodegen};

/// Registers the LLVM function of a `HirFunction` in `ProgramCodegen.functions`,
/// at the position `HirProgram.functions` uses.
///
/// Every native binding of one external symbol shares one declaration:
/// `add_function` under a used name renames it (`malloc.1`, an unresolvable
/// twin), and `declare_named` dedups by name, so whichever site came first
/// would hand its undecorated declaration to the rest.
///
/// A catalogued native is declared through its `abi::runtime_fn` row; an
/// uncatalogued one through [`native_declaration`], which shares a declaration
/// at one signature and lets a second signature (a stdlib overload) take the
/// suffixed name its definition carries. A native has no body, so it is never
/// replicated and never `internal`.
///
/// Which parameter claims a shared symbol's declaration may carry is sema's
/// decision (`hir_analyses::param_abi_attrs`): a native that does not speak for
/// its symbol alone has its parameters stamped with none, so the plan attaches
/// what it reads for every declaration alike.
pub(crate) fn declare<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    index: usize,
    f: &'hir HirFunction,
) -> Result<(), CodegenError> {
    let effective_return = signature_return_type(f);

    // The receiver's ABI contract, stamped by the sema pass that gave the
    // function its receiver, decides the parameters; `abi_params` is the one
    // answer, shared with the body's parameter binding.
    let effective_params = read::function::abi_params(f);
    let param_types: Vec<AbiParam<'_>> = effective_params.iter().map(AbiParam::declared).collect();

    // A function-value target takes the closure convention `ret (params…, ptr
    // env)`; the trailing env leaves the param-position stamps without an offset.
    let fn_ty = if read::function::closure_env(f).is_some() {
        cg.mcg
            .type_mapper
            .closure_code_fn_type(&effective_return, &param_types)?
    } else {
        cg.mcg.type_mapper.callable_fn_type(
            &effective_return,
            &param_types,
            CallShape::Thin,
            read::function::fail_shape(cg, f),
        )?
    };

    // An `extern "C"` export and `main` must stay visible to the linker. A
    // replicated body is defined in every codegen unit, so `internal` keeps the
    // copies from being duplicate definitions of one symbol.
    let role = cg.opts.unit.bodies.role(index);
    let replicated = role == BodyRole::Replicated;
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

    // `@link(symbol = "X")` names the external (libc / libm) export the system
    // linker resolves, not the `__axle_stdlib_*` mangling.
    let llvm_name = f.linked_symbol();

    // The row keeps a catalogued native's `noalias` / `allocsize` / `alloc-family`.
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
        native_declaration(
            cg,
            NativeBinding {
                llvm_name,
                fn_ty,
                linkage,
            },
        )
    } else {
        cg.mcg.module.declare_function(llvm_name, fn_ty, linkage)
    };

    // One plan, screened whole before its first attribute lands (all-or-nothing),
    // so a test compares the positions as values.
    let plan = FnAttrPlan::default()
        .with_target(cg, f)
        .with_inline_hint(cg, f, role)
        .with_unwind()
        .with_purity(cg, f)
        .with_cold(cg, f)
        .with_call_conv(cg, f)
        .with_return(cg, f)
        .with_params(
            cg,
            ParamSite {
                llvm_fn,
                params: effective_params,
                windows: WindowClaim::of(cg, f),
            },
        )?;
    annotate::apply_fn_plan(cg.types(), llvm_fn, &plan)?;
    apply_native_readonly_query(cg, llvm_fn, f)?;
    cg.mcg.declare_function(llvm_fn);
    Ok(())
}

/// The declaration a native binding calls through.
///
/// Two bindings of one symbol at one signature (two names for the same C
/// function) share a declaration, so the attributes each earns land on the
/// function both calls reach.
///
/// Two at *different* signatures are overloads of a stdlib method sharing a
/// mangled stem, told apart by declaration order: the module suffixes the
/// second (`.1`), as the stdlib's own build did.
fn native_declaration<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    binding: NativeBinding<'_, 'ctx>,
) -> Function<'ctx> {
    let NativeBinding {
        llvm_name,
        fn_ty,
        linkage,
    } = binding;
    match cg.mcg.module.function(llvm_name) {
        Some(existing) if existing.repr() == fn_ty => existing,
        _ => cg.mcg.module.declare_function(llvm_name, fn_ty, linkage),
    }
}

/// A native binding's symbol, signature and linkage.
struct NativeBinding<'a, 'ctx> {
    llvm_name: &'a str,
    fn_ty: FnRepr<'ctx>,
    linkage: Option<Linkage>,
}

/// A declared function and the parameters whose attributes its plan carries.
pub(crate) struct ParamSite<'a, 'ctx> {
    pub llvm_fn: Function<'ctx>,
    pub params: &'a [HirParameter],
    /// Whether the definition may state a bounded parameter's window.
    pub windows: WindowClaim,
}

/// What one declaration's attribute plan takes in, one source of evidence at a
/// time.
///
/// Methods on the plan because it is what they mutate; `cg` is the environment
/// the facts are read through. Each hands the plan back, so the set is one
/// expression, and [`Self::with_params`], the only fallible one, closes the
/// chain.
///
/// An extension trait because [`FnAttrPlan`] belongs to the kernel, which may
/// name none of the Axle types these read.
trait DeclaredAttrs {
    /// `"target-cpu"` / `"target-features"` from the build's options, absent at
    /// `-O0`. The stack probe is stamped once on the finished module
    /// (`post_link::stamp_stack_probes`), since it covers bodies no declaration
    /// plan sees.
    ///
    /// A body sema stamped [`TargetTier::X86V3`] or [`TargetTier::X86V4`] is
    /// compiled for that CPU and for what the build switches on: a feature the
    /// build disables describes the level below the copy, so carrying it over
    /// would take back what the copy was made for. The list is stamped even
    /// when empty, because a function without one inherits the build's.
    fn with_target(self, cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> Self;

    /// The inlining attribute sema's stamp earns at the level being built, if any.
    fn with_inline_hint(self, cg: &ProgramCodegen<'_, '_>, f: &HirFunction, role: BodyRole)
        -> Self;

    /// Files LLVM's `nounwind`; without it every call site must assume the callee
    /// may unwind, blocking inlining, fold-across-call CSE and unwind-table
    /// elision.
    ///
    /// Every function is `nounwind`, whatever it may *throw*: "may throw" is a
    /// language fact, "may unwind" an ABI one, and in Axle the second is always
    /// false.
    ///
    /// - **Axle fns** — a throw stashes a thread-local and returns normally (the
    ///   polling model, `exceptions::post_call_check`); `may_throw_for`
    ///   decides where the poll goes, never whether the stack unwinds.
    /// - **Native FFI fns** — they expand to plain `extern "C"` fns whose
    ///   `panic!` aborts the process rather than unwinding across the boundary.
    /// - **User C bindings** (`@link(symbol = …)`) — C has no unwinding, and an
    ///   exception escaping a C++ library is undefined behaviour at that boundary.
    ///
    /// Under LLVM-native EH the throwing functions would have to lose it; this
    /// is the polling model.
    fn with_unwind(self) -> Self;

    /// Files `nofree` / `nosync`, the typed `memory(...)` summary and
    /// `mustprogress` on the functions `hir_analyses::purity` classified (plus
    /// the call-graph `nofree` of `hir_analyses::nofree`). Silent when the
    /// analysis has no entry for the function, which leaves the full read/write
    /// default.
    ///
    /// A native declaration is stamped only when the purity pass's per-symbol
    /// whitelist vouched for its effects (a catalogued pure libm op or string
    /// reader); every other native has no `purity` entry and keeps just the
    /// `nounwind` filed by [`Self::with_unwind`].
    fn with_purity(self, cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> Self;

    /// Files `cold` for a user function whose body exits via `throw` on every
    /// path (an error-reporting helper), per `read::function::is_cold` from sema's
    /// `hir_analyses::cold_fn`. The optimiser sinks it out of line and weights
    /// branches reaching it as unlikely. Natives never carry it: they have no
    /// analysed body.
    fn with_cold(self, cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> Self;

    /// `fastcc` on an internal, non-address-taken free function. Every direct
    /// call site (`expr::calls`) reads the same `is_fastcc_eligible` predicate,
    /// since a declaration↔call convention mismatch is undefined behaviour.
    fn with_call_conv(self, cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> Self;

    /// Every parameter-position attribute, one entry per slot.
    ///
    /// # Errors
    /// [`CodegenError`] when a parameter has no matching LLVM slot.
    fn with_params<'ctx>(
        self,
        cg: &ProgramCodegen<'ctx, '_>,
        site: ParamSite<'_, 'ctx>,
    ) -> Result<Self, CodegenError>
    where
        Self: Sized;

    /// The return position; nothing for a native, whose nullness and freshness
    /// are the FFI author's contract rather than facts codegen may assert.
    fn with_return(self, cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> Self;
}

impl DeclaredAttrs for FnAttrPlan {
    fn with_target(mut self, cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> Self {
        let copy_cpu = match read::function::target_tier(cg, f) {
            TargetTier::X86V4 => Some(features::X86_V4_CPU),
            TargetTier::X86V3 => Some(features::X86_V3_CPU),
            TargetTier::Build => None,
        };

        if let Some(cpu) = copy_cpu {
            let enabled = cg
                .opts
                .target_features
                .as_deref()
                .map(features::enabled_features)
                .unwrap_or_default();
            self.strings
                .push((module::LL_ATTR_TARGET_CPU.to_string(), cpu.to_string()));
            self.strings
                .push((module::LL_ATTR_TARGET_FEATURES.to_string(), enabled));
            return self;
        }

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

    fn with_inline_hint(
        mut self,
        cg: &ProgramCodegen<'_, '_>,
        f: &HirFunction,
        role: BodyRole,
    ) -> Self {
        self.fn_attrs.extend(inline_hint::attr(cg, f, role));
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
        // `InaccessibleMem` / `Unknown` file nothing, which keeps the full
        // read/write default.
        self.memory = memory_effect::memory_effect_spec(info.memory_effect);
        // LLVM reads `mustprogress` on a function that writes no memory as
        // `willreturn`, whatever its body calls, and deletes a call it then
        // judges dead along with the trap on its error path; a function that may
        // write keeps the attribute.
        if let Some(term) = read::function::termination(cg, f.id) {
            if term.must_progress && !info.memory_effect.writes_nothing() {
                self.fn_attrs.push(AttrKind::Mustprogress);
            }
        }
        self
    }

    fn with_cold(mut self, cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> Self {
        // The entry point is never `cold`, which sinks a function out of the hot
        // text. `normalize_module_attrs` holds the same invariant on the finished
        // module, where LLVM's inference could otherwise reassert it.
        let is_cold = !read::function::is_native(f) && read::function::is_cold(cg, f.id);
        if is_cold && !f.is_program_entry() {
            self.fn_attrs.push(AttrKind::Cold);
        }
        self
    }

    fn with_params<'ctx>(
        mut self,
        cg: &ProgramCodegen<'ctx, '_>,
        site: ParamSite<'_, 'ctx>,
    ) -> Result<Self, CodegenError> {
        param_attrs::contribute(cg, &mut self, site.llvm_fn, site.params, site.windows)?;
        Ok(self)
    }

    fn with_return(mut self, cg: &ProgramCodegen<'_, '_>, f: &HirFunction) -> Self {
        // A tagged declaration returns a pair, not the value those facts
        // describe, and LLVM refuses the pointer ones on an aggregate (`noalias
        // applied to incompatible type`).
        if !read::function::is_native(f) && read::function::fail_shape(cg, f) == FailShape::None {
            self.ret = return_attrs::plan(cg, &signature_return_type(f), f);
        }
        self
    }
}

/// Re-confirms the read-only / producer summary on a native declaration whose
/// linked symbol is a catalogued row.
///
/// A native has no analysed body, so `with_purity` is silent on it. A
/// catalogued native was already declared through
/// `ProgramCodegen::declare_runtime`, which attached the row's full set, so this
/// repeat is idempotent; it stamps function-level facts only, never a
/// per-parameter one.
fn apply_native_readonly_query<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    llvm_fn: Function<'ctx>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    if !read::function::is_native(f) {
        return Ok(());
    }
    let llvm_name = f.linked_symbol();
    runtime_attrs::apply_if_readonly_query(cg.types(), llvm_name, llvm_fn)?;
    // The allocating side of the catalogue: a native stdlib string producer
    // (`__stringRepeat` / `__txtFormatDecimal`) earns `noalias` / `nofree` /
    // `willreturn` here, its bodyless declaration being silent to sema's purity
    // pass.
    runtime_attrs::apply_if_native_producer(cg.types(), llvm_name, llvm_fn)
}

#[cfg(test)]
mod tests {
    use axle_common::abi::symbol;
    use axle_diagnostics::Span;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::CallConvention;

    use axle_hir::program::HirProgram;
    use axle_hir::stmt::HirBlock;
    use axle_hir_exports::StdlibMetadata;

    use axle_codegen_llvm_kernel::ir::Context;

    use super::*;
    use crate::{compile_hir_to_module_with_meta_and_opts, CodegenOptions};

    /// A symbol two native bindings share in the first probe, so the declaration
    /// dedup is what the test observes.
    const SHARED_SYMBOL: &str = "axle_shared_probe";
    /// A CPU name no host default would produce, so the attribute is the probe's.
    const PROBE_TARGET_CPU: &str = "x86-64-v3";

    fn native_fn(name: &str, linked: &str, ret: HirType) -> HirFunction {
        HirFunction {
            name: name.into(),
            return_type: ret.clone(),
            effective_return_type: ret,
            body: HirBlock::empty(Span::dummy()),
            is_native: true,
            link_symbol: Some(linked.into()),
            ..Default::default()
        }
    }

    fn user_fn(name: &str, ret: HirType) -> HirFunction {
        HirFunction {
            name: name.into(),
            return_type: ret.clone(),
            effective_return_type: ret,
            body: HirBlock::empty(Span::dummy()),
            ..Default::default()
        }
    }

    fn lower_under(hir: &HirProgram, opts: CodegenOptions) -> Result<String, Vec<CodegenError>> {
        let ctx = Context::new();
        let meta = StdlibMetadata::with_defaults();
        let module = compile_hir_to_module_with_meta_and_opts(hir, &ctx, "t", &meta, opts)?;
        module.verify().expect("valid IR");
        Ok(module.ir_text())
    }

    /// The `declare` lines of `ir` that name `symbol` at its own spelling, so a
    /// suffixed twin (`symbol.1`) is not counted.
    fn declare_lines_of<'a>(ir: &'a str, name: &str) -> Vec<&'a str> {
        let needle = format!("@{name}(");
        ir.lines()
            .filter(|line| line.starts_with("declare") && line.contains(&needle))
            .collect()
    }

    /// The `define` line of `name`, when the module defines it.
    fn define_line_of<'a>(ir: &'a str, name: &str) -> Option<&'a str> {
        let needle = format!("@{name}(");
        ir.lines()
            .find(|line| line.starts_with("define") && line.contains(&needle))
    }

    /// Two bindings of one symbol at one signature share one declaration; a
    /// second `declare` would be renamed and never resolve against the first.
    #[test]
    fn test_native_bindings_of_one_symbol_at_one_signature_share_one_declaration() {
        let mut hir = HirProgram::new();
        hir.push_function(native_fn("probe_a", SHARED_SYMBOL, HirType::I32));
        hir.push_function(native_fn("probe_b", SHARED_SYMBOL, HirType::I32));
        let ir = lower_under(&hir, CodegenOptions::default()).expect("must compile");
        assert_eq!(
            declare_lines_of(&ir, SHARED_SYMBOL).len(),
            1,
            "IR was:\n{ir}"
        );
        assert!(
            !ir.contains(&format!("@{SHARED_SYMBOL}.1")),
            "no twin declaration may be renamed — IR was:\n{ir}",
        );
    }

    /// Overloads of a stdlib method sharing one mangled stem differ in signature,
    /// so the second takes the suffixed name its definition carries.
    #[test]
    fn test_native_bindings_of_one_symbol_at_two_signatures_suffix_the_second() {
        let mut hir = HirProgram::new();
        hir.push_function(native_fn("probe_a", SHARED_SYMBOL, HirType::I32));
        hir.push_function(native_fn("probe_b", SHARED_SYMBOL, HirType::I64));
        let ir = lower_under(&hir, CodegenOptions::default()).expect("must compile");
        assert_eq!(
            declare_lines_of(&ir, SHARED_SYMBOL).len(),
            1,
            "IR was:\n{ir}"
        );
        assert!(
            ir.contains(&format!("@{SHARED_SYMBOL}.1(")),
            "the second overload must take the suffixed name — IR was:\n{ir}",
        );
    }

    /// A catalogued runtime symbol keeps the one signature the catalogue states;
    /// a native binding that disagrees is a codegen↔runtime drift, refused.
    #[test]
    fn test_catalogued_native_declared_at_a_conflicting_signature_is_refused() {
        let mut hir = HirProgram::new();
        hir.push_function(native_fn("probe_malloc", symbol::MALLOC, HirType::I32));
        let errors = lower_under(&hir, CodegenOptions::default())
            .expect_err("a catalogued symbol at a second signature must be refused");
        assert!(
            errors.iter().any(|e| matches!(
                e,
                CodegenError::Internal { message }
                    if message.contains(symbol::MALLOC) && message.contains("already declared")
            )),
            "got {errors:?}",
        );
    }

    /// The build's target CPU is stamped on the declarations it compiles.
    #[test]
    fn test_target_cpu_option_is_stamped_on_the_declarations() {
        let mut hir = HirProgram::new();
        hir.push_function(user_fn("probe", HirType::I32));
        let opts = CodegenOptions {
            target_cpu: Some(PROBE_TARGET_CPU.into()),
            ..Default::default()
        };
        let ir = lower_under(&hir, opts).expect("must compile");
        assert!(
            ir.contains(&format!(
                "\"{}\"=\"{PROBE_TARGET_CPU}\"",
                module::LL_ATTR_TARGET_CPU
            )),
            "IR was:\n{ir}",
        );
    }

    /// The control: with no target CPU configured, no such attribute is written.
    #[test]
    fn test_target_cpu_is_absent_when_the_build_names_none() {
        let mut hir = HirProgram::new();
        hir.push_function(user_fn("probe", HirType::I32));
        let ir = lower_under(&hir, CodegenOptions::default()).expect("must compile");
        assert!(
            !ir.contains(&format!("\"{}\"", module::LL_ATTR_TARGET_CPU)),
            "IR was:\n{ir}",
        );
    }

    /// A copy sema stamped with a tier is compiled for that tier's CPU, whatever
    /// the build names; a body of no tier keeps the build's.
    #[test]
    fn test_tiered_copies_are_stamped_with_their_own_cpu_not_the_builds() {
        const BUILD_CPU: &str = "x86-64-v2";
        let mut hir = HirProgram::new();
        hir.push_function(user_fn("probe", HirType::I32));
        let v3 = hir.push_function(user_fn("probe$v3", HirType::I32));
        let v4 = hir.push_function(user_fn("probe$v4", HirType::I32));
        hir.set_x86_v3_copies([v3].into_iter().collect());
        hir.set_x86_v4_copies([v4].into_iter().collect());
        let opts = CodegenOptions {
            target_cpu: Some(BUILD_CPU.into()),
            ..Default::default()
        };
        let ir = lower_under(&hir, opts).expect("must compile");
        for cpu in [BUILD_CPU, "x86-64-v3", "x86-64-v4"] {
            let attribute = format!("\"{}\"=\"{cpu}\"", module::LL_ATTR_TARGET_CPU);
            assert!(ir.contains(&attribute), "no {attribute} in:\n{ir}");
        }
    }

    /// A copy keeps what the build switches on and drops what it switches off:
    /// a disabled feature would be inherited and undo the copy.
    #[test]
    fn test_tiered_copy_keeps_enabled_build_features_and_drops_disabled_ones() {
        let mut hir = HirProgram::new();
        hir.push_function(user_fn("probe", HirType::I32));
        let v3 = hir.push_function(user_fn("probe$v3", HirType::I32));
        hir.set_x86_v3_copies([v3].into_iter().collect());
        let opts = CodegenOptions {
            target_features: Some("+aes,-avx2".into()),
            ..Default::default()
        };
        let ir = lower_under(&hir, opts).expect("must compile");
        let copy = format!("\"{}\"=\"+aes\"", module::LL_ATTR_TARGET_FEATURES);
        let build = format!("\"{}\"=\"+aes,-avx2\"", module::LL_ATTR_TARGET_FEATURES);
        assert!(ir.contains(&copy), "no {copy} in:\n{ir}");
        assert!(ir.contains(&build), "no {build} in:\n{ir}");
    }

    /// Under the internal-linkage default a function sema granted
    /// `CallConvention::Fast` is `fastcc`, and its direct calls agree.
    #[test]
    fn test_internal_free_function_is_declared_fastcc() {
        let mut hir = HirProgram::new();
        let mut probe = user_fn("probe_fast", HirType::I32);
        probe.set_call_convention(CallConvention::Fast);
        hir.push_function(probe);
        let opts = CodegenOptions {
            internal_linkage_default: true,
            ..Default::default()
        };
        let ir = lower_under(&hir, opts).expect("must compile");
        let define = define_line_of(&ir, "probe_fast").expect("probe defined");
        assert!(define.contains("fastcc"), "IR was:\n{ir}");
    }

    /// The control: an external function keeps the C calling convention, since
    /// another object file may call it.
    #[test]
    fn test_external_free_function_keeps_the_default_calling_convention() {
        let mut hir = HirProgram::new();
        hir.push_function(user_fn("probe_external", HirType::I32));
        let ir = lower_under(&hir, CodegenOptions::default()).expect("must compile");
        let define = define_line_of(&ir, "probe_external").expect("probe defined");
        assert!(!define.contains("fastcc"), "IR was:\n{ir}");
    }

    /// `main` is the program's entry, called by the C runtime, so it is never
    /// `fastcc` even when the internal-linkage default applies.
    #[test]
    fn test_main_is_never_declared_fastcc() {
        let mut hir = HirProgram::new();
        hir.push_function(user_fn("main", HirType::Unit));
        let opts = CodegenOptions {
            internal_linkage_default: true,
            ..Default::default()
        };
        let ir = lower_under(&hir, opts).expect("must compile");
        let define = define_line_of(&ir, "main").expect("main defined");
        assert!(!define.contains("fastcc"), "IR was:\n{ir}");
    }
}
