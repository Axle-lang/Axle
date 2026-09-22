//! Per-constructor "all fields initialised" analysis.
//!
//! Sets [`axle_hir::HirFunction::ctor_inits_all`] when every field of
//! the owning class/struct is written by a top-level
//! `self.<field> = value` statement in the constructor body. Codegen
//! consults the flag at heap/stack/arena/shared alloc sites to decide
//! whether to skip the pre-ctor `memset(self, 0)`. Keeping the
//! analysis here lets every consumer read a single `bool` instead of
//! re-walking the constructor body.
//!
//! Conservative: only the body's top-level positions count — its
//! statements plus its trailing expression ([`axle_hir::HirBlock::result`],
//! where lowering parks a constructor's final `self.x = v` because a
//! block's last expression is its value). An `if cond { self.x = 1; }`
//! does NOT mark the ctor as total. A `return` / `throw` — top-level or
//! hidden inside a branch — ends the tally: writes after an early exit do
//! not dominate the constructor's exit, so counting them would skip a
//! memset the early-exit path still needs. Class hierarchies (`base` set)
//! and zero-field types always stay `false` — initialising a base requires
//! recursing into the base ctor, which the simple pattern doesn't model.
//!
//! # What a wrong `true` costs — read this before touching the guards
//!
//! The flag reaches the destructor, not only the allocator. `zero_init` turns
//! `!ctor_inits_all` into the pre-constructor `memset(self, 0)`, and
//! `hir_builder::synth_dtor::field_cleanup` builds the teardown of an owned
//! pointer field as `DropOwnedObject { nullable: true }` — a `ptr != null`
//! guard, on the strength of exactly that memset. The guard rejects **null**;
//! it cannot tell a live pointer from a garbage one.
//!
//! So the two failure modes are not the same size. A wrong `false` costs a
//! memset. A wrong `true` skips the memset, leaves an unwritten owned field
//! holding whatever the allocator last put there, the null guard waves it
//! through, and the teardown runs `<T>::__dtor` and `libc::free` on an address
//! the program never owned. The same reading applies to a `Shared<T>` field,
//! where the unguarded value is decremented as a refcount.
//!
//! That is the whole reason this analysis over-approximates everywhere it can,
//! and the reason [`body_writes_every_field`]'s two terminator guards are the
//! single load-bearing point in the file: they are what makes "every field is
//! written" mean "on every path out of the constructor".
//!
//! A constructor that can propagate an exception (`may_throw`, stamped
//! earlier in the schedule) also stays `false`, whatever its field
//! coverage. The tally proves each field is written on the *normal*
//! straight-line path, but a `self.field = <throwing expr>` unwinds
//! *before* the store lands: on the throw path every field the unwind
//! skips is still unwritten. Skipping the pre-ctor `memset(self, 0)` then
//! leaks garbage into those slots, which the unwind path (a destructor
//! run on the partially-built object) reads as a live value — a
//! double-free on a `Shared<T>` field. Keeping the memset whenever the
//! ctor is not proven throw-free is the safe direction: a throw-free ctor
//! keeps the optimisation, a possibly-throwing one keeps the memset.

use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{
    HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirFunctionKind, HirLValue, HirProgram, HirStmt,
    HirStmtKind, HirTypeDef,
};

/// Run the ctor-init analysis over every constructor in `program`.
///
/// For each `HirFunctionKind::Constructor { class, .. }` function,
/// scans the top-level body statements plus the body's trailing
/// expression and flips `ctor_inits_all = true` iff each declared field
/// of `class` is covered by a `self.field = …` assignment.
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
        // `may_throw` (schedule index 0, before this pass at index 7) is
        // stamped when a `self.field = <throwing expr>` can unwind before
        // its store lands, leaving that field — and every field the throw
        // skips — unwritten. Field coverage proves the *normal* path only,
        // so a possibly-throwing ctor must keep its memset regardless of
        // coverage; the short-circuit also skips the body walk for it.
        f.ctor_inits_all = !f.may_throw && body_writes_every_field(&f.body, class, field_count);
    }
}

