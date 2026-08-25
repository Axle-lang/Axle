//! Which parameters a callee **stores somewhere that outlives the call**.
//!
//! `OwnershipFacts::retains_arg` answered retention from one fact: the
//! declared convention. `own` retains, `borrowed` and `mut` do not — which is
//! true of the *right to release* and false of what actually happens to the
//! value. A callee that writes a borrowed parameter into a field keeps it,
//! says nothing, and the caller's teardown releases a buffer the callee's
//! object still points at:
//!
//! ```axle
//! class Box { data : i64[]; }
//! fn keep(bx : Box, xs : i64[]) { bx.data = xs; }   // `xs` outlives the call
//! ```
//!
//! The HIR is unambiguous about it — `keep`'s whole body is
//! `param#0.field#0 = param#1` — so the fact is derivable, and this module
//! derives it.
//!
//! **Which way this runs conservative.** Answering `true` makes the caller
//! keep the value alive: at worst a leak, and at worst a heap-resident
//! allocation the escape pass could have promoted. Answering `false` makes
//! the caller release a block the callee still holds: a double free, landing
//! in the caller on a line that did nothing wrong. The two failures are not
//! symmetric, so an unrecognised store shape must widen the set, never
//! narrow it — hence the store target below is matched by *what it is not*
//! (a plain local) rather than by an enumeration of the escaping shapes.
//!
//! **A callee this pass cannot name is one of those shapes.** The law applies
//! to the forwarding edge exactly as it does to the store: a vtable slot, a
//! call through a function value, a cross-module import and a resolution that
//! missed all mean "some body runs and this pass has not read it", and
//! recording no edge answers `false` about it. So a site whose callee has no
//! name marks its arguments retained where they stand. A compiler intrinsic is
//! the one exception, and for a reason rather than by omission: it is lowered
//! inline and enters no Axle body at all.
//!
//! **Both halves of a store are widened, not just the target.** A value
//! reaches its field through a binding or a cast as often as it reaches it
//! bare:
//!
//! ```axle
//! fn keep(bx : Box, xs : i64[]) { let t = xs; bx.data = t; }
//! ```
//!
//! Demanding a bare `Param` on the value side answers `false` here, which is
//! the direction that double-frees. So the value is resolved through the
//! forms that *carry* it — a frame slot bound to it, any wrapper that names
//! the same place, any branch a conditional can yield it from — and every
//! parameter that reaches the store is marked. The two carrier families are
//! not spelled out here: the wrappers come from `alias::peel_transparent` and
//! the branches from `ControlFlowRef::for_each_branch`, both closed matches,
//! so a new HIR variant is classified once rather than silently omitted from
//! a hand-kept list.
//!
//! What is deliberately **not** followed is a value merely *derived* from a
//! parameter: `bx.len = xs.length` stores a number, not the buffer, and
//! marking `xs` there would pin every buffer whose length is recorded. The
//! line is identity, not provenance: a form that yields the same value is
//! followed, a form that computes a new one is not.
//!
//! Frame slots — a local *or* a parameter the body writes to — are resolved to
//! a fixed point rather than in statement order, because a store can be walked
//! before the binding it reads (a loop body, a branch). The sets only grow and
//! are bounded by `parameters × slots`, so the iteration terminates; in
//! practice a second pass settles it.

use crate::hir_passes::alias;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    FunctionId, HirExpr, HirExprKind, HirLValue, HirProgram, HirStmt, HirStmtKind, LocalId, ParamId,
};
use axle_sema_kernel::dataflow::propagate;

use crate::hir_shared::call_graph::edge::CallEdge;

use crate::hir_shared::call_graph::param_index::{param_flow_graph, ParamIndex};
use crate::hir_shared::call_graph::resolve::FunctionIndex;
use crate::hir_shared::call_graph::resolve::{
    resolve_alloc, resolve_target, CtorIndex, ALLOC_SELF_OFFSET,
};
use std::collections::{BTreeSet, HashMap};

