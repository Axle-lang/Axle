//! Per-constructor "all fields initialised" analysis.
//!
//! Sets [`axle_hir::program::HirFunction::ctor_inits_all`] when every field of the owning
//! class/struct is written by a top-level `self.<field> = value` in the ctor body.
//! Codegen reads it at alloc sites to decide whether to skip the pre-ctor
//! `memset(self, 0)`; the analysis lives here so every consumer reads one `bool`.
//!
//! Conservative: only top-level positions count — the body's statements plus its
//! trailing expression ([`axle_hir::stmt::HirBlock::result`], where lowering parks a
//! ctor's final `self.x = v`). An `if cond { self.x = 1; }` does not make the ctor
//! total, and a `return` / `throw` anywhere ends the tally: a write after an early
//! exit does not dominate the exit, so counting it would skip a needed memset.
//! A derived class's constructor counts the base's fields as written when its
//! `super(..)` call reaches a total base constructor ([`super::ctor_base`]);
//! zero-field types stay `false`.
//!
//! # What a wrong `true` costs — read this before touching the guards
//!
//! The flag reaches the destructor, not only the allocator: `zero_init` turns
//! `!ctor_inits_all` into the pre-ctor `memset(self, 0)`, and
//! `hir_passes::synth_destructors::field_cleanup` builds an owned pointer field's
//! teardown as `DropOwnedObject { nullable: true }` on the strength of exactly
//! that memset. The guard rejects **null**; it cannot tell a live pointer from a
//! garbage one.
//!
//! A wrong `false` costs a memset. A wrong `true` skips it, leaves an unwritten
//! owned field holding allocator garbage, the null guard waves it through, and the
//! teardown runs `<T>::__dtor` and `libc::free` on an address the program never
//! owned — likewise a `Shared<T>` decremented as a refcount. That is why this
//! analysis over-approximates, and why [`body_writes_every_field`]'s two
//! terminator guards are the file's single load-bearing point.
//!
//! A ctor that can propagate an exception (`may_throw`, stamped earlier) also
//! stays `false`: a `self.field = <throwing expr>` unwinds *before* the store
//! lands, so every field the unwind skips is unwritten and the unwind's destructor
//! reads garbage as a live value — a double-free on a `Shared<T>`. Keeping the
//! memset unless the ctor is proven throw-free is the safe direction.

use std::collections::HashSet;

use axle_hir_core::ids::{FunctionId, ParamId, TypeId};
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirSuperCall};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use super::ctor_base::{self, ClassShape};
use super::ctor_reads::WrittenFields;

/// Run the ctor-init analysis over every constructor in `program`.
///
/// A constructor is total when it writes every field of its class at the top
/// level, or, for a derived class, writes the rest after a `super(..)` call to a
/// base constructor that is itself total. A base is settled before its derived
/// classes, so the sweep repeats until no constructor changes: the flag only ever
/// goes from `false` to `true`.
pub(crate) fn run(program: &mut HirProgram) {
    let shapes: Vec<Option<ClassShape>> = program
        .types
        .iter()
        .map(|(_, def)| ClassShape::of(def))
        .collect();

    let mut total: HashSet<FunctionId> = HashSet::new();
    loop {
        let newly_total: Vec<FunctionId> = program
            .functions
            .iter()
            .filter(|f| !total.contains(&f.id))
            .filter(|f| constructor_is_total(f, program, &shapes, &total))
            .map(|f| f.id)
            .collect();
        if newly_total.is_empty() {
            break;
        }
        total.extend(newly_total);
    }

    for f in program.functions.iter_mut() {
        f.set_ctor_inits_all(total.contains(&f.id));
    }
}

