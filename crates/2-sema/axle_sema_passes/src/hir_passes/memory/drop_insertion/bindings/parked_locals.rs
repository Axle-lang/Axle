//! The names a body hands to a second owner that outlives the call.
//!
//! A local declared from a fresh allocation, or a name bound to an `own`
//! parameter, is the caller's to release when the body only returns it. When the
//! body also parks it — stores it in a field or a global, passes it to a callee
//! that keeps it, captures it, builds a value around it — a second owner holds
//! the same block, and the caller that took the result as its sole owner
//! releases what that owner releases too.
//!
//! Entry: a function body and the callee fact "keeps its argument". Exit: the
//! locals and parameters named anywhere but as the plain operand of a `return`
//! (seen through the casts that keep the object, a nullable widening among them)
//! or a part of the struct or enum literal it hands back,
//! the base of an index, a field access or a `.length`, a base of a bulk array
//! statement (the loop it replaced indexed it), a side of a comparison (`n == null`
//! looks at the name and answers a `bool`), a `let` or a store that only renames them,
//! the operand of a `drop` (which ends the block rather than handing it
//! on, unless a rename gives the block a second name), the handle an `await` waits
//! for (it reads the result, and keeps no handle), an argument the
//! callee provably does not keep, or an argument a constructor takes when its
//! new object is stored back under the same name (`head = new Cell(t, head)`).
//!
//! A rename joins its two names to one verdict, so a buffer parked through a second
//! name is parked. A call proven to hand one of its arguments back (`a.me()`) is
//! that argument, so `let b = a.me();` is a rename too.
//!
//! Which way it errs: every shape not listed counts as parking, which withholds
//! the caller's release of the result — a leak, never a double free. A value read
//! out of a name by index or field is not the name, so parking that value does
//! not park the name.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::verdict::ResultAlias;

use axle_hir::expr::{
    Binding, CaptureSource, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue,
};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::retention::OwnershipFacts;

/// Whether the callee keeps the argument at a position past the call.
pub(in super::super) type RetainsArgument<'a> = &'a dyn Fn(&HirCallTarget, usize) -> bool;

/// The locals and parameters a body parks — see the module doc.
pub(in super::super) struct ParkedLocals {
    names: HashSet<Binding>,
}

impl ParkedLocals {
    /// The names `body` parks, asking `retains` about every argument that is a
    /// bare name and `facts` what each constructor does with its arguments.
    pub(in super::super) fn of(
        body: &HirBlock,
        facts: &OwnershipFacts,
        retains: RetainsArgument<'_>,
    ) -> Self {
        let mut scan = Scan {
            facts,
            retains,
            parked: HashSet::new(),
            renames: Vec::new(),
            sole_names: Vec::new(),
        };
        // The body's own tail is returned like a `return` operand; a nested
        // block's tail is an intermediate value and is read as a name.
        for stmt in &body.stmts {
            scan.visit_stmt(stmt);
        }
        if let Some(result) = body.result.as_deref() {
            scan.visit_returned(result);
        }
        scan.settle_renames();
        ParkedLocals { names: scan.parked }
    }

    /// Whether the body parks `local`.
    pub(in super::super) fn contains(&self, local: LocalId) -> bool {
        self.names.contains(&Binding::Local(local))
    }

    /// Whether the body parks `param`.
    pub(in super::super) fn contains_param(&self, param: ParamId) -> bool {
        self.names.contains(&Binding::Param(param))
    }
}

/// A `let` or a store that only gives a binding a second name.
struct Rename {
    alias: LocalId,
    origin: Binding,
}

impl Rename {
    /// The local `stmt` fills and the value it fills it with, when `stmt` does
    /// nothing else: `let a = b;`, or `a = b;` on a line of its own. A store
    /// written inside an expression also hands its value to whatever reads it, so
    /// it renames nothing.
    fn filled_by(stmt: &HirStmt) -> Option<(LocalId, &HirExpr)> {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => Some((decl.local, decl.init.as_ref()?)),
            HirStmtKind::Expression(store) => store.stored_into_local(),
            _ => None,
        }
    }
}

struct Scan<'a> {
    facts: &'a OwnershipFacts,
    retains: RetainsArgument<'a>,
    parked: HashSet<Binding>,
    renames: Vec<Rename>,
    /// The names whose block must have no other name: a `drop` releases it, or a
    /// returned literal holds it beside another part.
    sole_names: Vec<Binding>,
}

