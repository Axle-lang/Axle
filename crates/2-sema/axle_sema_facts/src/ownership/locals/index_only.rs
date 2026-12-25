//! The locals a body reaches only by indexing or measuring them — or, through
//! [`IndexOnlyLocals::lending`], by lending them to a call.
//!
//! A buffer named only that way is read and written through and never handed to
//! another name, so nothing can outlive the frame that owns it: its release is
//! the one fact its initialiser states, and it may live in that frame. Both
//! consumers read this walk — the stamp that confines a `new T[k]` buffer to its
//! frame (`hir_passes::escape`) and the scope-exit release that withholds a free
//! for it (`drop_insertion`) — which is why it lives here and not in either.
//!
//! A **lent** argument is a bare local at a call position
//! [`OwnershipFacts::lends_arg`] answers for: the callee keeps nothing of it and
//! the call's value cannot name it, so the buffer outlives the call and nothing
//! else. A call inside a launch (`spawn`, a coroutine or a
//! join) lends nothing: the task runs past the frame that launched it.
//!
//! # Two doors, one floor
//!
//! [`IndexOnlyLocals::of`] names every call argument; [`IndexOnlyLocals::lending`]
//! lets a lent one pass; [`IndexOnlyLocals::lending_and_returning`] also lets the
//! value of a bare `return x` pass. Each consumer reads the door its decision can
//! afford:
//!
//! | Consumer | Door | Why |
//! |---|---|---|
//! | the frame confinement stamp | `lending` | a lent buffer is reachable from its frame only, which is exactly what the stamp states |
//! | the constant-count release plan | `of` | a buffer the stamp did not confine (its shape fits no slot) is a heap buffer whatever it was lent to, and a free the optimiser can see after a call that read it is not a free the plan may claim |
//! | the fresh-buffer producer fact | `lending_and_returning` | a returned buffer leaves the frame, but only to the caller: nothing else names it, so no operand of the call can hold it |
//! | the returned-literal freshness proof | `lending_and_carried_out` | a buffer carried out by one field of the returned struct literal goes to the caller inside that value, and nowhere else |
//!
//! The last two are the only doors a returned local passes, so neither confines a
//! buffer to its frame: the stamp reads `lending`, where the `return` names it.
//!
//! `of` is therefore the stricter floor: a local it holds, `lending` holds too,
//! never the reverse. A consumer that read `lending` for the release plan would
//! stop withholding the plan for a lent heap buffer.
//!
//! Entry: a function body. Exit: [`IndexOnlyLocals::holds`] answers per local.
//!
//! # Which way it errs
//!
//! Towards **no**. Every appearance this walk does not recognise as an index, a
//! measurement or a proven loan names the local, and a named local keeps the
//! heap tier and the header-reading release: the cost is the heap round trip,
//! never a pointer that outlives its frame or a free of a stack address.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{CaptureSource, HirCallTarget, HirExpr, HirExprKind, HirLValue, RootBinding};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};

use crate::ownership::retention::OwnershipFacts;

/// Which locals of one body are never re-bound and never named outside an index
/// or a `.length` receiver (or, built by [`Self::lending`], a lent argument).
#[derive(Debug, Default)]
pub struct IndexOnlyLocals {
    /// Locals the body names anywhere but as the receiver of an element access,
    /// of `.length`, or a lent argument.
    named: HashSet<LocalId>,
    /// Locals the body assigns after their declaration, or whose address it
    /// takes.
    rebound: HashSet<LocalId>,
}

impl IndexOnlyLocals {
    /// Read `body` once; every call argument names its local.
    pub fn of(body: &HirBlock) -> Self {
        Self::read(body, None, Returned::Names)
    }

    /// Read `body` once; a bare local at a position `facts` proves lent does
    /// not name it.
    pub fn lending(body: &HirBlock, facts: &OwnershipFacts) -> Self {
        Self::read(body, Some(facts), Returned::Names)
    }

    /// Read `body` once, as [`Self::lending`] does, and let the value of a bare
    /// `return x` pass too: it hands the buffer to the caller and to no one
    /// else.
    pub fn lending_and_returning(body: &HirBlock, facts: &OwnershipFacts) -> Self {
        Self::read(body, Some(facts), Returned::BareLocalHandedBack)
    }

