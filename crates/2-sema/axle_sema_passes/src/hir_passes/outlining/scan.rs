//! What a run of statements does, asked before it leaves its function.
//!
//! The scan records what the run reads from outside, what it writes (whole, or
//! through a field, an element or a bulk array store), what it declares, and
//! whether it does anything that cannot move: a `return` or `throw` out of it,
//! an `await`, a closure, a call that may throw, the address of a binding. Each
//! caller then applies its own admission rule to the same answer.
//!
//! Entry: a run of one function's statements, read only. Exit: the [`Scan`].
//! The two classifiers are exhaustive, so a new statement or expression kind is
//! refused until someone decides otherwise.

use std::collections::{BTreeSet, HashSet};

use axle_common::OwnershipKind;

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{
    ExprWrite, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue, RootBinding,
};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirForPattern, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use super::refusal::RunRefusal;

/// What a run reads from outside itself, in the order the new function takes
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in crate::hir_passes) enum Capture {
    /// The caller's receiver.
    SelfValue,
    /// A caller parameter.
    Param(ParamId),
    /// A caller local declared before the run.
    Local(LocalId),
}

/// A value that has no teardown: copying it into a parameter duplicates
/// nothing anyone must release.
pub(in crate::hir_passes) fn owns_nothing(program: &HirProgram, ty: &HirType) -> bool {
    ty.is_value_primitive() || program.is_inert_value_ty(ty)
}

/// What a run of statements reads from outside itself, writes, declares, and
/// whether it does anything that could not leave its function.
pub(in crate::hir_passes) struct Scan<'p> {
    program: &'p HirProgram,
    /// The caller's receiver parameter, read as the receiver however it is
    /// spelled.
    receiver: Option<ParamId>,
    /// The first thing the run does that cannot leave its function, if any.
    pub(in crate::hir_passes) refusal: Option<RunRefusal>,
    /// Whether the run allocates: what makes a region worth moving.
    pub(in crate::hir_passes) heavy: bool,
    pub(in crate::hir_passes) declared: HashSet<LocalId>,
    pub(in crate::hir_passes) read_locals: BTreeSet<LocalId>,
    /// Every local the run writes, through a field or an element or whole.
    pub(in crate::hir_passes) written_locals: HashSet<LocalId>,
    /// The locals the run assigns whole (`x = …`), a subset of
    /// `written_locals`: the others are written only through what they point
    /// at.
    pub(in crate::hir_passes) rebound_locals: HashSet<LocalId>,
    pub(in crate::hir_passes) read_params: BTreeSet<ParamId>,
    /// The parameters the run writes through their elements: each a `T[]`,
    /// whose value is the address of elements the caller's buffer holds.
    pub(in crate::hir_passes) written_params: HashSet<ParamId>,
    /// The caller's `T[]` parameters: a store through one of their elements
    /// lands in the buffer whichever function makes it.
    element_params: HashSet<ParamId>,
    pub(in crate::hir_passes) reads_self: bool,
    /// Locals a cleanup statement names directly rather than through an
    /// expression.
    pub(in crate::hir_passes) direct_locals: HashSet<LocalId>,
}

/// Whether a store replaces its binding whole (`x = …`) or writes through it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rebinds {
    Yes,
    No,
}

impl Rebinds {
    /// A store into a bare local or parameter replaces it; one into a field, an
    /// element or through a pointer writes inside what it already holds.
    fn of(lvalue: &HirLValue) -> Self {
        match lvalue {
            HirLValue::Local(_) | HirLValue::Param(_) => Rebinds::Yes,
            HirLValue::Field { .. }
            | HirLValue::Index { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => Rebinds::No,
        }
    }
}

impl<'p> Scan<'p> {
    /// The scan of `stmts`, a run of `f`'s body.
    pub(in crate::hir_passes) fn of(
        program: &'p HirProgram,
        f: &HirFunction,
        stmts: &[HirStmt],
    ) -> Self {
        let mut scan = Scan {
            program,
            receiver: f.receiver_param(),
            refusal: None,
            heavy: false,
            declared: HashSet::new(),
            read_locals: BTreeSet::new(),
            written_locals: HashSet::new(),
            rebound_locals: HashSet::new(),
            read_params: BTreeSet::new(),
            written_params: HashSet::new(),
            element_params: f
                .params
                .iter()
                .filter(|p| p.ty.is_dynamic_array())
                .map(|p| p.id)
                .collect(),
            reads_self: false,
            direct_locals: HashSet::new(),
        };

        for stmt in stmts {
            scan.visit_stmt(stmt);
        }
        scan
    }

