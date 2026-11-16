//! Get-or-declare-by-canonical-name registry — the L0 mechanism behind
//! "declare this `llvm.*` intrinsic (or internal global) once per module,
//! keyed by its canonical LLVM symbol name, and hand back the existing one
//! on every later request".
//!
//! A back-end repeats the same idempotent dance at every intrinsic site:
//! `module.function(name).unwrap_or_else(|| module.declare_function(name,
//! ty, None))`. Hand-rolled per intrinsic (assume / memcpy.inline /
//! memset.inline / lifetime / fptosi.sat / the bit and vector-reduce
//! families …) it drifts: two sites that spell the same intrinsic with
//! *different* signatures both "succeed" at declaration and only collide at
//! `module.verify()` / link time, with no diagnostic naming the cause.
//! [`get_or_declare_fn`] closes that channel by checking the pre-existing
//! declaration's type against the requested one and surfacing a mismatch as
//! a typed error the caller can phrase; [`get_or_create_global`]
//! applies the same guard to the module-global case.
//!
//! Pure inkwell mechanism — the key is a canonical LLVM symbol name plus an
//! inkwell `FunctionType` / `BasicTypeEnum`, never an Axle / HIR type
//! (R-09). The module is the single source of truth (LLVM interns functions
//! and globals by name); this module adds the guard, not a competing cache.

use inkwell::types::AnyType;

use crate::builder::sealed::Wraps;
use crate::builder::{FnRepr, Function, Global, IrError, IrResult, Repr};
use crate::globals::GlobalScope;
use crate::ir_module::Module;

/// A name wanted for one kind of symbol is held by the other kind: LLVM would rename the
/// newcomer to `name.1` and the caller would hold a symbol nobody asked for.
const NAME_HELD_BY_OTHER_KIND: &str =
    "symbol name already held by a symbol of the other kind (function vs global)";

/// Two sites spelled the same intrinsic with different signatures. The
/// refusal's `detail` names the symbol and both signatures.
const FN_SIGNATURE_DRIFT: &str =
    "get_or_declare_fn: intrinsic already declared with a different signature (drift)";

/// Two sites spelled the same module global with different value types.
/// The refusal's `detail` names the symbol and both types.
const GLOBAL_TYPE_DRIFT: &str =
    "get_or_create_global: global already created with a different type (drift)";

/// Get-or-declare the function named `name` on `module` with signature
/// `ty`, keyed by its canonical LLVM symbol name.
///
/// Idempotent: the first call declares `name` (external linkage — an
/// `llvm.*` intrinsic or a runtime symbol resolved elsewhere); every later
/// call with the **same** signature returns that same `FunctionValue`, so
/// a module never carries two declarations of one intrinsic.
///
/// A later call naming an already-declared symbol with a **different**
/// signature is a drift: two sites disagree on the intrinsic's shape. That
/// is reported as [`IrError::Shape`] rather than silently returning the
/// existing (wrong-for-this-caller) declaration — which is the whole point
/// of routing through here. Left to `add_function`, the two spellings only
/// clash at `module.verify()` / link time with no diagnostic naming the
/// cause; caught here, the caller maps the [`IrError`] to a typed
/// `CodegenError` at the drifting site.
///
/// The invariant stays a `&'static str` — the stable, greppable wording the
/// back-end phrases its diagnostic around. The symbol name and
/// the two disagreeing signatures ride along as the error's `detail`: this
/// is the one place they are known, and "some intrinsic drifted" is a bisect
/// where "`llvm.assume`: declared `void (i1)`, requested `void (i32)`" is a
/// one-line fix. Rendering stays the back-end's.
///
/// # Errors
/// [`IrError::Shape`] when `name` is already declared with a signature
/// other than `ty`.
pub fn get_or_declare_fn<'ctx>(
    module: &Module<'ctx>,
    name: &str,
    ty: FnRepr<'ctx>,
) -> IrResult<Function<'ctx>> {
    if let Some(existing) = module.function(name) {
        let existing_ty = existing.repr();
        if existing_ty != ty {
            return Err(IrError::shape_detail(
                FN_SIGNATURE_DRIFT,
                format!(
                    "{name}: declared {}, requested {}",
                    existing_ty.llvm(),
                    ty.llvm()
                ),
            ));
        }
        return Ok(existing);
    }
    if module.global(name).is_some() {
        return Err(IrError::shape_detail(
            NAME_HELD_BY_OTHER_KIND,
            format!("{name}: held by a global, requested as a function"),
        ));
    }
    Ok(module.declare_function(name, ty, None))
}

