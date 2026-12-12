//! Named IR-leaf registry — the L0 mechanism behind "fold this self-contained
//! blob of textual LLVM IR into the module as `available_externally` so the
//! optimiser can inline it at its call sites instead of resolving them across
//! a static-library boundary", as `linkonce_odr` when the leaf must stay out of
//! line, or as `internal` when the module is to own a private copy it inlines.
//!
//! A back-end (e.g. `axle_codegen`) collects [`NativeIrLeaf`]s from wherever it
//! sources native hot-path bodies (a runtime crate's `build.rs` output, in
//! Axle's case) into one [`NativeIrRegistry`] per folding mode and folds them
//! all into a destination module with a single
//! [`NativeIrRegistry::fold_into`] or [`NativeIrRegistry::fold_into_linkonce`]
//! call.
//!
//! The registry is pure bookkeeping over
//! [`super::link::import_ir_as_available_externally`] and
//! [`super::link::import_ir_as_linkonce_odr`]: it decides nothing about *when*
//! to fold (gating on optimisation level / target is the back-end's policy) and
//! knows nothing about what a leaf's body does; it only carries named blobs and
//! folds them in registration order.

use super::link::{
    import_ir_as_available_externally, import_ir_as_internal, import_ir_as_linkonce_odr,
    ModuleLinkError,
};
use crate::ir::context::Context;
use crate::module::ir_module::Module;

/// One named blob of self-contained textual LLVM IR to fold into a module
/// as `available_externally` or `linkonce_odr`, by the registry call that
/// folds it. `ir` may be empty — e.g. the
/// producing build script could not run its native compiler — in which
/// case the leaf is a documented no-op rather than a special case the
/// caller must handle.
#[derive(Debug, Clone, Copy)]
pub struct NativeIrLeaf {
    /// Label surfaced in LLVM's own parse/link diagnostics and in
    /// [`NativeIrFoldError`] — not otherwise interpreted.
    pub name: &'static str,
    /// Textual, NUL-terminated LLVM IR, or empty for a no-op leaf.
    pub ir: &'static [u8],
}

impl NativeIrLeaf {
    /// Construct a leaf. `ir` empty is valid — it folds to nothing.
    pub const fn new(name: &'static str, ir: &'static [u8]) -> Self {
        Self { name, ir }
    }

    fn is_empty(&self) -> bool {
        self.ir.is_empty()
    }
}

/// A [`NativeIrLeaf`] that failed to fold, carrying its name alongside
/// the kernel's [`ModuleLinkError`] so the caller's diagnostic can name
/// the offending leaf without the kernel formatting a message itself
/// (message wording stays the back end's responsibility).
#[derive(Debug)]
pub struct NativeIrFoldError {
    /// The [`NativeIrLeaf::name`] that failed to fold.
    pub leaf_name: &'static str,
    /// Why it failed — parse or link.
    pub source: ModuleLinkError,
}

/// Ordered collection of [`NativeIrLeaf`]s folded into a destination
/// module in one pass. Registering an empty leaf is a transparent no-op,
/// so a caller sourcing a leaf whose backing build step failed need not
/// special-case it — the call site stays out-of-line, a perf difference
/// only.
#[derive(Debug, Clone, Default)]
pub struct NativeIrRegistry {
    leaves: Vec<NativeIrLeaf>,
}

impl NativeIrRegistry {
    /// An empty registry — folding it is a no-op.
    pub fn new() -> Self {
        Self::default()
    }

    /// Register one leaf. A no-op if [`NativeIrLeaf::ir`] is empty.
    pub fn register(&mut self, leaf: NativeIrLeaf) {
        if !leaf.is_empty() {
            self.leaves.push(leaf);
        }
    }

    /// True when no non-empty leaf has been registered.
    pub fn is_empty(&self) -> bool {
        self.leaves.is_empty()
    }