    /// Read `body` once, as [`Self::lending`] does, and let a bare `x` pass when
    /// it is a field of the struct literal a `return` hands back, the only field
    /// of that literal naming `x`: the buffer goes to the caller inside that
    /// value. A literal that names `x` twice would hand the caller two releases
    /// of one buffer, so both fields name it.
    pub fn lending_and_carried_out(body: &HirBlock, facts: &OwnershipFacts) -> Self {
        Self::read(body, Some(facts), Returned::CarriedOut)
    }

    fn read(body: &HirBlock, lender: Option<&OwnershipFacts>, returned: Returned) -> Self {
        let mut walk = NamedLocals {
            named: HashSet::new(),
            lender,
            launches_open: 0,
            returned,
        };
        walk.visit_block(body);
        let rebound = body.binding_writes().locals;
        Self {
            named: walk.named,
            rebound,
        }
    }

    /// The locals the body stores into after their declaration.
    pub fn rebound(&self) -> &HashSet<LocalId> {
        &self.rebound
    }

    /// `true` when `local` is never re-bound and only ever indexed or measured
    /// (or lent): it holds the value its declaration gave it, and no other
    /// name, kept argument, return, store, capture or address can reach what
    /// that value points at.
    pub fn holds(&self, local: LocalId) -> bool {
        !self.rebound.contains(&local) && !self.named.contains(&local)
    }
}

/// Whether what a `return` hands back names the locals it reads.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Returned {
    /// It does: the buffer leaves the frame.
    Names,
    /// A bare `return x` does not: the caller is the one place the buffer goes.
    BareLocalHandedBack,
    /// A bare `x` that is one field of a returned struct literal does not: the
    /// caller receives the buffer inside that value.
    CarriedOut,
}

/// The walk that collects [`IndexOnlyLocals::named`].
struct NamedLocals<'f> {
    named: HashSet<LocalId>,
    /// The retention facts a loan is proven against, or `None` when no
    /// argument is a loan.
    lender: Option<&'f OwnershipFacts>,
    /// How many launches enclose the node being visited; above zero, nothing
    /// is lent.
    launches_open: u32,
    /// Whether a returned bare local is named.
    returned: Returned,
}

impl<'f> NamedLocals<'f> {
    fn is_local(expr: &HirExpr) -> bool {
        matches!(expr.kind, HirExprKind::Local(_))
    }

    /// The value a `return` hands back, read under [`Returned::CarriedOut`]: a
    /// field of a struct literal that is a bare local, and the only field of
    /// that literal naming it, does not name it. Any other value is read whole.
    fn visit_returned_literal(&mut self, value: &HirExpr) {
        let HirExprKind::StructInit(literal) = &value.kind else {
            return self.visit_expr(value);
        };
        let carried: Vec<LocalId> = literal
            .fields
            .iter()
            .filter_map(|field| field.value.reads_local())
            .collect();
        for field in &literal.fields {
            let carried_once = field
                .value
                .reads_local()
                .is_some_and(|local| carried.iter().filter(|c| **c == local).count() == 1);
            match carried_once {
                true => {}
                false => self.visit_expr(&field.value),
            }
        }
    }

    /// The facts to prove a loan against at this point of the walk.
    fn lender(&self) -> Option<&'f OwnershipFacts> {
        self.lender.filter(|_| self.launches_open == 0)
    }

    /// Visit a call's callee and arguments, skipping each bare local the
    /// callee only borrows for the call.
    fn visit_call(
        &mut self,
        facts: &OwnershipFacts,
        target: &HirCallTarget,
        args: &[HirExpr],
        result: &HirType,
    ) {
        self.visit_call_target(target);
        if let HirCallTarget::Indirect(callee) = target {
            self.visit_expr(callee);
        }
        for (position, arg) in args.iter().enumerate() {
            let lent = Self::is_local(arg) && facts.lends_arg(target, position, result);
            if !lent {
                self.visit_expr(arg);
            }
        }
    }
}

