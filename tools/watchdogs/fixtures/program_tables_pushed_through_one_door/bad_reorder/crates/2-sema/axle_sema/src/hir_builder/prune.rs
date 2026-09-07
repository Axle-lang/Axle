//! A sema pass that drops functions from the table in place — every id after
//! the removed one now names a different body, and no push was involved.

pub(crate) fn run(ctx: &mut LowerCtx) {
    ctx.program.functions.retain(|f| !f.name.starts_with("__dead"));
}
