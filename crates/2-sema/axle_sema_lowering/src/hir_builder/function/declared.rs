//! What a declaration's annotations decided about the function they head.
//!
//! One `&[Annotation]` list answers every question here, so they are resolved
//! together and travel together — a caller that has one has all of them, and
//! threading them positionally would put two same-shaped values side by side at
//! every call site (CONV-014/015). The values come from the annotation engine
//! (`annotation::read`) under the vocabulary the compilation names, which the
//! check pass has already held them to. The two facts a module's siblings must
//! know before it is lowered are read as one [`DeclaredBinding`] — the reading
//! `pre_passes::declared_bindings` hands the stdlib build — so the export and the
//! stamp cannot read one declaration two ways.

use axle_hir_core::verdict::{FpMode, Heat, InlineRequest, UpsertRole};

use axle_ast::declaration::Annotation;

use super::upsert_role;
use crate::hir_builder::annotation::{self, DeclaredBinding, Site, FLOAT, HEAT, INLINE, UPSERT};
use crate::hir_builder::ctx::LowerCtx;

/// The annotation-decided facts a `HirFunction` carries.
#[derive(Debug, Default, Clone)]
pub(in super::super) struct Declared {
    /// Floating-point mode from `@float(…)`: `Contract` (fma fusion, nothing
    /// else) when none is written. Read by codegen's fast-math flag stampers.
    pub(in super::super) fp_mode: FpMode,
    /// The part this method declared it plays in its container's
    /// lookup-then-update, from `@upsert("…")`. `hir_passes::idioms::upsert_idiom`
    /// reads the role off the function; it has no other way to know.
    pub(in super::super) upsert_role: Option<UpsertRole>,
    /// From `@heat(…)`, `Unmarked` when none is written. `hir_analyses::cold_fn`
    /// and `inline_decision` read it off the function.
    pub(in super::super) heat: Heat,
    /// From `@inline(…)`, `Unmarked` when none is written.
    pub(in super::super) inline_request: InlineRequest,
    /// How the function binds outside its module: the symbol `@link` names in
    /// place of the standard mangling, and from `@wait(parks)` whether calling
    /// a native may park its caller's task — the fact the frame-suspension
    /// analysis seeds from.
    pub(in super::super) binding: DeclaredBinding,
}

/// Resolve every annotation-decided fact for one declaration on `site`.
///
/// `@upsert` keeps a grammar of its own, so its reader decodes the arguments —
/// but only once the engine has taken it on this site: a role on a free
/// function is refused by the check pass, and must not reach the HIR anyway.
pub(in super::super) fn resolve(
    ctx: &mut LowerCtx,
    annotations: &[Annotation],
    site: Site,
) -> Declared {
    let resolved = annotation::read(annotations, site, ctx.opts.annotations());
    Declared {
        fp_mode: annotation::axis(&resolved, FLOAT).unwrap_or_default(),
        upsert_role: if resolved.has(UPSERT) {
            upsert_role::resolve_upsert_role(ctx, annotations)
        } else {
            None
        },
        heat: annotation::axis(&resolved, HEAT).unwrap_or_default(),
        inline_request: annotation::axis(&resolved, INLINE).unwrap_or_default(),
        binding: DeclaredBinding::from_resolved(&resolved),
    }
}

/// How the declaration on `site` binds, read without lowering it.
///
/// Pass 1 asks this to reserve a native binding that says what it binds to
/// before its own declaration is lowered; the answer is the one
/// [`resolve`] stamps on the function, read through the same engine.
pub(in super::super) fn resolve_binding(
    ctx: &LowerCtx,
    annotations: &[Annotation],
    site: Site,
) -> DeclaredBinding {
    let resolved = annotation::read(annotations, site, ctx.opts.annotations());
    DeclaredBinding::from_resolved(&resolved)
}
