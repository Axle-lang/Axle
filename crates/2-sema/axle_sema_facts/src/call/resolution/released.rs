//! Which destructor bodies a release can run.
//!
//! A teardown names a type and carries no call site, so whoever follows calls
//! alone never sees the `drop()` it runs. Everyone who follows them asks here:
//! the call graph, the reading of a wait at one site, the termination proof.
//!
//! ```text
//!   statement ──► what it releases ──┬─ an object ───► its owner's class ───┐
//!                                    ├─ a trait ─────► each declarer ───────┤
//!                                    ├─ array slots ─► what one slot is owed┼─► bodies
//!                                    ├─ an enum ─────► every payload ───────┤
//!                                    └─ a handle ────► the last drop ───────┘
//! ```
//!
//! # Which way "conservative" runs
//!
//! A body named here **may** run: which variant an enum holds, which class a
//! trait value has and whether a reference is the last are decided at run time.
//! A type with no destructor contributes nothing, [`DtorIndex`] knowing every
//! one the program has.
//!
//! Entry: a program and the index of its destructors. Exit: the bodies of one
//! node; nothing is written.

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArrayElementCleanup, ReleaseShape};

use axle_hir::expr::HirExprKind;
use axle_hir::program::HirProgram;
use axle_hir::query::destructors::DtorIndex;
use axle_hir::stmt::HirStmtKind;

/// The destructor bodies the releases of one program can run.
#[derive(Clone, Copy)]
pub struct ReleasedBodies<'a> {
    pub program: &'a HirProgram,
    pub destructors: &'a DtorIndex,
}

