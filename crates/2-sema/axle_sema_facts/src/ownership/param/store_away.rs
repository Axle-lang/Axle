//! Which parameters a callee **stores somewhere that outlives the call**.
//!
//! The declared convention alone misanswers `OwnershipFacts::retains_arg`: `own`
//! retains and `borrowed` does not is true of the *right to release*, not of what
//! happens to the value. A callee writing a borrowed parameter into a field keeps
//! it silently, and the caller's teardown releases a buffer the object still
//! points at:
//!
//! ```axle
//! class Box { pub(file) data : i64[]; constructor(data : i64[]) { self.data = data; } }
//! fn keep(mut bx : Box, xs : i64[]) { bx.data = xs; }   // `xs` outlives the call
//! ```
//!
//! # Which way it runs conservative
//!
//! `true` costs a leak at worst; `false` makes the caller release a block the
//! callee still holds, a double free landing on an innocent line.
//!
//! So **anything unrecognised widens the set**: a store target is matched by
//! what it is *not* (a plain local), both halves of a store are followed (a
//! value reaches a field through a binding or a cast as often as bare), and a
//! callee this pass cannot **name** (a vtable slot, a function value, a
//! cross-module import) marks its arguments retained. Only a compiler intrinsic
//! is dropped, since it enters no Axle body.
//!
//! # Two stages
//!
//! Each body settles what it can alone and records the argument positions it
//! forwards a parameter into. Those edges over `(function, parameter)` pairs
//! are flattened to node numbers by [`ParamIndex`] (the kernel driver never
//! learns what a node stands for, R-09) and saturated by
//! `dataflow::propagate_joined`, from the callee's parameter to the caller's,
//! the direction inheritance flows.
//!
//! The label is a [`Keep`], not a bit: an owned buffer is taken, a `Shared<T>` is
//! only co-owned, and a consumer on the boolean would reject every
//! `Shared`-storing constructor (see [`super::keep`]).

use std::collections::{BTreeSet, HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, LocalId, ParamId, TypeId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_kernel::dataflow::{propagate_joined, ExpansionCap, Unsettled};

use crate::call::param_index::{param_flow_graph, ParamIndex};
use crate::call::resolve::{
    resolve_alloc, resolve_target, CtorIndex, FunctionIndex, ALLOC_SELF_OFFSET,
};
use crate::call::trait_rows::TraitRows;
use crate::place::escape::trivial_struct_types;

use super::keep::Keep;

mod forward;
mod launch;
mod payload_transfer;
mod target;

/// `FunctionId.0` → parameter index → the rung of what the callee does with
/// that parameter once it outlives the call.
pub(crate) type StoreAwayTable = Vec<Vec<Keep>>;

/// Derive the table for the whole program.
///
/// Each body is scanned alone for the parameters it parks past the call and the
/// argument positions it forwards a parameter into; the second stage saturates
/// that over the forwarding edges, so a parameter handed to a retaining callee is
/// retained here too.
///
/// `trait_rows` names the bodies a trait slot can run, so a parameter handed
/// through one inherits what each implementer does with it.
pub(crate) fn build(program: &HirProgram, trait_rows: &TraitRows) -> StoreAwayTable {
    let tables = ScanTables::build(program, trait_rows);
    let functions = FunctionIndex::new(program);
    let index = ParamIndex::new(program);
    let Ok(mut edges) = param_flow_graph(&index) else {
        // No edge is trustworthy without one node per parameter: everything reads
        // `Retained`, which leaks rather than double-frees (`Sole` would consume on
        // an unsupported claim).
        return program
            .functions
            .iter()
            .map(|f| vec![Keep::Retained; f.params.len()])
            .collect();
    };
    let mut seeds: Vec<(u32, Keep)> = Vec::new();

    for (fid, f) in program.functions.iter().enumerate() {
        let mut scan = Scan::new(f.params.len(), program, &tables)
            .with_payload_binders(f)
            .with_imported_keeps(f);
        scan.walk_until_aliases_settle(f);
        for (param, &keep) in scan.stored.iter().enumerate() {
            if keep.retains() {
                if let Some(n) = index.of(fid, param) {
                    seeds.push((n as u32, keep));
                }
            }
        }

        // The edge runs callee → our parameter (`add_edge(from, to)` makes `to`
        // inherit). `forwards` names its callee by id and `ParamIndex` is
        // positional, so the conversion goes through `FunctionIndex`, not dense
        // ids. The refusals below are unreachable but written out, since a dropped
        // edge is a retention nobody learns.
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

    // The kernel owns propagation; what a node means and which edge inherits stay here.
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
        ExpansionCap::RECOMMENDED,
    );
    // A keep says what a call *may* hold on to, so a join that did not settle
    // is answered by its over-approximation, never by a weaker rung.
    let labels = labels.unwrap_or_else(Unsettled::over_approximation);
    index.explode_labels(&labels)
}

/// A frame slot a value can be parked in on its way to the store.
///
/// A [`LocalId`] and a [`ParamId`] index disjoint spaces; a map keyed on the
/// raw integer would answer about local 3 what was proven about parameter 3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Slot {
    /// A `let` binding of the callee.
    Local(LocalId),
    /// A parameter slot the callee writes to (`ys = xs;`).
    Param(ParamId),
}

