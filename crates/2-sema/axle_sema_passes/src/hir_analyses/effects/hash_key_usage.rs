//! Whole-program `hash_key` usage proof — decides whether `main`'s
//! prologue draws the process-random 128-bit hash key.
//!
//! Entry: a whole [`HirProgram`], in its final post-transform shape.
//! Exit: [`HirProgram::uses_hash_key`] — `true` iff some function body
//! still holds a `hash_key` builtin call, i.e. iff codegen will emit a
//! load of `@axle_hash_seed_lo` / `@axle_hash_seed_hi`.
//!
//! # Why it is a whole-program scan and not a lowering-time flip
//!
//! The flag has exactly one consumer — codegen's `emit_hash_seed_init`, which
//! writes the two seed globals — and the two must agree on one property: *this
//! module loads the seed*. A `hash_key` call reaches the program through two
//! disjoint doors: AST lowering of a user source that spells it, and the
//! instantiation of a stdlib generic template (`HashMap<K, V>` / `HashSet<T>`),
//! whose body is cloned from `stdlib_meta.bin` and never passes through the AST
//! lowerer.
//!
//! A flip installed at the lowering door answers for the first door only — and
//! the second door is the one every real program uses, so the seed stayed zero
//! for every `HashMap` in existence while the flag reported "no hashing here".
//!
//! Deriving the fact from the property the consumer actually keys on
//! (a `HirCallTarget::Builtin` naming `hash_key`, which is verbatim the
//! condition codegen's builtin dispatcher routes to `lower_hash_key`)
//! makes both doors report the same answer, and any future third door
//! report it for free.
//!
//! # Which way "conservative" runs
//!
//! Over-approximating costs one `__axle_stdlib_random_nextI64` call and
//! two stores in `main`'s prologue of a program that never hashes.
//!
//! Under-approximating ships a key of zero: every hash degenerates to
//! the unkeyed public mix, the HashDoS resistance the containers
//! advertise is gone, and — because the globals are `internal` and
//! never stored — LLVM's GlobalOpt is free to constant-fold the zero
//! into every use, freezing it. So the scan errs towards `true`: it
//! runs last (after every body-rewriting pass), and it flags a call it
//! sees regardless of whether that call is reachable.
//!
//! An un-run pass leaves the flag `false` — the dangerous direction —
//! so [`HirProgram::assert_analyses_ran`] asserts the bit in debug
//! builds, and `tools/watchdogs/check_hash_seed_before_use.sh` asserts
//! the emitted property (a module that loads the seed also stores it)
//! on the compiler's own output.

use axle_common::abi::fn_name;
use axle_hir_core::tables::builtins;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

/// Set [`HirProgram::uses_hash_key`] — `true` iff a `hash_key` builtin
/// call survives anywhere in the program.
pub(crate) fn run(program: &mut HirProgram) {
    let hashes = hashes_a_key(program);
    program.set_uses_hash_key(hashes);
}

/// `true` if any function body holds a `hash_key` builtin call.
fn hashes_a_key(program: &HirProgram) -> bool {
    let mut scanner = HashKeyScanner { found: false };
    for f in &program.functions {
        walk_hir_block(&mut scanner, &f.body);
        if scanner.found {
            return true;
        }
    }
    false
}

/// Flags the first `hash_key` builtin call. Only `visit_expr` is
/// overridden; the default descent reaches a call nested anywhere in
/// the body (an argument, a condition, a loop step).
struct HashKeyScanner {
    found: bool,
}

impl HirVisit for HashKeyScanner {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.found {
            return;
        }
        if let HirExprKind::Call(call) = &expr.kind {
            if let HirCallTarget::Builtin(id) = &call.target {
                if builtins::name_for(*id) == Some(fn_name::HASH_KEY) {
                    self.found = true;
                    return;
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{BuiltinId, FunctionId, HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::expr::{CallEffect, HirAssignExpr, HirCallExpr, HirLValue};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    fn empty_fn(body: HirBlock) -> HirFunction {
        HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            body,
            span: Span::dummy(),
            ..Default::default()
        }
    }

    fn builtin_call_stmt(id: BuiltinId) -> HirStmt {
        let call = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Builtin(id),
                args: vec![],
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(call), Span::dummy())
    }

    // A program with no `hash_key` call leaves the seed prologue off.
    #[test]
    fn test_hash_key_usage_no_call_leaves_flag_false() {
        let mut p = HirProgram::new();
        p.push_function(empty_fn(HirBlock::new(vec![], Span::dummy())));
        run(&mut p);
        assert!(!p.uses_hash_key);
    }

    // A `hash_key` builtin call anywhere forces the seed prologue.
    #[test]
    fn test_hash_key_usage_builtin_call_flips_flag() {
        let id =
            builtins::id_for(fn_name::HASH_KEY).expect("`hash_key` is a row of the builtin table");
        let mut p = HirProgram::new();
        p.push_function(empty_fn(HirBlock::new(
            vec![builtin_call_stmt(id)],
            Span::dummy(),
        )));
        run(&mut p);
        assert!(p.uses_hash_key);
    }

    // A different builtin must not be mistaken for a hash — the scan
    // keys on the builtin's name, not on "is a builtin call".
    #[test]
    fn test_hash_key_usage_other_builtin_leaves_flag_false() {
        let hash =
            builtins::id_for(fn_name::HASH_KEY).expect("`hash_key` is a row of the builtin table");
        let other = (0..u32::MAX)
            .map(BuiltinId::new)
            .take_while(|id| builtins::name_for(*id).is_some())
            .find(|id| *id != hash)
            .expect("the builtin table holds more than the single `hash_key` row");
        let mut p = HirProgram::new();
        p.push_function(empty_fn(HirBlock::new(
            vec![builtin_call_stmt(other)],
            Span::dummy(),
        )));
        run(&mut p);
        assert!(!p.uses_hash_key);
    }

    fn hash_key_id() -> BuiltinId {
        builtins::id_for(fn_name::HASH_KEY).expect("`hash_key` is a row of the builtin table")
    }

    /// The call sits under an assignment; the descent must reach it there.
    #[test]
    fn test_hash_key_usage_call_nested_in_an_assignment_flips_flag() {
        let call = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Builtin(hash_key_id()),
                args: vec![],
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        );
        let assign = HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(call),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(assign), Span::dummy())],
            Span::dummy(),
        );
        let mut p = HirProgram::new();
        p.push_function(empty_fn(body));
        run(&mut p);
        assert!(p.uses_hash_key);
    }

    /// The scan does not stop at a clean first body.
    #[test]
    fn test_hash_key_usage_call_in_a_later_function_flips_flag() {
        let mut p = HirProgram::new();
        p.push_function(empty_fn(HirBlock::new(vec![], Span::dummy())));
        p.push_function(empty_fn(HirBlock::new(
            vec![builtin_call_stmt(hash_key_id())],
            Span::dummy(),
        )));
        run(&mut p);
        assert!(p.uses_hash_key);
    }

    /// Over-approximation is the safe side here: a call the body never reaches
    /// still seeds the key, because the opposite error ships a zero key.
    #[test]
    fn test_hash_key_usage_unreachable_call_still_flips_flag() {
        let body = HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::Return(None), Span::dummy()),
                builtin_call_stmt(hash_key_id()),
            ],
            Span::dummy(),
        );
        let mut p = HirProgram::new();
        p.push_function(empty_fn(body));
        run(&mut p);
        assert!(p.uses_hash_key);
    }
}