impl ReleasedBodies<'_> {
    /// The bodies the statement `kind` can run by releasing something, empty for
    /// one that releases nothing. What its operands and nested statements run is
    /// theirs.
    ///
    /// Exhaustive, so a new teardown statement is classified here before any
    /// reader can miss the body it runs.
    pub fn of_stmt(&self, kind: &HirStmtKind) -> Vec<FunctionId> {
        match kind {
            HirStmtKind::StackDtor { class, .. } => {
                self.destructors.of_exactly(*class).into_iter().collect()
            }
            HirStmtKind::DropOwnedObject { class_id, .. } => {
                self.of_owned(*class_id).into_iter().collect()
            }
            HirStmtKind::CloseStdlibHandle { teardown, .. } => vec![*teardown],
            HirStmtKind::DropTraitObject { trait_id, .. } => self.of_trait(*trait_id),
            HirStmtKind::FreeArray {
                ptr,
                element_cleanup,
            } => self.of_held_slots(element_cleanup, ptr.ty.array_element()),
            HirStmtKind::ReclaimSlot { place, cleanup } => {
                self.of_held_slots(cleanup, Some(&place.ty))
            }
            HirStmtKind::DropEnumPayload { enum_ty, .. } => self.of_enum(*enum_ty),
            HirStmtKind::DropClosureEnv { owned_fields, .. } => owned_fields
                .iter()
                .filter_map(|captured| self.of_owned(captured.class_id))
                .collect(),
            HirStmtKind::CancelFutureHandle { handle } => self.of_abandoned_result(&handle.ty),

            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::StringFree(_)
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => Vec::new(),
        }
    }

    /// The body the expression `kind` can run by giving a `Shared<T>` reference
    /// back.
    pub fn of_expr(&self, kind: &HirExprKind) -> Option<FunctionId> {
        let HirExprKind::RefcountDec { class_id, .. } = kind else {
            return None;
        };
        self.of_owned(*class_id)
    }

    /// An object held under the type `class`, which may be of a subclass.
    fn of_owned(&self, class: Option<TypeId>) -> Option<FunctionId> {
        self.destructors.of_object(class?)
    }

    /// Any declarer of the trait: the tags the dispatch switches on.
    fn of_trait(&self, trait_id: TypeId) -> Vec<FunctionId> {
        self.program
            .trait_impl_closure(trait_id)
            .into_iter()
            .filter_map(|class| self.destructors.of_object(class))
            .collect()
    }

    /// One slot declared `held`. Giving a task up runs what releases its result, which
    /// the type of the handle says and the cleanup does not.
    fn of_held_slots(&self, slot: &ArrayElementCleanup, held: Option<&HirType>) -> Vec<FunctionId> {
        let task = held.filter(|_| *slot == ArrayElementCleanup::CancelTask);
        match task {
            Some(handle) => self.of_abandoned_result(handle),
            None => self.of_slots(slot),
        }
    }

    /// One slot of an array, every slot being released alike.
    fn of_slots(&self, slot: &ArrayElementCleanup) -> Vec<FunctionId> {
        match slot {
            ArrayElementCleanup::DtorThenFree(class) | ArrayElementCleanup::ValueDtor(class) => {
                self.of_owned(Some(*class)).into_iter().collect()
            }
            ArrayElementCleanup::RefcountDec(class, _) => {
                self.of_owned(*class).into_iter().collect()
            }
            ArrayElementCleanup::TraitObject(trait_id) => self.of_trait(*trait_id),
            ArrayElementCleanup::None
            | ArrayElementCleanup::WeakDec
            | ArrayElementCleanup::FreeString
            | ArrayElementCleanup::FreeBuffer
            // No payload is proven to hold tasks of its own: `of_held_slots` answers.
            | ArrayElementCleanup::CancelTask => Vec::new(),
        }
    }

    /// Every payload of the enum, whichever variant the value holds.
    fn of_enum(&self, enum_ty: TypeId) -> Vec<FunctionId> {
        self.program
            .derive_enum_teardown(enum_ty, self.destructors)
            .iter()
            .flat_map(|teardown| teardown.shapes())
            .flat_map(|shape| self.of_shape(shape))
            .collect()
    }

    /// The result nobody awaits, which cancelling the task releases when it has
    /// already settled.
    fn of_abandoned_result(&self, handle: &HirType) -> Vec<FunctionId> {
        let HirType::Future(result) = handle else {
            return Vec::new();
        };
        result
            .enum_payload_release(|elem| self.program.owned_slot_release(elem, self.destructors))
            .iter()
            .flat_map(|shape| self.of_shape(shape))
            .collect()
    }

    fn of_shape(&self, shape: &ReleaseShape) -> Vec<FunctionId> {
        match shape {
            ReleaseShape::Object(class) | ReleaseShape::Shared(class) => {
                self.of_owned(*class).into_iter().collect()
            }
            ReleaseShape::Value(class) => self.of_owned(Some(*class)).into_iter().collect(),
            ReleaseShape::Array(slots) => self.of_slots(slots),
            ReleaseShape::Slots(slots) => self.of_slots(slots.value_release()),
            ReleaseShape::Enum(inner) => self.of_enum(*inner),
            ReleaseShape::String | ReleaseShape::Weak => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use axle_hir_core::naming;

    use axle_hir::expr::HirExpr;
    use axle_hir::stmt::HirStmt;
    use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

    use super::*;
    use crate::test_support::analyze_code;

    /// The classes whose `drop()` some release of a body may run.
    struct Dropped<'a> {
        released: ReleasedBodies<'a>,
        classes: BTreeSet<String>,
    }

    impl Dropped<'_> {
        fn note(&mut self, bodies: impl IntoIterator<Item = FunctionId>) {
            let program = self.released.program;
            for body in bodies {
                let destructor = program
                    .functions
                    .iter()
                    .find(|f| f.id == body)
                    .expect("a released body is a function of the program");
                self.classes.extend(
                    destructor
                        .kind
                        .destructor_class()
                        .map(|class| program.type_def(class).name().to_string()),
                );
            }
        }
    }

    impl HirVisit for Dropped<'_> {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            self.note(self.released.of_stmt(&stmt.kind));
            walk_hir_stmt(self, stmt);
        }

        fn visit_expr(&mut self, expr: &HirExpr) {
            self.note(self.released.of_expr(&expr.kind));
            walk_hir_expr(self, expr);
        }
    }

    /// The classes whose `drop()` the releases of `job` may run, `job` being
    /// `body` after `declarations`.
    fn dropped_by(declarations: &str, body: &str) -> Vec<String> {
        dropped_in("job", declarations, body)
    }

    /// [`dropped_by`], for the releases written in `function`.
    fn dropped_in(function: &str, declarations: &str, body: &str) -> Vec<String> {
        let source = format!(
            "class Loud {{\n\
                 pub v : i32;\n\
                 Loud(v : i32) {{ self.v = v; }}\n\
                 drop() {{ println(\"${{self.v}}\"); }}\n\
             }}\n\
             class Quiet {{ pub v : i32; Quiet(v : i32) {{ self.v = v; }} }}\n\
             {declarations}\n\
             fn job(n : i32) : void {{ {body} }}\n"
        );
        let program = analyze_code(&source).expect("the fixture compiles");
        let destructors = DtorIndex::build(&program);
        let mut dropped = Dropped {
            released: ReleasedBodies {
                program: &program,
                destructors: &destructors,
            },
            classes: BTreeSet::new(),
        };
        let released_in = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .expect("the program has the function the test reads");
        walk_hir_block(&mut dropped, &released_in.body);
        dropped.classes.into_iter().collect()
    }

    #[test]
    fn test_released_bodies_find_the_drop_behind_every_holder() {
        let held = "enum Held { Empty, Of(Loud), Many(Loud[]), Handle(Shared<Loud>) }";
        let bodies = [
            "let a = new Loud(n); println(\"${a.v}\");",
            "let a = new Loud[2]; a[0] = new Loud(n);",
            "let a = share new Loud(n); println(\"${a.v}\");",
            "let a = new Shared<Loud>[2];",
            "let a : Held = Held::Of(new Loud(n));",
            "let a : Held = Held::Many(new Loud[2]);",
            "let a : Held = Held::Handle(share new Loud(n));",
        ];
        for body in bodies {
            assert_eq!(dropped_by(held, body), ["Loud"], "`{body}`");
        }
    }

    /// The twin of the test above: the same holders over a class with no
    /// destructor run nothing.
    #[test]
    fn test_released_bodies_are_none_for_a_class_without_a_drop() {
        let held = "enum Held { Empty, Of(Quiet), Many(Quiet[]), Text(string) }";
        let bodies = [
            "let a = new Quiet(n); println(\"${a.v}\");",
            "let a = new Quiet[2]; a[0] = new Quiet(n);",
            "let a = share new Quiet(n); println(\"${a.v}\");",
            "let a : Held = Held::Of(new Quiet(n));",
            "let a : Held = Held::Many(new Quiet[2]);",
            "let a : Held = Held::Text(\"${n}\");",
        ];
        for body in bodies {
            assert!(dropped_by(held, body).is_empty(), "`{body}`");
        }
    }

    /// The variant is chosen at run time, so a value built as one of them counts
    /// the payloads of the others.
    #[test]
    fn test_released_bodies_of_an_enum_count_every_variant() {
        let either = "class Bell {\n\
                          pub v : i32;\n\
                          Bell(v : i32) { self.v = v; }\n\
                          drop() { println(\"bell\"); }\n\
                      }\n\
                      enum Either { One(Loud), Two(Bell) }";
        let body = "let a : Either = n > 0 ? Either::One(new Loud(n)) : Either::Two(new Bell(n));";
        assert_eq!(dropped_by(either, body), ["Bell", "Loud"]);
    }

    /// A trait value may be of any class that declares it, the slots of an array
    /// of them too; a declarer without a `drop()` adds nothing. One value is
    /// released by the function every site of its trait calls.
    #[test]
    fn test_released_bodies_of_a_trait_are_those_of_its_declarers() {
        let named = "trait Named { fn name(self) : i32; }\n\
                     class Horn : Named {\n\
                         Horn() {}\n\
                         pub fn name(self) : i32 { return 1; }\n\
                         drop() { println(\"horn\"); }\n\
                     }\n\
                     class Mute : Named {\n\
                         Mute() {}\n\
                         pub fn name(self) : i32 { return 2; }\n\
                     }\n\
                     fn made(n : i32) : Named {\n\
                         if (n > 0) { return new Horn(); }\n\
                         return new Mute();\n\
                     }";
        assert_eq!(
            dropped_in(
                &naming::trait_destroy("Named"),
                named,
                "let a : Named = made(n); println(\"${a.name()}\");"
            ),
            ["Horn"]
        );
        assert_eq!(
            dropped_by(named, "let a = new Named[2]; a[0] = made(n);"),
            ["Horn"]
        );
    }

    /// A task nobody awaits leaves its result to the cancel, which releases it
    /// here when the task has already settled.
    #[test]
    fn test_released_bodies_count_the_result_of_an_abandoned_task() {
        let task = "fn work(n : i32) : Loud { sleep(1); return new Loud(n); }";
        assert_eq!(dropped_by(task, "let h = spawn work(n);"), ["Loud"]);
    }
}
