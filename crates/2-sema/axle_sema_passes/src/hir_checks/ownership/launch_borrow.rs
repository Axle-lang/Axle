//! **E0509** — a borrowed object handed to a thread or task.
//!
//! A launch outlives the call that made it: the worker reads its arguments for
//! as long as it runs, which may be longer than the frame that owns them. So an
//! object it is given must not depend on that frame — a `Shared<T>` or
//! `Weak<T>` (the task keeps a count of its own), an `own` hand-over (the task
//! becomes the only owner), or a value with no storage behind it. An object the
//! launching function only *borrows* is none of these: the caller keeps and
//! releases it, whatever the task is still doing.
//!
//! The refused shapes are a borrowed parameter, the borrowed receiver `self`, a
//! field read out of either (`self.gate`, `self.pool.gate`), and a local bound to
//! one of those. Their type decides what counts as an object
//! ([`HirProgram::is_launch_object`]): a scalar, a `string`, a value struct, a
//! counted handle and a stdlib handle are copied or counted and stay legal.
//!
//! Which way it errs: a field of an object the frame itself owns (`job.state`
//! for a local `job`) is accepted — the frame owns it and the launch's handover
//! decides its fate. Only a place whose owner is somebody else is refused.
//!
//! The sibling of `borrow_escape` (E0513), which refuses a borrow that leaves
//! through a return or a store; a launch is a third way out. The address of a
//! caller local (`spawn f(&x)`) is the builder's own refusal, upstream.
//!
//! Entry: the HIR is built. Exit: every launch argument naming a borrowed
//! object has surfaced E0509.

use std::collections::HashMap;

use axle_hir_core::ids::{LocalId, ParamId};

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue, HirSpawn, PlaceRef};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::HirVisit;

use super::place_aliases::{each_candidate, AliasWalk, PlaceAliases};
use super::projection::field_path;
use crate::error::SemanticError;

/// Refuse every borrowed object `f` hands to a launch.
pub(crate) fn check_function(
    program: &HirProgram,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    let borrowed_params: HashMap<ParamId, String> = f
        .params
        .iter()
        .filter(|p| !p.ownership.retains_argument())
        .map(|p| (p.id, p.name.clone()))
        .collect();
    if borrowed_params.is_empty() {
        return;
    }
    let receiver_name = f
        .receiver_param()
        .and_then(|receiver| borrowed_params.get(&receiver).cloned());
    let mut visitor = LaunchBorrow {
        program,
        borrowed_params,
        receiver_name,
        aliases: PlaceAliases::new(),
        errors,
    };
    visitor.visit_block(&f.body);
}

struct LaunchBorrow<'a> {
    program: &'a HirProgram,
    /// Every parameter the function does not own, by id, with its name.
    borrowed_params: HashMap<ParamId, String>,
    /// How the borrowed receiver is named, `None` when the function owns it or
    /// has none.
    receiver_name: Option<String>,
    /// Locals currently bound to a borrowed place, with its path.
    aliases: PlaceAliases<String>,
    errors: &'a mut Vec<SemanticError>,
}

