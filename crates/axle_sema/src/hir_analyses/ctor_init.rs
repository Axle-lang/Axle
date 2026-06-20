//! Per-constructor "all fields initialised" analysis.
//!
//! Sets [`axle_hir::HirFunction::ctor_inits_all`] when every field of
//! the owning class/struct is written by a top-level
//! `this.<field> = value` statement in the constructor body. Codegen
//! consults the flag at heap/stack/arena/shared alloc sites to decide
//! whether to skip the pre-ctor `memset(self, 0)`. Keeping the
//! analysis here lets every consumer read a single `bool` instead of
//! re-walking the constructor body.
//!
//! Conservative: only top-level statements count, so an `if cond {
//! this.x = 1; }` does NOT mark the ctor as total. Class hierarchies
//! (`base` set) and zero-field types always stay `false` — initialising
//! a base requires recursing into the base ctor, which the simple
//! pattern doesn't model.

use axle_hir::{
    HirAssignExpr, HirExprKind, HirFunctionKind, HirLValue, HirProgram, HirStmtKind, HirTypeDef,
};

/// Run the ctor-init analysis over every constructor in `program`.
///
/// For each `HirFunctionKind::Constructor { class, .. }` function,
/// scans the top-level body statements and flips
/// `ctor_inits_all = true` iff each declared field of `class` is
/// covered by a `this.field = …` assignment.
pub(crate) fn run(program: &mut HirProgram) {
    // Snapshot the type table so we can read class layouts while
    // mutating `program.functions`.
    let type_layouts: Vec<Option<(usize, bool)>> = program
        .types
        .iter()
        .map(|(_, def)| field_count_and_has_base(def))
        .collect();

    for f in program.functions.iter_mut() {
        let HirFunctionKind::Constructor { class, .. } = f.kind else {
            f.ctor_inits_all = false;
            continue;
        };
        let layout = type_layouts.get(class.0 as usize).copied().flatten();
        let Some((field_count, has_base)) = layout else {
            f.ctor_inits_all = false;
            continue;
        };
        if field_count == 0 || has_base {
            // Conservative: no fields means nothing to init (memset
            // is trivially skippable but the flag isn't load-bearing
            // here — keep `false` so the answer is uniformly read
            // from the analysis); a base class would require the base
            // ctor to also be total, which this pass does not track.
            f.ctor_inits_all = false;
            continue;
        }
        f.ctor_inits_all = body_writes_every_field(&f.body.stmts, class, field_count);
    }
}

fn field_count_and_has_base(def: &HirTypeDef) -> Option<(usize, bool)> {
    match def {
        HirTypeDef::Class { fields, base, .. } => Some((fields.len(), base.is_some())),
        HirTypeDef::Struct { fields, .. } => Some((fields.len(), false)),
        _ => None,
    }
}

fn body_writes_every_field(
    stmts: &[axle_hir::HirStmt],
    class: axle_hir::TypeId,
    field_count: usize,
) -> bool {
    let mut written = vec![false; field_count];
    for stmt in stmts {
        // A field write lexically after an unconditional top-level
        // terminator never executes, so it must not count toward
        // "every field initialised" — tallying it would suppress the
        // pre-ctor `memset(self, 0)` and leak an uninitialised field
        // into a runtime read. DCE keeps these statements (a
        // `this.x = …` assign is not pure), so the guard lives here.
        if matches!(stmt.kind, HirStmtKind::Return(_) | HirStmtKind::Throw(_)) {
            break;
        }
        let HirStmtKind::Expression(expr) = &stmt.kind else {
            continue;
        };
        let HirExprKind::Assign(HirAssignExpr { target, .. }) = &expr.kind else {
            continue;
        };
        let HirLValue::Field {
            receiver,
            index,
            origin,
        } = target
        else {
            continue;
        };
        if *origin != class {
            continue;
        }
        if !matches!(receiver.kind, HirExprKind::This) {
            continue;
        }
        if let Some(slot) = written.get_mut(*index as usize) {
            *slot = true;
        }
    }
    written.iter().all(|w| *w)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirField, HirFunction, HirFunctionKind,
        HirLValue, HirNodeId, HirParameter, HirStmt, HirStmtKind, HirType, ParamId, TypeId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn ctor_with_body(class: TypeId, body: HirBlock) -> HirFunction {
        HirFunction {
            name: "T::__ctor".into(),
            kind: HirFunctionKind::Constructor {
                class,
                self_param: ParamId::new(0),
            },
            params: vec![HirParameter {
                ty: HirType::HeapOwned(Box::new(HirType::User(class))),
                ..HirParameter::self_param(class, sp())
            }],
            body,
            span: sp(),
            ..Default::default()
        }
    }

    fn assign_this_field(class: TypeId, index: u32, value: HirExpr) -> HirStmt {
        let target = HirLValue::Field {
            receiver: Box::new(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::HeapOwned(Box::new(HirType::User(class))),
                HirExprKind::This,
            )),
            index,
            origin: class,
        };
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target,
                    value: Box::new(value),
                }),
            )),
            sp(),
        )
    }

    fn lit(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn make_class(prog: &mut HirProgram, fields: usize) -> TypeId {
        let field_decls: Vec<HirField> = (0..fields)
            .map(|i| HirField {
                name: format!("f{}", i),
                ty: HirType::I32,
                span: sp(),
            })
            .collect();
        prog.add_type(HirTypeDef::Class {
            name: "T".into(),
            is_abstract: false,
            base: None,
            interfaces: vec![],
            fields: field_decls,
            methods: vec![],
            type_params: vec![],
            type_args: vec![],
            template_id: None,
            span: sp(),
        })
    }

    #[test]
    fn ctor_writing_every_field_flips_flag() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let body = HirBlock::new(
            vec![
                assign_this_field(class, 0, lit(1)),
                assign_this_field(class, 1, lit(2)),
            ],
            sp(),
        );
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(prog.functions[0].ctor_inits_all);
    }

    #[test]
    fn ctor_missing_a_field_stays_false() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        // Only writes field 0 — field 1 stays uninit.
        let body = HirBlock::new(vec![assign_this_field(class, 0, lit(1))], sp());
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    /// A field write after an unconditional top-level `return` never
    /// runs, so the ctor is NOT total — the post-return `this.f1 = …`
    /// must not count, or the skipped memset leaves field 1 uninit.
    #[test]
    fn ctor_field_write_after_return_stays_false() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let body = HirBlock::new(
            vec![
                assign_this_field(class, 0, lit(1)),
                HirStmt::new(HirStmtKind::Return(None), sp()),
                assign_this_field(class, 1, lit(2)),
            ],
            sp(),
        );
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    #[test]
    fn class_with_base_stays_false() {
        let mut prog = HirProgram::new();
        let base = make_class(&mut prog, 1);
        let derived = prog.add_type(HirTypeDef::Class {
            name: "D".into(),
            is_abstract: false,
            base: Some(base),
            interfaces: vec![],
            fields: vec![HirField {
                name: "x".into(),
                ty: HirType::I32,
                span: sp(),
            }],
            methods: vec![],
            type_params: vec![],
            type_args: vec![],
            template_id: None,
            span: sp(),
        });
        let body = HirBlock::new(vec![assign_this_field(derived, 0, lit(1))], sp());
        prog.push_function(ctor_with_body(derived, body));
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    #[test]
    fn non_ctor_function_stays_false() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 1);
        let mut f = ctor_with_body(class, HirBlock::new(vec![], sp()));
        f.kind = HirFunctionKind::Free;
        prog.push_function(f);
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }
}