/// Get-or-create the `internal`-linkage global named `name` of type `ty`
/// on `module`, keyed by its symbol name.
///
/// Idempotent: the first call adds the global and stamps the linkage
/// [`GlobalScope`] asks for; every later call with the **same** value type
/// returns that same `GlobalValue`. The caller installs the initializer —
/// inkwell leaves a global without one as an external declaration, which is
/// exactly what [`GlobalScope::BinaryImport`] wants and what the other two
/// scopes complete (the same division of labour as
/// [`get_or_define_tls_global`](crate::module::get_or_define_tls_global)).
///
/// A later call naming an already-created symbol with a **different** value
/// type is a drift — two sites disagree on the global's shape, and a
/// wrong-typed `GlobalValue` handed back would GEP / load at the wrong type.
/// It is reported as [`IrError::Shape`] rather than silently returning the
/// existing (wrong-for-this-caller) global, mirroring [`get_or_declare_fn`];
/// an existing global's linkage / initializer stay the first creator's.
///
/// # Errors
/// [`IrError::Shape`] when `name` is already created with a value type
/// other than `ty`.
pub fn get_or_create_global<'ctx>(
    module: &Module<'ctx>,
    name: &str,
    ty: impl Into<Repr<'ctx>>,
    scope: GlobalScope,
) -> IrResult<Global<'ctx>> {
    let ty = ty.into();
    if let Some(g) = module.global(name) {
        let existing_ty = g.llvm().get_value_type();
        if existing_ty != ty.llvm().as_any_type_enum() {
            return Err(IrError::shape_detail(
                GLOBAL_TYPE_DRIFT,
                format!("{name}: created {existing_ty}, requested {}", ty.llvm()),
            ));
        }
        return Ok(g);
    }
    if module.function(name).is_some() {
        return Err(IrError::shape_detail(
            NAME_HELD_BY_OTHER_KIND,
            format!("{name}: held by a function, requested as a global"),
        ));
    }
    let g = module.declare_global(name, ty);
    g.llvm().set_linkage(scope.linkage());
    Ok(g)
}

/// The mangled name of an `llvm.*` intrinsic overloaded on **one integer
/// type**: its stem, plus the type suffix LLVM appends.
///
/// `llvm.cttz` at 32 bits *is* `llvm.cttz.i32` — that is LLVM's own overload
/// rule, not a spelling a back end gets to choose, so it is written once here
/// beside the declaration door rather than at each family.
///
/// A caller that formats the suffix itself is a caller that can put a different
/// width there than the one it built the signature at, and an intrinsic whose
/// name and signature disagree is one LLVM reports only at `module.verify()` —
/// far from the site that asked.
///
/// Only the single-integer-overload shape. An intrinsic overloaded on two
/// types (`llvm.fptosi.sat.i32.f64`) or on a vector (`llvm.vector.reduce.fadd.v8f32`)
/// mangles differently and keeps its own factory.
pub fn int_intrinsic_symbol(stem: &str, bits: u32) -> String {
    format!("{stem}.i{bits}")
}