/// One forwarding edge: a parameter of *this* body reaching a callee's.
///
/// Named, not a `(FunctionId, usize, u32)`, whose two parameter positions in
/// different functions would be told apart only by order.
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
    /// The parameters each frame slot may hold; the commonest way a parameter
    /// reaches a field unspelled at the store.
    aliases: HashMap<Slot, BTreeSet<ParamId>>,
    /// Whether the round added an alias, which is what a walk reads back.
    aliases_grew: bool,
    /// One per argument position this body forwards a parameter into.
    forwards: Vec<Forward>,
    /// The shared call-site resolver every interprocedural pass reads, so none
    /// disagrees about which body a site enters.
    program: &'a HirProgram,
    ctors: &'a CtorIndex,
    /// The bodies a trait slot can run, which turn a call through one into
    /// forwarding edges.
    trait_rows: &'a TraitRows,
    /// The local binders whose declared type owns a resource
    /// ([`HirType::enum_payload_owns_resource`](axle_hir_core::ty::HirType::enum_payload_owns_resource))
    /// — the only arm values whose yield takes a payload out of its enum.
    payload_binders: HashSet<LocalId>,
    /// The receiver's parameter, so a `self` scrutinee names the parameter it
    /// is, as a bare `Param` does.
    self_param: Option<ParamId>,
    /// Each local's declared type, so a field store can tell a struct **value**
    /// — a frame aggregate — from storage the call can reach.
    local_tys: HashMap<LocalId, &'a HirType>,
    /// Each parameter's declared type, for the same question about a parameter
    /// or a `self` receiver.
    param_tys: Vec<&'a HirType>,
    /// The struct value types with no registered teardown. A value of one dies
    /// with the frame; a struct in a type outside this set owns what it holds,
    /// so a write into its field outlives the call. The set is
    /// [`trivial_struct_types`], the same fact the escape analysis reads.
    trivial_structs: &'a HashSet<TypeId>,
}

/// The program-wide inputs every body's [`Scan`] reads and none writes.
///
/// Built once per [`build`]: both answers depend on the whole program (a
/// destructor anywhere changes which structs are trivial), so deriving them
/// inside each body's scan made the pass quadratic in the function count.
struct ScanTables<'r> {
    ctors: CtorIndex,
    trivial_structs: HashSet<TypeId>,
    trait_rows: &'r TraitRows,
}

impl<'r> ScanTables<'r> {
    fn build(program: &HirProgram, trait_rows: &'r TraitRows) -> Self {
        Self {
            ctors: CtorIndex::build(program),
            trivial_structs: trivial_struct_types(program),
            trait_rows,
        }
    }
}

impl<'a> Scan<'a> {
    fn new(params: usize, program: &'a HirProgram, tables: &'a ScanTables<'a>) -> Self {
        Self {
            stored: vec![Keep::Nothing; params],
            aliases: HashMap::new(),
            aliases_grew: false,
            forwards: Vec::new(),
            program,
            ctors: &tables.ctors,
            trait_rows: tables.trait_rows,
            payload_binders: HashSet::new(),
            self_param: None,
            local_tys: HashMap::new(),
            param_tys: Vec::new(),
            trivial_structs: &tables.trivial_structs,
        }
    }