    /// Fold every registered leaf into `dest` as `available_externally`
    /// (see `import_ir_as_available_externally`), in registration
    /// order.
    ///
    /// # Errors
    /// The first leaf that fails to parse or link, as a
    /// [`NativeIrFoldError`] naming it.
    pub fn fold_into<'ctx>(
        &self,
        dest: &Module<'ctx>,
        ctx: &'ctx Context,
    ) -> Result<(), NativeIrFoldError> {
        for leaf in &self.leaves {
            import_ir_as_available_externally(dest, ctx, leaf.ir, leaf.name).map_err(|source| {
                NativeIrFoldError {
                    leaf_name: leaf.name,
                    source,
                }
            })?;
        }
        Ok(())
    }

    /// Fold every registered leaf into `dest` as `linkonce_odr` (see
    /// `import_ir_as_linkonce_odr`), in registration order — for leaves
    /// that must stay **out-of-line** (a real, discardable in-module symbol)
    /// rather than inline at the call site.
    ///
    /// # Errors
    /// The first leaf that fails to parse or link, as a
    /// [`NativeIrFoldError`] naming it.
    pub fn fold_into_linkonce<'ctx>(
        &self,
        dest: &Module<'ctx>,
        ctx: &'ctx Context,
    ) -> Result<(), NativeIrFoldError> {
        for leaf in &self.leaves {
            import_ir_as_linkonce_odr(dest, ctx, leaf.ir, leaf.name).map_err(|source| {
                NativeIrFoldError {
                    leaf_name: leaf.name,
                    source,
                }
            })?;
        }
        Ok(())
    }

    /// Fold into `dest`, as `internal`, the definitions of every registered
    /// leaf that `dest` references (see `import_ir_as_internal`), in
    /// registration order — for bodies the module inlines into its own code.
    ///
    /// # Errors
    /// The first leaf that fails to parse or link, as a
    /// [`NativeIrFoldError`] naming it.
    pub fn fold_into_internal<'ctx>(
        &self,
        dest: &Module<'ctx>,
        ctx: &'ctx Context,
    ) -> Result<(), NativeIrFoldError> {
        for leaf in &self.leaves {
            import_ir_as_internal(dest, ctx, leaf.ir, leaf.name).map_err(|source| {
                NativeIrFoldError {
                    leaf_name: leaf.name,
                    source,
                }
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;

    use super::*;
    use crate::calls::FnParams;
    use crate::module::Linkage;

    /// A tiny self-contained `i32 @leaf_fn(i32)` module, textual IR,
    /// NUL-terminated (the parser's invariant) — same shape as a real
    /// `build.rs`-produced leaf.
    const LEAF_IR: &str = "define i32 @leaf_fn(i32 %x) {\n  ret i32 %x\n}\n\0";

    /// The linkonce fold keeps a referenced leaf as a real symbol in the destination,
    /// the shape the out-of-line leaves rely on.
    #[test]
    fn test_fold_into_linkonce_retags_a_referenced_leaf_as_linkonce_odr() {
        let ctx = Context::new();
        let dest = ctx.open_module("dest");
        let i32t = ctx.types().int(IntBits::B32);
        dest.declare_function("leaf_fn", FnParams::new().and(i32t).fn_type(i32t), None);

        let mut registry = NativeIrRegistry::new();
        registry.register(NativeIrLeaf::new("leaf", LEAF_IR.as_bytes()));

        registry
            .fold_into_linkonce(&dest, &ctx)
            .expect("a well-formed leaf must fold");

        let f = dest
            .function("leaf_fn")
            .expect("the folded leaf defines leaf_fn");
        assert_eq!(
            f.linkage(),
            Linkage::LinkOnceOdr,
            "an out-of-line leaf is a mergeable, discardable symbol, not an available one"
        );
    }

    /// The first refusal in registration order is the one named, so the diagnostic
    /// points at the leaf a reader meets first.
    #[test]
    fn test_fold_names_the_first_failing_leaf_in_registration_order() {
        let ctx = Context::new();
        let dest = ctx.open_module("dest");

        let mut registry = NativeIrRegistry::new();
        registry.register(NativeIrLeaf::new("first_bad", b"not valid llvm ir\0"));
        registry.register(NativeIrLeaf::new("second_bad", b"also not llvm\0"));

        let err = registry
            .fold_into(&dest, &ctx)
            .expect_err("malformed IR must not fold silently");
        assert_eq!(err.leaf_name, "first_bad");
    }

    /// Folding stops at the first refusal: a leaf registered after a broken one is
    /// never folded, so the module holds no half-applied set of leaves.
    #[test]
    fn test_fold_stops_at_a_failing_leaf_and_leaves_later_leaves_unfolded() {
        let ctx = Context::new();
        let dest = ctx.open_module("dest");
        let i32t = ctx.types().int(IntBits::B32);
        let later =
            dest.declare_function("later_fn", FnParams::new().and(i32t).fn_type(i32t), None);

        let mut registry = NativeIrRegistry::new();
        registry.register(NativeIrLeaf::new("broken", b"not valid llvm ir\0"));
        registry.register(NativeIrLeaf::new(
            "later",
            b"define i32 @later_fn(i32 %x) {\n  ret i32 %x\n}\n\0",
        ));

        assert!(
            registry.fold_into(&dest, &ctx).is_err(),
            "the broken leaf refuses the fold"
        );
        assert_eq!(
            later.linkage(),
            Linkage::External,
            "the leaf after the refusal must not have been folded"
        );
        assert_eq!(later.block_count(), 0);
    }

    /// A registry holding a real leaf is not empty; only a registry of empty leaves
    /// is.
    #[test]
    fn test_registry_reports_non_empty_once_a_real_leaf_is_registered() {
        let mut registry = NativeIrRegistry::new();
        assert!(registry.is_empty(), "a fresh registry holds no leaves");

        registry.register(NativeIrLeaf::new("leaf", LEAF_IR.as_bytes()));

        assert!(
            !registry.is_empty(),
            "a registered non-empty leaf is content"
        );
    }

    /// A leaf whose text lacks its terminator is refused by name as a parse failure, so
    /// the build step that produced it is the thing a reader goes and looks at.
    #[test]
    fn test_fold_refuses_an_unterminated_leaf_and_names_it() {
        let ctx = Context::new();
        let dest = ctx.open_module("dest");

        let mut registry = NativeIrRegistry::new();
        registry.register(NativeIrLeaf::new(
            "unterminated",
            b"define i32 @u(i32 %x) {\n  ret i32 %x\n}\n",
        ));

        let err = registry
            .fold_into(&dest, &ctx)
            .expect_err("an unterminated leaf must not fold");
        assert_eq!(err.leaf_name, "unterminated");
        assert!(matches!(err.source, ModuleLinkError::Parse(_)));
    }

    /// Registering and folding one leaf must re-tag its definition
    /// `available_externally` in the destination module — the state
    /// LLVM's inliner requires to fold the call instead of leaving it
    /// pointing at an external declaration.
    ///
    /// `dest` first carries a bare *declaration* of `leaf_fn` (mirroring a
    /// real compile: the user module already emits `call @axle_shared_free`
    /// before the native-IR fold runs) — LLVM's linker only imports an
    /// `available_externally` definition when the destination actually
    /// references the symbol; an entirely unreferenced leaf has nothing to
    /// attach to and is dropped, which would make this test vacuous.
    #[test]
    fn test_fold_into_registered_leaf_becomes_available_externally() {
        let ctx = Context::new();
        let dest = ctx.open_module("dest");
        let i32t = ctx.types().int(IntBits::B32);
        dest.declare_function("leaf_fn", FnParams::new().and(i32t).fn_type(i32t), None);

        let mut registry = NativeIrRegistry::new();
        registry.register(NativeIrLeaf::new("leaf", LEAF_IR.as_bytes()));

        registry
            .fold_into(&dest, &ctx)
            .expect("a well-formed leaf must fold");

        let f = dest
            .function("leaf_fn")
            .expect("folded leaf must define leaf_fn in dest");
        assert_eq!(
            f.linkage(),
            Linkage::AvailableExternally,
            "a folded leaf's definition must be available_externally so the \
             inliner treats it as inlinable rather than a competing symbol"
        );
        assert!(
            f.block_count() > 0,
            "the folded leaf must carry a body (not stay a bare declaration)"
        );
    }

    /// A leaf folded as `internal` gives the module a private copy of the
    /// definition it declared, and nothing of the one it never named.
    #[test]
    fn test_fold_into_internal_keeps_only_the_referenced_definition_private() {
        const NAMED: &str = "define i32 @named(i32 %x) {\n  ret i32 %x\n}\n";
        const UNNAMED: &str = "define i32 @unnamed(i32 %x) {\n  ret i32 %x\n}\n";
        let leaf: &'static str = Box::leak(format!("{NAMED}{UNNAMED}\0").into_boxed_str());
        let ctx = Context::new();
        let dest = ctx.open_module("dest");
        let i32t = ctx.types().int(IntBits::B32);
        dest.declare_function("named", FnParams::new().and(i32t).fn_type(i32t), None);

        let mut registry = NativeIrRegistry::new();
        registry.register(NativeIrLeaf::new("pair", leaf.as_bytes()));
        registry
            .fold_into_internal(&dest, &ctx)
            .expect("a well-formed leaf must fold");

        let named = dest
            .function("named")
            .expect("the declared leaf is defined");
        assert_eq!(named.linkage(), Linkage::Internal);
        assert!(named.block_count() > 0);
        assert!(
            dest.function("unnamed").is_none(),
            "a definition the module never referenced must not be folded in"
        );
    }

    /// An empty leaf registers as a no-op — the registry stays empty and
    /// folding it does nothing (the documented behaviour for a leaf whose
    /// producing build step didn't run).
    #[test]
    fn test_register_empty_leaf_is_noop() {
        let mut registry = NativeIrRegistry::new();
        registry.register(NativeIrLeaf::new("empty", &[]));
        assert!(
            registry.is_empty(),
            "registering an empty-IR leaf must not add an entry"
        );
    }

    /// Unparsable IR surfaces as a [`NativeIrFoldError`] naming the
    /// offending leaf, not a panic.
    #[test]
    fn test_fold_into_bad_ir_returns_named_error() {
        let ctx = Context::new();
        let dest = ctx.open_module("dest");

        let mut registry = NativeIrRegistry::new();
        registry.register(NativeIrLeaf::new("broken", b"not valid llvm ir\0"));

        let err = registry
            .fold_into(&dest, &ctx)
            .expect_err("malformed IR must not fold silently");
        assert_eq!(err.leaf_name, "broken");
        assert!(matches!(err.source, ModuleLinkError::Parse(_)));
    }
}
