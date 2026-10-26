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

use super::run::FieldRef;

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
    ///   retention proof this gate needs and cannot derive itself, which is why
    ///   `p.a.method()` is refused outright — and refusing it is what makes the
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
                    (
                        _,
                        HirTypeDef::Enum { .. }
                        | HirTypeDef::Exception { .. }
                        | HirTypeDef::Alias { .. }
                        | HirTypeDef::Trait { .. },
                    ) => None,
                }
            }
            HirCallTarget::Constructor(_)
            | HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Import(_)
            | HirCallTarget::Builtin(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Indirect(_) => None,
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
            // `p?.a` is refused wherever it sits, where a plain `p.a` is admitted in a
            // receiver: the null-guarded read loads the field into a slot and hands the
            // value back, so the child is materialised even when only reached through.
            HirExprKind::SafeField(f) => {
                self.refuse((f.origin, f.index));
                self.reach_through(&f.receiver);
            }
            // A literal `T { a: … }` writes its fields outside any `Assign`, so the write
            // rule applies; it cannot fire on a candidate (**E0741** refuses class
            // brace-init), but relaxing E0741 would open a silent use-after-free.
            HirExprKind::StructInit(s) => {
                for f in &s.fields {
                    self.note_write(s.ty, f.index, &f.value);
                    self.as_value(&f.value);
                }
            }
            // A call is judged per argument against the callee's own stamped facts, not
            // by a blunt rule reading every argument as a value somebody might keep —
            // under which `p.a.method()`, the receiver being argument zero, refuses the
            // field. An unresolvable callee answers `false`, that blunt rule's answer exactly.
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
            // The one write shape that can be admitted, judged here because only the
            // assignment knows the value the field is given; its target is handled inline
            // rather than through `visit_lvalue`, which refuses every field write it sees.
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
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => {
                let saved = mem::replace(&mut self.in_receiver, false);
                walk_hir_expr(self, expr);
                self.in_receiver = saved;
            }
        }
    }

    fn visit_stmt(&mut self, stmt: &axle_hir::HirStmt) {
        // The synthesised destructor frees each owned field, reading it as a value.
        // Refusing on that read would refuse every field the feature targets; the
        // release is not an observation but the operation inlining deletes.
        //
        // Both shapes of that release are the same operation: a non-class pointee by
        // `Free`, a class-typed one by `DropOwnedObject` — the difference names the
        // allocator, not the release. Matching only the first refused most children.
        let released = match &stmt.kind {
            HirStmtKind::Free(expr) => Some(expr),
            HirStmtKind::DropOwnedObject { ptr, .. } | HirStmtKind::DropTraitObject { ptr, .. } => {
                Some(ptr)
            }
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
