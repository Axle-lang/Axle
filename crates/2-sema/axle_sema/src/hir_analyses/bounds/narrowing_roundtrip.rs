//! `x as i32 as i64` under a proven fit becomes `x`.
//!
//! A bounded accessor takes an `i32` index, and the retarget `fault_lower` and
//! the ordinary lowering perform leaves the caller's `x as i32` under the
//! accessor body's own `as i64`. Once `range` or `relational` stamped the
//! truncation [`NarrowingFit::SignedValue`], the pair is the identity on `x`,
//! and this walk writes it that way. LLVM cannot do it from the `nsw` flag: it
//! rewrites `sext (trunc nsw x)` into a shift pair that has dropped the flag, so
//! left in the tree the pair costs two ALU operations on every address built
//! through it, at every optimisation level.
//!
//! **Entry**: `relational` has stamped the width witness, and `fault_lower` and
//! `accessor_coalesce` have finished moving casts about — the recognisers they
//! run read the pair, so folding earlier would blind them. **Exit**: no
//! sign-extension of a proven truncation of its own type remains; every other
//! node is untouched.
//!
//! **Which way "conservative" runs.** A missed fold keeps the pair and costs the
//! two operations. A *wrong* fold changes the value an index carries, so the
//! walk acts only on the witness a pass wrote (`HirExpr::take_proven_round_trip`
//! reads the stamp and nothing else), never on the shape of the pair.

use axle_hir::decision::{record, Decision, Outcome, Subject};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{HirExpr, HirProgram};

/// The name this pass files its journal entries under.
pub(crate) const PASS_NAME: &str = "narrowing_roundtrip";

/// Entry point: fold every proven round trip in the program's rewritable bodies.
pub(crate) fn run(program: &mut HirProgram) {
    for function in program.iter_rewritable_functions_mut() {
        RoundTripFolder.visit_block(&mut function.body);
    }
}

struct RoundTripFolder;

impl HirVisitMut for RoundTripFolder {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Children first: a folded operand may itself be the outer half of
        // another pair.
        walk_hir_expr_mut(self, expr);
        let id = expr.id;
        let Some(folded) = expr.take_proven_round_trip() else {
            return;
        };
        let proven_by = folded.proven_by;
        record(move || Decision {
            pass: PASS_NAME,
            function: None,
            node: Some(id),
            subject: Subject::NarrowingWidth,
            outcome: Outcome::Applied(proven_by),
            detail: "sign-extension of a value-preserving truncation read back as its operand"
                .to_string(),
        });
        *expr = folded.operand;
    }
}