    /// Whether the run does something that cannot leave its function.
    pub(in crate::hir_passes) fn is_refused(&self) -> bool {
        self.refusal.is_some()
    }

    /// Keep the first reason the run cannot move: the one read off the
    /// statement a reader meets first.
    fn refuse(&mut self, why: RunRefusal) {
        self.refusal.get_or_insert(why);
    }

    /// Every parameter the run reads, or writes through its elements.
    pub(in crate::hir_passes) fn touched_params(&self) -> BTreeSet<ParamId> {
        self.read_params
            .iter()
            .chain(self.written_params.iter())
            .copied()
            .collect()
    }

    /// A store into `root`: a local is written (and rebound, for a whole
    /// assignment). A parameter refuses, since an outer value reaches the new
    /// function by value and the write would land in the copy — unless it is a
    /// `T[]` written through an element: the copy is the address, and the
    /// element it reaches is the caller's.
    fn record_store(&mut self, root: Option<RootBinding>, rebinds: Rebinds) {
        match root {
            Some(RootBinding::Local(local)) => {
                self.written_locals.insert(local);

                if rebinds == Rebinds::Yes {
                    self.rebound_locals.insert(local);
                }
            }
            Some(RootBinding::Param(param)) => {
                let through_elements =
                    rebinds == Rebinds::No && self.element_params.contains(&param);
                match through_elements {
                    true => {
                        self.written_params.insert(param);
                    }
                    false => self.refuse(RunRefusal::WritesAParameter),
                }
            }
            None => {}
        }
    }

    /// The bindings a call may write through its arguments: the callee stores
    /// through a `mut` or `own` parameter, and that store lands in whatever the
    /// caller passed. A value handed to the new function by copy would take the
    /// write in the copy, so the argument's binding counts as written.
    ///
    /// A callee whose parameters cannot be paired with the arguments is read as
    /// writing every one of them.
    fn record_granted_arguments(&mut self, call: &HirCallExpr) {
        let callee = match &call.target {
            HirCallTarget::Function(_) | HirCallTarget::Method { .. } => {
                self.callee_of(&call.target)
            }
            HirCallTarget::Builtin(_) | HirCallTarget::VectorBuiltin { .. } => return,
            HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Constructor(_)
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => None,
        };

        let paired = callee.filter(|f| f.params.len() == call.args.len());
        for (position, argument) in call.args.iter().enumerate() {
            let granted = match paired.and_then(|f| f.params.get(position)) {
                Some(parameter) => parameter.ownership != OwnershipKind::Borrowed,
                None => true,
            };

            if granted {
                self.record_store(argument.root_binding(), Rebinds::No);
            }
        }
    }

    /// Whether a call through `target` may throw — a callee this pass cannot
    /// resolve may.
    fn may_throw(&self, target: &HirCallTarget) -> bool {
        match target {
            HirCallTarget::Builtin(_) | HirCallTarget::VectorBuiltin { .. } => false,
            HirCallTarget::Function(_) | HirCallTarget::Method { .. } => {
                self.callee_of(target).is_none_or(HirFunction::may_throw)
            }
            HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Constructor(_)
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => true,
        }
    }

    /// The body of the function a direct call enters, when it resolves to one.
    fn callee_of(&self, target: &HirCallTarget) -> Option<&'p HirFunction> {
        let program = self.program;
        program
            .resolve_call_fid(target)
            .and_then(|fid| program.try_function(fid))
    }