impl HirVisit for NamedLocals<'_> {
    /// A `return` inside a launch returns from the task, which runs past the
    /// frame: its value is named like any other.
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        let returned = match self.launches_open == 0 {
            true => self.returned,
            false => Returned::Names,
        };
        match (&stmt.kind, returned) {
            (HirStmtKind::Return(Some(value)), Returned::BareLocalHandedBack)
                if Self::is_local(value) => {}
            (HirStmtKind::Return(Some(value)), Returned::CarriedOut) => {
                self.visit_returned_literal(value)
            }
            _ => walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Local(id) => {
                self.named.insert(*id);
            }
            // A range index yields a view of the buffer rather than an element,
            // so it hands the storage on like any other read of the local.
            HirExprKind::Index(index)
                if Self::is_local(&index.receiver)
                    && !matches!(index.idx.ty, HirType::Range(_)) =>
            {
                self.visit_expr(&index.idx);
            }
            HirExprKind::ArrayLen(len) if Self::is_local(&len.receiver) => {}
            // `&buf[i]` is a pointer into the buffer: the root is named even
            // though the operand is an element access.
            HirExprKind::AddrOf(place) => {
                if let Some(RootBinding::Local(id)) = place.root_binding() {
                    self.named.insert(id);
                }
                walk_hir_expr(self, expr);
            }
            HirExprKind::Call(call) => match self.lender() {
                Some(facts) => self.visit_call(facts, &call.target, &call.args, &expr.ty),
                None => walk_hir_expr(self, expr),
            },
            HirExprKind::Spawn(_) | HirExprKind::CoroCreate(_) | HirExprKind::JoinCreate(_) => {
                self.launches_open += 1;
                walk_hir_expr(self, expr);
                self.launches_open -= 1;
            }
            _ => walk_hir_expr(self, expr),
        }
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Index { receiver, idx, .. } if Self::is_local(receiver) => {
                self.visit_expr(idx);
            }
            _ => walk_hir_lvalue(self, lvalue),
        }
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if let CaptureSource::Local(id) = source {
            self.named.insert(*id);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::verdict::HirLenSource;

    use axle_hir::expr::{HirArrayLen, HirAssignExpr, HirIndexExpr};
    use axle_hir::stmt::{HirStmt, HirStmtKind};

    use super::*;
    use crate::test_support::analyze_code;

    /// The buffer under test.
    const BUFFER: LocalId = LocalId(0);

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn buffer() -> HirExpr {
        expr(HirType::I64, HirExprKind::Local(BUFFER))
    }

    fn literal(value: i128) -> HirExpr {
        expr(HirType::I64, HirExprKind::IntLiteral(value))
    }

    fn element() -> HirExpr {
        expr(
            HirType::I64,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(buffer()),
                idx: Box::new(literal(0)),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: HirLenSource::default(),
                bytes: Default::default(),
            }),
        )
    }

    fn body_of(expression: HirExpr) -> HirBlock {
        HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(expression),
                Span::dummy(),
            )],
            Span::dummy(),
        )
    }

    #[test]
    fn test_holds_a_buffer_that_is_only_indexed_and_measured() {
        let measured = expr(
            HirType::I64,
            HirExprKind::ArrayLen(HirArrayLen {
                receiver: Box::new(buffer()),
                len_source: HirLenSource::default(),
            }),
        );
        assert!(IndexOnlyLocals::of(&body_of(element())).holds(BUFFER));
        assert!(IndexOnlyLocals::of(&body_of(measured)).holds(BUFFER));
    }

    #[test]
    fn test_refuses_a_buffer_read_as_a_whole_value() {
        assert!(!IndexOnlyLocals::of(&body_of(buffer())).holds(BUFFER));
    }

    #[test]
    fn test_refuses_a_buffer_whose_element_address_is_taken() {
        let address = expr(HirType::Ptr(None), HirExprKind::AddrOf(Box::new(element())));
        assert!(!IndexOnlyLocals::of(&body_of(address)).holds(BUFFER));
    }

    #[test]
    fn test_refuses_a_rebound_buffer() {
        let rebind = expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(BUFFER),
                value: Box::new(literal(0)),
            }),
        );
        assert!(!IndexOnlyLocals::of(&body_of(rebind)).holds(BUFFER));
    }

    /// The fixture both doors are asked of: one buffer per call shape, each
    /// otherwise only indexed.
    const LOANS: &str = "fn peek(b : i64[]) : i64 { return b[0]; }
