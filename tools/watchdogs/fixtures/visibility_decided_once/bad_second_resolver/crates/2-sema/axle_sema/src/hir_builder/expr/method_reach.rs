//! A second reading of the ladder, grown beside the first because a method
//! call site wanted its own answer. Rustfmt has split the long arms, which is
//! the shape a gate keyed on the joined expression would miss.
fn method_is_reachable(ctx: &LowerCtx, sight: Sight) -> bool {
    match sight.visibility {
        Visibility::Public => true,
        Visibility::Crate =>
            sight.declared_in.krate == ctx.current_module.krate,
        Visibility::File =>
            sight.declared_in == ctx.current_module,
        Visibility::Derived =>
            ctx.is_subclass_or_same(ctx.current_class, sight.declared_by),
        Visibility::Private => Some(ctx.current_class) == sight.declared_by,
    }
}