/// `true` when `f` is a constructor proven to write every field of its class.
fn constructor_is_total(
    f: &HirFunction,
    program: &HirProgram,
    shapes: &[Option<ClassShape>],
    total: &HashSet<FunctionId>,
) -> bool {
    let HirFunctionKind::Constructor {
        class, self_param, ..
    } = f.kind
    else {
        return false;
    };
    let Some(shape) = shapes.get(class.0 as usize).and_then(Option::as_ref) else {
        return false;
    };
    // A zero-field class has nothing to initialise, and the answer is read
    // uniformly from this analysis, so it stays `false`.
    if shape.field_names.is_empty() {
        return false;
    }
    // The mask is non-empty when a `self.field = <throwing expr>` can unwind
    // before its store lands, leaving that field (and every field the throw
    // skips) unwritten. Coverage proves the normal path only, so a throwing ctor
    // keeps its memset.
    if f.may_throw() {
        return false;
    }
    // A derived class owes its base's fields to the base constructor: without a
    // `super(..)` call into a total one, those fields are written by nobody.
    let inherited =
        |call: &HirSuperCall| ctor_base::fields_written_by(call, shape, program, shapes, total);
    let calls_a_total_base = f
        .body
        .stmts
        .iter()
        .any(|stmt| matches!(&stmt.kind, HirStmtKind::SuperCall(call) if inherited(call) > 0));
    let writes_every_field = body_writes_every_field(
        &f.body,
        class,
        self_param,
        shape.field_names.len(),
        &inherited,
    );
    writes_every_field && (shape.base.is_none() || calls_a_total_base)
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
fn body_writes_every_field(
    body: &HirBlock,
    class: TypeId,
    self_param: ParamId,
    field_count: usize,
    inherited: &dyn Fn(&HirSuperCall) -> usize,
) -> bool {
    let mut written = vec![false; field_count];
    let mut tail_runs = true;
    for stmt in &body.stmts {
        // A field write after an unconditional top-level terminator never
        // executes, so it must not count toward "every field initialised" —
        // tallying it would suppress the pre-ctor `memset(self, 0)` and leak an
        // uninitialised field. DCE keeps these statements, so the guard lives here.
        if matches!(stmt.kind, HirStmtKind::Return(_) | HirStmtKind::Throw(_)) {
            tail_runs = false;
            break;
        }
        // A control-flow statement (an `if`, a loop, a `try`) hiding a nested
        // `return` / `throw` opens an early-exit path, so every field write that
        // lexically follows — and the trailing expression — no longer dominates the
        // ctor's exit and must keep its memset. Stop the tally as for a terminator.
        if contains_early_exit(stmt) {
            tail_runs = false;
            break;
        }
        // A write whose value reads a field not yet written, or a call that may
        // reach an override, depends on the zero-fill the verdict would drop.
        if reads_unwritten_state(&written, self_param, |fields| {
            fields.stmt_reads_unwritten_state(stmt)
        }) {
            return false;
        }
        if let HirStmtKind::SuperCall(call) = &stmt.kind {
            let covered = inherited(call).min(written.len());
            written[..covered].fill(true);
            continue;
        }
        let HirStmtKind::Expression(expr) = &stmt.kind else {
            continue;
        };
        mark_self_field_write(expr, class, &mut written);
    }
    // The block's trailing expression is a top-level position too, and
    // the one a ctor's last `self.x = v` lands in; it is evaluated last,
    // so reaching it means every preceding write already happened.
    let tail = body.result.as_deref().filter(|_| tail_runs);
    if let Some(result) = tail {
        if reads_unwritten_state(&written, self_param, |fields| {
            fields.expr_reads_unwritten_state(result)
        }) {
            return false;
        }
        if !contains_early_exit_expr(result) {
            mark_self_field_write(result, class, &mut written);
        }
    }
    all_written(&written)
}

/// `true` when every field has been written.
fn all_written(written: &[bool]) -> bool {
    written.iter().all(|w| *w)
}

/// Ask `probe` whether a statement reads state `written` does not cover yet.
/// Once every field is written nothing is left to read uninitialised.
fn reads_unwritten_state(
    written: &[bool],
    self_param: ParamId,
    probe: impl FnOnce(&WrittenFields<'_>) -> bool,
) -> bool {
    match all_written(written) {
        true => false,
        false => probe(&WrittenFields {
            written,
            self_param,
        }),
    }
}

/// `true` when `stmt`'s subtree contains a `return` / `throw`.
///
/// Used to detect an early exit hidden inside a control-flow statement so
/// the ctor-init tally can stop counting writes that no longer dominate the
/// constructor's exit. A lambda body is a leaf of the walk, so a `return` in one
/// is not seen: it is not this constructor's exit.
fn contains_early_exit(stmt: &HirStmt) -> bool {
    let mut probe = EarlyExitProbe { found: false };
    probe.visit_stmt(stmt);
    probe.found
}

/// The same question for an expression, for a trailing `self.f = { … }` whose
/// value block can leave the constructor before the store lands.
fn contains_early_exit_expr(expr: &HirExpr) -> bool {
    let mut probe = EarlyExitProbe { found: false };
    probe.visit_expr(expr);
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
fn mark_self_field_write(expr: &HirExpr, class: TypeId, written: &mut [bool]) {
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
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId, TypeId};
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::ops::{ArithOp, CompoundOp};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{AccessBytes, ErrorMask, HirFunctionKind};

    use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirFieldExpr, HirLValue};
    use axle_hir::program::{HirField, HirFunction, HirParameter, HirTypeDef};
    use axle_hir::stmt::{HirBlock, HirIfStmt, HirStmt, HirStmtKind};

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
    /// must survive. Fails without the `!f.may_throw()` guard in `run`.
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
        f.set_escapes(ErrorMask::unnamed());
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
        let f = ctor_with_body(class, body);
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

    /// A derived class laying out the base's `base_fields` first, then
    /// `own_fields` of its own.
    fn make_derived(
        prog: &mut HirProgram,
        base: TypeId,
        base_fields: usize,
        own_fields: usize,
    ) -> TypeId {
        let field_decls: Vec<HirField> = (0..base_fields + own_fields)
            .map(|i| HirField {
                name: format!("f{}", i),
                ty: HirType::I32,
                span: sp(),
                visibility: Visibility::Public,
            })
            .collect();
        prog.add_type(HirTypeDef::Class {
            name: "D".into(),
            base: Some(base),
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

    fn super_call(base_ctor: FunctionId) -> HirStmt {
        HirStmt::new(
            HirStmtKind::SuperCall(HirSuperCall {
                args: vec![],
                base_ctor: Some(base_ctor),
            }),
            sp(),
        )
    }

    /// `super(..)` into a base constructor that writes the base's only field,
    /// then the derived constructor writes its own: nothing is left for the
    /// zero-fill, so both flags flip.
    #[test]
    fn test_ctor_init_derived_after_a_total_base_constructor_flips_flag() {
        let mut prog = HirProgram::new();
        let base = make_class(&mut prog, 1);
        let derived = make_derived(&mut prog, base, 1, 1);
        let base_ctor = prog.push_function(ctor_with_body(
            base,
            HirBlock::new(vec![assign_self_field(base, 0, lit(1))], sp()),
        ));
        prog.push_function(ctor_with_body(
            derived,
            HirBlock::new(
                vec![super_call(base_ctor), assign_self_field(derived, 1, lit(2))],
                sp(),
            ),
        ));
        run(&mut prog);
        assert!(prog.functions[0].ctor_inits_all);
        assert!(prog.functions[1].ctor_inits_all);
    }

    /// The control: the base constructor leaves its field unwritten, so the
    /// `super(..)` call covers nothing and the derived constructor keeps its
    /// memset.
    #[test]
    fn test_ctor_init_derived_after_a_partial_base_constructor_stays_false() {
        let mut prog = HirProgram::new();
        let base = make_class(&mut prog, 1);
        let derived = make_derived(&mut prog, base, 1, 1);
        let base_ctor = prog.push_function(ctor_with_body(base, HirBlock::new(vec![], sp())));
        prog.push_function(ctor_with_body(
            derived,
            HirBlock::new(
                vec![super_call(base_ctor), assign_self_field(derived, 1, lit(2))],
                sp(),
            ),
        ));
        run(&mut prog);
        assert!(!prog.functions[1].ctor_inits_all);
    }

    /// The control for the dispatch hazard: a base constructor that hands `self`
    /// to anything but a field access may reach an override that reads derived
    /// fields, so its fields are not credited to the derived constructor.
    #[test]
    fn test_ctor_init_base_constructor_that_uses_self_beyond_fields_is_not_credited() {
        let mut prog = HirProgram::new();
        let base = make_class(&mut prog, 1);
        let derived = make_derived(&mut prog, base, 1, 1);
        let self_use = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::SelfExpr,
            )),
            sp(),
        );
        let base_ctor = prog.push_function(ctor_with_body(
            base,
            HirBlock::new(vec![assign_self_field(base, 0, lit(1)), self_use], sp()),
        ));
        prog.push_function(ctor_with_body(
            derived,
            HirBlock::new(
                vec![super_call(base_ctor), assign_self_field(derived, 1, lit(2))],
                sp(),
            ),
        ));
        run(&mut prog);
        assert!(prog.functions[0].ctor_inits_all);
        assert!(!prog.functions[1].ctor_inits_all);
    }

    /// `self.<index>` read as a value.
    fn read_self_field(class: TypeId, index: u32) -> HirExpr {
        let receiver = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::HeapOwned(Box::new(HirType::User(class))),
            HirExprKind::SelfExpr,
        );
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Field(HirFieldExpr::new(Box::new(receiver), index, class)),
        )
    }

    /// `self.f0 = self.f0` leans on the zero-fill for the value it reads, so
    /// dropping the fill would read allocator garbage.
    #[test]
    fn test_ctor_init_write_reading_its_own_unwritten_field_stays_false() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 1);
        let value = read_self_field(class, 0);
        let body = HirBlock::new(vec![assign_self_field(class, 0, value)], sp());
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(!prog.functions[0].ctor_inits_all);
    }

    /// The control: reading a field a statement above already wrote needs no fill.
    #[test]
    fn test_ctor_init_write_reading_an_earlier_written_field_flips_flag() {
        let mut prog = HirProgram::new();
        let class = make_class(&mut prog, 2);
        let body = HirBlock::new(
            vec![
                assign_self_field(class, 0, lit(1)),
                assign_self_field(class, 1, read_self_field(class, 0)),
            ],
            sp(),
        );
        prog.push_function(ctor_with_body(class, body));
        run(&mut prog);
        assert!(prog.functions[0].ctor_inits_all);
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
            HirExprKind::Compound(axle_hir::expr::HirCompoundExpr {
                exactness: Default::default(),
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
            HirStmtKind::Throw(axle_hir::stmt::HirThrowStmt {
                value: lit(0),
                thrown_class: None,
                value_owned: false,
                withheld: Vec::new(),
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
            HirStmtKind::Throw(axle_hir::stmt::HirThrowStmt {
                value: lit(0),
                thrown_class: None,
                value_owned: false,
                withheld: Vec::new(),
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
            HirStmtKind::If(axle_hir::stmt::HirIfStmt {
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
    /// field is total — the `Struct` shape in the positive direction
    /// (the `Class` shape has its own coverage).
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
