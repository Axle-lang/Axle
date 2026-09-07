//! The same direct push, after rustfmt has broken the receiver chain across
//! three lines — the shape a real one arrives in.

pub(crate) fn run(ctx: &mut LowerCtx) {
    let def = HirTypeDef::Alias {
        name: "Synth".into(),
        target: HirType::I32,
        span: Span::dummy(),
    };
    ctx.program
        .types
        .push((TypeId::new(ctx.program.types.len() as u32), def));
}
