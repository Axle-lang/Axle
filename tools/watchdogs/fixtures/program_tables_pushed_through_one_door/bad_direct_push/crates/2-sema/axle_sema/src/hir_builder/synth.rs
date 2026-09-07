//! A sema pass that grows the function table by hand — the write the gate
//! refuses: the id is computed here, not at the door.

pub(crate) fn run(ctx: &mut LowerCtx) {
    let id = FunctionId::new(ctx.program.functions.len() as u32);
    let f = HirFunction::placeholder("synth".into(), Span::dummy());
    ctx.program.functions.push(f);
    let _ = id;
}