impl Scan<'_> {
    /// The name whose value `value` is: a bare one, through the casts that keep
    /// its object, or the argument a call is proven to hand back.
    fn name_behind(&self, value: &HirExpr) -> Option<Binding> {
        let value = value.peel_object_casts();
        let Some(result) = value.produced_by_call() else {
            return Binding::named_by(value);
        };
        match self.facts.result_alias(&result.call.target) {
            ResultAlias::Input { index } => self.name_behind(result.call.args.get(index)?),
            ResultAlias::Unread | ResultAlias::AnyInput | ResultAlias::NoInput => None,
        }
    }

    /// An operand the function hands to its caller: a bare name, or a value
    /// block whose tail is one, is returned rather than parked. The block's
    /// statements still run through the scan.
    ///
    /// The name is read through the casts that keep its object: `return l`
    /// into a `T | null` return is `l` wrapped in a nullable widening, and it
    /// hands the caller the same block. A rename reads through them too; an
    /// argument keeps reading the bare name.
    fn visit_returned(&mut self, value: &HirExpr) {
        let returned_name = |operand: &HirExpr| Binding::named_by(operand.peel_object_casts());
        match &value.kind {
            HirExprKind::Block(block)
                if block.result.as_deref().and_then(returned_name).is_some() =>
            {
                for stmt in &block.stmts {
                    self.visit_stmt(stmt);
                }
            }
            _ if value.literal_parts().is_some() => self.visit_returned_literal(value),
            _ if returned_name(value).is_some() => {}
            _ => self.visit_expr(value),
        }
    }

    /// A returned literal takes its parts out with it, so a name written in one is
    /// handed to the caller like a returned name.
    ///
    /// An object written in two parts has two owners inside the value: a name
    /// repeated is parked, and so is one of several that has a second name.
    /// `E::V(a, a.me())` repeats `a`.
    fn visit_returned_literal(&mut self, literal: &HirExpr) {
        let mut handed = Vec::new();
        self.hand_parts_over(literal, &mut handed);
        if handed.len() > 1 {
            self.sole_names.extend(handed);
        }
    }

    /// Adds to `handed` the names `value` takes out: the binding it holds, or, for
    /// a literal inside the returned one, the ones its own parts hold. A number is
    /// copied, so its name takes nothing out.
    fn hand_parts_over(&mut self, value: &HirExpr, handed: &mut Vec<Binding>) {
        if let Some(parts) = value.literal_parts() {
            for part in parts {
                self.hand_parts_over(part, handed);
            }
            return;
        }
        self.visit_unless_a_name(value);
        if value.ty.is_primitive_or_void() {
            return;
        }
        match self.name_behind(value) {
            Some(name) if handed.contains(&name) => {
                self.parked.insert(name);
            }
            Some(name) => handed.push(name),
            None => {}
        }
    }

    /// Read a value that hands a name on. The bare name is no use beyond that; a
    /// call that hands it back still runs, and may keep its other arguments.
    fn visit_unless_a_name(&mut self, value: &HirExpr) {
        match Binding::named_by(value.peel_object_casts()) {
            Some(_) => {}
            None => self.visit_expr(value),
        }
    }

    /// Records the rename `stmt` is, `false` when it is none: the value it fills
    /// a local with is no other binding's.
    fn note_rename(&mut self, stmt: &HirStmt) -> bool {
        let Some((alias, value)) = Rename::filled_by(stmt) else {
            return false;
        };
        let Some(origin) = self.name_behind(value) else {
            return false;
        };
        self.renames.push(Rename { alias, origin });
        self.visit_unless_a_name(value);
        true
    }

    /// `name = new C(.., name, ..)` with a constructor that takes the argument:
    /// the object the old value goes into is stored back under the same name, so
    /// the name stays the only holder of both. A constructor that does not take
    /// it leaves the binding live beside the new object, and any other read of
    /// the name inside the value parks it as usual. A value that is not a new
    /// object is read whole.
    fn visit_stored_into_itself(&mut self, target: LocalId, value: &HirExpr) {
        let allocation = value.peel_transparent();
        if allocation.allocation_args().is_none() {
            self.visit_expr(value);
            return;
        }
        for argument in self.facts.allocation_ctor_args(allocation) {
            match argument.consumes_local(target) {
                true => {}
                false => self.visit_expr(argument.value),
            }
        }
    }

    /// The names `call` keeps past its return are parked, and any other argument is read
    /// whole.
    fn visit_arguments(&mut self, call: &HirCallExpr) {
        for (position, argument) in call.args.iter().enumerate() {
            let Some(name) = Binding::named_by(argument) else {
                self.visit_expr(argument);
                continue;
            };
            if (self.retains)(&call.target, position) {
                self.parked.insert(name);
            }
        }
    }

    /// A bulk array statement is the loop `dst[i] = src[i]` folded into one
    /// node: its buffers are index receivers there, so a bare name in that
    /// position reads elements and parks nothing. Any other shape in a base
    /// position, and every value operand, is read as usual.
    fn visit_bulk_array(&mut self, stmt: &HirStmt) {
        let Some(operands) = stmt.kind.bulk_array_operands() else {
            return walk_hir_stmt(self, stmt);
        };
        for base in operands.bases {
            if Binding::named_by(base).is_none() {
                self.visit_expr(base);
            }
        }
        for value in operands.values {
            self.visit_expr(value);
        }
    }

    /// A `drop` of a name ends the block it held and parks nothing: the place is
    /// dead until a store refills it, and reading it first is refused upstream.
    /// A dropped name that shares its block with another through a rename is the
    /// exception, since the other name still reads the released block. Two payloads
    /// of one enum meet the same rule: their names must not be one block.
    fn park_renamed_sole_names(&mut self) {
        for name in &self.sole_names {
            let renamed = self
                .renames
                .iter()
                .any(|rename| rename.origin == *name || Binding::Local(rename.alias) == *name);
            if renamed {
                self.parked.insert(*name);
            }
        }
    }

    /// A rename joins its two names: they hold one block, so parking either parks
    /// both. Repeated until nothing joins, so a chain of renames settles.
    fn settle_renames(&mut self) {
        self.park_renamed_sole_names();
        loop {
            let before = self.parked.len();
            for rename in &self.renames {
                let alias = Binding::Local(rename.alias);
                if self.parked.contains(&alias) {
                    self.parked.insert(rename.origin);
                } else if self.parked.contains(&rename.origin) {
                    self.parked.insert(alias);
                }
            }
            if self.parked.len() == before {
                return;
            }
        }
    }
}

