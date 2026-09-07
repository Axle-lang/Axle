pub(crate) fn run(ctx: &mut LowerCtx, grafted: Vec<HirFunction>) {
    // A bulk append is the same write as a `.push`, minus the one line a
    // reader could have spotted: every element keeps whatever `id` its
    // producer left on it, so the table's slot and the function's own id
    // disagree from here on.
    ctx.program.functions.extend(grafted);
}
