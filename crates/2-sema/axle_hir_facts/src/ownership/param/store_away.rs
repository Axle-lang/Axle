//! Which parameters a callee **stores somewhere that outlives the call**.
//!
//! Answering `OwnershipFacts::retains_arg` from the declared convention alone
//! is wrong: `own` retains, `borrowed` does not — which is true of the *right to
//! release* and false of what happens to the value. A callee writing a borrowed
//! parameter into a field keeps it, says nothing, and the caller's teardown
//! releases a buffer the object still points at:
//!
//! ```axle
//! class Box { pub(file) data : i64[]; constructor(data : i64[]) { self.data = data; } }
//! fn keep(bx : Box, xs : i64[]) { bx.data = xs; }   // `xs` outlives the call
//! ```
//!
//! # Which way it runs conservative
//!
//! `true` costs a leak at worst. `false` makes the caller release a block the
//! callee still holds — a double free, landing in the caller on a line that did
//! nothing wrong. The two are not symmetric, so **anything unrecognised widens
//! the set**: the store target is matched by what it is *not* (a plain local)
//! rather than by an enumeration of the escaping shapes, both halves of a store
//! are followed (a value reaches a field through a binding or a cast as often
//! as bare), and a callee this pass cannot **name** — a vtable slot, a function
//! value, a cross-module import — marks its arguments retained where they
//! stand. Only a compiler intrinsic is dropped, because it enters no Axle body.
//!
//! # Two stages
//!
//! Each body settles what it can alone and records the argument positions it
//! forwards a parameter into; those forwardings are edges over
//! `(function, parameter)` pairs, flattened to node numbers by `ParamIndex` so
//! the kernel driver never learns what a node stands for (R-09), and the fact
//! is saturated along them by `dataflow::propagate_joined`. The edge runs from
//! the callee's parameter to the caller's, because inheritance flows that way.
//!
//! The label that saturation carries is a [`Keep`], not a bit. What a store
//! does to the caller's binding depends on what it stores — an owned buffer is
//! taken, a `Shared<T>` is only co-owned — and a consumer that consumes on the
//! boolean rejects every `Shared`-storing constructor there is (see
//! [`super::keep`]).

use std::collections::{BTreeSet, HashMap};

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    FunctionId, HirExpr, HirExprKind, HirLValue, HirProgram, HirStmt, HirStmtKind, LocalId, ParamId,
};

use axle_sema_kernel::dataflow::propagate_joined;

use crate::call::edge::CallEdge;
use crate::call::param_index::{param_flow_graph, ParamIndex};
use crate::call::resolve::{
    resolve_alloc, resolve_target, CtorIndex, FunctionIndex, ALLOC_SELF_OFFSET,
};
use crate::place::alias;

use super::keep::Keep;

mod launch;

/// `FunctionId.0` → parameter index → the rung of what the callee does with
/// that parameter once it outlives the call.
pub(crate) type StoreAwayTable = Vec<Vec<Keep>>;