fn field_count_and_has_base(def: &HirTypeDef) -> Option<(usize, bool)> {
    match def {
        HirTypeDef::Class { fields, base, .. } | HirTypeDef::Exception { fields, base, .. } => {
            Some((fields.len(), base.is_some()))
        }
        HirTypeDef::Struct { fields, .. } => Some((fields.len(), false)),
        _ => None,
    }
}

/// `true` when every declared field of `class` is written by a top-level
/// `self.f = …` that **dominates the constructor's exit**.
///
/// Domination is the whole claim, and it rests on the two `tail_runs` guards
/// below and nothing else: once control can leave the constructor early, no
/// later write is guaranteed, and a tally that counted one would report a
/// constructor as total on a path where it is not. See the module doc for what
/// a wrong `true` does at teardown — the guards are not an optimisation
/// detail.
fn body_writes_every_field(body: &HirBlock, class: axle_hir::TypeId, field_count: usize) -> bool {
    let mut written = vec![false; field_count];
    let mut tail_runs = true;
    for stmt in &body.stmts {
        // A field write lexically after an unconditional top-level
        // terminator never executes, so it must not count toward
        // "every field initialised" — tallying it would suppress the
        // pre-ctor `memset(self, 0)` and leak an uninitialised field
        // into a runtime read. DCE keeps these statements (a
        // `self.x = …` assign is not pure), so the guard lives here.
        // The same terminator also skips the trailing expression, which
        // is evaluated only when control falls off the end of `stmts`.
        if matches!(stmt.kind, HirStmtKind::Return(_) | HirStmtKind::Throw(_)) {
            tail_runs = false;
            break;
        }
        // A control-flow statement (an `if`, a loop, a `try`) that hides a
        // nested `return` / `throw` opens an early-exit path. Every field
        // write that lexically follows it — and the trailing expression —
        // no longer dominates the ctor's exit: the early-exit path skips
        // them, so their memset must survive. Stop the tally here exactly
        // as a top-level terminator does.
        if contains_early_exit(stmt) {
            tail_runs = false;
            break;
        }
        let HirStmtKind::Expression(expr) = &stmt.kind else {
            continue;
        };
        mark_self_field_write(expr, class, &mut written);
    }
    // The block's trailing expression is a top-level position too, and
    // the one a ctor's last `self.x = v` lands in; it is evaluated last,
    // so reaching it means every preceding write already happened.
    if tail_runs {
        if let Some(result) = &body.result {
            mark_self_field_write(result, class, &mut written);
        }
    }
    written.iter().all(|w| *w)
}

/// `true` when `stmt`'s subtree contains a `return` / `throw`.
///
/// Used to detect an early exit hidden inside a control-flow statement so
/// the ctor-init tally can stop counting writes that no longer dominate the
/// constructor's exit. A `return` inside a nested lambda body is not the
/// constructor's exit, so a false positive there only keeps a memset the
/// optimisation could have skipped — the conservative direction.
fn contains_early_exit(stmt: &HirStmt) -> bool {
    let mut probe = EarlyExitProbe { found: false };
    probe.visit_stmt(stmt);
    probe.found
}

/// Flags the first `return` / `throw` statement in the walked subtree.
struct EarlyExitProbe {
    found: bool,
}

impl HirVisit for EarlyExitProbe {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if self.found {
            return;
        }
        if matches!(stmt.kind, HirStmtKind::Return(_) | HirStmtKind::Throw(_)) {
            self.found = true;
            return;
        }
        walk_hir_stmt(self, stmt);
    }
}

