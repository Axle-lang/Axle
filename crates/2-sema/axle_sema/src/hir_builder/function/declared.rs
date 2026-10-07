//! What a declaration's annotations decided about the function they head.
//!
//! One `&[Annotation]` list answers every question here, so they are resolved
//! together and travel together — a caller that has one has all of them, and
//! threading them positionally would put two same-shaped values side by side at
//! every call site (CONV-014/015). The values come from the annotation engine
//! (`annotation::read`), which the check pass has already held to their specs.

use axle_ast::{Annotation, LINK_SYMBOL};
use axle_hir::{FpMode, Heat, InlineRequest, UpsertRole};

use super::upsert_role;
use crate::hir_builder::annotation::{self, Site, FLOAT, HEAT, INLINE, LINK, UPSERT};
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
    /// From `@inline(always)` / `@inline(never)`, `Unmarked` when none is
    /// written. `inline_decision` reads it off the function, ahead of any size
    /// rule.
    pub(in super::super) inline_request: InlineRequest,
    /// The symbol `@link(symbol = …)` binds the function to, in place of the
    /// standard mangling. Only a function carries one: on a method the table
    /// refuses `@link`, a method's symbol being its class's mangling.
    pub(in super::super) link_symbol: Option<String>,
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
    let resolved = annotation::read(annotations, site);
    Declared {
        fp_mode: annotation::axis(&resolved, FLOAT).unwrap_or_default(),
        upsert_role: if resolved.has(UPSERT) {
            upsert_role::resolve_upsert_role(ctx, annotations)
        } else {
            None
        },
        heat: annotation::axis(&resolved, HEAT).unwrap_or_default(),
        inline_request: annotation::axis(&resolved, INLINE).unwrap_or_default(),
        link_symbol: resolved.field(LINK, LINK_SYMBOL).map(str::to_string),
    }
}
