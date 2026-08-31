//! The resolver itself — the one place the ladder becomes a verdict.
pub(crate) fn is_visible_here(ctx: &LowerCtx, sight: Sight) -> bool {
    match sight.visibility {
        Visibility::Public => true,
        Visibility::Crate => same_crate(sight.declared_in, ctx.current_module),
        Visibility::File => sight.declared_in == ctx.current_module,
        Visibility::Derived => derives(ctx, sight.declared_by),
        Visibility::Private => owns(ctx, sight.declared_by),
    }
}