/// Derive the table for the whole program.
///
/// Two stages. Each body is scanned alone for what it settles by itself — a
/// parameter it parks in a place that outlives the call — and, at the same
/// time, for the argument positions it forwards a parameter into. The second
/// stage saturates the first over those forwarding edges, so a parameter
/// handed to a callee that retains it is retained here too.
pub(crate) fn build(program: &HirProgram) -> StoreAwayTable {
    let ctors = CtorIndex::build(program);
    let functions = FunctionIndex::new(program);
    let index = ParamIndex::new(program);
    let Ok(mut edges) = param_flow_graph(&index) else {
        // The graph could not hold one node per parameter, so no edge is
        // trustworthy. Every parameter reads `Retained`: the caller keeps every
        // value alive, which leaks rather than double-frees — while `Sole` would
        // consume a binding on a claim nothing supports.
        return program
            .functions
            .iter()
            .map(|f| vec![Keep::Retained; f.params.len()])
            .collect();
    };
    let mut seeds: Vec<(u32, Keep)> = Vec::new();

    for (fid, f) in program.functions.iter().enumerate() {
        let mut scan = Scan::new(f.params.len(), program, &ctors);
        // Both tables only ever gain entries, so re-walking until a pass adds
        // nothing terminates, and it is what lets a store be seen before the
        // binding it reads. The forwarding edges are rebuilt each round and
        // kept from the last, which is the round whose alias table is complete.
        //
        // **No round cap, deliberately.** Its neighbours carry one — the
        // ownership walk widens after eight — and here a cap would stop the
        // ascent at a table that is *smaller* than the truth, which is a
        // retention this pass never learns and the caller then releases twice.
        // Termination is by monotonicity instead: `aliases` and `stored` only
        // grow, over `parameters × slots` pairs, so the loop cannot run more
        // rounds than a body has bindings.
        loop {
            scan.grew = false;
            scan.forwards.clear();
            walk_hir_block(&mut scan, &f.body);
            if !scan.grew {
                break;
            }
        }
        for (param, &keep) in scan.stored.iter().enumerate() {
            if keep.retains() {
                if let Some(n) = index.of(fid, param) {
                    seeds.push((n as u32, keep));
                }
            }
        }
        // The edge runs from the callee's parameter to ours: our parameter
        // inherits the retention, not the other way round. `add_edge(from, to)`
        // makes `to` inherit from `from`, so `succ` is the inheritance
        // direction. `ParamIndex` is addressed by position and `forwards` names
        // its callee by id, so the conversion goes through `FunctionIndex`
        // rather than resting on ids being dense. The refusals below are
        // unreachable — the callee resolved against this program and both ends
        // come from `ParamIndex::of` — and are written out because a dropped
        // edge is a retention nobody learns, which double-frees.
        for &Forward {
            callee,
            callee_param,
            ours,
        } in &scan.forwards
        {
            let (Some(callee_node), Some(to)) =
                (functions.of(callee), index.of(fid, ours.0 as usize))
            else {
                continue;
            };
            let Some(from) = index.of(callee_node, callee_param) else {
                continue;
            };
            if edges.add_edge(from, to).is_err() {
                continue;
            }
        }
    }

    // The kernel owns the propagation: seeds in, inheritance edges walked to
    // saturation, each node joined into at most once per ascent of its label.
    // What a node means, which edge inherits the fact, and what a rung says
    // stay here.
    let successors = edges.succ();
    let labels = propagate_joined(
        index.len(),
        Keep::Nothing,
        seeds,
        |n| {
            successors
                .get(n as usize)
                .map_or(&[][..], |d| d.as_slice())
                .iter()
                .map(|&t| t as u32)
        },
        |held, incoming| held.join(*incoming),
    );
    index.explode_labels(&labels)
}

/// A frame slot a value can be parked in on its way to the store.
///
/// A `LocalId` and a `ParamId` index disjoint spaces, and a map keyed on the
/// raw integer merges them — answering about local 3 what was proven about
/// parameter 3. The payloads are the id types for the same reason (CONV-016).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Slot {
    /// A `let` binding of the callee.
    Local(LocalId),
    /// A parameter slot the callee writes to (`ys = xs;`).
    Param(ParamId),
}

/// One forwarding edge: a parameter of *this* body reaching a callee's.
///
/// Named rather than a `(FunctionId, usize, u32)`: two of the three are
/// parameter positions in different functions, told apart in a tuple only by
/// their order (CONV-014).
#[derive(Debug, Clone, Copy)]
struct Forward {
    /// The body the argument reaches.
    callee: FunctionId,
    /// Which of the callee's parameters it lands on.
    callee_param: usize,
    /// The parameter of this body that was handed over.
    ours: ParamId,
}

struct Scan<'a> {
    stored: Vec<Keep>,
    /// The parameters each frame slot may hold. A binding is the commonest
    /// way a parameter reaches a field without being spelled at the store.
    aliases: HashMap<Slot, BTreeSet<ParamId>>,
    /// Whether the pass in progress added anything, which is what the fixed
    /// point in [`build`] iterates on.
    grew: bool,
    /// One per argument position this body forwards a parameter into. These
    /// are the edges the interprocedural saturation runs over.
    forwards: Vec<Forward>,
    /// The shared call-site resolver: the same `CtorIndex` and the same
    /// `resolve_target` every interprocedural pass reads, so two passes cannot
    /// disagree about which body a site enters.
    program: &'a HirProgram,
    ctors: &'a CtorIndex,
}

impl<'a> Scan<'a> {
    fn new(params: usize, program: &'a HirProgram, ctors: &'a CtorIndex) -> Self {
        Self {
            stored: vec![Keep::Nothing; params],
            aliases: HashMap::new(),
            grew: false,
            forwards: Vec::new(),
            program,
            ctors,
        }
    }