/// `FunctionId.0` → parameter index → "this parameter is written into a
/// location that outlives the call".
pub(crate) type StoreAwayTable = Vec<Vec<bool>>;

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
        // trustworthy. Every parameter is reported retained: the caller keeps
        // every value alive, which leaks rather than double-frees.
        return program
            .functions
            .iter()
            .map(|f| vec![true; f.params.len()])
            .collect();
    };
    let mut seeds: Vec<u32> = Vec::new();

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
        for (param, &stored) in scan.stored.iter().enumerate() {
            if stored {
                if let Some(n) = index.of(fid, param) {
                    seeds.push(n as u32);
                }
            }
        }
        // The edge runs from the callee's parameter to ours: our parameter
        // inherits the retention, not the other way round. `add_edge(from, to)`
        // makes `to` inherit from `from`, so `succ` below is the inheritance
        // direction.
        //
        // `ParamIndex` is addressed by *position*, and `forwards` names its
        // callee by `FunctionId` — the two agree only because ids are minted
        // densely, so the conversion is spelled through `FunctionIndex` rather
        // than assumed. Every refusal below is dropped, and the direction is
        // the uncomfortable one: a lost edge is a retention this table never
        // learns, which is what double-frees. None can happen — the callee was
        // resolved against this program, and both ends come from
        // `ParamIndex::of`, which refuses an out-of-range slot before the edge
        // is offered — and they are written out so that if one ever could, it
        // is a visible decision rather than an index landing on another
        // parameter.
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
    // saturation, each node enqueued once. What a node means, and which edge
    // inherits the fact, stay here.
    let successors = edges.succ();
    let retained = propagate(seeds, |n| {
        successors
            .get(n as usize)
            .map_or(&[][..], |d| d.as_slice())
            .iter()
            .map(|&t| t as u32)
    });
    index.explode(&retained)
}

/// A frame slot a value can be parked in on its way to the store.
///
/// Named rather than a bare `u32`, because a `LocalId` and a `ParamId` index
/// two disjoint spaces and one map keyed on the raw integer would merge them —
/// answering about local 3 what was proven about parameter 3. The payloads are
/// the id types for the same reason one level down (CONV-016): a variant that
/// held `u32` would let the two be swapped at a construction site, which is
/// the same merge with the enum still in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Slot {
    /// A `let` binding of the callee.
    Local(LocalId),
    /// A parameter slot the callee writes to (`ys = xs;`).
    Param(ParamId),
}

