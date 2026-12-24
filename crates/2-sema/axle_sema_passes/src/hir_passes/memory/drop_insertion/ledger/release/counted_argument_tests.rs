//! A call given a counted handle returns a value of its own: the release filed
//! for the result never names the handle.

use axle_hir_core::ids::LocalId;

use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{self, HirVisit};

use crate::tests;

const LOGGED: &str = "class Log { pub n : i32; constructor() { self.n = 0; } }
class Node { pub v : i32; constructor(v : i32) { self.v = v; } }
struct Pair { left : Node; right : Node; }
fn build(k : i32, log : Shared<Log>) : Pair {
    let left = new Node(k + log.n);
    return Pair { left: left, right: new Node(k) };
}
";

/// The names whose storage a struct destructor runs on.
#[derive(Default)]
struct DestroyedAsStruct {
    locals: Vec<LocalId>,
}

impl HirVisit for DestroyedAsStruct {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::StackDtor { ptr, .. } = &stmt.kind {
            self.locals.extend(ptr.peel_to_local());
        }
        visitor::walk_hir_stmt(self, stmt);
    }
}

#[test]
fn test_file_release_a_struct_built_beside_a_counted_handle_never_names_the_handle() {
    let program = tests::analyze_code_uninlined(&format!(
        "{LOGGED}fn caller(k : i32) : i32 {{
            let log : Shared<Log> = share new Log();
            let pair = build(k, log);
            return pair.left.v + log.n;
        }}"
    ));
    let caller = program
        .functions
        .iter()
        .find(|f| f.name == "caller")
        .expect("the fixture declares `caller`");
    let mut destroyed = DestroyedAsStruct::default();
    destroyed.visit_block(&caller.body);
    let log = caller
        .locals
        .iter()
        .find(|local| local.name == "log")
        .expect("`caller` declares `log`");
    assert!(!destroyed.locals.contains(&log.id));
}
