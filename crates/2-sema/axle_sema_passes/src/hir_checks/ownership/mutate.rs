//! **E0281** `mut<T>` parameter declared but never mutated.
//!
//! Walks the function body for assignments / compound-assigns /
//! inc-dec whose target is a `HirLValue::Param(id)`, and for a parameter
//! lent on by address (`&p`, the shape `param_passing` gives an argument
//! bound to a `mut` struct parameter), or lent on as an argument the callee
//! takes `mut` (`c.inc()`, `bump(p)`, `super(p)`): the callee may write it. Any `mut<T>`
//! parameter whose id never appears as one of these surfaces as E0281.
//!
//! A write through a local that may name the parameter's storage is a write to
//! the parameter (`let m = mobs[i]; m.hit();`), the relation E0283 refuses on
//! when the parameter is read-only: the two rules read one answer, so a
//! signature cannot be refused for lacking `mut` and for having it.
//!
//! A lent argument is asked of that relation too, because a counted handle
//! reaches its callee through a cast (`c.bump()` on a `Shared<T>` passes `c as
//! T`), which changes the representation and not the storage.

use std::collections::HashSet;

use axle_common::OwnershipKind;
use axle_hir_core::ids::ParamId;
use axle_hir_core::naming;

use axle_hir::expr::{HirExpr, HirExprKind, RootBinding};
use axle_hir::program::{HirFunction, HirParameter, HirProgram, HirTraitMethod};
use axle_hir::stmt::{HirStmt, HirStmtKind, HirSuperCall};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::place::result_sources::ResultSources;
use axle_sema_facts::place::storage_names::{StorageName, StorageNames};

use crate::error::SemanticError;

/// The conventions the trait contracts a method honours impose on it.
///
/// An implementer must spell `mut` where the contract does, whether or not its
/// own body writes: `readBytes(mut buf)` on a stream that fills the buffer
/// through a raw address is still the contract's `mut`, not a choice to flag.
struct ContractConventions<'a> {
    contracts: Vec<&'a HirTraitMethod>,
}

impl<'a> ContractConventions<'a> {
    fn of(program: &'a HirProgram, f: &'a HirFunction) -> Self {
        Self {
            contracts: program.contracts_honoured_by(f),
        }
    }

    /// Whether a contract declares `mut` at the value position `param` holds
    /// in `f` (a contract lists no receiver).
    fn requires_mut(&self, f: &HirFunction, param: &HirParameter) -> bool {
        let Some(position) = f
            .params
            .iter()
            .filter(|p| p.name != naming::SELF_PARAM_NAME)
            .position(|p| p.id == param.id)
        else {
            return false;
        };
        self.contracts.iter().any(|contract| {
            contract
                .params
                .get(position)
                .is_some_and(|slot| slot.ownership == OwnershipKind::Mutable)
        })
    }
}

/// Walk one function body and emit E0281 for every `mut<T>`
/// parameter whose binding is never on the LHS of a write.
pub(super) fn check_function(
    program: &HirProgram,
    sources: &ResultSources,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    // The `mut self` receiver is exempt: its mutability is a semantic contract
    // ("this method may mutate the receiver"), not an ordinary `mut<T>` param
    // whose declared mutation must be observed — a `mut self` that happens not
    // to write on every path is not a mistake (as `&mut self` is not in Rust).
    let receiver = f.receiver_param();
    let imposed = ContractConventions::of(program, f);
    let muts: Vec<_> = f
        .mut_params()
        .filter(|p| Some(p.id) != receiver)
        .filter(|p| !imposed.requires_mut(f, p))
        .collect();
    if muts.is_empty() {
        return;
    }

    let names = StorageNames::of_function_following(program, f, sources);
    let mut tracker = MutationTracker {
        program,
        names: &names,
        guarded: muts.iter().map(|p| p.id).collect(),
        mutated: HashSet::new(),
    };
    tracker.visit_block(&f.body);

    for p in muts {
        if !tracker.mutated.contains(&p.id) {
            errors.push(SemanticError::mut_param_never_mutated(&p.name, p.span));
        }
    }
}

struct MutationTracker<'a> {
    program: &'a HirProgram,
    names: &'a StorageNames<'a>,
    /// The `mut` parameters whose mutation is being looked for.
    guarded: Vec<ParamId>,
    mutated: HashSet<ParamId>,
}

impl MutationTracker<'_> {
    /// A write lands on `root`: the parameter itself, or every guarded
    /// parameter a local root may name the storage of.
    fn mark(&mut self, root: RootBinding) {
        match root {
            RootBinding::Param(id) => {
                self.mutated.insert(id);
            }
            RootBinding::Local(id) => {
                for param in &self.guarded {
                    let is_param = |name| name == StorageName::Param(*param);

                    if self.names.local_reaches(id, is_param) {
                        self.mutated.insert(*param);
                    }
                }
            }
        }
    }

    /// `lent` is handed to something that may write it: every guarded
    /// parameter whose storage it may be is written.
    fn mark_lent(&mut self, lent: &HirExpr) {
        for param in &self.guarded {
            let is_param = |name| name == StorageName::Param(*param);
            if self.names.reaches(lent, is_param) {
                self.mutated.insert(*param);
            }
        }
    }
}