    /// Record that this body hands its parameters to `edge`'s callee at the
    /// argument positions they reach.
    ///
    /// `self_offset` is 1 for a constructor reached through an allocation node,
    /// whose `args` are the value arguments: the callee's parameter 0 is the
    /// implicit receiver, so argument `i` lands on parameter `i + 1`.
    ///
    /// **A site whose callee cannot be named marks its arguments retained on
    /// the spot**, rather than recording no edge. The module's law is that an
    /// unrecognised shape widens the set (see the header), and dropping the
    /// edge narrows it: the row stays `Nothing`, the caller reads "the callee
    /// does not keep this" off a body it never saw, and frees a block that
    /// callee parked in a field. A vtable slot, a call through a function
    /// value, a cross-module import and a resolution that missed are all that
    /// shape. Only [`CallEdge::Intrinsic`] is dropped, because it enters no
    /// Axle body at all — it is lowered inline.
    ///
    /// The rung is `Retained` and not `Sole`: an unnameable callee is a
    /// retention the caller must honour, not a transfer it may act on, and
    /// consuming a binding on an unproven claim is the direction that rejects
    /// valid programs.
    fn note_forward(&mut self, edge: CallEdge, args: &[HirExpr], self_offset: usize) {
        if matches!(edge, CallEdge::Intrinsic) {
            return;
        }
        let callee = edge.callee();
        for (i, a) in args.iter().enumerate() {
            let mut carried = BTreeSet::new();
            self.params_carried_by(a, &mut carried);
            for p in carried {
                match callee {
                    Some(callee) => self.forwards.push(Forward {
                        callee,
                        callee_param: i + self_offset,
                        ours: p,
                    }),
                    None => self.mark_stored(p, Keep::Retained),
                }
            }
        }
    }

    /// Raise one of *this* body's parameters to `keep`.
    ///
    /// The rung is **joined**, not assigned: a parameter parked twice — once as
    /// a co-owned `Shared` and once as an owned buffer — is consumed by the
    /// call, and the second store must not lower what the first proved.
    ///
    /// Dropping an out-of-range `param` would leave it `Nothing` — the
    /// double-free direction. Unreachable: `stored` is sized `f.params.len()`
    /// and every id here came from a `Param` in that same body. Checked rather
    /// than indexed because the alternative is a panic in a pass with no
    /// diagnostic to raise (CONV-023).
    fn mark_stored(&mut self, param: ParamId, keep: Keep) {
        if let Some(slot) = self.stored.get_mut(param.0 as usize) {
            let raised = slot.join(keep);
            if raised != *slot {
                *slot = raised;
                self.grew = true;
            }
        }
    }

    /// The parameters `value` **is**, following the forms that carry a value
    /// without changing it. A form that computes a new value from a parameter
    /// yields nothing: what is stored there is not the parameter.
    ///
    /// Neither family of carrier is spelled here: the transparent wrappers come
    /// from [`alias::peel_transparent`] and the value-out branches from
    /// `ControlFlowRef::for_each_branch`, both total. A hand-kept list is what
    /// leaves a `match` in value position unfollowed, and an unfollowed carrier
    /// answers `false` — the direction that double-frees.
    fn params_carried_by(&self, value: &HirExpr, out: &mut BTreeSet<ParamId>) {
        let value = alias::peel_transparent(value);
        match &value.kind {
            HirExprKind::Param(id) => {
                out.insert(*id);
                self.extend_from_slot(Slot::Param(*id), out);
            }
            HirExprKind::Local(id) => self.extend_from_slot(Slot::Local(*id), out),
            // Every other leaf is not a parameter or computes a new value from
            // one; the branch forms are reached just below. A default is safe
            // only because the two carrier sets are closed: a new wrapper breaks
            // `peel_transparent`'s match, a new control-flow variant
            // `ControlFlowRef`'s.
            _ => {}
        }
        if let Some(cf) = value.as_control_flow() {
            cf.for_each_branch(|branch| self.params_carried_by(branch, out));
        }
    }

    /// Add the parameters already recorded for `slot`, if any.
    fn extend_from_slot(&self, slot: Slot, out: &mut BTreeSet<ParamId>) {
        if let Some(known) = self.aliases.get(&slot) {
            out.extend(known.iter().copied());
        }
    }

    /// Record that `slot` may hold whatever `value` carries.
    fn bind(&mut self, slot: Slot, value: &HirExpr) {
        let mut carried = BTreeSet::new();
        self.params_carried_by(value, &mut carried);
        if carried.is_empty() {
            return;
        }
        let known = self.aliases.entry(slot).or_default();
        for p in carried {
            self.grew |= known.insert(p);
        }
    }

    /// Record a store of `value` into `target`. A target that outlives the
    /// call marks every parameter the value carries; a target that is a frame
    /// slot instead records the alias, so a later store through it is seen.
    /// A parameter slot carries a value exactly as a local does — `ys = xs;`
    /// then `bx.data = ys` parks `xs`, and reading only the store blames `ys`.
    fn note(&mut self, target: &HirLValue, value: &HirExpr) {
        match target {
            HirLValue::Local(id) => return self.bind(Slot::Local(*id), value),
            HirLValue::Param(id) => return self.bind(Slot::Param(*id), value),
            _ => {}
        }
        if !outlives_the_binding(target) {
            return;
        }
        let mut carried = BTreeSet::new();
        self.params_carried_by(value, &mut carried);
        // The rung comes from the **stored** value's type, which is the type the
        // target receives — not from the peeled form, whose type a cast may have
        // changed.
        let keep = Keep::of_stored_type(&value.ty, self.program);
        for p in carried {
            self.mark_stored(p, keep);
        }
    }
}