/// The mangled name of an `llvm.*` intrinsic overloaded on **one vector
/// type**: its stem, plus `.v<lanes><lane>` — `llvm.smax` over `<16 x i32>`
/// *is* `llvm.smax.v16i32`, and `llvm.masked.compressstore` over `<32 x i16>`
/// is `llvm.masked.compressstore.v32i16`.
///
/// The vector twin of [`int_intrinsic_symbol`], for the same reason: the name
/// and the signature are built from one width, here. `lane` is LLVM's lane
/// type tag (`i16`, `f32`), never a source spelling such as `u16`.
pub fn vector_intrinsic_symbol(stem: &str, lanes: u32, lane: &str) -> String {
    format!("{stem}.v{lanes}{lane}")
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;

    use super::*;
    use crate::calls::FnParams;
    use crate::ir::Context;
    use crate::module::Linkage;

    /// Declaring the same `(name, type)` twice must return the identical
    /// [`FunctionValue`] and leave exactly one declaration on the module —
    /// the idempotence the hand-rolled `get_function().unwrap_or_else(add)`
    /// sites rely on.
    #[test]
    fn test_get_or_declare_fn_same_signature_is_idempotent() {
        let ctx = Context::new();
        let module = ctx.open_module("intrinsics_idempotent");
        let i1 = ctx.types().bool();
        let ty = FnParams::new().and(i1).fn_type_void(ctx.types());

        let first =
            get_or_declare_fn(&module, "llvm.assume", ty).expect("first declare must succeed");
        let second = get_or_declare_fn(&module, "llvm.assume", ty)
            .expect("second declare with the same signature must succeed");

        assert_eq!(
            first, second,
            "the same (name, type) must return the identical FunctionValue"
        );
        assert!(
            module.function("llvm.assume").is_some(),
            "the intrinsic must be present on the module"
        );
    }

    /// Re-declaring an existing symbol with a **different** signature is a
    /// drift — it must surface as [`IrError::Shape`](crate::ir::IrError::Shape), not a silently-wrong
    /// declaration that only `module.verify()` would later reject.
    ///
    /// The refusal must also **name the symbol and both signatures**: a
    /// module declares dozens of intrinsics, and an error that says only
    /// "an intrinsic drifted" is a bisect. The `detail` is the only place
    /// that datum still exists — the back-end cannot re-derive it.
    #[test]
    fn test_get_or_declare_fn_conflicting_signature_names_the_symbol() {
        let ctx = Context::new();
        let module = ctx.open_module("intrinsics_drift");
        let i1 = ctx.types().bool();
        let i32t = ctx.types().int(IntBits::B32);

        let void_i1 = FnParams::new().and(i1).fn_type_void(ctx.types());
        get_or_declare_fn(&module, "llvm.assume", void_i1).expect("first declare must succeed");

        // Same name, a deliberately different signature: void(i32) vs void(i1).
        let void_i32 = FnParams::new().and(i32t).fn_type_void(ctx.types());
        let err = get_or_declare_fn(&module, "llvm.assume", void_i32)
            .expect_err("a conflicting signature must not be accepted");
        let IrError::Shape { invariant, detail } = err else {
            panic!("signature drift must surface as IrError::Shape");
        };
        assert_eq!(invariant, FN_SIGNATURE_DRIFT);
        let detail = detail.expect("the drifting symbol must ride along with the refusal");
        assert!(
            detail.contains("llvm.assume"),
            "the detail must name the drifting symbol; got {detail:?}"
        );
        assert!(
            detail.contains("i1") && detail.contains("i32"),
            "the detail must carry both disagreeing signatures; got {detail:?}"
        );
    }

    /// Creating the same module-scoped global twice must return the identical
    /// [`GlobalValue`] stamped `internal` — the get-or-create the twice-
    /// duplicated hash-seed-global sites collapse into.
    #[test]
    fn test_get_or_create_global_module_scope_is_idempotent_and_internal() {
        let ctx = Context::new();
        let module = ctx.open_module("intrinsics_global");
        let i64t = ctx.types().int(IntBits::B64);

        let first = get_or_create_global(&module, "axle_hash_seed_lo", i64t, GlobalScope::Module)
            .expect("first create must succeed");
        let second = get_or_create_global(&module, "axle_hash_seed_lo", i64t, GlobalScope::Module)
            .expect("second create with the same type must succeed");

        assert_eq!(
            first, second,
            "the same name must return the identical GlobalValue"
        );
        assert_eq!(
            first.linkage(),
            Linkage::Internal,
            "an internal global must carry internal linkage so it never \
             collides with a like-named global in another translation unit"
        );
        assert!(
            module.global("axle_hash_seed_lo").is_some(),
            "the global must be present on the module"
        );
    }

    /// Re-creating an existing global with a **different** value type is a
    /// drift — it must surface as [`IrError::Shape`](crate::ir::IrError::Shape) naming the global and
    /// both types, not a wrong-typed [`GlobalValue`] a later GEP / load
    /// would address at the wrong type.
    #[test]
    fn test_get_or_create_global_conflicting_type_names_the_global() {
        let ctx = Context::new();
        let module = ctx.open_module("intrinsics_global_drift");
        let i64t = ctx.types().int(IntBits::B64);
        let i32t = ctx.types().int(IntBits::B32);

        get_or_create_global(&module, "axle_seed", i64t, GlobalScope::Module)
            .expect("first create must succeed");

        let err = get_or_create_global(&module, "axle_seed", i32t, GlobalScope::Module)
            .expect_err("a conflicting value type must not be accepted");
        let IrError::Shape { invariant, detail } = err else {
            panic!("type drift must surface as IrError::Shape");
        };
        assert_eq!(invariant, GLOBAL_TYPE_DRIFT);
        let detail = detail.expect("the drifting global must ride along with the refusal");
        assert!(
            detail.contains("axle_seed") && detail.contains("i64") && detail.contains("i32"),
            "the detail must name the global and both types; got {detail:?}"
        );
    }
}