/// Tally `expr` into `written` when it is a direct `self.<field> = …`
/// assignment on `class`.
///
/// Only a plain [`HirExprKind::Assign`] counts: a compound
/// `self.x += v` reads the field before writing it, so it cannot be the
/// initialising write. Anything else — a call, a nested block, an
/// assignment through another receiver — leaves `written` untouched, so
/// the caller's verdict stays `false` and the memset is kept.
fn mark_self_field_write(expr: &HirExpr, class: axle_hir::TypeId, written: &mut [bool]) {
    let HirExprKind::Assign(HirAssignExpr { target, .. }) = &expr.kind else {
        return;
    };
    let HirLValue::Field {
        receiver,
        index,
        origin,
        ..
    } = target
    else {
        return;
    };
    if *origin != class {
        return;
    }
    if !matches!(receiver.kind, HirExprKind::SelfExpr) {
        return;
    }
    if let Some(slot) = written.get_mut(*index as usize) {
        *slot = true;
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArithOp, CompoundOp, HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirField,
        HirFunction, HirFunctionKind, HirIfStmt, HirLValue, HirNodeId, HirParameter, HirStmt,
        HirStmtKind, HirType, LocalId, ParamId, TypeId, Visibility,
    };

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// `if (true) { return; }` — a `return` hidden one level down, the
    /// shape a straight-line terminator scan misses.
    fn if_true_returns() -> HirStmt {
        let cond = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: cond,
                then_block: HirBlock::new(
                    vec![HirStmt::new(HirStmtKind::Return(None), sp())],
                    sp(),
                ),
                else_arm: None,
            }),
            sp(),
        )
    }

    fn ctor_with_body(class: TypeId, body: HirBlock) -> HirFunction {
        HirFunction {
            name: "T::__ctor".into(),
            kind: HirFunctionKind::Constructor {
                class,
                self_param: ParamId::new(0),
            },
            params: vec![HirParameter::self_param(class, sp())],
            body,
            span: sp(),
            ..Default::default()
        }
    }

    /// The `self.<index> = value` assignment as a bare expression — the
    /// shape lowering parks in `HirBlock::result` for a ctor's trailing
    /// field write.
    fn assign_self_field_expr(class: TypeId, index: u32, value: HirExpr) -> HirExpr {
        let target = HirLValue::Field {
            receiver: Box::new(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::HeapOwned(Box::new(HirType::User(class))),
                HirExprKind::SelfExpr,
            )),
            index,
            origin: class,
            bytes: AccessBytes::default(),
        };
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(value),
            }),
        )
    }

    fn assign_self_field(class: TypeId, index: u32, value: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(assign_self_field_expr(class, index, value)),
            sp(),
        )
    }

    fn block_with_tail(stmts: Vec<HirStmt>, tail: HirExpr) -> HirBlock {
        HirBlock {
            stmts,
            result: Some(Box::new(tail)),
            span: sp(),
        }
    }

    fn lit(v: i128) -> HirExpr {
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
                visibility: Visibility::Public,
            })
            .collect();
        prog.add_type(HirTypeDef::Class {
            name: "T".into(),
            base: None,
            traits: vec![],
            fields: field_decls,
            methods: vec![],
            type_params: vec![],
            type_args: vec![],
            template_id: None,
            span: sp(),
            facts: Default::default(),
        })
    }

    #[test]
    fn ctor_writing_every_field_flips_flag() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let body = HirBlock::new(
            vec![
                assign_self_field(class, 0, lit(1)),
                assign_self_field(class, 1, lit(2)),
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
        let body = HirBlock::new(vec![assign_self_field(class, 0, lit(1))], sp());
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    /// A field write after an unconditional top-level `return` never
    /// runs, so the ctor is NOT total — the post-return `self.f1 = …`
    /// must not count, or the skipped memset leaves field 1 uninit.
    #[test]
    fn ctor_field_write_after_return_stays_false() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let body = HirBlock::new(
            vec![
                assign_self_field(class, 0, lit(1)),
                HirStmt::new(HirStmtKind::Return(None), sp()),
                assign_self_field(class, 1, lit(2)),
            ],
            sp(),
        );
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    /// A ctor that writes every field but can throw mid-body
    /// (`may_throw`, stamped earlier in the schedule) must NOT be stamped
    /// total: a throw before a `self.field = <throwing expr>` store lands
    /// leaves fields unwritten, and skipping the memset then leaks garbage
    /// the unwind path reads. Coverage alone is not enough — the memset
    /// must survive. Fails without the `!f.may_throw` guard in `run`.
    #[test]
    fn test_ctor_init_may_throw_ctor_stays_false() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let body = HirBlock::new(
            vec![
                assign_self_field(class, 0, lit(1)),
                assign_self_field(class, 1, lit(2)),
            ],
            sp(),
        );
        let mut f = ctor_with_body(class, body);
        f.may_throw = true;
        prog.push_function(f);
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    /// The paired positive control: the same total ctor with `may_throw`
    /// clear keeps the optimisation, so the guard above narrows exactly to
    /// the throwing case and never suppresses a throw-free skip.
    #[test]
    fn test_ctor_init_throw_free_total_ctor_keeps_skip() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let body = HirBlock::new(
            vec![
                assign_self_field(class, 0, lit(1)),
                assign_self_field(class, 1, lit(2)),
            ],
            sp(),
        );
        let mut f = ctor_with_body(class, body);
        f.may_throw = false;
        prog.push_function(f);
        run(&mut prog);
        assert!(prog.functions[0].ctor_inits_all);
    }

    /// A ctor's last `self.f = v` carries no trailing `;` in the
    /// source, so lowering parks it in `body.result`, not `stmts` — the
    /// overwhelmingly common shape. Scanning only `stmts` leaves the
    /// last field unaccounted and keeps a needless pre-ctor memset on
    /// nearly every class in the language.
    #[test]
    fn ctor_writing_last_field_in_tail_expr_flips_flag() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let body = block_with_tail(
            vec![assign_self_field(class, 0, lit(1))],
            assign_self_field_expr(class, 1, lit(2)),
        );
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(prog.functions[0].ctor_inits_all);
    }

    /// The tail expression alone must still leave an unwritten field
    /// uncovered — a tail write is evidence for one field, not a blanket
    /// "the ctor is total".
    #[test]
    fn ctor_tail_expr_missing_a_field_stays_false() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let body = block_with_tail(vec![], assign_self_field_expr(class, 0, lit(1)));
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    /// A tail expression that is not a `self.field = …` assignment (here
    /// a bare literal) covers nothing, so the missing field keeps the
    /// verdict `false` and the memset alive.
    #[test]
    fn ctor_non_assign_tail_expr_stays_false() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let body = block_with_tail(vec![assign_self_field(class, 0, lit(1))], lit(7));
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    /// The trailing expression is evaluated only when control falls off
    /// the end of `stmts`. An unconditional top-level `return` skips it,
    /// so its write must not count — tallying it would suppress the
    /// memset and leave field 1 uninitialised at runtime.
    #[test]
    fn ctor_tail_expr_after_return_stays_false() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let body = block_with_tail(
            vec![
                assign_self_field(class, 0, lit(1)),
                HirStmt::new(HirStmtKind::Return(None), sp()),
            ],
            assign_self_field_expr(class, 1, lit(2)),
        );
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    /// A `return` hidden inside an `if` opens an early-exit path: the
    /// later top-level `self.f1 = …` does not run on that path, so it must
    /// not count. A scan that only recognises a *top-level* terminator
    /// misses the nested one, stamps the ctor total, and skips the memset
    /// that field 1 still needs — an uninitialised read at runtime.
    #[test]
    fn ctor_field_write_after_nested_return_stays_false() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let body = HirBlock::new(
            vec![
                assign_self_field(class, 0, lit(1)),
                if_true_returns(),
                assign_self_field(class, 1, lit(2)),
            ],
            sp(),
        );
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    /// The same early exit, but the surviving write lands in the tail
    /// expression (`body.result`) — the position a ctor's final
    /// `self.f = v` parks in. Counting the tail past a nested `return`
    /// is the exact shape that reads uninitialised on the early path.
    #[test]
    fn ctor_tail_expr_after_nested_return_stays_false() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let body = block_with_tail(
            vec![assign_self_field(class, 0, lit(1)), if_true_returns()],
            assign_self_field_expr(class, 1, lit(2)),
        );
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    /// The optimisation must survive an `if` that hides no early exit: a
    /// constructor whose branches write no field (a pure side-effect guard)
    /// still counts its top-level writes and stays total.
    #[test]
    fn ctor_if_without_return_still_counts_top_level_writes() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let empty_if = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                ),
                then_block: HirBlock::empty(sp()),
                else_arm: None,
            }),
            sp(),
        );
        let body = HirBlock::new(
            vec![
                assign_self_field(class, 0, lit(1)),
                empty_if,
                assign_self_field(class, 1, lit(2)),
            ],
            sp(),
        );
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(prog.functions[0].ctor_inits_all);
    }

    #[test]
    fn class_with_base_stays_false() {
        let mut prog = HirProgram::new();
        let base = make_class(&mut prog, 1);
        let derived = prog.add_type(HirTypeDef::Class {
            name: "D".into(),
            base: Some(base),
            traits: vec![],
            fields: vec![HirField {
                name: "x".into(),
                ty: HirType::I32,
                span: sp(),
                visibility: Visibility::Public,
            }],
            methods: vec![],
            type_params: vec![],
            type_args: vec![],
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });
        let body = HirBlock::new(vec![assign_self_field(derived, 0, lit(1))], sp());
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

    /// A `self.<index> op= value` compound write as a bare expression.
    fn compound_self_field_expr(class: TypeId, index: u32, value: HirExpr) -> HirExpr {
        let target = HirLValue::Field {
            receiver: Box::new(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::HeapOwned(Box::new(HirType::User(class))),
                HirExprKind::SelfExpr,
            )),
            index,
            origin: class,
            bytes: AccessBytes::default(),
        };
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Compound(axle_hir::HirCompoundExpr {
                op: CompoundOp::Arith(ArithOp::Add),
                target,
                value: Box::new(value),
            }),
        )
    }

    /// `self.f<index> = value` written through a **local** receiver instead of
    /// `self` — the same field slot, a different object.
    fn assign_local_field_expr(class: TypeId, index: u32, value: HirExpr) -> HirExpr {
        let target = HirLValue::Field {
            receiver: Box::new(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::HeapOwned(Box::new(HirType::User(class))),
                HirExprKind::Local(LocalId::new(0)),
            )),
            index,
            origin: class,
            bytes: AccessBytes::default(),
        };
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(value),
            }),
        )
    }

    /// Run the pass over a 2-field class whose ctor body is built by `stmts`
    /// from the registered class id, and report the verdict.
    fn verdict_for_two_field_ctor(stmts: impl Fn(TypeId) -> Vec<HirStmt>) -> bool {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        prog.push_function(ctor_with_body(class, HirBlock::new(stmts(class), sp())));
        run(&mut prog);
        prog.functions[0].ctor_inits_all
    }

    /// `self.x += v` reads the field before writing it, so it cannot be the
    /// *initialising* write — the memset it would suppress is the very thing
    /// that gave the read a defined value. Field 0 covered only by a compound
    /// leaves the ctor non-total.
    #[test]
    fn test_ctor_init_compound_field_write_stays_false() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let body = HirBlock::new(
            vec![
                HirStmt::new(
                    HirStmtKind::Expression(compound_self_field_expr(class, 0, lit(1))),
                    sp(),
                ),
                assign_self_field(class, 1, lit(2)),
            ],
            sp(),
        );
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(
            !prog.functions[0].ctor_inits_all,
            "a compound write is not an initialising write"
        );
    }

    /// A top-level `throw` is an unconditional terminator exactly like
    /// `return`: the field write after it never runs. The pass names both,
    /// so both directions need pinning — a guard that checked only `Return`
    /// would tally the dead write and skip the memset.
    #[test]
    fn test_ctor_init_field_write_after_throw_stays_false() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let throw = HirStmt::new(
            HirStmtKind::Throw(axle_hir::HirThrowStmt {
                value: lit(0),
                thrown_class: None,
                value_owned: false,
            }),
            sp(),
        );
        let body = HirBlock::new(
            vec![
                assign_self_field(class, 0, lit(1)),
                throw,
                assign_self_field(class, 1, lit(2)),
            ],
            sp(),
        );
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    /// The trailing expression is skipped by a `throw` for the same reason a
    /// `return` skips it: control never falls off the end of `stmts`.
    #[test]
    fn test_ctor_init_tail_expr_after_throw_stays_false() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let throw = HirStmt::new(
            HirStmtKind::Throw(axle_hir::HirThrowStmt {
                value: lit(0),
                thrown_class: None,
                value_owned: false,
            }),
            sp(),
        );
        let body = block_with_tail(
            vec![assign_self_field(class, 0, lit(1)), throw],
            assign_self_field_expr(class, 1, lit(2)),
        );
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    /// A write to the same field index but with a **foreign** `origin` names a
    /// base/other class's slot, not this class's. Ignoring `origin` would
    /// credit field 1 of the wrong layout and skip a needed memset.
    #[test]
    fn test_ctor_init_foreign_origin_field_write_stays_false() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let other = make_class(&mut prog, 2);
        let foreign = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(HirExpr::new(
                        HirNodeId::new(0),
                        sp(),
                        HirType::HeapOwned(Box::new(HirType::User(class))),
                        HirExprKind::SelfExpr,
                    )),
                    index: 1,
                    origin: other,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(lit(2)),
            }),
        );
        let body = HirBlock::new(
            vec![
                assign_self_field(class, 0, lit(1)),
                HirStmt::new(HirStmtKind::Expression(foreign), sp()),
            ],
            sp(),
        );
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    /// `other.f1 = v` initialises a *different object's* field. Only a write
    /// through `self` proves this allocation's slot is live, so the receiver
    /// check must hold — dropping it would skip the memset on `self` because
    /// some other object was fully written.
    #[test]
    fn test_ctor_init_write_through_non_self_receiver_stays_false() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let body = HirBlock::new(
            vec![
                assign_self_field(class, 0, lit(1)),
                HirStmt::new(
                    HirStmtKind::Expression(assign_local_field_expr(class, 1, lit(2))),
                    sp(),
                ),
            ],
            sp(),
        );
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    /// Writing one field twice is not writing two fields. Guards against a
    /// counter-based tally ("as many writes as fields ⇒ total") replacing the
    /// per-slot set.
    #[test]
    fn test_ctor_init_duplicate_write_to_one_field_stays_false() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let body = HirBlock::new(
            vec![
                assign_self_field(class, 0, lit(1)),
                assign_self_field(class, 0, lit(2)),
            ],
            sp(),
        );
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    /// An out-of-range field index (a shape only a malformed/rewritten HIR
    /// produces) must be dropped rather than panic or be credited — the
    /// `written.get_mut` bounds guard. Field 1 stays uncovered, so the memset
    /// survives.
    #[test]
    fn test_ctor_init_out_of_range_field_index_is_ignored() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let body = HirBlock::new(
            vec![
                assign_self_field(class, 0, lit(1)),
                assign_self_field(class, 5, lit(2)),
            ],
            sp(),
        );
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    /// The conservative rule the module doc states: only top-level positions
    /// count. `if (c) { self.f1 = 1; }` does not always run, so the ctor is
    /// not total — the field's initialisation depends on a runtime condition
    /// the pass does not evaluate.
    #[test]
    fn test_ctor_init_field_write_inside_if_stays_false() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let if_stmt = HirStmt::new(
            HirStmtKind::If(axle_hir::HirIfStmt {
                condition: HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                ),
                then_block: HirBlock::new(vec![assign_self_field(class, 1, lit(2))], sp()),
                else_arm: None,
            }),
            sp(),
        );
        let body = HirBlock::new(vec![assign_self_field(class, 0, lit(1)), if_stmt], sp());
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    /// A `Struct` layout has no base by construction, so a ctor writing every
    /// field is total — the `field_count_and_has_base` `Struct` arm in the
    /// positive direction (the `Class` arm has its own coverage).
    #[test]
    fn test_ctor_init_struct_writing_every_field_flips_flag() {
        let mut prog = HirProgram::new();
        let class = prog.add_type(HirTypeDef::Struct {
            name: "S".into(),
            fields: vec![
                HirField {
                    name: "a".into(),
                    ty: HirType::I32,
                    span: sp(),
                    visibility: Visibility::Public,
                },
                HirField {
                    name: "b".into(),
                    ty: HirType::I32,
                    span: sp(),
                    visibility: Visibility::Public,
                },
            ],
            implements: vec![],
            methods: vec![],
            span: sp(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
        });
        let body = block_with_tail(
            vec![assign_self_field(class, 0, lit(1))],
            assign_self_field_expr(class, 1, lit(2)),
        );
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(prog.functions[0].ctor_inits_all);
    }

    /// A zero-field class stays `false` by the documented rule: the answer is
    /// read uniformly from the analysis rather than from a vacuous "all of
    /// nothing is written".
    #[test]
    fn test_ctor_init_zero_field_class_stays_false() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 0);
        prog.push_function(ctor_with_body(class, HirBlock::new(vec![], sp())));
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    /// A ctor whose `class` names no registered type resolves to no layout —
    /// the `type_layouts.get(..).flatten()` miss. The verdict must be the
    /// conservative `false`, not a panic or a vacuous `true`.
    #[test]
    fn test_ctor_init_unregistered_class_stays_false() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 1);
        let mut f = ctor_with_body(class, HirBlock::new(vec![], sp()));
        f.kind = HirFunctionKind::Constructor {
            class: TypeId::new(99),
            self_param: ParamId::new(0),
        };
        prog.push_function(f);
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    /// The pass is a recompute, not an accumulate: a `true` left over from an
    /// earlier HIR shape must be cleared when the current body no longer
    /// justifies it. Otherwise a rewrite that drops a field write keeps the
    /// memset suppressed and leaks an uninitialised field.
    #[test]
    fn test_ctor_init_rerun_clears_a_stale_true() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let body = HirBlock::new(vec![assign_self_field(class, 0, lit(1))], sp());
        prog.push_function(ctor_with_body(class, body));
        prog.functions[0].ctor_inits_all = true;
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    /// The tail-expression rule and the statement rule are one rule, not two:
    /// a ctor whose ONLY body position is the trailing `self.f0 = v` of a
    /// one-field class is total. This is the minimal shape the real lowerer
    /// produces for `constructor(a) { self.a = a }`.
    #[test]
    fn test_ctor_init_single_field_written_only_in_tail_flips_flag() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 1);
        let body = block_with_tail(vec![], assign_self_field_expr(class, 0, lit(1)));
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(prog.functions[0].ctor_inits_all);
    }

    /// Sibling discrimination across functions: one total ctor and one partial
    /// ctor in the same program must get different verdicts. A pass that wrote
    /// a single program-wide answer would pass every one-function test above.
    #[test]
    fn test_ctor_init_partial_ctor_does_not_taint_a_total_sibling() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let total = block_with_tail(
            vec![assign_self_field(class, 0, lit(1))],
            assign_self_field_expr(class, 1, lit(2)),
        );
        let partial = HirBlock::new(vec![assign_self_field(class, 0, lit(1))], sp());
        prog.push_function(ctor_with_body(class, total));
        prog.push_function(ctor_with_body(class, partial));
        run(&mut prog);
        assert!(prog.functions[0].ctor_inits_all);
        assert!(!prog.functions[1].ctor_inits_all);
    }

    /// The positive control the negative cases above are measured against: a
    /// 2-field ctor writing both fields through plain statements IS total.
    #[test]
    fn test_ctor_init_two_statement_writes_flip_flag() {
        assert!(verdict_for_two_field_ctor(|c| vec![
            assign_self_field(c, 0, lit(1)),
            assign_self_field(c, 1, lit(2)),
        ]));
    }

    /// The reverse-order twin: field order in the body is irrelevant, only
    /// coverage matters.
    #[test]
    fn test_ctor_init_writes_in_reverse_field_order_flip_flag() {
        assert!(verdict_for_two_field_ctor(|c| vec![
            assign_self_field(c, 1, lit(2)),
            assign_self_field(c, 0, lit(1)),
        ]));
    }
}