fn keep(own b : i64[]) : i64 { return b[0]; }
fn read(n : i64) : i64 {
    var lent = new i64[n];
    lent[0] = 1;
    return peek(lent);
}
fn give(n : i64) : i64 {
    var given = new i64[n];
    given[0] = 1;
    return keep(own given);
}
fn launch(n : i64) : i64 {
    var launched = new i64[n];
    launched[0] = 1;
    let f = spawn peek(launched);
    return 0;
}
fn main() : i32 { return 0; }
";

    /// The body of `function` and the id of its local `name`.
    fn body_and_local<'p>(
        program: &'p axle_hir::program::HirProgram,
        function: &str,
        name: &str,
    ) -> (&'p HirBlock, LocalId) {
        let f = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .unwrap_or_else(|| panic!("the fixture declares no `{function}`"));
        let local = f
            .locals
            .iter()
            .find(|l| l.name == name)
            .unwrap_or_else(|| panic!("`{function}` declares no `{name}`"));
        (&f.body, local.id)
    }

    #[test]
    fn test_lending_holds_a_buffer_passed_to_a_reading_callee() {
        let program = analyze_code(LOANS).expect("the loans fixture compiles");
        let facts = OwnershipFacts::build(&program);
        let (body, lent) = body_and_local(&program, "read", "lent");
        assert!(IndexOnlyLocals::lending(body, &facts).holds(lent));
    }

    /// The two doors differ by the loan alone.
    #[test]
    fn test_of_names_a_buffer_passed_to_a_reading_callee() {
        let program = analyze_code(LOANS).expect("the loans fixture compiles");
        let (body, lent) = body_and_local(&program, "read", "lent");
        assert!(!IndexOnlyLocals::of(body).holds(lent));
    }

    /// `of` is the stricter floor: nothing it holds is refused by `lending`.
    #[test]
    fn test_lending_holds_every_local_the_stricter_door_holds() {
        let program = analyze_code(LOANS).expect("the loans fixture compiles");
        let facts = OwnershipFacts::build(&program);
        for function in program.functions.iter().filter(|f| !f.locals.is_empty()) {
            let strict = IndexOnlyLocals::of(&function.body);
            let lending = IndexOnlyLocals::lending(&function.body, &facts);
            for local in &function.locals {
                assert!(
                    !strict.holds(local.id) || lending.holds(local.id),
                    "`{}` in `{}`",
                    local.name,
                    function.name
                );
            }
        }
    }

    #[test]
    fn test_lending_names_a_buffer_passed_to_an_own_callee() {
        let program = analyze_code(LOANS).expect("the loans fixture compiles");
        let facts = OwnershipFacts::build(&program);
        let (body, given) = body_and_local(&program, "give", "given");
        assert!(!IndexOnlyLocals::lending(body, &facts).holds(given));
    }

    /// The task outlives the frame, so a call inside the launch lends nothing.
    #[test]
    fn test_lending_names_a_buffer_passed_inside_a_spawn() {
        let program = analyze_code(LOANS).expect("the loans fixture compiles");
        let facts = OwnershipFacts::build(&program);
        let (body, launched) = body_and_local(&program, "launch", "launched");
        assert!(!IndexOnlyLocals::lending(body, &facts).holds(launched));
    }

    /// The fixture the returning door is asked of: one buffer per way of
    /// handing it back.
    const RETURNS: &str = "fn filled(n : i64) : i64[] {
    var out = new i64[n];
    out[0] = n;
    return out;
}
fn aliased(n : i64) : i64[] {
    var first = new i64[n];
    var second : i64[] = first;
    second[0] = n;
    return first;
}
fn main() : i32 { return 0; }
";

    /// A buffer only filled and then returned is handed to the caller alone.
    #[test]
    fn test_returning_holds_a_buffer_filled_then_returned() {
        let program = analyze_code(RETURNS).expect("the returns fixture compiles");
        let facts = OwnershipFacts::build(&program);
        let (body, out) = body_and_local(&program, "filled", "out");
        assert!(IndexOnlyLocals::lending_and_returning(body, &facts).holds(out));
    }

    /// The `return` names the buffer for the other doors: a returned buffer is
    /// never confined to its frame.
    #[test]
    fn test_lending_names_a_returned_buffer() {
        let program = analyze_code(RETURNS).expect("the returns fixture compiles");
        let facts = OwnershipFacts::build(&program);
        let (body, out) = body_and_local(&program, "filled", "out");
        assert!(!IndexOnlyLocals::lending(body, &facts).holds(out));
        assert!(!IndexOnlyLocals::of(body).holds(out));
    }

    /// A buffer read into a second name before it is returned has two names.
    #[test]
    fn test_returning_names_a_buffer_bound_to_another_local() {
        let program = analyze_code(RETURNS).expect("the returns fixture compiles");
        let facts = OwnershipFacts::build(&program);
        let (body, first) = body_and_local(&program, "aliased", "first");
        assert!(!IndexOnlyLocals::lending_and_returning(body, &facts).holds(first));
    }

    /// The fixture the carried-out door is asked of: one buffer per way a
    /// returned struct literal can hold it.
    const STRUCTS: &str = "struct SB {
    pub xs : i64[];
    pub n : i64;
}
struct Two {
    pub a : i64[];
    pub b : i64[];
}
fn carried(n : i64) : SB {
    var xs = new i64[n];
    for (i of 0..n) { xs[i] = i; }
    return SB { xs: xs, n: n };
}
fn twice(n : i64) : Two {
    var xs = new i64[n];
    xs[0] = n;
    return Two { a: xs, b: xs };
}
fn boundFirst(n : i64) : SB {
    var xs = new i64[n];
    xs[0] = n;
    let s : SB = SB { xs: xs, n: n };
    return s;
}
fn main() : i32 { return 0; }
";

    /// A buffer filled, then handed back as one field of the returned literal,
    /// goes to the caller inside that value alone.
    #[test]
    fn test_carried_out_holds_a_buffer_one_returned_field_carries() {
        let program = analyze_code(STRUCTS).expect("the structs fixture compiles");
        let facts = OwnershipFacts::build(&program);
        let (body, xs) = body_and_local(&program, "carried", "xs");
        assert!(IndexOnlyLocals::lending_and_carried_out(body, &facts).holds(xs));
        assert!(!IndexOnlyLocals::lending(body, &facts).holds(xs));
    }

    /// Two fields of one literal naming the buffer would hand the caller two
    /// releases of it.
    #[test]
    fn test_carried_out_names_a_buffer_two_fields_carry() {
        let program = analyze_code(STRUCTS).expect("the structs fixture compiles");
        let facts = OwnershipFacts::build(&program);
        let (body, xs) = body_and_local(&program, "twice", "xs");
        assert!(!IndexOnlyLocals::lending_and_carried_out(body, &facts).holds(xs));
    }

    /// A literal bound to a name first is a second name for the buffer.
    #[test]
    fn test_carried_out_names_a_buffer_a_let_literal_carries() {
        let program = analyze_code(STRUCTS).expect("the structs fixture compiles");
        let facts = OwnershipFacts::build(&program);
        let (body, xs) = body_and_local(&program, "boundFirst", "xs");
        assert!(!IndexOnlyLocals::lending_and_carried_out(body, &facts).holds(xs));
    }

    /// `lending` is the stricter floor: nothing it holds is refused by the
    /// returning door, over both fixtures.
    #[test]
    fn test_returning_holds_every_local_lending_holds() {
        for source in [LOANS, RETURNS] {
            let program = analyze_code(source).expect("the fixture compiles");
            let facts = OwnershipFacts::build(&program);
            for function in program.functions.iter().filter(|f| !f.locals.is_empty()) {
                let lending = IndexOnlyLocals::lending(&function.body, &facts);
                let returning = IndexOnlyLocals::lending_and_returning(&function.body, &facts);
                for local in &function.locals {
                    assert!(
                        !lending.holds(local.id) || returning.holds(local.id),
                        "`{}` in `{}`",
                        local.name,
                        function.name
                    );
                }
            }
        }
    }
}
