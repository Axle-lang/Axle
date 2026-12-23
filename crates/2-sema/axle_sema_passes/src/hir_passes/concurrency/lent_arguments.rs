//! Who releases what a coroutine only borrows, settled where it is created.
//!
//! Calling an `async fn` copies its arguments into a frame. A borrowed one stays
//! its caller's when the caller is known to outlive the frame's last read:
//!
//! - an `await` consumes the future where it is made;
//! - a `spawn` or a `Thread` launch, whose handover already states what becomes
//!   of each argument.
//!
//! Any other future may outlive the caller, and there the frame takes the
//! argument over.
//!
//! Entry: the built HIR, machine clones cut. Exit: every call of the two shapes
//! above carries [`LentArguments::CallerKeeps`]; the escape walk, the caller's
//! release and the frame's teardown table all read that one stamp.
//!
//! A missed call keeps the default, which is the safe side for a future that
//! outlives its caller and a second release for an argument the caller goes on
//! using.

use axle_hir_core::verdict::LentArguments;

use axle_hir::expr::{HirCallExpr, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

/// Stamp every call whose coroutine leaves its borrowed arguments behind.
pub(crate) fn run(program: &mut HirProgram) {
    for f in &mut program.functions {
        KeptByTheCaller.visit_block(&mut f.body);
    }
}

struct KeptByTheCaller;

impl HirVisitMut for KeptByTheCaller {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        let created = match &mut expr.kind {
            HirExprKind::Await(awaited) => called_in_place(&mut awaited.future),
            HirExprKind::Spawn(spawn) => called_in_place(&mut spawn.call),
            _ => None,
        };
        if let Some(call) = created {
            call.effect.set_lent_arguments(LentArguments::CallerKeeps);
        }
    }
}

/// The call `expr` is, read through the casts that keep its value.
///
/// Not through a block: `await { let o = new Obj(); read(o) }` releases `o` at
/// the block's end, before the wait.
fn called_in_place(expr: &mut HirExpr) -> Option<&mut HirCallExpr> {
    match &mut expr.kind {
        HirExprKind::Call(call) => Some(call),
        HirExprKind::Cast(cast) => called_in_place(&mut cast.expr),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::program::HirProgram;
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

    use super::*;
    use crate::tests;

    const READ: &str = "class Obj { pub(file) v : i32; constructor(v : i32) { self.v = v; } }
async fn read(o : Obj) : i32 { await Async::sleep(1); return o.v; }
";

    /// What the one creation of `read` in the program was settled as, read off
    /// the coroutine the whole pipeline built.
    fn settled(caller: &str) -> LentArguments {
        struct Creations<'p> {
            program: &'p HirProgram,
            found: Vec<LentArguments>,
        }
        impl HirVisit for Creations<'_> {
            fn visit_expr(&mut self, expr: &HirExpr) {
                walk_hir_expr(self, expr);
                let HirExprKind::CoroCreate(create) = &expr.kind else {
                    return;
                };
                let resume = self.program.try_function(create.resume);
                if resume.is_some_and(|f| f.name == "read") {
                    self.found.push(create.lent_arguments);
                }
            }
        }
        let program =
            tests::analyze_code(&format!("{READ}{caller}")).expect("the fixture compiles");
        let mut creations = Creations {
            program: &program,
            found: Vec::new(),
        };
        for f in &program.functions {
            creations.visit_block(&f.body);
        }
        assert_eq!(creations.found.len(), 1, "one creation of `read`");
        creations.found[0]
    }

    #[test]
    fn test_lent_arguments_awaited_in_place_stay_with_the_caller() {
        let caller = "fn main() : i32 { let o : Obj = new Obj(1); return await read(o); }";
        assert_eq!(settled(caller), LentArguments::CallerKeeps);
    }

    #[test]
    fn test_lent_arguments_of_a_spawn_follow_its_handover() {
        let caller = "fn main() : i32 { let o : Obj = new Obj(1);
let f : Future<i32> = spawn read(o); return await f; }";
        assert_eq!(settled(caller), LentArguments::CallerKeeps);
    }

    /// The future may be awaited after `o` is gone, so the frame keeps it.
    #[test]
    fn test_lent_arguments_of_a_stored_future_go_to_the_frame() {
        let caller = "fn main() : i32 { let o : Obj = new Obj(1);
let f : Future<i32> = read(o); return await f; }";
        assert_eq!(settled(caller), LentArguments::FrameTakesOver);
    }
}