    /// What `expr` writes, when it is a write. A store into a field or an
    /// element writes its root binding, which the new function would receive by
    /// value. Taking the address of any place rooted at a binding, a field or
    /// element included, lets a later write land in the caller's copy: refused.
    fn record_write_of(&mut self, expr: &HirExpr) {
        match expr.kind.write() {
            Some(ExprWrite::Place(lvalue)) => {
                self.record_store(lvalue.root_binding(), Rebinds::of(lvalue));
            }
            Some(ExprWrite::AddrOf(place)) => {
                let is_self = matches!(place.kind, HirExprKind::SelfExpr);

                if is_self || place.root_binding().is_some() {
                    self.refuse(RunRefusal::TakesTheAddressOfABinding);
                }
            }
            None => {}
        }
    }

    /// What `expr` itself reads, allocates or refuses; its operands are the
    /// walk's.
    fn record_node(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Local(local) => {
                self.read_locals.insert(*local);
            }
            HirExprKind::Param(param) if Some(*param) == self.receiver => self.reads_self = true,
            HirExprKind::Param(param) => {
                self.read_params.insert(*param);
            }
            HirExprKind::SelfExpr => self.reads_self = true,
            HirExprKind::Call(call) => {
                if self.may_throw(&call.target) {
                    self.refuse(RunRefusal::CallMayThrow);
                }
                self.record_granted_arguments(call);
            }
            HirExprKind::StackAlloc(a)
            | HirExprKind::HeapAlloc(a)
            | HirExprKind::SharedAlloc(a) => {
                self.heavy = true;

                if a.ctor.emits_call() {
                    self.refuse(RunRefusal::ConstructorCall);
                }
            }
            HirExprKind::NewArray(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. } => self.heavy = true,
            // Captures the frame, suspends, or binds through a pattern.
            HirExprKind::ArenaAlloc(_) => self.refuse(RunRefusal::ArenaFrame),
            HirExprKind::Match(_) | HirExprKind::MatchType(_) => {
                self.refuse(RunRefusal::BindsThroughAPattern)
            }
            HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_) => self.refuse(RunRefusal::Suspends),
            HirExprKind::Lambda(_) | HirExprKind::Closure(_) | HirExprKind::EnvCapture(_) => {
                self.refuse(RunRefusal::CapturesAnEnvironment)
            }
            HirExprKind::Error => self.refuse(RunRefusal::Malformed),
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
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
            | HirExprKind::FnValue(_)
            | HirExprKind::Prefetch(_) => {}
        }
    }
}

