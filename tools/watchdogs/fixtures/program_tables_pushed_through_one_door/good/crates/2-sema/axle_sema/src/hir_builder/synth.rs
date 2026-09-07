//! A sema pass that grows the tables through the door, and a test module
//! that assembles a program by hand — a fixture, not the pipeline.

pub(crate) fn run(ctx: &mut LowerCtx) {
    let f = HirFunction::placeholder("synth".into(), Span::dummy());
    let _fid = ctx.program.push_function(f);
    let _tid = ctx.program.push_type(HirTypeDef::Alias {
        name: "Synth".into(),
        target: HirType::I32,
        span: Span::dummy(),
    });
    // A comment naming program.functions.push(f) is prose, not a write.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_by_hand() {
        let mut program = HirProgram::new();
        program.functions.push(HirFunction::default());
        program
            .types
            .push((TypeId::new(0), HirTypeDef::Alias { name: "A".into(), target: HirType::I32, span: Span::dummy() }));
        assert_eq!(program.functions.len(), 1);
    }
}