impl HirVisit for Scan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if self.note_rename(stmt) {
            return;
        }
        match &stmt.kind {
            HirStmtKind::Return(Some(value)) => self.visit_returned(value),
            HirStmtKind::Free(operand) if Binding::named_by(operand).is_some() => {
                self.sole_names.extend(Binding::named_by(operand));
            }
            HirStmtKind::ArrayFill(_) | HirStmtKind::ArrayCopy(_) | HirStmtKind::ArrayMove(_) => {
                self.visit_bulk_array(stmt)
            }
            _ => walk_hir_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Local(id) => {
                self.parked.insert(Binding::Local(*id));
            }
            HirExprKind::Param(id) => {
                self.parked.insert(Binding::Param(*id));
            }
            HirExprKind::Index(index) if Binding::named_by(&index.receiver).is_some() => {
                self.visit_expr(&index.idx);
            }
            HirExprKind::ArrayLen(len) if Binding::named_by(&len.receiver).is_some() => {}
            HirExprKind::Field(field) if Binding::named_by(&field.receiver).is_some() => {}
            HirExprKind::CmpBinary(compared) => {
                self.visit_unless_a_name(&compared.lhs);
                self.visit_unless_a_name(&compared.rhs);
            }
            HirExprKind::Await(wait) if Binding::named_by(&wait.future).is_some() => {}
            HirExprKind::AwaitTimeout(wait) if Binding::named_by(&wait.future).is_some() => {
                self.visit_expr(&wait.deadline);
            }
            HirExprKind::Assign(assign) => match assign.target {
                HirLValue::Local(target) => self.visit_stored_into_itself(target, &assign.value),
                HirLValue::Param(_)
                | HirLValue::Field { .. }
                | HirLValue::Index { .. }
                | HirLValue::Deref(_)
                | HirLValue::Error => walk_hir_expr(self, expr),
            },
            HirExprKind::Call(call) => {
                if let HirCallTarget::Indirect(callee) = &call.target {
                    self.visit_expr(callee);
                }
                self.visit_arguments(call);
            }
            _ => walk_hir_expr(self, expr),
        }
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Index { receiver, idx, .. } if Binding::named_by(receiver).is_some() => {
                self.visit_expr(idx);
            }
            HirLValue::Field { receiver, .. } if Binding::named_by(receiver).is_some() => {}
            _ => walk_hir_lvalue(self, lvalue),
        }
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        if let CaptureSource::Local(id) = source {
            self.parked.insert(Binding::Local(*id));
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, TypeId};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{ArrayBulkMode, BulkBounds};

    use axle_hir::expr::{CallEffect, HirAssignExpr, HirCallExpr, HirRangeBinary};
    use axle_hir::program::HirProgram;
    use axle_hir::stmt::{HirArrayCopyStmt, HirVariableDecl};
    use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};

    use super::*;

    const BUFFER: LocalId = LocalId::new(0);
    const ALIAS: LocalId = LocalId::new(1);
    const SECOND_ALIAS: LocalId = LocalId::new(2);
    const OWNED: ParamId = ParamId::new(0);

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn array_ty() -> HirType {
        HirType::HeapOwned(Box::new(HirType::I8))
    }

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), array_ty(), kind)
    }

    fn read(local: LocalId) -> HirExpr {
        expr(HirExprKind::Local(local))
    }

    fn read_param(param: ParamId) -> HirExpr {
        expr(HirExprKind::Param(param))
    }

    fn statement(kind: HirStmtKind) -> HirStmt {
        HirStmt::new(kind, sp())
    }

    fn declare(local: LocalId, init: HirExpr) -> HirStmt {
        statement(HirStmtKind::VariableDecl(HirVariableDecl {
            local,
            name: "l".into(),
            ty: array_ty(),
            init: Some(init),
            mutability: Mutability::Mutable,
        }))
    }

    fn returns(local: LocalId) -> HirStmt {
        statement(HirStmtKind::Return(Some(read(local))))
    }

    /// `self.buf = <value>;` — the store that parks it.
    fn store_value_in_field(value: HirExpr) -> HirStmt {
        let receiver = expr(HirExprKind::SelfExpr);
        let target = HirLValue::Field {
            receiver: Box::new(receiver),
            index: FieldIndex::new(0),
            origin: TypeId::new(1),
            bytes: Default::default(),
        };
        statement(HirStmtKind::Expression(expr(HirExprKind::Assign(
            HirAssignExpr {
                target,
                value: Box::new(value),
            },
        ))))
    }

    fn store_in_field(local: LocalId) -> HirStmt {
        store_value_in_field(read(local))
    }

    /// A call expression naming `target`, with `args`.
    fn call(target: HirCallTarget, args: Vec<HirExpr>) -> HirExpr {
        expr(HirExprKind::Call(HirCallExpr {
            target,
            args,
            callee_span: sp(),
            effect: CallEffect::default(),
        }))
    }

    /// `callee(<local>);`
    fn pass_to_callee(local: LocalId) -> HirStmt {
        statement(HirStmtKind::Expression(call(
            HirCallTarget::Function(FunctionId::new(0)),
            vec![read(local)],
        )))
    }

    fn parked(stmts: Vec<HirStmt>, retains: bool) -> ParkedLocals {
        let body = HirBlock::new(stmts, sp());
        let facts = OwnershipFacts::build(&HirProgram::new());
        ParkedLocals::of(&body, &facts, &|_, _| retains)
    }

    /// The local only returned is not parked: the shape the verdict exists for.
    #[test]
    fn test_parked_locals_a_local_only_returned_is_not_parked() {
        let found = parked(vec![declare(BUFFER, read(ALIAS)), returns(BUFFER)], true);
        assert!(!found.contains(BUFFER));
    }

    /// A store into a field names the local as the stored value.
    #[test]
    fn test_parked_locals_a_field_store_parks_the_local() {
        let found = parked(vec![store_in_field(BUFFER), returns(BUFFER)], false);
        assert!(found.contains(BUFFER));
    }

    /// An argument is parking only when the callee keeps it.
    #[test]
    fn test_parked_locals_an_argument_parks_only_when_the_callee_keeps_it() {
        let kept = parked(vec![pass_to_callee(BUFFER), returns(BUFFER)], true);
        let borrowed = parked(vec![pass_to_callee(BUFFER), returns(BUFFER)], false);
        assert!(kept.contains(BUFFER));
        assert!(!borrowed.contains(BUFFER));
    }

    /// Parking through a second name parks the first: one block, two names.
    #[test]
    fn test_parked_locals_a_rename_that_is_parked_parks_its_origin() {
        let found = parked(
            vec![
                declare(ALIAS, read(BUFFER)),
                store_in_field(ALIAS),
                returns(BUFFER),
            ],
            false,
        );
        assert!(found.contains(BUFFER));
    }

    /// `<target> = <value>;`
    fn store_in_local(target: LocalId, value: HirExpr) -> HirExpr {
        expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(target),
            value: Box::new(value),
        }))
    }

    /// `alias = buffer;` names the block a second time, and parks neither name
    /// until one of them is.
    #[test]
    fn test_parked_locals_a_store_of_a_name_renames_it() {
        let rename = || statement(HirStmtKind::Expression(store_in_local(ALIAS, read(BUFFER))));
        let only_renamed = parked(vec![rename(), returns(ALIAS)], false);
        assert!(!only_renamed.contains(BUFFER));
        assert!(!only_renamed.contains(ALIAS));

        let parked_after = parked(
            vec![rename(), store_in_field(ALIAS), returns(BUFFER)],
            false,
        );
        assert!(parked_after.contains(BUFFER));
        assert!(parked_after.contains(ALIAS));
    }

    /// `keep(alias = buffer)` hands the value on, so it is not a mere rename.
    #[test]
    fn test_parked_locals_a_store_inside_an_argument_parks_the_name() {
        let passed = call(
            HirCallTarget::Function(FunctionId::new(0)),
            vec![store_in_local(ALIAS, read(BUFFER))],
        );
        let found = parked(
            vec![statement(HirStmtKind::Expression(passed)), returns(BUFFER)],
            true,
        );
        assert!(found.contains(BUFFER));
    }

    /// And the other way: a name bound after its origin was parked is parked.
    #[test]
    fn test_parked_locals_a_rename_of_a_parked_origin_is_parked() {
        let found = parked(
            vec![
                store_in_field(BUFFER),
                declare(ALIAS, read(BUFFER)),
                returns(ALIAS),
            ],
            false,
        );
        assert!(found.contains(ALIAS));
    }

    /// A local read in the callee position of an indirect call is the argument of
    /// the call that produces the function value: `keeper(b)(i)` keeps `b`.
    #[test]
    fn test_parked_locals_a_local_in_an_indirect_callee_is_parked() {
        let producer = call(
            HirCallTarget::Function(FunctionId::new(0)),
            vec![read(BUFFER)],
        );
        let outer = call(HirCallTarget::Indirect(Box::new(producer)), Vec::new());
        let found = parked(
            vec![statement(HirStmtKind::Expression(outer)), returns(BUFFER)],
            true,
        );
        assert!(found.contains(BUFFER));
    }

    /// `drop <local>;`
    fn drops(local: LocalId) -> HirStmt {
        statement(HirStmtKind::Free(read(local)))
    }

    /// A `drop` ends the block the name held; it hands it to nobody.
    #[test]
    fn test_parked_locals_a_dropped_local_is_not_parked() {
        let found = parked(
            vec![
                declare(BUFFER, expr(HirExprKind::Error)),
                drops(BUFFER),
                returns(BUFFER),
            ],
            false,
        );
        assert!(!found.contains(BUFFER));
    }

    /// A name that shares its block with a dropped one still reads released
    /// storage, so the drop parks both.
    #[test]
    fn test_parked_locals_a_dropped_rename_parks_its_origin() {
        let found = parked(
            vec![declare(ALIAS, read(BUFFER)), drops(ALIAS), returns(BUFFER)],
            false,
        );
        assert!(found.contains(ALIAS));
        assert!(found.contains(BUFFER));
    }

    /// A parameter handed back and nothing else is not parked.
    #[test]
    fn test_parked_locals_a_param_only_returned_is_not_parked() {
        let body = vec![statement(HirStmtKind::Return(Some(read_param(OWNED))))];
        assert!(!parked(body, true).contains_param(OWNED));
    }

    /// A parameter stored in a field is parked, and so is the name it was
    /// re-bound to.
    #[test]
    fn test_parked_locals_a_param_stored_in_a_field_is_parked_with_its_rename() {
        let found = parked(
            vec![
                store_value_in_field(read_param(OWNED)),
                declare(ALIAS, read_param(OWNED)),
                returns(ALIAS),
            ],
            false,
        );
        assert!(found.contains_param(OWNED));
        assert!(found.contains(ALIAS));
    }

    /// `<local>.field`: a value read out of the name, which is not the name.
    fn field_of(local: LocalId) -> HirExpr {
        expr(HirExprKind::Field(axle_hir::expr::HirFieldExpr {
            receiver: Box::new(read(local)),
            index: FieldIndex::new(0),
            origin: TypeId::new(1),
            load_attrs: Default::default(),
            bytes: Default::default(),
            receiver_storage: Default::default(),
        }))
    }

    /// Storing a field's value parks that value, and the local it was read from
    /// stays unparked.
    #[test]
    fn test_parked_locals_a_field_read_of_a_local_does_not_park_it() {
        let found = parked(
            vec![store_value_in_field(field_of(BUFFER)), returns(BUFFER)],
            false,
        );
        assert!(!found.contains(BUFFER));
    }

    /// A block returned by its tail hands back the tail, so the tail is not parked.
    #[test]
    fn test_parked_locals_a_block_tail_returned_by_name_is_not_parked() {
        let block = expr(HirExprKind::Block(Box::new(HirBlock::with_result(
            Vec::new(),
            read(BUFFER),
            sp(),
        ))));
        let found = parked(vec![statement(HirStmtKind::Return(Some(block)))], true);
        assert!(!found.contains(BUFFER));
    }

    /// A block in statement position is an intermediate value, so its tail is read
    /// as a name and parks it.
    #[test]
    fn test_parked_locals_a_nested_block_tail_is_read_as_a_name() {
        let block = expr(HirExprKind::Block(Box::new(HirBlock::with_result(
            Vec::new(),
            read(BUFFER),
            sp(),
        ))));
        let found = parked(
            vec![statement(HirStmtKind::Expression(block)), returns(BUFFER)],
            false,
        );
        assert!(found.contains(BUFFER));
    }

    /// A chain of renames settles through every link: the parked end of the chain
    /// parks each name before it, back to the origin.
    #[test]
    fn test_parked_locals_a_chain_of_renames_parks_the_origin_at_its_end() {
        let found = parked(
            vec![
                declare(ALIAS, read(BUFFER)),
                declare(SECOND_ALIAS, read(ALIAS)),
                store_in_field(SECOND_ALIAS),
                returns(BUFFER),
            ],
            false,
        );
        assert!(found.contains(SECOND_ALIAS));
        assert!(found.contains(ALIAS));
        assert!(found.contains(BUFFER));
    }

    /// A parameter passed to a callee that keeps nothing is not parked.
    #[test]
    fn test_parked_locals_a_param_passed_to_a_borrowing_callee_is_not_parked() {
        let pass = statement(HirStmtKind::Expression(call(
            HirCallTarget::Function(FunctionId::new(0)),
            vec![read_param(OWNED)],
        )));
        assert!(!parked(vec![pass], false).contains_param(OWNED));
    }

    /// A field read passed to a callee that keeps its argument parks the field's
    /// value, not the local the field was read from.
    #[test]
    fn test_parked_locals_a_field_read_passed_to_a_keeping_callee_does_not_park_the_local() {
        let pass = statement(HirStmtKind::Expression(call(
            HirCallTarget::Function(FunctionId::new(0)),
            vec![field_of(BUFFER)],
        )));
        let found = parked(vec![pass, returns(BUFFER)], true);
        assert!(!found.contains(BUFFER));
    }

    /// `dst[0..n] = src[0..n]`, the statement `array_idioms` leaves behind.
    fn bulk_copy(dst: LocalId, src: LocalId) -> HirStmt {
        statement(HirStmtKind::ArrayCopy(HirArrayCopyStmt {
            dst: read(dst),
            src: read(src),
            elem_ty: HirType::I8,
            range: HirRangeBinary {
                lo: Box::new(expr(HirExprKind::Error)),
                hi: Box::new(expr(HirExprKind::Error)),
                inclusive: false,
                signedness: Default::default(),
            },
            lower_mode: ArrayBulkMode::RuntimeIntrinsic,
            bounds: BulkBounds::Proven,
        }))
    }

    /// The copy loop's buffers are index receivers there: folded into a bulk
    /// statement they still read elements and park nothing.
    #[test]
    fn test_parked_locals_a_bulk_copy_base_is_not_parked() {
        let found = parked(vec![bulk_copy(BUFFER, ALIAS), returns(BUFFER)], false);
        assert!(!found.contains(BUFFER));
        assert!(!found.contains(ALIAS));
    }

    /// Control: the same buffer stored in a field after the copy is parked, so
    /// the bulk statement is not what clears it.
    #[test]
    fn test_parked_locals_a_bulk_copy_destination_stored_afterwards_is_parked() {
        let found = parked(
            vec![
                bulk_copy(BUFFER, ALIAS),
                store_in_field(BUFFER),
                returns(BUFFER),
            ],
            false,
        );
        assert!(found.contains(BUFFER));
    }

    /// The accumulation shapes the scan is asked about, read off real
    /// front-end output.
    const LISTS: &str = "class Cell {
    pub v : i64;
    pub next : Cell | null;
    Cell(v : i64, own next : Cell | null) {
        self.v = v;
        self.next = next;
    }
}
fn build(n : i64) : Cell | null {
    var head : Cell | null = null;
    for (i of 0..n) {
        head = new Cell(i, own head);
    }
    return head;
}
fn handOff(n : i64) : Cell | null {
    let head : Cell | null = new Cell(0, null);
    let other : Cell | null = new Cell(n, own head);
    return other;
}
class Tally {
    pub v : i64;
    pub next : Tally | null;
    Tally(v : i64, next : Tally | null) {
        self.v = v;
        self.next = null;
    }
}
fn rebuildIgnoring(n : i64) : Tally | null {
    var head : Tally | null = null;
    for (i of 0..n) {
        head = new Tally(i, head);
    }
    return head;
}
fn widened(v : i64) : Cell | null {
    let l : Cell = new Cell(v, null);
    return l;
}
fn main() : i32 { return 0; }
";

    /// The ways two names of a returned value can be one object.
    const TWINS: &str = "class Node {
    pub v : i32;
    Node(v : i32) { self.v = v; }
    pub fn me(self) : Node { return self; }
}
enum Two { Both(Node, Node), Neither }
fn apart() : Two { let a = new Node(1); let b = new Node(2); return Two::Both(a, b); }
fn direct() : Two { let a = new Node(1); return Two::Both(a, a.me()); }
fn bothCalls() : Two { let a = new Node(1); return Two::Both(a.me(), a.me()); }
fn renamed() : Two { let a = new Node(1); let b = a.me(); return Two::Both(a, b); }
fn twiceRemoved() : Two { let a = new Node(1); let b = a.me().me(); return Two::Both(a, b); }
fn stored() : Two {
    let a = new Node(1); var b = new Node(2); b = a.me(); return Two::Both(a, b);
}
fn alone() : Node { let a = new Node(1); let b = a.me(); return b; }
fn main() : i32 { return 0; }
";

    /// A call that hands its argument back gives the object a second name, and
    /// an enum holding both names would release it twice.
    #[test]
    fn test_parked_locals_an_object_a_returned_enum_holds_twice_through_a_call_is_parked() {
        for function in ["direct", "bothCalls", "renamed", "twiceRemoved", "stored"] {
            assert!(
                parks_in(TWINS, function, "a", Keeps::Nothing),
                "`{function}`"
            );
        }
    }

    /// Two objects under two names are two releases, and a second name returned
    /// alone hands out one object once.
    #[test]
    fn test_parked_locals_distinct_objects_of_a_returned_enum_are_not_parked() {
        assert!(!parks_in(TWINS, "apart", "a", Keeps::Nothing));
        assert!(!parks_in(TWINS, "apart", "b", Keeps::Nothing));
        assert!(!parks_in(TWINS, "alone", "a", Keeps::Nothing));
    }

    const COMPARED: &str = "class Node { pub v : i32; Node(v : i32) { self.v = v; } }
