//! Which values a launch gets a name for, where the name stands, and what is said of
//! the tasks that may read the object.

use axle_hir_core::verdict::{LaunchJoins, LocalRole};

use axle_hir::program::{HirFunction, HirLocal};
use axle_hir::stmt::HirStmt;
use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};

use crate::tests::{analyze_code_uninlined, user_fn};

use super::*;

const DECLARATIONS: &str = "
    class Cell { pub n : i32; Cell(n : i32) { self.n = n; } drop() { println(\"cell\"); } }
    class Box {
        pub cell : Cell;
        Box(n : i32) { self.cell = new Cell(n); }
        pub fn inner(self) : Cell { return self.cell; }
        drop() { println(\"box\"); }
    }
    class Shelf { pub item : Box; Shelf(n : i32) { self.item = new Box(n); } }
    fn read(c : Cell) : i32 { sleep(1); return c.n; }
    fn both(a : Cell, b : Cell) : i32 { sleep(1); return a.n + b.n; }
    fn count(n : i32, c : Cell) : i32 { sleep(1); return c.n + n; }
    fn part(b : Box) : Cell { sleep(1); return b.cell; }
    fn say(n : i32) : i32 { println(\"${n}\"); return n; }
    fn made(n : i32) : Box { return new Box(n); }
    fn cells(n : i32) : Cell[] { return [new Cell(n), new Cell(n)]; }
    fn handle(n : i32) : Shared<Box> { return share new Box(n); }
";

/// Runs `assert` on `pick`, declared with `parameters` and `body`.
fn on_pick(parameters: &str, body: &str, assert: impl FnOnce(&HirFunction)) {
    let source = format!("{DECLARATIONS} fn pick({parameters}) : i32 {{ {body} }}");
    assert(user_fn(&analyze_code_uninlined(&source), "pick"));
}

fn owners(function: &HirFunction) -> Vec<&HirLocal> {
    let locals = function.locals.iter();
    locals
        .filter(|local| local.role == LocalRole::LaunchedOwner)
        .collect()
}

/// How many owners `body` gets a name for.
fn named_in(parameters: &str, body: &str) -> usize {
    let mut named = 0;
    on_pick(parameters, body, |function| named = owners(function).len());
    named
}

/// What is known of the tasks on the one owner named in `body`.
fn joins_in(parameters: &str, body: &str) -> LaunchJoins {
    let mut joins = LaunchJoins::default();
    on_pick(parameters, body, |function| {
        let [owner] = owners(function)[..] else {
            panic!("`{body}` names one owner");
        };
        joins = owner.launch_joins;
    });
    joins
}

/// The compiler's names declared in a body, in the order they are written.
#[derive(Default)]
struct Declared {
    names: Vec<&'static str>,
}

impl HirVisit for Declared {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(declaration) = &stmt.kind {
            let kinds = [
                naming::OWN_ARGUMENT_TEMP_PREFIX,
                naming::OWN_OPERAND_TEMP_PREFIX,
            ];
            let kind = kinds
                .iter()
                .find(|kind| declaration.name.starts_with(**kind));
            self.names.extend(kind);
        }
        walk_hir_stmt(self, stmt);
    }
}

fn declared_in(body: &str) -> Vec<&'static str> {
    let mut declared = Declared::default();
    on_pick("", body, |function| {
        walk_hir_block(&mut declared, &function.body)
    });
    declared.names
}

const OWNER: &str = naming::OWN_ARGUMENT_TEMP_PREFIX;
const OPERAND: &str = naming::OWN_OPERAND_TEMP_PREFIX;

#[test]
fn test_launched_parts_names_every_kind_of_owner_made_in_the_argument() {
    for argument in [
        "(new Box(6)).cell",
        "made(6).cell",
        "cells(6)[1]",
        "[new Cell(1), new Cell(2)][0]",
        "handle(6).cell",
        "(new Box(6)).inner()",
        "made(6).inner()",
        "(n > 0 ? new Box(1) : made(2)).cell",
    ] {
        for launch in [
            "return await spawn read(ARG);",
            "let t = spawn read(ARG); return await t;",
            "return 1 + await spawn read(ARG);",
            "return n > 3 ? await spawn read(ARG) : 0;",
            "var t = spawn read(new Cell(1)); let a = await t; t = spawn read(ARG); return a + await t;",
        ] {
            let body = launch.replace("ARG", argument);
            assert_eq!(named_in("n : i32", &body), 1, "{body}");
        }
    }
}

#[test]
fn test_launched_parts_names_nothing_where_an_owner_exists_or_the_task_takes_the_value() {
    for body in [
        "let b = made(1); return await spawn read(b.cell);",
        "let b = made(1); return await spawn read(b.inner());",
        "let all = cells(1); return await spawn read(all[0]);",
        "return await spawn read(new Cell(1));",
        "return read((new Box(1)).cell);",
        "return await spawn say(3);",
    ] {
        assert_eq!(named_in("", body), 0, "{body}");
    }
}

#[test]
fn test_launched_parts_names_one_owner_per_argument() {
    let body = "return await spawn both((new Box(1)).cell, made(2).cell);";
    assert_eq!(named_in("", body), 2);
}

#[test]
fn test_launched_parts_names_an_acting_operand_ahead_of_the_owner_after_it() {
    let body = "return await spawn count(say(1), made(2).cell);";
    assert_eq!(declared_in(body), [OPERAND, OWNER]);
}

#[test]
fn test_launched_parts_leaves_what_cannot_be_seen_to_move() {
    for body in [
        "return await spawn count(4, made(2).cell);",
        "let k = say(1); return await spawn count(k, made(2).cell);",
    ] {
        assert_eq!(declared_in(body), [OWNER], "{body}");
    }
    let body = "return await spawn both(made(1).cell, made(2).cell);";
    assert_eq!(declared_in(body), [OWNER, OWNER]);
}

#[test]
fn test_launched_parts_keeps_an_owner_whose_task_may_run_on() {
    for body in [
        "let t = spawn read(cells(6)[1]); return 1;",
        "spawn read(cells(6)[1]); return 1;",
        "let t = spawn read(cells(6)[1]); if (n > 0) { return 1; } return await t;",
        "defer { println(\"d\"); } let t = spawn read(cells(6)[1]); return 1;",
        "let ts = [spawn read(cells(6)[1])]; return 1;",
    ] {
        assert_eq!(
            joins_in("n : i32", body),
            LaunchJoins::MayOutliveTheFrame,
            "{body}"
        );
    }
}

#[test]
fn test_launched_parts_gives_back_an_owner_whose_task_is_awaited() {
    for body in [
        "let t = spawn read(cells(6)[1]); return await t;",
        "return await spawn read(cells(6)[1]);",
        "let t = spawn read(cells(6)[1]); if (n > 0) { return await t; } return 1 + await t;",
    ] {
        assert_ne!(
            joins_in("n : i32", body),
            LaunchJoins::MayOutliveTheFrame,
            "{body}"
        );
    }
}

#[test]
fn test_launched_parts_leaves_a_result_read_past_the_launch_to_the_argument_pass() {
    let body = "return 1 + read(await spawn part((new Shelf(6)).item));";
    assert_eq!(named_in("", body), 0);
}