    /// Start each parameter at what the build that compiled the body derived
    /// ([`HirParameter::body_keep`](axle_hir::program::HirParameter::body_keep)). A
    /// declaration with no body here has nothing else to be read from, and a
    /// row left at `Nothing` is the claim "the callee does not keep this".
    fn with_imported_keeps(mut self, f: &HirFunction) -> Self {
        for (stored, param) in self.stored.iter_mut().zip(&f.params) {
            *stored = stored.join(Keep::imported(param.body_keep));
        }
        self
    }

    /// Seed the binders whose declared type owns a payload — the arm values
    /// whose yield takes a payload out of its enum — and the receiver slot a
    /// `self` scrutinee names.
    fn with_payload_binders(mut self, f: &'a HirFunction) -> Self {
        self.payload_binders = f
            .locals
            .iter()
            .filter(|local| local.ty.enum_payload_owns_resource())
            .map(|local| local.id)
            .collect();
        self.self_param = f.receiver_param();
        self.param_tys = f.params.iter().map(|p| &p.ty).collect();
        self.local_tys = f.locals.iter().map(|local| (local.id, &local.ty)).collect();
        self
    }

    /// Walk `f`'s body until a round adds no alias.
    ///
    /// The alias table is the only thing a walk reads back: a store seen
    /// before the binding it reads misses the parameters that binding holds.
    /// A round that adds no alias saw the complete table at every node, so
    /// what it stored and the edges it recorded are final; the edges are
    /// cleared first because an earlier round recorded them under less.
    ///
    /// **No round cap, deliberately**: a cap would stop at a table *smaller*
    /// than the truth, a retention never learned and then released twice.
    /// The table only gains entries, so the body's bindings bound the rounds.
    fn walk_until_aliases_settle(&mut self, f: &HirFunction) {
        loop {
            self.aliases_grew = false;
            self.forwards.clear();
            walk_hir_block(self, &f.body);
            if !self.aliases_grew {
                break;
            }
        }
    }

    /// Raise one of *this* body's parameters to `keep`.
    ///
    /// The rung is **joined**, not assigned: a parameter parked as a co-owned
    /// `Shared` and as an owned buffer is consumed, and the second store must not
    /// lower what the first proved.
    ///
    /// An out-of-range `param` is unreachable (`stored` is sized `f.params.len()`
    /// and every id came from this body) and checked rather than indexed, since
    /// dropping it would leave `Nothing`, the double-free direction.
    fn mark_stored(&mut self, param: ParamId, keep: Keep) {
        if let Some(slot) = self.stored.get_mut(param.0 as usize) {
            *slot = slot.join(keep);
        }
    }

    /// The parameters `value` **is**, following forms that carry a value
    /// unchanged; one that computes a new value yields nothing.
    ///
    /// Neither carrier family is spelled here: the wrappers come from
    /// [`HirExpr::peel_transparent`] and the value-out branches from
    /// `ControlFlowRef::for_each_branch`, both total. A hand-kept list leaves a
    /// value-position `match` unfollowed, answering `false`, the double-free
    /// direction.
    fn params_carried_by(&self, value: &HirExpr, out: &mut BTreeSet<ParamId>) {
        let value = value.peel_transparent();
        match &value.kind {
            HirExprKind::Param(id) => {
                out.insert(*id);
                self.extend_from_slot(Slot::Param(*id), out);
            }
            HirExprKind::Local(id) => self.extend_from_slot(Slot::Local(*id), out),
            HirExprKind::SelfExpr => {
                if let Some(id) = self.self_param {
                    out.insert(id);
                }
            }
            // Safe as a default only because both carrier sets are closed: a new
            // wrapper breaks `peel_transparent`, a new control-flow variant
            // `ControlFlowRef`.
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
            self.aliases_grew |= known.insert(p);
        }
    }