impl HirVisit for MutationTracker<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(lv) = expr.lvalue_write_target() {
            if let Some(root) = lv.root_binding() {
                self.mark(root);
            }
        }

        // Lending the parameter on is a write the callee may perform.
        if let HirExprKind::AddrOf(place) = &expr.kind {
            self.mark_lent(place);
        }

        if let HirExprKind::Call(call) = &expr.kind {
            for lent in self.program.lent_arguments(call) {
                self.mark_lent(lent);
            }
        }
        walk_hir_expr(self, expr);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::SuperCall(call) = &stmt.kind {
            for lent in self.lent_to_the_base_constructor(call) {
                self.mark_lent(lent);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

impl MutationTracker<'_> {
    /// The arguments of `super(…)` the base constructor takes `mut`: it may
    /// write them, as any callee may write what it is lent. The constructor's
    /// receiver is not written in the call, so it pairs with no argument.
    fn lent_to_the_base_constructor<'c>(&self, call: &'c HirSuperCall) -> Vec<&'c HirExpr> {
        let Some(base) = call.base_ctor else {
            return Vec::new();
        };

        let Some(ctor) = self.program.functions.get(base.0 as usize) else {
            return Vec::new();
        };

        let receiver = ctor.receiver_param();
        ctor.params
            .iter()
            .filter(|param| Some(param.id) != receiver)
            .zip(&call.args)
            .filter(|(param, _)| param.ownership == OwnershipKind::Mutable)
            .map(|(_, arg)| arg)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use axle_common::OwnershipKind;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, ParamId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
    use axle_hir::program::HirParameter;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// A single `mut<Box>` parameter `p` at id 0.
    fn mut_param() -> HirParameter {
        HirParameter {
            id: ParamId::new(0),
            name: "p".into(),
            ty: HirType::User(TypeId::new(1)),
            ownership: OwnershipKind::Mutable,
            ..Default::default()
        }
    }

    /// `fn f(mut p : Box) { <stmts> }`.
    fn mut_fn(stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            kind: HirFunctionKind::Free,
            params: vec![mut_param()],
            return_type: HirType::Unit,
            body: HirBlock::new(stmts, sp()),
            span: sp(),
            ..Default::default()
        }
    }

    /// `p = <value>;` — a write whose root binding is the `mut` param.
    fn write_to_param() -> HirStmt {
        let value = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        let assign = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Param(ParamId::new(0)),
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), sp())
    }

    fn run(f: &HirFunction) -> Vec<SemanticError> {
        let mut errors = Vec::new();
        check_function(
            &HirProgram::new(),
            &ResultSources::disabled(),
            f,
            &mut errors,
        );
        errors
    }

    /// A `mut<T>` parameter written at least once is clean — no E0281.
    #[test]
    fn test_mutate_mut_param_written_is_clean() {
        let errs = run(&mut_fn(vec![write_to_param()]));
        assert!(
            errs.is_empty(),
            "a mutated mut param must pass, got {errs:?}"
        );
    }

    /// A `mut<T>` parameter never written surfaces E0281, naming `p`.
    #[test]
    fn test_mutate_mut_param_never_mutated_emits_e0281() {
        let errs = run(&mut_fn(vec![]));
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert_eq!(errs[0].code, ErrorCode::E0281);
        assert!(errs[0].message.contains('p'), "{:?}", errs[0]);
    }

    /// A function with no `mut` parameter at all never fires E0281 — the
    /// rule is scoped to declared `mut<T>` params.
    #[test]
    fn test_mutate_no_mut_param_is_clean() {
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            kind: HirFunctionKind::Free,
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "p".into(),
                ty: HirType::User(TypeId::new(1)),
                ownership: OwnershipKind::Borrowed,
                ..Default::default()
            }],
            return_type: HirType::Unit,
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        };
        assert!(run(&f).is_empty());
    }
}

/// Source-level tests: a body-less store reaches the rule through the real
/// front end, so the argument position the target declares is the one sema
/// assembles. Each acceptance is paired with the refusal of the same parameter
/// never written.
#[cfg(test)]
mod source_tests {
    use crate::error::ErrorCode;
    use crate::tests::analyze_code_recovering;

    /// The codes of every diagnostic `source` draws. The fixture must lex and
    /// parse, so an accepted program is never an empty list born of a broken
    /// fixture.
    fn refusals(source: &str) -> Vec<ErrorCode> {
        let (_, errors) = analyze_code_recovering(source);
        errors.iter().map(|e| e.code).collect()
    }

    fn accepts(source: &str) -> bool {
        refusals(source).is_empty()
    }

    fn program(function: &str) -> String {
        format!("{function}\nfn main() : i32 {{ return 0; }}\n")
    }

    #[test]
    fn test_mutate_mut_param_written_by_a_vector_store_is_clean() {
        let source = program("fn w(mut o : f32[]) { f32x8::splat(1.0 as f32).store(o, 0); }");
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    #[test]
    fn test_mutate_mut_param_written_by_a_compressed_store_is_clean() {
        let source =
            program("fn w(mut o : i32[], v : i32x4) { v.storeCompressed(o, 0, v.eq(v)); }");
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    #[test]
    fn test_mutate_mut_param_written_by_a_word_store_is_clean() {
        let source = program("fn w(mut b : i8[]) { setU32BE(b, 0, 7 as u32); }");
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    #[test]
    fn test_mutate_mut_param_only_loaded_from_emits_e0281() {
        let source = program("fn w(mut o : f32[]) : f32 { return f32x8::load(o, 0).sum(); }");
        assert_eq!(refusals(&source), vec![ErrorCode::E0281]);
    }
}