impl LaunchBorrow<'_> {
    /// E0509 for each argument of `spawn` that is a borrowed object.
    fn refuse_borrowed_arguments(&mut self, spawn: &HirSpawn) {
        for arg in spawn.launch_args() {
            if !self.program.is_launch_object(&arg.ty) {
                continue;
            }
            if let Some(name) = self.borrowed_names(arg).first() {
                self.errors
                    .push(SemanticError::launch_argument_borrowed(name, arg.span));
            }
        }
    }

    /// The paths of `value` when it may be a borrowed place, seen through an
    /// upcast (which hands on the same object). A local bound to several places
    /// yields each of them.
    fn borrowed_names(&self, value: &HirExpr) -> Vec<String> {
        let value = value.peel_casts();
        let Some(place) = value.as_place() else {
            return Vec::new();
        };
        match place {
            PlaceRef::Field(_) | PlaceRef::SafeField(_) => {
                each_candidate(self.aliases.widest(), |candidate| {
                    let root_name = |root: PlaceRef<'_>| self.root_name(root, candidate);
                    field_path(self.program, value, &root_name)
                })
            }
            root => each_candidate(self.aliases.widest(), |candidate| {
                self.root_name(root, candidate)
            }),
        }
    }

    /// The name of the borrowed binding `root` is, or `None`. A local that may
    /// name several places answers with its `candidate`th.
    fn root_name(&self, root: PlaceRef<'_>, candidate: usize) -> Option<String> {
        match root {
            PlaceRef::Param(id) => self
                .borrowed_params
                .get(id)
                .filter(|_| candidate == 0)
                .cloned(),
            PlaceRef::SelfExpr => self.receiver_name.clone().filter(|_| candidate == 0),
            PlaceRef::Local(id) => self.aliases.places(*id).get(candidate).cloned(),
            PlaceRef::Field(_)
            | PlaceRef::SafeField(_)
            | PlaceRef::Global(_)
            | PlaceRef::ScopedPath { .. }
            | PlaceRef::Index(_)
            | PlaceRef::TupleAccess { .. } => None,
        }
    }

    /// Record, or clear, what a local is bound to.
    fn rebind(&mut self, local: LocalId, value: Option<&HirExpr>) {
        let paths = value.map(|v| self.borrowed_names(v)).unwrap_or_default();
        self.aliases.rebind(local, paths);
    }
}

impl AliasWalk for LaunchBorrow<'_> {
    type Place = String;

    fn aliases(&mut self) -> &mut PlaceAliases<String> {
        &mut self.aliases
    }

    fn diagnostics(&mut self) -> Option<&mut Vec<SemanticError>> {
        Some(&mut *self.errors)
    }
}