    /// Record a store of `value` into `target`. A target outliving the call marks
    /// every parameter the value carries; a frame slot records the alias so a later
    /// store through it is seen. A parameter slot carries a value as a local does
    /// (`ys = xs;` then `bx.data = ys` parks `xs`).
    fn note(&mut self, target: &HirLValue, value: &HirExpr) {
        match target {
            HirLValue::Local(id) => return self.bind(Slot::Local(*id), value),
            HirLValue::Param(id) => return self.bind(Slot::Param(*id), value),
            _ => {}
        }
        if !self.target_outlives(target) {
            return;
        }
        let mut carried = BTreeSet::new();
        self.params_carried_by(value, &mut carried);
        // The rung comes from the **stored** value's type, not the peeled
        // form's, which a cast may have changed.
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
            // Retained here too if the callee retains it; this body alone cannot say.
            HirExprKind::Call(c) => {
                let edge = resolve_target(self.program, self.ctors, &c.target);
                self.note_call(edge, &c.args)
            }
            HirExprKind::Match(m) => self.note_arm_value_transfer(m),
            // `new Class(args)` enters the constructor (parameter 0 is the receiver).
            // The default arm, not a list: `resolve_alloc` answers every tier, so a
            // fifth tier arrives here instead of a silently missing edge.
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
/// **Everything else is assumed to survive** (a field, an element, a global, a
/// deref, any lvalue added later): an unrecognised shape must read as "escapes",
/// since guessing the other way is a double free. Read here and by the ownership
/// walk (where the same place makes the store a move), so the two cannot disagree
/// about which stores outlive a frame.
pub fn outlives_the_binding(target: &HirLValue) -> bool {
    !matches!(target, HirLValue::Local(_) | HirLValue::Param(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::analyze_code;

    /// The hand-built scans below exercise the intra-procedural half, which
    /// resolves no call target: an empty program is the whole callee universe.
    fn empty_program() -> HirProgram {
        HirProgram::default()
    }
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId, ParamId, TypeId};
    use axle_hir_core::ty::{ArraySize, HirType};
    use axle_hir_core::verdict::{AccessBytes, BodyKeep};

    use axle_hir::program::HirParameter;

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

    /// A declaration with no body starts from what its own build derived: the
    /// stamp is the only reading there is, and a row left at `Nothing` tells
    /// the caller to release a buffer the callee stored.
    #[test]
    fn test_build_seeds_a_bodiless_declaration_from_its_exported_keeps() {
        let mut program = empty_program();
        let stamped = |keep: BodyKeep| HirParameter {
            body_keep: keep,
            ..Default::default()
        };
        let declaration = program.push_function(HirFunction {
            is_native: true,
            params: vec![
                stamped(BodyKeep::Nothing),
                stamped(BodyKeep::Sole),
                stamped(BodyKeep::Retained),
            ],
            ..Default::default()
        });
        let table = build(&program, &TraitRows::default());
        assert_eq!(
            table[declaration.0 as usize],
            vec![Keep::Nothing, Keep::Sole, Keep::Retained]
        );
    }

    /// A field store of a parameter that carries ownership is seen, and at the
    /// rung its type proves. The contrast is the local store just below, which
    /// is the same shape reaching a slot the call ends with.
    #[test]
    fn test_scan_marks_a_parameter_written_into_a_field() {
        let program = empty_program();
        let rows = TraitRows::default();
        let tables = ScanTables::build(&program, &rows);
        let mut scan = Scan::new(2, &program, &tables);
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
        let rows = TraitRows::default();
        let tables = ScanTables::build(&program, &rows);
        let mut scan = Scan::new(2, &program, &tables);
        scan.note(&field_target(), &param(1));
        assert_eq!(scan.stored, vec![Keep::Nothing, Keep::Nothing]);
    }

    #[test]
    fn test_scan_leaves_a_parameter_written_into_a_local_unmarked() {
        let program = empty_program();
        let rows = TraitRows::default();
        let tables = ScanTables::build(&program, &rows);
        let mut scan = Scan::new(2, &program, &tables);
        scan.note(&HirLValue::Local(LocalId::new(0)), &param(1));
        assert_eq!(scan.stored, vec![Keep::Nothing, Keep::Nothing]);
    }

    #[test]
    fn test_scan_ignores_a_store_whose_value_is_not_a_parameter() {
        let program = empty_program();
        let rows = TraitRows::default();
        let tables = ScanTables::build(&program, &rows);
        let mut scan = Scan::new(1, &program, &tables);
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
        let rows = TraitRows::default();
        let tables = ScanTables::build(&program, &rows);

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

        let mut takes = Scan::new(2, &program, &tables);
        takes.note(&field_target(), &buffer);
        assert_eq!(takes.stored, vec![Keep::Nothing, Keep::Sole]);

        let mut co_owns = Scan::new(2, &program, &tables);
        co_owns.note(&field_target(), &shared);
        assert_eq!(co_owns.stored, vec![Keep::Nothing, Keep::Retained]);
    }

    /// A parameter parked twice is read at the strongest rung either store
    /// proves. Lowering it back to the weaker one is how a call that consumed a
    /// binding reads as one that did not.
    #[test]
    fn test_scan_keeps_the_stronger_rung_when_a_parameter_is_parked_twice() {
        let program = empty_program();
        let rows = TraitRows::default();
        let tables = ScanTables::build(&program, &rows);
        let mut scan = Scan::new(2, &program, &tables);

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
fn keep(mut bx : Box, xs : i64[]) : void {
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
    var buf : i64[] = new i64[2];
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
fn keep(mut bx : Box, xs : i64[]) : void {
    var t : i64[] = xs;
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
fn keep(mut bx : Box, xs : i64[]) : void {
    var a : i64[] = xs;
    var b : i64[] = a;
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
fn record(mut bx : Box, xs : i64[]) : void {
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
fn keep(mut bx : Box, xs : i64[], k : i64) : void {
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
fn keep(mut bx : Box, xs : i64[], ys : i64[]) : void {
    var curYs = ys;
    curYs = xs;
    bx.data = curYs;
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
    var a : i64[] = new i64[2];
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
fn park(mut bx : Box, xs : i64[]) : void {
    bx.data = xs;
}
fn middle(mut bx : Box, ys : i64[]) : void {
    park(mut bx, ys);
}
fn outer(mut bx : Box, zs : i64[]) : void {
    middle(mut bx, zs);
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
fn park(mut bx : Box, xs : i64[], n : i64) : void {
    if (n <= 0) {
        bx.data = xs;
    } else {
        park(mut bx, xs, n - 1);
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
fn start(own h : Holder) : Future<i64> { return spawn read(h); }
fn startShared(h : Shared<Holder>) : Future<i64> { return spawn readShared(h); }
fn startNumber(n : i64) : Future<i64> { return spawn readNumber(n); }
fn startBuffer(own xs : i32[]) : Future<i64> { return spawn readBuffer(xs); }
fn forward(own h : Holder) : Future<i64> { return start(own h); }
";

    /// A task reads the object it was launched on for its whole run, so the
    /// parameter handed to a `spawn` is kept past the call: `Retained`, never
    /// `Sole` — the task takes the object by `own` at the launch, not by a
    /// store the table would prove.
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
        let table = build(program, &TraitRows::of(program));
        let idx = program
            .functions
            .iter()
            .position(|f| f.name == name)
            .unwrap_or_else(|| panic!("the guard program declares no `{name}`"));
        table[idx].clone()
    }

    /// A trait slot is the join of its implementers. `Box::take` parks `xs` in a
    /// field, so `mid` retains what it hands the slot: `main` would otherwise
    /// release a buffer the receiver's teardown frees too.
    #[test]
    fn test_build_a_trait_slot_retains_what_an_implementer_parks() {
        let program = analyze_code(
            "trait Sink {
    fn take(mut self, xs : i64[]);
}
class Box : Sink {
    data : i64[];
    constructor() {
        self.data = new i64[1];
    }
    fn take(mut self, xs : i64[]) {
        self.data = xs;
    }
}
fn mid(mut s : Sink, xs : i64[]) {
    s.take(xs);
}
fn main() : i32 {
    var a : i64[] = new i64[4];
    var b : Box = new Box();
    mid(mut b, a);
    return 0;
}
",
        )
        .expect("the guard program analyses");
        assert_eq!(
            stored_params(&program, "mid"),
            vec![false, true],
            "the receiver is only read, the buffer is parked by the one implementer"
        );
    }

    /// The other half: when every implementer only reads, the slot keeps
    /// nothing, so a caller of `measure` still owns the object it lent.
    #[test]
    fn test_build_a_trait_slot_every_implementer_reads_retains_nothing() {
        let program = analyze_code(
            "trait Shape {
    fn area(self) : i64;
}
class Circle : Shape {
    r : i64;
    constructor(r : i64) {
        self.r = r;
    }
    pub fn area(self) : i64 {
        return self.r * self.r;
    }
}
class Square : Shape {
    side : i64;
    constructor(side : i64) {
        self.side = side;
    }
    pub fn area(self) : i64 {
        return self.side * self.side;
    }
}
fn measure(s : Shape) : i64 {
    return s.area();
}
fn main() : i32 {
    let c : Circle = new Circle(3);
    let q : Square = new Square(2);
    return (measure(c) + measure(q)) as i32;
}
",
        )
        .expect("the guard program analyses");
        assert_eq!(stored_params(&program, "measure"), vec![false]);
    }

    /// A receiver is an argument like another: an implementer that stores
    /// `self` in a longer-lived object keeps it, and the slot says so even
    /// when a second implementer only reads.
    #[test]
    fn test_build_a_trait_slot_retains_a_receiver_one_implementer_parks() {
        let program = analyze_code(
            "trait Shape {
    fn area(self, mut reg : Registry) : i64;
}
class Registry {
    pub last : Circle | null;
    constructor() {
        self.last = null;
    }
}
class Circle : Shape {
    pub r : i64;
    constructor(r : i64) {
        self.r = r;
    }
    pub fn area(self, mut reg : Registry) : i64 {
        reg.last = self;
        return self.r;
    }
}
class Dot : Shape {
    constructor() {}
    pub fn area(self, mut reg : Registry) : i64 {
        return 0;
    }
}
fn measure(s : Shape, mut reg : Registry) : i64 {
    return s.area(reg);
}
fn main() : i32 {
    let reg : Registry = new Registry();
    let c : Circle = new Circle(3);
    return measure(c, mut reg) as i32;
}
",
        )
        .expect("the guard program analyses");
        assert_eq!(
            stored_params(&program, "measure"),
            vec![true, false],
            "the receiver outlives the call through `Circle::area`"
        );
    }

    /// A slot whose implementer set is empty is not a proof over zero bodies:
    /// the argument is retained where it stands.
    #[test]
    fn test_build_a_trait_slot_nobody_implements_retains_the_argument() {
        let program = analyze_code(
            "trait Sink {
    fn take(mut self, xs : i64[]);
}
fn mid(mut s : Sink, xs : i64[]) {
    s.take(xs);
}
",
        )
        .expect("the guard program analyses");
        assert_eq!(stored_params(&program, "mid"), vec![true, true]);
    }

    /// A struct value lives in the callee's frame. `Line { src: line }` copies
    /// the caller's string into a temporary the callee reads and drops; the
    /// struct owns nothing, so the copy never releases it. Marking it retained
    /// made every caller leak the whole text it parsed.
    #[test]
    fn test_build_leaves_a_parameter_stored_in_a_local_trivial_struct_unmarked() {
        let src = "struct Line {
    pub src : string = \"\";
    pub start : i64 = 0;
    pub end : i64 = 0;
}
fn peek(line : string) : i64 {
    let after : Line = Line { src: line, start: 0, end: line.byteLength };
    return after.start;
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        assert_eq!(
            stored_params(&hir, "peek"),
            vec![false],
            "a trivially finalized struct value dies with the frame"
        );
    }

    /// The control: a **class** local is a pointer to heap storage. A field
    /// write through it mutates an object the frame may hand on, so the
    /// parameter is still retained.
    #[test]
    fn test_build_keeps_a_parameter_stored_through_a_local_class_marked() {
        let src = "class Box {
    pub data : i64[];
    constructor() { self.data = new i64[1]; }
}
fn keep(xs : i64[]) : void {
    var bx : Box = new Box();
    bx.data = xs;
}
";
        let hir = analyze_code(src).expect("the guard program must compile");
        assert_eq!(
            stored_params(&hir, "keep"),
            vec![true],
            "a write through a class local reaches heap storage"
        );
    }

    /// The mirror, so the widening cannot be read as "mark everything": a
    /// callee the resolver *does* name is answered from that callee's own row,
    /// and a body that only reads its parameter keeps it unretained.
    #[test]
    fn test_build_a_named_callee_that_only_reads_retains_nothing() {
        let program = analyze_code(
            "fn peek(xs : i64[]) : i64 {\n    return xs[0];\n}\nfn mid(xs : i64[]) : i64 {\n    return peek(xs);\n}\nfn main() : i32 {\n    var a : i64[] = new i64[4];\n    return mid(a) as i32;\n}\n",
        )
        .expect("the guard program analyses");
        assert_eq!(stored_params(&program, "mid"), vec![false]);
        assert_eq!(stored_params(&program, "peek"), vec![false]);
    }
}