class Hold { pub n : Node | null; Hold() { self.n = null; } }
fn made(v : i32) : Node | null { return new Node(v); }
fn tested(k : i32) : Node | null { let n = made(k); if (n == null) { return null; } return n; }
fn unlike(k : i32) : Node | null { let n = made(k); let c = k > 0 && n != null; if (c) { return n; } return null; }
fn reversed(k : i32) : Node | null { let n = made(k); if (null == n) { return null; } return n; }
fn looped(k : i32) : Node | null { let n = made(k); var i = 0; while (n != null && i < k) { i = i + 1; } return n; }
fn chosen(k : i32) : Node | null { let n = made(k); let c = n == null ? 1 : 2; if (c > 1) { return n; } return null; }
fn matched(k : i32) : Node | null { let n = made(k); let c = match (n == null) { true => 0, _ => k, }; if (c > 1) { return n; } return null; }
fn negated(k : i32) : Node | null { let n = made(k); if (!(n == null || k < 0)) { return n; } return null; }
fn renamed(k : i32) : Node | null { let n = new Node(k); let w : Node | null = n; if (w == null) { return null; } return n; }
fn answered(k : i32) : bool { let n = made(k); return n == null; }
fn stored(k : i32, mut h : Hold) : i32 { let n = made(k); if (n == null) { return 0; } h.n = n; return 1; }
fn storedFirst(k : i32, mut h : Hold) : bool { let n = made(k); h.n = n; return h.n == null; }
fn called(k : i32) : Node | null { let n = made(k); if (same(n) == null) { return null; } return n; }
fn same(n : Node | null) : bool | null { return n == null; }
fn main() : i32 { return 0; }";

    /// A comparison looks at the name and answers a `bool`: nothing holds the object
    /// afterwards.
    #[test]
    fn test_parked_locals_a_compared_name_is_not_parked() {
        let looking = [
            "tested", "unlike", "reversed", "looped", "chosen", "matched", "negated", "renamed",
            "answered",
        ];
        for function in looking {
            assert!(
                !parks_in(COMPARED, function, "n", Keeps::Everything),
                "{function}"
            );
        }
    }

    /// Comparing the name, or what it was stored into, does not undo the store.
    #[test]
    fn test_parked_locals_a_compared_name_stored_elsewhere_stays_parked() {
        for function in ["stored", "storedFirst"] {
            assert!(
                parks_in(COMPARED, function, "n", Keeps::Nothing),
                "{function}"
            );
        }
    }

    /// A call inside the comparison still answers for the name it is given.
    #[test]
    fn test_parked_locals_a_name_a_compared_call_keeps_is_parked() {
        assert!(parks_in(COMPARED, "called", "n", Keeps::Everything));
        assert!(!parks_in(COMPARED, "called", "n", Keeps::Nothing));
    }

    /// What every callee of a fixture does with its arguments.
    #[derive(Clone, Copy, PartialEq)]
    enum Keeps {
        Everything,
        Nothing,
    }

    /// Whether `function` of `LISTS` parks its local `name`, every argument
    /// read as kept.
    fn parks(function: &str, name: &str) -> bool {
        parks_in(LISTS, function, name, Keeps::Everything)
    }

    /// Whether `function` of `source` parks its local `name`.
    /// Takes out the releases the pass wrote: the scan runs before any of them.
    struct WithoutReleases;

    impl HirVisitMut for WithoutReleases {
        fn visit_block(&mut self, block: &mut HirBlock) {
            block
                .stmts
                .retain(|stmt| !matches!(stmt.kind, HirStmtKind::DropOwnedObject { .. }));
            walk_hir_block_mut(self, block);
        }
    }

    fn parks_in(source: &str, function: &str, name: &str, keeps: Keeps) -> bool {
        let mut program = crate::tests::analyze_code_uninlined(source);
        for f in &mut program.functions {
            WithoutReleases.visit_block(&mut f.body);
        }
        let f = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .unwrap_or_else(|| panic!("the fixture declares `{function}`"));
        let local = f
            .locals
            .iter()
            .find(|l| l.name == name)
            .unwrap_or_else(|| panic!("`{function}` declares `{name}`"))
            .id;
        let facts = OwnershipFacts::build(&program);
        ParkedLocals::of(&f.body, &facts, &|_, _| keeps == Keeps::Everything).contains(local)
    }

    /// `head = new Cell(i, head)` puts the old list in the new cell and the
    /// cell back under `head`: nothing else holds either.
    #[test]
    fn test_parked_locals_a_name_rebuilt_around_itself_is_not_parked() {
        assert!(!parks("build", "head"));
    }

    /// A constructor that ignores the argument leaves the old value live beside
    /// the new object, so the name is parked.
    #[test]
    fn test_parked_locals_a_name_rebuilt_by_a_constructor_that_ignores_it_is_parked() {
        assert!(parks("rebuildIgnoring", "head"));
    }

    /// Built into an object stored under another name, the list has a second
    /// holder.
    #[test]
    fn test_parked_locals_a_name_built_into_another_name_is_parked() {
        assert!(parks("handOff", "head"));
    }

    /// `return l` into a `Cell | null` return is `l` under a nullable widening:
    /// the cast keeps the object, so the name is handed back, not parked.
    #[test]
    fn test_parked_locals_a_name_returned_through_a_nullable_widening_is_not_parked() {
        assert!(!parks("widened", "l"));
    }
}
