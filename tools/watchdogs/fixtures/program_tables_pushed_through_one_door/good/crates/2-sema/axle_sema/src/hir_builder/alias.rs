//! A program reached through a binding the gate does not name. This is the
//! stated limit of the receiver pattern, kept visible here: the file passes
//! the gate, and a reader who widens the pattern will see this fixture move.

pub(crate) fn run(ctx: &mut LowerCtx) {
    let p = &mut ctx.program;
    let f = HirFunction::placeholder("synth".into(), Span::dummy());
    let _fid = p.push_function(f);
}