impl HirVisit for Scan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                self.declared.insert(decl.local);
            }
            HirStmtKind::ForOf(for_of) => match &for_of.pattern {
                HirForPattern::Identifier(local) => {
                    self.declared.insert(*local);
                }
                HirForPattern::Destructure(locals) => self.declared.extend(locals.iter().copied()),
            },
            HirStmtKind::DropEnumPayload { local, .. } => {
                self.direct_locals.insert(*local);
            }
            HirStmtKind::DropClosureEnv { env_local, .. } => {
                self.direct_locals.insert(*env_local);
            }
            // A statement that leaves the region, unwinds from it, or names
            // something the new function would not have.
            HirStmtKind::Return(_) | HirStmtKind::Throw(_) => {
                self.refuse(RunRefusal::LeavesTheFunction)
            }
            HirStmtKind::TryCatch(_) | HirStmtKind::Synchronized(_) | HirStmtKind::Defer(_) => {
                self.refuse(RunRefusal::BoundToTheFrame)
            }
            HirStmtKind::SuperCall(_) => self.refuse(RunRefusal::SuperCall),
            HirStmtKind::NestedItem(_) => self.refuse(RunRefusal::NestedItem),
            HirStmtKind::Error => self.refuse(RunRefusal::Malformed),
            // A `break` / `continue` in a top-level region targets a loop the
            // region holds: the body's top level is inside none.
            HirStmtKind::Expression(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::Block(_) => {}
            // A bulk store writes its destination as surely as `d[i] = x` does,
            // though the destination is an expression the walk reads.
            HirStmtKind::ArrayFill(fill) => self.record_store(fill.dst.root_binding(), Rebinds::No),
            HirStmtKind::ArrayCopy(copy) => self.record_store(copy.dst.root_binding(), Rebinds::No),
            HirStmtKind::ArrayMove(moved) => {
                self.record_store(moved.dst.root_binding(), Rebinds::No)
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        self.record_write_of(expr);
        self.record_node(expr);
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{FillByte, HirArrayFillStmt, HirStmt, HirStmtKind};
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use super::{RunRefusal, Scan};
    use crate::tests::analyze_code;

    /// The node id the hand-built statement's expressions carry.
    const SYNTHETIC: HirNodeId = HirNodeId::new(0);

    fn program() -> HirProgram {
        let src = "
fn fill() : i32 {
    var seen : i32[64] = i32[64];
    for (j of 0..64) {
        seen[j] = j;
    }
    return seen[2];
}

fn main() : i32 {
    return fill() - 2;
}
";
        analyze_code(src).expect("the fixture compiles")
    }

    fn fill(program: &HirProgram) -> &HirFunction {
        program
            .functions
            .iter()
            .find(|f| f.name == "fill")
            .expect("the fixture defines it")
    }

    fn buffer(f: &HirFunction) -> (LocalId, HirType) {
        let decl = f
            .body
            .stmts
            .iter()
            .find_map(HirStmt::as_variable_decl)
            .expect("the buffer is declared");
        (decl.local, decl.ty.clone())
    }

    /// `seen[0..64] = 0` as the fill idiom writes it, over the fixture's own
    /// buffer and loop range: the statement shape is `axle_hir`'s, the
    /// bindings are the front end's.
    fn bulk_fill(f: &HirFunction) -> HirStmt {
        let (seen, ty) = buffer(f);
        let range = f
            .body
            .stmts
            .iter()
            .find_map(|s| match &s.kind {
                HirStmtKind::ForOf(for_of) => match &for_of.iterable.kind {
                    HirExprKind::RangeBinary(range) => Some(range.clone()),
                    _ => None,
                },
                _ => None,
            })
            .expect("the fixture loops over a range");
        let expr =
            |ty: HirType, kind: HirExprKind| HirExpr::new(SYNTHETIC, Span::dummy(), ty, kind);
        HirStmt::new(
            HirStmtKind::ArrayFill(HirArrayFillStmt {
                dst: expr(ty, HirExprKind::Local(seen)),
                elem_ty: HirType::I32,
                range,
                value: expr(HirType::I32, HirExprKind::IntLiteral(0)),
                fill_byte: FillByte::Const(0),
            }),
            Span::dummy(),
        )
    }

    /// A bulk fill writes its destination: read as a mere read, an admission
    /// rule that passes an unwritten capture by value would treat the buffer
    /// as untouched, and the fill would land in the copy.
    #[test]
    fn test_scan_bulk_fill_writes_its_destination() {
        let program = program();
        let f = fill(&program);
        let stmt = bulk_fill(f);
        let scan = Scan::of(&program, f, std::slice::from_ref(&stmt));
        let (seen, _) = buffer(f);
        assert!(scan.written_locals.contains(&seen));
        assert!(!scan.rebound_locals.contains(&seen));
        assert!(scan.refusal.is_none());
    }

    /// The control: the declaration alone declares the buffer and writes
    /// nothing outside the run.
    #[test]
    fn test_scan_declaration_declares_and_writes_nothing() {
        let program = program();
        let f = fill(&program);
        let decl = f
            .body
            .stmts
            .iter()
            .find(|s| s.as_variable_decl().is_some())
            .expect("the buffer is declared");
        let scan = Scan::of(&program, f, std::slice::from_ref(decl));
        assert!(scan.declared.contains(&buffer(f).0));
        assert!(scan.written_locals.is_empty());
    }

    /// A store through an element of a `T[]` parameter lands in the caller's
    /// buffer, so the run may leave; a whole store into the parameter itself
    /// (`buf = other`) would land in the copy, so it refuses.
    #[test]
    fn test_scan_whole_store_into_an_array_parameter_refuses_and_element_store_does_not() {
        let src = "
fn zero(mut buf : i32[]) : i32 {
    buf[0] = 0;
    return 0;
}

fn main() : i32 {
    var data : i32[] = new i32[4];
    return zero(mut data);
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        let zero = program
            .functions
            .iter()
            .find(|f| f.name == "zero")
            .expect("the fixture defines it");
        let parameter = zero.params.first().expect("`zero` takes the buffer");
        let element_store = zero.body.stmts.first().expect("`zero` stores first");

        let through = Scan::of(&program, zero, std::slice::from_ref(element_store));
        assert!(through.written_params.contains(&parameter.id));
        assert!(through.refusal.is_none());

        let read = HirExpr::new(
            SYNTHETIC,
            Span::dummy(),
            parameter.ty.clone(),
            HirExprKind::Param(parameter.id),
        );
        let whole_store = HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                SYNTHETIC,
                Span::dummy(),
                HirType::Unit,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Param(parameter.id),
                    value: Box::new(read),
                }),
            )),
            Span::dummy(),
        );
        let whole = Scan::of(&program, zero, std::slice::from_ref(&whole_store));
        assert!(whole.written_params.is_empty());
        assert_eq!(whole.refusal, Some(RunRefusal::WritesAParameter));
    }

    /// A callee stores through its `mut` parameter, so the binding handed to
    /// it is written by the run that holds the call.
    #[test]
    fn test_scan_argument_granted_mut_counts_as_a_write_of_its_binding() {
        let src = "
struct Acc {
    pub total : f32;
}

fn addInto(mut a : Acc, x : f32) : void {
    a.total = a.total + x;
}

fn peek(a : Acc) : f32 {
    return a.total;
}

fn run(n : i32) : f32 {
    var acc : Acc = Acc { total: 0.0 as f32 };
    var seen : Acc = Acc { total: 0.0 as f32 };
    for (i of 0..n) {
        addInto(mut acc, peek(seen));
    }
    return acc.total;
}

fn main() : i32 {
    return (run(5) as i32) - 5;
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        let run = program
            .functions
            .iter()
            .find(|f| f.name == "run")
            .expect("the fixture defines it");
        let mut declared = run.body.stmts.iter().filter_map(HirStmt::as_variable_decl);
        let acc = declared.next().expect("`acc` is declared").local;
        let seen = declared.next().expect("`seen` is declared").local;
        let scan = Scan::of(&program, run, &run.body.stmts);
        assert!(scan.written_locals.contains(&acc));
        assert!(!scan.written_locals.contains(&seen));
    }

    /// The address of a field is rooted at its binding: a later store through
    /// it would land wherever the new function put the copy, so the run
    /// refuses as it does for the address of a bare binding.
    #[test]
    fn test_scan_address_of_a_field_refuses() {
        let src = "
struct Pair {
    pub value : i64;
}

fn poke() : i64 {
    var p : Pair = Pair { value: 0 };
    unsafe {
        var q : ptr<i64> = (&p.value) as ptr<i64>;
        *q = 1;
    }
    return p.value;
}

fn main() : i32 {
    return poke() as i32 - 1;
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        let poke = program
            .functions
            .iter()
            .find(|f| f.name == "poke")
            .expect("the fixture defines it");
        let scan = Scan::of(&program, poke, &poke.body.stmts);
        assert_eq!(scan.refusal, Some(RunRefusal::TakesTheAddressOfABinding));
    }

    /// The same rule for an element of a binding.
    #[test]
    fn test_scan_address_of_an_element_refuses() {
        let src = "
fn poke(mut buf : i32[]) : i32 {
    unsafe {
        var q : ptr<i32> = (&buf[0]) as ptr<i32>;
        *q = 1;
    }
    return buf[0];
}

fn main() : i32 {
    var data : i32[] = new i32[4];
    return poke(mut data) - 1;
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        let poke = program
            .functions
            .iter()
            .find(|f| f.name == "poke")
            .expect("the fixture defines it");
        let scan = Scan::of(&program, poke, &poke.body.stmts);
        assert_eq!(scan.refusal, Some(RunRefusal::TakesTheAddressOfABinding));
    }
}