impl HirVisit for LaunchBorrow<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.walk_tracked_stmt(stmt);
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.rebind(decl.local, decl.init.as_ref());
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Spawn(spawn) = &expr.kind {
            self.refuse_borrowed_arguments(spawn);
        }
        self.walk_tracked_expr(expr);
        if let HirExprKind::Assign(assign) = &expr.kind {
            if let HirLValue::Local(id) = &assign.target {
                self.rebind(*id, Some(&assign.value));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::error::ErrorCode;
    use crate::tests::{accepts, refusals};

    /// The objects every fixture launches over, and the readers that take them.
    const PRELUDE: &str = r#"
use std::concurrent::{CountDownLatch, Thread};
use std::lang::IllegalStateException;

class Node {
    pub n : i64;

    constructor(n : i64) {
        self.n = n;
    }

    pub fn get(self) : i64 {
        return self.n;
    }
}

fn read(h : Node) : i64 {
    return h.n;
}

fn readShared(h : Shared<Node>) : i64 {
    return h.n;
}

fn readAll(xs : i64[]) : i64 {
    return xs[0];
}

fn tick(latch : CountDownLatch) : i32 {
    latch.countDown();
    return 0;
}

fn touch(n : i64) : i64 {
    return n;
}
"#;

    fn with_prelude(body: &str) -> String {
        format!("{PRELUDE}{body}")
    }

    fn refused(body: &str) -> Vec<ErrorCode> {
        refusals(&with_prelude(body))
    }

    fn is_accepted(body: &str) -> bool {
        accepts(&with_prelude(body))
    }

    const BORROWED_PARAMETER: &str = r#"
fn start(h : Node) : Future<i64> {
    return spawn read(h);
}

fn main() : i32 {
    let h : Node = new Node(1);
    let f : Future<i64> = start(h);
    let v : i64 = await f;
    return 0;
}
"#;

    const MUT_PARAMETER: &str = r#"
fn start(mut h : Node) : Future<i64> {
    h.n = 2;
    return spawn read(h);
}

fn main() : i32 {
    return 0;
}
"#;

    const BORROWED_ARRAY_PARAMETER: &str = r#"
fn start(xs : i64[]) : Future<i64> {
    return spawn readAll(xs);
}

fn main() : i32 {
    return 0;
}
"#;

    const BORROWED_FIELD: &str = r#"
class Holder {
    pub node : Node;

    constructor(own n : Node) {
        self.node = n;
    }

    pub fn go(self) : Future<i64> {
        return spawn read(self.node);
    }
}

fn main() : i32 {
    return 0;
}
"#;

    const NESTED_FIELD: &str = r#"
class Holder {
    pub node : Node;

    constructor(own n : Node) {
        self.node = n;
    }
}

class Outer {
    pub inner : Holder;

    constructor(own h : Holder) {
        self.inner = h;
    }

    pub fn go(self) : Future<i64> {
        return spawn read(self.inner.node);
    }
}

fn main() : i32 {
    return 0;
}
"#;

    const METHOD_RECEIVER: &str = r#"
class Boxed {
    pub n : i64;

    constructor(n : i64) {
        self.n = n;
    }

    pub fn get(self) : i64 {
        return self.n;
    }

    pub fn go(self) : Future<i64> {
        return spawn self.get();
    }
}

fn main() : i32 {
    return 0;
}
"#;

    const ALIAS_OF_A_FIELD: &str = r#"
class Holder {
    pub node : Node;

    constructor(own n : Node) {
        self.node = n;
    }

    pub fn go(self) : i64 {
        let alias : Node = self.node;
        let f : Future<i64> = spawn read(alias);
        return await f;
    }
}

fn main() : i32 {
    return 0;
}
"#;

    const THREAD_RUN_BORROWED: &str = r#"
fn work(h : Node) : void {
    let v : i64 = h.n;
}

fn start(h : Node) : void {
    try {
        let t : Thread = Thread::run(work, h);
    } catch e : IllegalStateException {
    }
}

fn main() : i32 {
    return 0;
}
"#;

    const THREAD_CREATE_BORROWED: &str = r#"
fn work(h : Node) : void {
    let v : i64 = h.n;
}

fn start(h : Node) : void {
    let t : Thread = Thread::create(work, h);
}

fn main() : i32 {
    return 0;
}
"#;

    #[test]
    fn test_launch_borrow_borrowed_parameter_is_e0509() {
        assert_eq!(refused(BORROWED_PARAMETER), vec![ErrorCode::E0509]);
    }

    #[test]
    fn test_launch_borrow_mut_parameter_is_e0509() {
        assert_eq!(refused(MUT_PARAMETER), vec![ErrorCode::E0509]);
    }

    #[test]
    fn test_launch_borrow_borrowed_array_parameter_is_e0509() {
        assert_eq!(refused(BORROWED_ARRAY_PARAMETER), vec![ErrorCode::E0509]);
    }

    #[test]
    fn test_launch_borrow_field_of_the_receiver_is_e0509() {
        assert_eq!(refused(BORROWED_FIELD), vec![ErrorCode::E0509]);
    }

    #[test]
    fn test_launch_borrow_nested_field_of_the_receiver_is_e0509() {
        assert_eq!(refused(NESTED_FIELD), vec![ErrorCode::E0509]);
    }

    #[test]
    fn test_launch_borrow_method_receiver_is_e0509() {
        assert_eq!(refused(METHOD_RECEIVER), vec![ErrorCode::E0509]);
    }

    #[test]
    fn test_launch_borrow_local_bound_to_a_borrowed_field_is_e0509() {
        assert_eq!(refused(ALIAS_OF_A_FIELD), vec![ErrorCode::E0509]);
    }

    #[test]
    fn test_launch_borrow_thread_run_of_a_borrowed_parameter_is_e0509() {
        assert_eq!(refused(THREAD_RUN_BORROWED), vec![ErrorCode::E0509]);
    }

    #[test]
    fn test_launch_borrow_thread_create_of_a_borrowed_parameter_is_e0509() {
        assert_eq!(refused(THREAD_CREATE_BORROWED), vec![ErrorCode::E0509]);
    }

    const SHARED_PARAMETER: &str = r#"
fn start(h : Shared<Node>) : Future<i64> {
    return spawn readShared(h);
}

fn main() : i32 {
    let h : Shared<Node> = share new Node(1);
    let f : Future<i64> = start(h);
    let v : i64 = await f;
    return 0;
}
"#;

    const OWN_PARAMETER: &str = r#"
fn start(own h : Node) : Future<i64> {
    return spawn read(h);
}

fn main() : i32 {
    let h : Node = new Node(1);
    let f : Future<i64> = start(own h);
    let v : i64 = await f;
    return 0;
}
"#;

    const SHARED_FIELD: &str = r#"
class Holder {
    pub node : Shared<Node>;

    constructor(n : Shared<Node>) {
        self.node = n;
    }

    pub fn go(self) : Future<i64> {
        return spawn readShared(self.node);
    }
}

fn main() : i32 {
    return 0;
}
"#;

    const SCALAR_AND_HANDLE_PARAMETERS: &str = r#"
fn start(n : i64, latch : CountDownLatch) : Future<i32> {
    let a : Future<i64> = spawn touch(n);
    return spawn tick(latch);
}

fn main() : i32 {
    return 0;
}
"#;

    const OWNED_LOCAL_AND_FRESH_OBJECT: &str = r#"
fn main() : i32 {
    let h : Node = new Node(1);
    let f : Future<i64> = spawn read(h);
    let g : Future<i64> = spawn read(new Node(2));
    let a : i64 = await f;
    let b : i64 = await g;
    return 0;
}
"#;

    const FIELD_OF_AN_OWNED_LOCAL: &str = r#"
class Holder {
    pub node : Node;

    constructor(own n : Node) {
        self.node = n;
    }
}

fn main() : i32 {
    let holder : Holder = new Holder(new Node(1));
    let f : Future<i64> = spawn read(holder.node);
    let a : i64 = await f;
    return 0;
}
"#;

    const OWN_RECEIVER: &str = r#"
class Boxed {
    pub n : i64;

    constructor(n : i64) {
        self.n = n;
    }

    pub fn get(self) : i64 {
        return self.n;
    }

    pub fn go(own self) : Future<i64> {
        return spawn self.get();
    }
}

fn main() : i32 {
    return 0;
}
"#;

    #[test]
    fn test_launch_borrow_shared_parameter_is_accepted() {
        assert!(
            is_accepted(SHARED_PARAMETER),
            "{:?}",
            refused(SHARED_PARAMETER)
        );
    }

    #[test]
    fn test_launch_borrow_own_parameter_is_accepted() {
        assert!(is_accepted(OWN_PARAMETER), "{:?}", refused(OWN_PARAMETER));
    }

    #[test]
    fn test_launch_borrow_shared_field_of_the_receiver_is_accepted() {
        assert!(is_accepted(SHARED_FIELD), "{:?}", refused(SHARED_FIELD));
    }

    #[test]
    fn test_launch_borrow_scalar_and_handle_parameters_are_accepted() {
        assert!(
            is_accepted(SCALAR_AND_HANDLE_PARAMETERS),
            "{:?}",
            refused(SCALAR_AND_HANDLE_PARAMETERS)
        );
    }

    #[test]
    fn test_launch_borrow_owned_local_and_fresh_object_are_accepted() {
        assert!(
            is_accepted(OWNED_LOCAL_AND_FRESH_OBJECT),
            "{:?}",
            refused(OWNED_LOCAL_AND_FRESH_OBJECT)
        );
    }

    #[test]
    fn test_launch_borrow_field_of_an_owned_local_is_accepted() {
        assert!(
            is_accepted(FIELD_OF_AN_OWNED_LOCAL),
            "{:?}",
            refused(FIELD_OF_AN_OWNED_LOCAL)
        );
    }

    #[test]
    fn test_launch_borrow_own_receiver_is_accepted() {
        assert!(is_accepted(OWN_RECEIVER), "{:?}", refused(OWN_RECEIVER));
    }
}
