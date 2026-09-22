//! What the program actually does with a candidate field.
//!
//! Entry: the candidate map from [`super::gate`] and every function body.
//! Exit: the two sets [`super::run`] intersects — fields given a freshly
//! allocated child, and fields observed a way that hands their address to
//! somebody.
//!
//! The whole walk turns on one bit, `in_receiver`: a candidate may be *reached
//! through* and may not be *materialised*, and every arm below either sets
//! that bit or answers to it.

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, HirVisit};
use axle_hir::{
    visitor, FunctionId, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirFunctionKind,
    HirLValue, HirProgram, HirStmtKind, HirTypeDef, TypeId,
};

use super::FieldRef;

/// What the walk concluded: the fields given a fresh child, and the fields
/// handed to somebody. Returned together because the decision needs both and
/// neither half means anything alone.
pub(super) struct Observed {
    pub(super) initialised: HashSet<FieldRef>,
    pub(super) disqualified: HashSet<FieldRef>,
}

/// Walk every function body once, judging each candidate field.
pub(super) fn observe(
    program: &axle_hir::HirProgram,
    candidates: &HashMap<FieldRef, TypeId>,
) -> Observed {
    let mut scan = UseScan {
        program,
        candidates,
        in_receiver: false,
        dtor_of: None,
        initialised: HashSet::new(),
        disqualified: HashSet::new(),
    };
    for function in program.functions.iter() {
        scan.enter(function);
    }
    Observed {
        initialised: scan.initialised,
        disqualified: scan.disqualified,
    }
}

/// The whole-program walk: which candidate fields are initialised the one way
/// that is admissible, and which are observed a way that is not.
struct UseScan<'a> {
    /// Read for the two callee facts an argument's admissibility rests on —
    /// `nocapture` on the parameter and `no_free` on the function.
    program: &'a HirProgram,
    candidates: &'a HashMap<FieldRef, TypeId>,
    /// Whether the expression being visited sits in the receiver position of a
    /// field access — the one place a candidate field may be read, because
    /// reaching *through* a child never hands its address to anyone.
    in_receiver: bool,
    /// The class whose destructor is being walked, if any. Its synthesised body
    /// reads each owned field in order to `free` it, and that read is the one
    /// materialisation of a child that inlining does not have to fear — it is
    /// the teardown the inlining *removes*.
    dtor_of: Option<TypeId>,
    initialised: HashSet<FieldRef>,
    disqualified: HashSet<FieldRef>,
}