impl HirVisit for Scan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            if let Some(init) = &d.init {
                self.bind(Slot::Local(d.local), init);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, e: &HirExpr) {
        match &e.kind {
            HirExprKind::Assign(a) => self.note(&a.target, &a.value),
            HirExprKind::Compound(c) => self.note(&c.target, &c.value),
            HirExprKind::Spawn(spawn) => self.note_launch(spawn.launch_args()),
            // A parameter handed to a callee that retains it is retained here
            // too, and no reading of this body alone can say so.
            HirExprKind::Call(c) => {
                let edge = resolve_target(self.program, self.ctors, &c.target);
                self.note_forward(edge, &c.args, 0)
            }
            // `new Class(args)` enters the constructor, whose parameter 0 is
            // the implicit receiver. Reached through the default arm rather
            // than a hand-kept list: `resolve_alloc` answers every tier and
            // `None` for the rest, so a fifth tier arrives here instead of a
            // silent no-op — which is how a constructor edge would go missing.
            _ => {
                let Some(edge) = resolve_alloc(self.program, self.ctors, e) else {
                    walk_hir_expr(self, e);
                    return;
                };
                let Some(args) = e.allocation_args() else {
                    walk_hir_expr(self, e);
                    return;
                };
                self.note_forward(edge, args, ALLOC_SELF_OFFSET)
            }
        }
        walk_hir_expr(self, e);
    }
}

