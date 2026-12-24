//! Source programs whose `main` spawns one function, `probe`, and what the
//! compiler made of it: shared by the tests of each shape the segmenter cuts.

use axle_hir_core::naming;
use axle_hir_core::verdict::SpawnRuntime;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use crate::tests::{analyze_code, user_fn};

/// `prelude`, then a `main` that spawns `probe(1)`, whose body is `body`.
pub(super) fn spawning(prelude: &str, body: &str) -> HirProgram {
    let source = format!(
        "{prelude}fn probe(n : i32) : i32 {{ {body} }}\n\
         fn main() : i32 {{ return await spawn probe(1); }}"
    );
    analyze_code(&source).expect("the fixture compiles")
}

/// The state machine `probe` became.
pub(super) fn machine_of_probe(program: &HirProgram) -> &HirBlock {
    &user_fn(program, &naming::machine_clone_name("probe")).body
}

/// Whether `main` launches `probe` on no stack.
pub(super) fn needs_no_stack(program: &HirProgram) -> bool {
    struct Launch {
        runtime: Option<SpawnRuntime>,
    }
    impl HirVisit for Launch {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Spawn(spawn) = &expr.kind {
                self.runtime = Some(spawn.runtime);
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut launch = Launch { runtime: None };
    walk_hir_block(&mut launch, &user_fn(program, "main").body);
    launch.runtime == Some(SpawnRuntime::Coroutine)
}