impl UseScan<'_> {
    /// Walk one function body, remembering whether it is a destructor.
    fn enter(&mut self, function: &HirFunction) {
        self.dtor_of = match function.kind {
            HirFunctionKind::Destructor { class, .. } => Some(class),
            _ => None,
        };
        self.in_receiver = false;
        self.visit_block(&function.body);
        self.dtor_of = None;
    }

    /// Whether `expr` is this destructor releasing one of its own class's
    /// fields — `free(self.f)` inside `C::__dtor`, where `f` is declared by
    /// `C`. Narrow on purpose: a destructor that hands the child anywhere else
    /// is observing it, and a user-written `drop()` can do exactly that.
    fn is_own_field_release(&self, expr: &HirExpr) -> bool {
        matches!(&expr.kind, HirExprKind::Field(f) if self.dtor_of == Some(f.origin))
    }

    /// Visit an expression that is only ever reached *through* — a field
    /// access's receiver. Nothing here materialises the inner value.
    fn reach_through(&mut self, expr: &HirExpr) {
        let saved = mem::replace(&mut self.in_receiver, true);
        self.visit_expr(expr);
        self.in_receiver = saved;
    }

    /// Visit an expression whose value is consumed by something that may keep
    /// it.
    fn as_value(&mut self, expr: &HirExpr) {
        let saved = mem::replace(&mut self.in_receiver, false);
        self.visit_expr(expr);
        self.in_receiver = saved;
    }

    /// Whether argument `i` of `target` may hold a candidate field's address
    /// without that address outliving the call.
    ///
    /// Two facts, both already proved elsewhere and both conservative by
    /// default, so an unresolvable callee — a trait dispatch, an indirect call,
    /// a native shim with no body — answers `false`:
    ///
    /// * **`nocapture` on the parameter** (`hir_analyses::param_ref_attrs`):
    ///   no copy of the pointer outlives the call. This is precisely the
    ///   retention proof this gate used to say it did not have, which is why
    ///   `p.a.method()` was refused outright — and refusing it is what made the
    ///   whole feature miss a composition root, the one shape it exists for.
    /// * **`no_free` on the callee** (`hir_analyses::nofree`): the call frees
    ///   nothing, transitively. Needed on top, because `nocapture` permits a
    ///   callee to `free` the very pointer it was handed — it did not *keep* a
    ///   copy, it destroyed the object. Against a pointer field that is a
    ///   double-free the program already had; against a sub-object it is a
    ///   `free` of an interior pointer, which is worse and new.
    fn arg_may_be_borrowed(&self, target: &HirCallTarget, i: usize) -> bool {
        let Some(fid) = self.callee(target) else {
            return false;
        };
        let Some(callee) = self.program.functions.get(fid.0 as usize) else {
            return false;
        };
        let frees = !self
            .program
            .purity
            .get(&fid)
            .map(|p| p.no_free)
            .unwrap_or(false);
        if frees {
            return false;
        }
        callee.params.get(i).is_some_and(|p| p.abi_attrs.nocapture)
    }

    /// The concrete function a call runs, or `None` when this pass cannot name
    /// one. A trait method, an indirect call and a builtin all answer `None` —
    /// there is no single body whose facts would apply.
    fn callee(&self, target: &HirCallTarget) -> Option<FunctionId> {
        match target {
            HirCallTarget::Function(fid) => Some(*fid),
            HirCallTarget::Method { class, method } => {
                match self.program.types.iter().find(|(t, _)| t == class)? {
                    (_, HirTypeDef::Class { methods, .. })
                    | (_, HirTypeDef::Struct { methods, .. }) => {
                        methods.get(method.0 as usize).copied()
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Refuse a field, whatever else the program does with it.
    fn refuse(&mut self, field: FieldRef) {
        if self.candidates.contains_key(&field) {
            self.disqualified.insert(field);
        }
    }

    /// Record an admissible write: the field is given a **freshly allocated**
    /// child, so nothing else can already hold it.
    ///
    /// Deliberately not "the write is in the parent's constructor": by the time
    /// this analysis runs, `ctor_inline` has spliced many constructors into
    /// their call sites, and the write that initialises a field frequently sits
    /// in the function that built the parent. Requiring the constructor refused
    /// the exact shape the feature targets — which is how this clause was found.
    fn note_write(&mut self, origin: TypeId, index: u32, value: &HirExpr) {
        let field = (origin, index);
        let fresh = matches!(
            value.kind,
            HirExprKind::HeapAlloc(_) | HirExprKind::StackAlloc(_) | HirExprKind::ArenaAlloc(_)
        );
        if fresh {
            self.initialised.insert(field);
        } else {
            self.refuse(field);
        }
    }
}

impl HirVisit for UseScan<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Field(f) => {
                if !self.in_receiver {
                    // Materialised as a value: somebody may keep this address.
                    self.refuse((f.origin, f.index));
                }
                // The receiver of a field access is only ever reached
                // *through*, so descending with the flag set is what admits
                // `p.a.value` while refusing `f(p.a)`.
                self.reach_through(&f.receiver);
            }
            // `p?.a` — refused whatever position it sits in, where a plain
            // `p.a` is admitted in a receiver's. The null-guarded read does
            // not reach through: it loads the field into a slot and hands the
            // slot's value back as a `Nullable<C>`, so the child's address is
            // materialised even when the result is only reached through in
            // turn. A sub-object has no address to load, which is the whole
            // point — and reaching this arm at all means somebody wrote `?.`
            // on a field that cannot be null, so the cost of refusing is an
            // allocation on a shape that was already asking a question it
            // knew the answer to.
            HirExprKind::SafeField(f) => {
                self.refuse((f.origin, f.index));
                self.reach_through(&f.receiver);
            }
            // A literal `T { a: …, b: … }` initialises its fields outside any
            // `Assign`, so the write rule is applied here too — the value
            // decides, exactly as it does for `p.a = …`.
            //
            // It cannot fire on a candidate today: **E0741** refuses
            // brace-initialisation of a class, and only a class hosts a
            // candidate field. That is the whole reason this arm is written
            // rather than left out — the clause the gate depends on lives in
            // a diagnostic, not here, and a relaxation of E0741 would
            // otherwise open a silent use-after-free: a field seeded with a
            // borrowed child by a literal and given a fresh one by an
            // assignment elsewhere would pass on the assignment alone, and
            // inlining would move an object out from under whoever the
            // literal took it from.
            HirExprKind::StructInit(s) => {
                for f in &s.fields {
                    self.note_write(s.ty, f.index, &f.value);
                    self.as_value(&f.value);
                }
            }
            // A call is where the blunt rule used to sit: every argument was a
            // value somebody might keep, so `p.a.method()` — the receiver is
            // argument zero — refused the field. Per argument now, against the
            // callee's own stamped facts. An unresolvable callee answers
            // `false` for every position, which is the old behaviour exactly.
            HirExprKind::Call(c) => {
                for (i, arg) in c.args.iter().enumerate() {
                    if self.arg_may_be_borrowed(&c.target, i) {
                        self.reach_through(arg);
                    } else {
                        self.as_value(arg);
                    }
                }
                // An indirect call's callee expression is itself a value: a
                // function held in a field is not reached through.
                if let HirCallTarget::Indirect(callee) = &c.target {
                    self.as_value(callee);
                }
            }
            // The one write shape that can be admitted, judged here because
            // only the assignment knows the value the field is given. Its
            // target is handled inline rather than through `visit_lvalue`,
            // which refuses every field write it sees precisely because it
            // cannot see the value.
            HirExprKind::Assign(a) => {
                if let HirLValue::Field {
                    receiver,
                    index,
                    origin,
                    ..
                } = &a.target
                {
                    self.note_write(*origin, *index, &a.value);
                    self.reach_through(receiver);
                } else {
                    self.visit_lvalue(&a.target);
                }
                self.as_value(&a.value);
            }
            // Every other form consumes its operands as values.
            _ => {
                let saved = mem::replace(&mut self.in_receiver, false);
                walk_hir_expr(self, expr);
                self.in_receiver = saved;
            }
        }
    }

    fn visit_stmt(&mut self, stmt: &axle_hir::HirStmt) {
        // The synthesised destructor frees each owned field, which reads it as
        // a value. Refusing on that read would refuse every field the feature
        // targets — a container owning children is exactly what earns a
        // destructor. The release is not an observation: it is the operation
        // inlining deletes, since a sub-object is freed with its parent.
        //
        // Both shapes of that release are the same operation: a field whose
        // pointee is not a class is released by `Free`, one whose pointee is a
        // class by `DropOwnedObject` — the difference names the allocator, not
        // whether the statement is a release. Matching only the first refused
        // every class-typed child, which is the majority of what a container
        // owns.
        let released = match &stmt.kind {
            HirStmtKind::Free(expr) => Some(expr),
            HirStmtKind::DropOwnedObject { ptr, .. } => Some(ptr),
            _ => None,
        };
        if let Some(expr) = released {
            if self.is_own_field_release(expr) {
                self.reach_through(expr);
                return;
            }
        }
        visitor::walk_hir_stmt(self, stmt);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        if let HirLValue::Field {
            receiver,
            index,
            origin,
            ..
        } = lvalue
        {
            // Reached by any route other than the plain assignment above — a
            // compound assignment, an increment, a nested target. Each writes
            // the field through a path this analysis has not proved is the
            // single initialising one, so the field is refused.
            self.refuse((*origin, *index));
            self.reach_through(receiver);
            return;
        }
        let saved = mem::replace(&mut self.in_receiver, false);
        walk_hir_lvalue(self, lvalue);
        self.in_receiver = saved;
    }
}