/// Does a write to this place survive the binding it took the value from?
///
/// A write to the callee's own `Local` or `Param` slot dies with the frame.
/// **Everything else is assumed to survive** — a field, an array element, a
/// global, a deref through a pointer, and any lvalue shape added later. The
/// default is deliberate: a store shape this function does not recognise
/// must read as "escapes", because the cost of guessing wrong the other way
/// is a double free rather than a missed optimisation.
///
/// Read here, where a parameter parked past the call is what the table exists
/// for, and by the ownership walk, where the same place makes the store a move
/// the caller's binding does not survive. One predicate, so the two cannot come
/// to disagree about which stores outlive a frame.
pub fn outlives_the_binding(target: &HirLValue) -> bool {
    !matches!(target, HirLValue::Local(_) | HirLValue::Param(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::analyze_code;

    /// The hand-built scans below exercise the intra-procedural half, which
    /// resolves no call target: an empty table is the whole callee universe.
    /// The hand-built scans below exercise the intra-procedural half, which
    /// resolves no call target: an empty program is the whole callee universe.
    fn empty_program() -> HirProgram {
        HirProgram::default()
    }
    use axle_diagnostics::Span;
    use axle_hir::{AccessBytes, ArraySize, HirNodeId, HirType, LocalId, ParamId, TypeId};

    fn param(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I64,
            HirExprKind::Param(ParamId::new(id)),
        )
    }

    fn field_target() -> HirLValue {
        HirLValue::Field {
            receiver: Box::new(param(0)),
            index: 0,
            origin: TypeId::new(1),
            bytes: AccessBytes::default(),
        }
    }

    #[test]
    fn test_outlives_the_binding_rejects_a_callee_local() {
        assert!(!outlives_the_binding(&HirLValue::Local(LocalId::new(0))));
    }

    #[test]
    fn test_outlives_the_binding_rejects_a_parameter_slot() {
        assert!(!outlives_the_binding(&HirLValue::Param(ParamId::new(0))));
    }

    #[test]
    fn test_outlives_the_binding_accepts_a_field_store() {
        assert!(outlives_the_binding(&field_target()));
    }

    /// A field store of a parameter that carries ownership is seen, and at the
    /// rung its type proves. The contrast is the local store just below, which
    /// is the same shape reaching a slot the call ends with.
    #[test]
    fn test_scan_marks_a_parameter_written_into_a_field() {
        let program = empty_program();
        let ctors = CtorIndex::build(&program);
        let mut scan = Scan::new(2, &program, &ctors);
        let buffer = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Array {
                elem: Box::new(HirType::I8),
                size: ArraySize::Dynamic,
            },
            HirExprKind::Param(ParamId::new(1)),
        );
        scan.note(&field_target(), &buffer);
        assert_eq!(scan.stored, vec![Keep::Nothing, Keep::Sole]);
    }

    /// A field store of a scalar is seen and claims nothing: the callee copies
    /// a number and holds none of the caller's storage. A rung above `Nothing`
    /// would shadow the declared convention, so `constructor(own start : i64)
    /// { self.n = start; }` would stop reading as a transfer.
    #[test]
    fn test_scan_reads_a_field_store_of_a_scalar_as_the_bottom_rung() {
        let program = empty_program();
        let ctors = CtorIndex::build(&program);
        let mut scan = Scan::new(2, &program, &ctors);
        scan.note(&field_target(), &param(1));
        assert_eq!(scan.stored, vec![Keep::Nothing, Keep::Nothing]);
    }

    #[test]
    fn test_scan_leaves_a_parameter_written_into_a_local_unmarked() {
        let program = empty_program();
        let ctors = CtorIndex::build(&program);
        let mut scan = Scan::new(2, &program, &ctors);
        scan.note(&HirLValue::Local(LocalId::new(0)), &param(1));
        assert_eq!(scan.stored, vec![Keep::Nothing, Keep::Nothing]);
    }

    #[test]
    fn test_scan_ignores_a_store_whose_value_is_not_a_parameter() {
        let program = empty_program();
        let ctors = CtorIndex::build(&program);
        let mut scan = Scan::new(1, &program, &ctors);
        let local = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I64,
            HirExprKind::Local(LocalId::new(0)),
        );
        scan.note(&field_target(), &local);
        assert_eq!(scan.stored, vec![Keep::Nothing]);
    }

    /// The rung is read off the **stored value's type**, which is the whole
    /// point of the ladder: the same `bx.data = xs` shape takes a buffer and
    /// only co-owns a `Shared`.
    #[test]
    fn test_scan_reads_the_rung_off_the_stored_value_type() {
        let program = empty_program();
        let ctors = CtorIndex::build(&program);

        let buffer = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Array {
                elem: Box::new(HirType::I8),
                size: ArraySize::Dynamic,
            },
            HirExprKind::Param(ParamId::new(1)),
        );
        let shared = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::HeapShared(Box::new(HirType::User(TypeId::new(1)))),
            HirExprKind::Param(ParamId::new(1)),
        );

        let mut takes = Scan::new(2, &program, &ctors);
        takes.note(&field_target(), &buffer);
        assert_eq!(takes.stored, vec![Keep::Nothing, Keep::Sole]);

        let mut co_owns = Scan::new(2, &program, &ctors);
        co_owns.note(&field_target(), &shared);
        assert_eq!(co_owns.stored, vec![Keep::Nothing, Keep::Retained]);
    }

    /// A parameter parked twice is read at the strongest rung either store
    /// proves. Lowering it back to the weaker one is how a call that consumed a
    /// binding reads as one that did not.
    #[test]
    fn test_scan_keeps_the_stronger_rung_when_a_parameter_is_parked_twice() {
        let program = empty_program();
        let ctors = CtorIndex::build(&program);
        let mut scan = Scan::new(2, &program, &ctors);

        let shared = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::HeapShared(Box::new(HirType::User(TypeId::new(1)))),
            HirExprKind::Param(ParamId::new(1)),
        );
        let buffer = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Array {
                elem: Box::new(HirType::I8),
                size: ArraySize::Dynamic,
            },
            HirExprKind::Param(ParamId::new(1)),
        );

        scan.note(&field_target(), &shared);
        assert_eq!(scan.stored, vec![Keep::Nothing, Keep::Retained]);
        scan.note(&field_target(), &buffer);
        assert_eq!(
            scan.stored,
            vec![Keep::Nothing, Keep::Sole],
            "one sole store is enough"
        );
    }

    /// The hand-built cases above prove the scan agrees with *this file's*
    /// model of what sema emits. This one proves the model, by running the
    /// front end: `keep`'s body must reach the scan as a field store whose
    /// value is a bare `Param`, or the table is all-`false` and every caller
    /// releases a buffer the callee parked.
    #[test]
    fn test_build_marks_a_parameter_a_real_body_parks_in_a_field() {
        let src = "class Box {
    pub(file) data : i64[];
    constructor(data : i64[]) { self.data = data; }
}
fn keep(bx : Box, xs : i64[]) : void {
    bx.data = xs;
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        let stored = stored_params(&hir, "keep");
        assert_eq!(stored, vec![false, true], "`xs` is parked in `bx.data`");
    }

    /// The constructor spelling of the same body, which is where a parameter
    /// is parked in a field most often. `OwnershipFacts::ctor_keep_of_fid`
    /// reads this table at the resolved constructor's id and skips the
    /// implicit `self`, so the entry must land on the value parameter.
    #[test]
    fn test_build_marks_a_constructor_parameter_parked_in_a_field() {
        let src = "class Holder {
    pub(file) data : i64[];

    constructor(xs : i64[]) {
        self.data = xs;
    }
}
fn main() : void {
    let mut buf : i64[] = malloc<i64>(2);
    let h = new Holder(buf);
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        let stored = stored_keeps(&hir, "Holder::__ctor");
        assert_eq!(
            stored,
            vec![Keep::Nothing, Keep::Sole],
            "`self` is param 0 and is not itself parked; `xs` is, and it is taken"
        );
    }

    /// The same store with a co-owned value: the constructor keeps a hold
    /// without taking possession. `Sole` here would consume the caller's
    /// reference and reject every `Shared`-storing constructor there is.
    #[test]
    fn test_build_reads_a_constructor_parameter_parked_as_a_shared() {
        let src = "class Node {
    pub(file) next : Shared<Node>;

    constructor(n : Shared<Node>) {
        self.next = n;
    }
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        assert_eq!(
            stored_keeps(&hir, "Node::__ctor"),
            vec![Keep::Nothing, Keep::Retained],
            "`n` is stored as a reference, so the caller keeps its own"
        );
    }

    /// A parameter reaches its field through a local binding as often as it
    /// reaches it bare. Demanding a bare `Param` on the value side answers
    /// `false` here, and `false` is the direction that releases a buffer the
    /// callee still points at.
    #[test]
    fn test_build_marks_a_parameter_parked_through_a_local_binding() {
        let src = "class Box {
    pub(file) data : i64[];
    constructor(data : i64[]) { self.data = data; }
}
fn keep(bx : Box, xs : i64[]) : void {
    let mut t : i64[] = xs;
    bx.data = t;
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        assert_eq!(
            stored_params(&hir, "keep"),
            vec![false, true],
            "`xs` reaches `bx.data` through `t`"
        );
    }

    /// The binding chain, which is what makes the alias table a fixed point
    /// rather than a single lookup.
    #[test]
    fn test_build_follows_a_chain_of_local_bindings() {
        let src = "class Box {
    pub(file) data : i64[];
    constructor(data : i64[]) { self.data = data; }
}
fn keep(bx : Box, xs : i64[]) : void {
    let mut a : i64[] = xs;
    let mut b : i64[] = a;
    bx.data = b;
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        assert_eq!(
            stored_params(&hir, "keep"),
            vec![false, true],
            "`xs` reaches `bx.data` through `a` then `b`"
        );
    }

    /// A value merely *derived* from a parameter is not the parameter. Marking
    /// `xs` here would pin every buffer whose length is recorded in a field,
    /// which is the cost of widening past identity — this is the control half
    /// of the two tests above.
    #[test]
    fn test_build_leaves_a_parameter_only_read_from_unmarked() {
        let src = "class Box {
    pub(file) len : i64;
}
fn record(bx : Box, xs : i64[]) : void {
    bx.len = xs.length;
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        assert_eq!(
            stored_params(&hir, "record"),
            vec![false, false],
            "a length is not the buffer"
        );
    }

    /// A `match` in value position is a carrier: every arm hands the store
    /// the same buffer. Following `Ternary` alone answers `false` here, and
    /// the resulting HIR emits both `free_array(a)` in the caller and the
    /// container's `free_array(self.data)` on one block.
    #[test]
    fn test_build_marks_a_parameter_parked_through_a_match_arm() {
        let src = "class Box {
    pub(file) data : i64[];
    constructor(data : i64[]) { self.data = data; }
}
fn keep(bx : Box, xs : i64[], k : i64) : void {
    bx.data = match (k) {
        0 => xs,
        _ => xs,
    };
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        assert_eq!(
            stored_params(&hir, "keep"),
            vec![false, true, false],
            "every arm of the `match` hands `bx.data` the buffer"
        );
    }

    /// A parameter slot is a carrier exactly as a local is. `ys = xs;` then
    /// `bx.data = ys` parks `xs`; reading only the store blames `ys`, leaves
    /// `xs` unmarked, and the caller releases the block the field now holds.
    #[test]
    fn test_build_marks_a_parameter_parked_through_a_reassigned_parameter() {
        let src = "class Box {
    pub(file) data : i64[];
    constructor(data : i64[]) { self.data = data; }
}
fn keep(bx : Box, xs : i64[], ys : i64[]) : void {
    ys = xs;
    bx.data = ys;
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        assert_eq!(
            stored_params(&hir, "keep"),
            vec![false, true, true],
            "`xs` reaches `bx.data` through the `ys` slot"
        );
    }

    /// The transitive shape: `make` stores into no field of its own, so its
    /// own body settles nothing — yet it forwards `xs` into an argument
    /// position the constructor retains. Read one function at a time this fact
    /// exists nowhere, and the caller frees a block the object still holds.
    #[test]
    fn test_build_marks_a_parameter_forwarded_to_a_retaining_callee() {
        let src = "class Holder {
    pub(file) data : i64[];
    n : i64;

    constructor(xs : i64[], k : i64) {
        if (k > 0) {
            self.data = xs;
            self.n = k;
        } else {
            self.data = xs;
            self.n = 0;
        }
    }
}
fn make(xs : i64[]) : Holder {
    return new Holder(xs, 3);
}
fn main() : void {
    let mut a : i64[] = malloc<i64>(2);
    let h = make(a);
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        assert_eq!(
            stored_params(&hir, "make"),
            vec![true],
            "`xs` reaches `Holder`'s field through the constructor call"
        );
    }

    /// Through a plain function rather than a constructor, and one link
    /// further out: the saturation is a fixed point, not a single hop.
    #[test]
    fn test_build_marks_a_parameter_forwarded_along_a_chain_of_callees() {
        let src = "class Box {
    pub(file) data : i64[];
    constructor(data : i64[]) { self.data = data; }
}
fn park(bx : Box, xs : i64[]) : void {
    bx.data = xs;
}
fn middle(bx : Box, ys : i64[]) : void {
    park(bx, ys);
}
fn outer(bx : Box, zs : i64[]) : void {
    middle(bx, zs);
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        assert_eq!(
            stored_params(&hir, "park"),
            vec![false, true],
            "`park` settles its own row"
        );
        assert_eq!(
            stored_params(&hir, "middle"),
            vec![false, true],
            "`middle` inherits it one hop out"
        );
        assert_eq!(
            stored_params(&hir, "outer"),
            vec![false, true],
            "`outer` inherits it two hops out"
        );
    }

    /// The control half. A callee that only *reads* its argument retains
    /// nothing, so nothing propagates back — the saturation must not mark a
    /// parameter merely because it was passed somewhere.
    #[test]
    fn test_build_leaves_a_parameter_forwarded_to_a_reading_callee_unmarked() {
        let src = "fn count(xs : i64[]) : i64 {
    return xs.length;
}
fn outer(ys : i64[]) : i64 {
    return count(ys);
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        assert_eq!(stored_params(&hir, "count"), vec![false]);
        assert_eq!(
            stored_params(&hir, "outer"),
            vec![false],
            "passing a buffer to a reader does not hand it over"
        );
    }

    /// Recursion closes a cycle in the call graph. The fixed point must settle
    /// on it rather than spin, and must still carry the fact the base case
    /// establishes.
    #[test]
    fn test_build_settles_on_a_recursive_callee() {
        let src = "class Box {
    pub(file) data : i64[];
    constructor(data : i64[]) { self.data = data; }
}
fn park(bx : Box, xs : i64[], n : i64) : void {
    if (n <= 0) {
        bx.data = xs;
    } else {
        park(bx, xs, n - 1);
    }
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        assert_eq!(
            stored_params(&hir, "park"),
            vec![false, true, false],
            "the base case parks `xs`, and the recursive edge does not spin"
        );
    }

    /// The rung crosses the interprocedural edge, not just the retention bit.
    /// `make` stores nothing itself; the constructor it forwards `xs` into
    /// takes the buffer. A row that only said "retained" would leave the
    /// caller's binding live after a call that consumed it.
    #[test]
    fn test_build_carries_the_sole_rung_along_a_forwarding_edge() {
        let src = "class Holder {
    pub(file) data : i64[];

    constructor(xs : i64[]) {
        self.data = xs;
    }
}
fn make(xs : i64[]) : Holder {
    return new Holder(xs);
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        assert_eq!(
            stored_keeps(&hir, "make"),
            vec![Keep::Sole],
            "the constructor takes the buffer, and `make` forwards it there"
        );
    }

    /// The control half: forwarding does not raise the rung by itself. A
    /// co-owning callee leaves its caller's parameter `Retained` — reading
    /// `Sole` here would consume a binding the callee still shares.
    #[test]
    fn test_build_keeps_the_retained_rung_along_a_co_owning_edge() {
        let src = "class Node {
    pub(file) next : Shared<Node>;

    constructor(n : Shared<Node>) {
        self.next = n;
    }
}
fn link(n : Shared<Node>) : Node {
    return new Node(n);
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        assert_eq!(
            stored_keeps(&hir, "link"),
            vec![Keep::Retained],
            "the constructor co-owns, so `link` does not take `n`"
        );
    }

    const LAUNCH_FIXTURE: &str = "class Holder {
    pub(file) n : i64;
    constructor(n : i64) { self.n = n; }
}
fn read(h : Holder) : i64 { return h.n; }
fn readShared(h : Shared<Holder>) : i64 { return h.n; }
fn readNumber(n : i64) : i64 { return n; }
fn readBuffer(xs : i32[]) : i64 { return xs.length; }
fn direct(h : Holder) : i64 { return read(h); }
fn start(h : Holder) : Future<i64> { return spawn read(h); }
fn startShared(h : Shared<Holder>) : Future<i64> { return spawn readShared(h); }
fn startNumber(n : i64) : Future<i64> { return spawn readNumber(n); }
fn startBuffer(xs : i32[]) : Future<i64> { return spawn readBuffer(xs); }
fn forward(h : Holder) : Future<i64> { return start(h); }
";

    /// A task reads the object it was launched on for its whole run, so the
    /// borrowed parameter handed to a `spawn` is kept past the call — and not
    /// taken: `Retained`, since the caller still owns the binding.
    #[test]
    fn test_build_marks_a_borrowed_parameter_handed_to_a_spawn_as_retained() {
        let hir = analyze_code(LAUNCH_FIXTURE).expect("the guard program must compile");
        assert_eq!(stored_keeps(&hir, "start"), vec![Keep::Retained]);
    }

    /// The control: the same callee reached by a plain call keeps nothing, so
    /// the rung comes from the launch and not from the callee's body.
    #[test]
    fn test_build_leaves_a_parameter_handed_to_a_direct_call_unmarked() {
        let hir = analyze_code(LAUNCH_FIXTURE).expect("the guard program must compile");
        assert_eq!(stored_keeps(&hir, "direct"), vec![Keep::Nothing]);
    }

    /// A `Shared<T>` launch raises its own count, and a scalar has no storage
    /// behind it: neither is something the caller must keep alive.
    #[test]
    fn test_build_leaves_a_shared_and_a_scalar_launch_argument_unmarked() {
        let hir = analyze_code(LAUNCH_FIXTURE).expect("the guard program must compile");
        assert_eq!(stored_keeps(&hir, "startShared"), vec![Keep::Nothing]);
        assert_eq!(stored_keeps(&hir, "startNumber"), vec![Keep::Nothing]);
    }

    /// A buffer is stored by a field as the thing itself (`Sole`); a launch
    /// only borrows it for the task's run, so the rung stops at `Retained`.
    #[test]
    fn test_build_reads_a_buffer_handed_to_a_spawn_as_retained_not_sole() {
        let hir = analyze_code(LAUNCH_FIXTURE).expect("the guard program must compile");
        assert_eq!(stored_keeps(&hir, "startBuffer"), vec![Keep::Retained]);
    }

    /// The retention crosses a forwarding edge: `forward` launches nothing
    /// itself, and the caller of `forward` is still freed from under the task.
    #[test]
    fn test_build_carries_a_launch_retention_along_a_forwarding_edge() {
        let hir = analyze_code(LAUNCH_FIXTURE).expect("the guard program must compile");
        assert_eq!(stored_keeps(&hir, "forward"), vec![Keep::Retained]);
    }

    /// The store-away row of the function named `name`, which must exist.
    fn stored_params(program: &HirProgram, name: &str) -> Vec<bool> {
        stored_keeps(program, name)
            .iter()
            .map(|k| k.retains())
            .collect()
    }

    /// The rung of each parameter of the function named `name`.
    fn stored_keeps(program: &HirProgram, name: &str) -> Vec<Keep> {
        let table = build(program);
        let idx = program
            .functions
            .iter()
            .position(|f| f.name == name)
            .unwrap_or_else(|| panic!("the guard program declares no `{name}`"));
        table[idx].clone()
    }

    /// The direction the module exists to protect, at the axis most easily
    /// discarded: a callee the resolver cannot name.
    ///
    /// `mid` hands `xs` to a trait slot. No reading of that slot says which
    /// body runs, so no reading of it can say the body does not keep the value
    /// — and `false` is exactly that claim. `main` would then release a buffer
    /// the callee parked in a field, which its teardown frees too.
    #[test]
    fn test_build_a_trait_slot_callee_retains_the_argument() {
        let program = analyze_code(
            "trait Sink {\n    fn take(mut self, xs : i64[]);\n}\nclass Box : Sink {\n    data : i64[];\n    constructor() {\n        self.data = malloc<i64>(1);\n    }\n    fn take(mut self, xs : i64[]) {\n        self.data = xs;\n    }\n}\nfn mid(s : Sink, xs : i64[]) {\n    s.take(xs);\n}\nfn main() : i32 {\n    let mut a : i64[] = malloc<i64>(4);\n    let mut b : Box = new Box();\n    mid(b, a);\n    return 0;\n}\n",
        )
        .expect("the guard program analyses");
        let row = stored_params(&program, "mid");
        assert_eq!(
            row.get(1),
            Some(&true),
            "an argument handed to an unnameable callee is retained where it stands"
        );
    }

    /// The mirror, so the widening cannot be read as "mark everything": a
    /// callee the resolver *does* name is answered from that callee's own row,
    /// and a body that only reads its parameter keeps it unretained.
    #[test]
    fn test_build_a_named_callee_that_only_reads_retains_nothing() {
        let program = analyze_code(
            "fn peek(xs : i64[]) : i64 {\n    return xs[0];\n}\nfn mid(xs : i64[]) : i64 {\n    return peek(xs);\n}\nfn main() : i32 {\n    let mut a : i64[] = malloc<i64>(4);\n    return mid(a) as i32;\n}\n",
        )
        .expect("the guard program analyses");
        assert_eq!(stored_params(&program, "mid"), vec![false]);
        assert_eq!(stored_params(&program, "peek"), vec![false]);
    }
}