/// One forwarding edge: a parameter of *this* body reaching a parameter of a
/// callee.
///
/// A named group rather than a `(FunctionId, usize, u32)`: two of the three are
/// parameter positions in different functions, and the only thing separating
/// them in a tuple is their order (CONV-014). `callee_param` is a position in
/// the callee's list and `ours` is an id of this body's, which is exactly the
/// pair a reader would otherwise have to keep straight from the field order.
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
    stored: Vec<bool>,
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
            stored: vec![false; params],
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
    /// edge narrows it: the row stays `false`, the caller reads "the callee
    /// does not keep this" off a body it never saw, and frees a block that
    /// callee parked in a field. A vtable slot, a call through a function
    /// value, a cross-module import and a resolution that missed are all that
    /// shape. Only [`CallEdge::Intrinsic`] is dropped, because it enters no
    /// Axle body at all — it is lowered inline.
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
                    None => self.mark_stored(p),
                }
            }
        }
    }

    /// Mark one of *this* body's parameters as retained past the call.
    ///
    /// A `param` the row cannot hold is dropped, and that is the direction the
    /// module header calls a double free: the parameter stays `false`, the
    /// caller reads "not retained" and releases a block the callee kept. It
    /// cannot happen — `stored` is sized `f.params.len()` and every `ParamId`
    /// reaching here came from a `HirExprKind::Param` inside that same body —
    /// and the bound is still checked rather than indexed, because the failure
    /// it would otherwise produce is a panic in a pass that has no diagnostic
    /// to raise (CONV-023).
    fn mark_stored(&mut self, param: ParamId) {
        if let Some(slot) = self.stored.get_mut(param.0 as usize) {
            if !*slot {
                *slot = true;
                self.grew = true;
            }
        }
    }

    /// The parameters `value` **is**, following the forms that carry a value
    /// without changing it. A form that computes a new value from a parameter
    /// yields nothing: what is stored there is not the parameter.
    ///
    /// Neither family of carrier is enumerated here. The wrappers that name
    /// the same place — a cast, `&a`, `*p`, a value-position block — come from
    /// [`alias::peel_transparent`], whose match is total, so a new wrapper has
    /// to be classified there rather than falling into this function's
    /// default. The value-out branches of a conditional come from
    /// `ControlFlowRef::for_each_branch`, closed over the five control-flow
    /// variants. Spelling either set by hand is what leaves a `match` in value
    /// position unfollowed, and an unfollowed carrier answers `false` — the
    /// direction that double-frees.
    fn params_carried_by(&self, value: &HirExpr, out: &mut BTreeSet<ParamId>) {
        let value = alias::peel_transparent(value);
        match &value.kind {
            HirExprKind::Param(id) => {
                out.insert(*id);
                self.extend_from_slot(Slot::Param(*id), out);
            }
            HirExprKind::Local(id) => self.extend_from_slot(Slot::Local(*id), out),
            // Every other leaf either is not a parameter or computes a new
            // value from one; the branch forms are reached just below. A
            // default is safe only because the two carrier sets are closed:
            // a new wrapper breaks `peel_transparent`'s match, a new
            // control-flow variant breaks `ControlFlowRef`'s.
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
        if !outlives_the_call(target) {
            return;
        }
        let mut carried = BTreeSet::new();
        self.params_carried_by(value, &mut carried);
        for p in carried {
            self.mark_stored(p);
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
            // A parameter handed to a callee that retains it is retained here
            // too, and no reading of this body alone can say so.
            HirExprKind::Call(c) => {
                let edge = resolve_target(self.program, self.ctors, &c.target);
                self.note_forward(edge, &c.args, 0)
            }
            // `new Class(args)` enters the constructor, whose parameter 0 is
            // the implicit receiver. Reached through the default arm rather
            // than a hand-kept list of allocation variants: `resolve_alloc`
            // answers for every tier and returns `None` for anything that is
            // not one, so a fifth tier arrives here instead of falling into a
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

/// Does a write to this place survive the call?
///
/// A write to the callee's own `Local` or `Param` slot dies with the frame.
/// **Everything else is assumed to survive** — a field, an array element, a
/// global, a deref through a pointer, and any lvalue shape added later. The
/// default is deliberate: a store shape this function does not recognise
/// must read as "escapes", because the cost of guessing wrong the other way
/// is a double free rather than a missed optimisation.
fn outlives_the_call(target: &HirLValue) -> bool {
    !matches!(target, HirLValue::Local(_) | HirLValue::Param(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::analyze_code;

    /// The hand-built scans below exercise the intra-procedural half, which
    /// resolves no call target: an empty table is the whole callee universe.
    /// The hand-built scans below exercise the intra-procedural half, which
    /// resolves no call target: an empty program is the whole callee universe.
    fn empty_program() -> HirProgram {
        HirProgram::default()
    }
    use axle_diagnostics::Span;
    use axle_hir::{HirNodeId, HirType, LocalId, ParamId, TypeId};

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
        }
    }

    #[test]
    fn test_outlives_the_call_rejects_a_callee_local() {
        assert!(!outlives_the_call(&HirLValue::Local(LocalId::new(0))));
    }

    #[test]
    fn test_outlives_the_call_rejects_a_parameter_slot() {
        assert!(!outlives_the_call(&HirLValue::Param(ParamId::new(0))));
    }

    #[test]
    fn test_outlives_the_call_accepts_a_field_store() {
        assert!(outlives_the_call(&field_target()));
    }

    #[test]
    fn test_scan_marks_a_parameter_written_into_a_field() {
        let program = empty_program();
        let ctors = CtorIndex::build(&program);
        let mut scan = Scan::new(2, &program, &ctors);
        scan.note(&field_target(), &param(1));
        assert_eq!(scan.stored, vec![false, true]);
    }

    #[test]
    fn test_scan_leaves_a_parameter_written_into_a_local_unmarked() {
        let program = empty_program();
        let ctors = CtorIndex::build(&program);
        let mut scan = Scan::new(2, &program, &ctors);
        scan.note(&HirLValue::Local(LocalId::new(0)), &param(1));
        assert_eq!(scan.stored, vec![false, false]);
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
        assert_eq!(scan.stored, vec![false]);
    }

    /// The hand-built cases above prove the scan agrees with *this file's*
    /// model of what sema emits. This one proves the model, by running the
    /// front end: `keep`'s body must reach the scan as a field store whose
    /// value is a bare `Param`, or the table is all-`false` and every caller
    /// releases a buffer the callee parked.
    #[test]
    fn test_build_marks_a_parameter_a_real_body_parks_in_a_field() {
        let src = "class Box {
    data : i64[];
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
    /// is parked in a field most often. `OwnershipFacts::ctor_retains_arg`
    /// reads the peeled projection of this table, so the entry must land on
    /// the value parameter and not on the implicit `self`.
    #[test]
    fn test_build_marks_a_constructor_parameter_parked_in_a_field() {
        let src = "class Holder {
    data : i64[];

    constructor(xs : i64[]) {
        self.data = xs;
    }
}
fn main() : void {
    let buf : i64[] = malloc<i64>(2);
    let h = new Holder(buf);
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        let stored = stored_params(&hir, "Holder::__ctor");
        assert_eq!(
            stored,
            vec![false, true],
            "`self` is param 0 and is not itself parked; `xs` is"
        );
    }

    /// A parameter reaches its field through a local binding as often as it
    /// reaches it bare. Demanding a bare `Param` on the value side answers
    /// `false` here, and `false` is the direction that releases a buffer the
    /// callee still points at.
    #[test]
    fn test_build_marks_a_parameter_parked_through_a_local_binding() {
        let src = "class Box {
    data : i64[];
}
fn keep(bx : Box, xs : i64[]) : void {
    let t : i64[] = xs;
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
    data : i64[];
}
fn keep(bx : Box, xs : i64[]) : void {
    let a : i64[] = xs;
    let b : i64[] = a;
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
    len : i64;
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
    data : i64[];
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
    data : i64[];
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
    data : i64[];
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
    let a : i64[] = malloc<i64>(2);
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
    data : i64[];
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
    data : i64[];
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

    /// The store-away row of the function named `name`, which must exist.
    fn stored_params(program: &HirProgram, name: &str) -> Vec<bool> {
        let table = build(program);
        let idx = program
            .functions
            .iter()
            .position(|f| f.name == name)
            .unwrap_or_else(|| panic!("the guard program declares no `{name}`"));
        table[idx].clone()
    }

    /// The direction the module exists to protect, at the one axis it used to
    /// discard: a callee the resolver cannot name.
    ///
    /// `mid` hands `xs` to a trait slot. No reading of that slot says which
    /// body runs, so no reading of it can say the body does not keep the value
    /// — and `false` is exactly that claim. `main` would then release a buffer
    /// the callee parked in a field, which its teardown frees too.
    #[test]
    fn test_build_a_trait_slot_callee_retains_the_argument() {
        let program = analyze_code(
            "trait Sink {\n    fn take(mut self, xs : i64[]);\n}\nclass Box : Sink {\n    data : i64[];\n    constructor() {\n        self.data = malloc<i64>(1);\n    }\n    fn take(mut self, xs : i64[]) {\n        self.data = xs;\n    }\n}\nfn mid(s : Sink, xs : i64[]) {\n    s.take(xs);\n}\nfn main() : i32 {\n    let a : i64[] = malloc<i64>(4);\n    let b : Box = new Box();\n    mid(b, a);\n    return 0;\n}\n",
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
            "fn peek(xs : i64[]) : i64 {\n    return xs[0];\n}\nfn mid(xs : i64[]) : i64 {\n    return peek(xs);\n}\nfn main() : i32 {\n    let a : i64[] = malloc<i64>(4);\n    return mid(a) as i32;\n}\n",
        )
        .expect("the guard program analyses");
        assert_eq!(stored_params(&program, "mid"), vec![false]);
        assert_eq!(stored_params(&program, "peek"), vec![false]);
    }
}
