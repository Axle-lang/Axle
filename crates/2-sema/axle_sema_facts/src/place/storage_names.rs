//! Which bindings' storage a local's value may be.
//!
//! `let d = c;` gives the object `c` names a second name, and so does
//! `let inner = c.cell;`, `cursor = cursor.next`, a `for` variable over
//! `c.items` and a `match` binder reading `c.slot`. A rule written about `c`
//! — "nothing writes through it", "nothing releases it" — is then a rule about
//! every name that may be `c`'s storage, and a check that reads only the spelling
//! `c.field = …` is bypassed by one `let`.
//!
//! [`StorageNames`] is that relation for one function body, recorded over the
//! **whole** body before any query: a loop-carried alias (`while … { cursor.v =
//! 0; cursor = head; }` writes the first time round through whatever `cursor`
//! was bound to *last* time) is invisible to a walk that reads the body once in
//! source order. The relation itself is the kernel's [`Reach`]; this module is
//! only its reading of the HIR: which declarations and rebindings state an
//! edge, and which values can be storage at all.
//!
//! # What states an edge
//!
//! | Form | Edge |
//! |---|---|
//! | `let d = e;` / `d = e;` | `d` ← the root of `e`, or of each branch of a conditional `e`, or of each argument a call `e` may return |
//! | `for x of e { … }` | `x` ← the root of `e` |
//! | `match e { … b … }` | every binder `b` ← the root of `e` |
//!
//! The root of an expression is the binding at the base of its chain of fields,
//! elements, tuple accesses, pointer hops and casts. A call result has none of
//! its own: a relation built with [`StorageNames::of_function_following`] reads
//! it as the arguments the callee may hand back ([`ResultSources`]), and one
//! built with [`StorageNames::of_function`] does not follow calls.
//!
//! # Which way it errs
//!
//! A rebinding never forgets: `d = new C()` after `d = c.cell` leaves `d` a
//! name that *may* be `c`'s storage, because the relation is flow-insensitive
//! and a forgetting reassignment in one branch would forget it for both.
//!
//! A consumer that refuses on this relation therefore refuses a little more
//! than the program does, never less; one that *removes* something (a teardown,
//! a guard) on it must read the opposite direction.
//!
//! A local of a value type (a struct, an enum) is never an edge's target: its
//! assignment copies, so a write to its own field lands in its own slot. A
//! struct's resource fields are shared by that copy, which is a defect of the
//! copy and not of this relation.
//!
//! Entry invariant: the HIR is built. Exit invariant: none (a pure fact, no
//! stamp, no diagnostic).

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue, HirMatch, PlaceRef};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirForPattern, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_ownership::reach::Reach;

use super::result_sources::ResultSources;
use crate::ownership::escape::for_each_value_out;

/// A binding whose storage a value may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StorageName {
    /// A parameter, read through its id (an ordinary parameter, or the
    /// receiver in its implicit bare-field form).
    Param(ParamId),
    /// A local binding.
    Local(LocalId),
    /// The receiver spelled `self`.
    SelfValue,
}

impl StorageName {
    /// The binding at the base of `expr`'s chain of projections, or `None` when
    /// the chain bottoms out on something that is not a binding (a call, a
    /// literal, a global).
    ///
    /// Casts and pointer hops are looked through: they change the
    /// representation, not the storage.
    pub fn root_of(expr: &HirExpr) -> Option<StorageName> {
        if let HirExprKind::Cast(cast) = &expr.kind {
            return StorageName::root_of(&cast.expr);
        }
        if let HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) = &expr.kind {
            return StorageName::root_of(inner);
        }
        match expr.as_place()? {
            PlaceRef::Param(id) => Some(StorageName::Param(*id)),
            PlaceRef::Local(id) => Some(StorageName::Local(*id)),
            PlaceRef::SelfExpr => Some(StorageName::SelfValue),
            PlaceRef::Field(field) | PlaceRef::SafeField(field) => {
                StorageName::root_of(&field.receiver)
            }
            PlaceRef::Index(index) => StorageName::root_of(&index.receiver),
            PlaceRef::TupleAccess { base, .. } => StorageName::root_of(base),
            PlaceRef::Global(_) | PlaceRef::ScopedPath { .. } => None,
        }
    }
}

/// Whether a binding of type `ty` can name storage another binding names:
/// a class, a counted handle, a trait object or a dynamic array, nullable or
/// not. A scalar, a string and a value type are copied by the binding.
pub fn may_name_storage(program: &HirProgram, ty: &HirType) -> bool {
    let handle = ty.peel_nullable();
    if handle.is_dynamic_array() {
        return true;
    }
    handle.is_escapable_ref() && !program.is_bare_value_type(handle)
}

/// `local → the bindings whose storage it may be`, for one function body.
pub struct StorageNames<'a> {
    program: &'a HirProgram,
    /// What a call result may name, when the relation follows calls.
    sources: Option<&'a ResultSources>,
    /// The declared type of every local, which decides whether a binding can
    /// share storage at all.
    local_types: HashMap<LocalId, &'a HirType>,
    reach: Reach<StorageName>,
}

impl<'a> StorageNames<'a> {
    /// The relation `f`'s whole body states, nested blocks and loops included.
    /// A call result names no binding.
    pub fn of_function(program: &'a HirProgram, f: &'a HirFunction) -> Self {
        Self::build(program, f, None)
    }

    /// [`Self::of_function`], with a call result naming the arguments `sources`
    /// say its callee may hand back.
    pub fn of_function_following(
        program: &'a HirProgram,
        f: &'a HirFunction,
        sources: &'a ResultSources,
    ) -> Self {
        Self::build(program, f, Some(sources))
    }

    fn build(
        program: &'a HirProgram,
        f: &'a HirFunction,
        sources: Option<&'a ResultSources>,
    ) -> Self {
        let mut names = StorageNames {
            program,
            sources,
            local_types: f.locals.iter().map(|local| (local.id, &local.ty)).collect(),
            reach: Reach::new(),
        };
        let mut recorder = Recorder { names: &mut names };
        recorder.visit_block(&f.body);
        names
    }

    /// Every binding whose storage the value of `value` may be: the roots of its
    /// branches and call results, and what those roots may themselves be.
    pub fn storage_of(&self, value: &HirExpr) -> HashSet<StorageName> {
        let mut roots = Vec::new();
        self.collect_roots(value, &mut roots);
        self.reach.closure_of(roots)
    }

    /// `true` when the value of `expr` may be the storage of a binding
    /// `is_root` accepts: `expr` is a chain over a binding that is one, or
    /// over a local that may be one.
    pub fn reaches(&self, expr: &HirExpr, is_root: impl Fn(StorageName) -> bool) -> bool {
        self.storage_of(expr).into_iter().any(is_root)
    }

    /// `true` when `local` may be the storage of a binding `is_root` accepts.
    pub fn local_reaches(&self, local: LocalId, is_root: impl Fn(StorageName) -> bool) -> bool {
        self.reach
            .closure_of([StorageName::Local(local)])
            .into_iter()
            .any(is_root)
    }

    /// State that `local` may be the storage of every root of `value`.
    fn bind(&mut self, local: LocalId, value: &HirExpr) {
        let Some(ty) = self.local_types.get(&local).copied() else {
            return;
        };
        if !may_name_storage(self.program, ty) {
            return;
        }
        let mut roots = Vec::new();
        self.collect_roots(value, &mut roots);
        self.reach.record(StorageName::Local(local), roots);
    }

    /// The roots `value` may be the storage of: its own, those of each
    /// value-position branch of a conditional, and those of each argument a
    /// call may hand back.
    fn collect_roots(&self, value: &HirExpr, roots: &mut Vec<StorageName>) {
        if for_each_value_out(value, |branch| self.collect_roots(branch, roots)) {
            return;
        }
        let leaf = value.peel_casts();
        let (HirExprKind::Call(call), Some(sources)) = (&leaf.kind, self.sources) else {
            roots.extend(StorageName::root_of(value));
            return;
        };
        for (argument, _) in sources.named_arguments(self.program, call, &leaf.ty) {
            self.collect_roots(argument, roots);
        }
    }

    /// State that every binder of `matched` reads out of its scrutinee's
    /// storage.
    fn bind_binders(&mut self, matched: &HirMatch) {
        for arm in &matched.arms {
            for binder in arm.pattern.bound_locals() {
                self.bind(binder, &matched.scrutinee);
            }
        }
    }
}

/// The walk that states each edge.
struct Recorder<'n, 'a> {
    names: &'n mut StorageNames<'a>,
}

impl HirVisit for Recorder<'_, '_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = &decl.init {
                self.names.bind(decl.local, init);
            }
        }
        if let HirStmtKind::ForOf(for_of) = &stmt.kind {
            let loop_locals = match &for_of.pattern {
                HirForPattern::Identifier(local) => vec![*local],
                HirForPattern::Destructure(locals) => locals.clone(),
            };
            for local in loop_locals {
                self.names.bind(local, &for_of.iterable);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Assign(assign) = &expr.kind {
            if let HirLValue::Local(local) = &assign.target {
                self.names.bind(*local, &assign.value);
            }
        }
        if let HirExprKind::Match(matched) = &expr.kind {
            self.names.bind_binders(matched);
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::analyze_code;

    const CLASSES: &str = "
class Cell {
    pub n : i32;
    constructor(n : i32) { self.n = n; }
}
class Holder {
    pub cell : Cell;
    pub next : Holder | null;
    constructor(own cell : Cell) { self.cell = cell; self.next = null; }
    pub fn inner(self) : Cell { return self.cell; }
}
struct Plain { pub x : i32; }
";

    /// Lower `CLASSES` and `body` (one function `probe` with one parameter `p`)
    /// and answer whether the local named `local` may be `p`'s storage.
    fn local_may_be_param(signature: &str, body: &str, local: &str) -> bool {
        let source = format!("{CLASSES}\nfn probe({signature}) : void {{\n{body}\n}}\n");
        let program: HirProgram = analyze_code(&source).expect("the fixture must compile");
        let probe = program
            .functions
            .iter()
            .find(|f| f.name == "probe")
            .expect("`probe`");
        let id = probe
            .locals
            .iter()
            .find(|l| l.name == local)
            .map(|l| l.id)
            .expect("the named local");
        let param = probe.params.first().expect("`p`").id;
        let names = StorageNames::of_function(&program, probe);
        names.local_reaches(id, |root| root == StorageName::Param(param))
    }

    /// The fixtures rebind their aliases: the pipeline substitutes a trivial
    /// alias that is never reassigned before this relation is read, so such a
    /// local states no edge of its own.
    #[test]
    fn test_a_plain_alias_of_a_parameter_may_be_its_storage() {
        assert!(local_may_be_param("p : Holder", "var d = p; d = p;", "d"));
    }

    #[test]
    fn test_a_field_object_read_out_of_a_parameter_may_be_its_storage() {
        assert!(local_may_be_param(
            "p : Holder",
            "let inner = p.cell;",
            "inner"
        ));
    }

    #[test]
    fn test_an_alias_of_an_alias_may_be_the_parameters_storage() {
        assert!(local_may_be_param(
            "p : Holder",
            "var a = p; a = p; var b = a; b = a;",
            "b"
        ));
    }

    /// The order of the body is not the order of the relation: the write comes
    /// first and the alias is taken later in the same loop.
    #[test]
    fn test_an_alias_taken_later_in_a_loop_is_recorded_all_the_same() {
        let body = "
            var cursor = new Holder(new Cell(0));
            var i = 0;
            while (i < 2) {
                let seen = cursor.cell.n;
                cursor = p;
                i = i + 1;
            }";
        assert!(local_may_be_param("p : Holder", body, "cursor"));
    }

    #[test]
    fn test_a_rebinding_to_a_fresh_object_does_not_forget_the_alias() {
        let body = "var d = p; d = new Holder(new Cell(1));";
        assert!(local_may_be_param("p : Holder", body, "d"));
    }

    #[test]
    fn test_a_for_variable_over_a_parameters_array_may_be_its_storage() {
        let body = "for c of p { let k = c; }";
        assert!(local_may_be_param("p : Cell[]", body, "c"));
    }

    #[test]
    fn test_a_scalar_read_out_of_a_parameter_is_a_copy() {
        assert!(!local_may_be_param("p : Cell", "let n = p.n;", "n"));
    }

    #[test]
    fn test_an_object_built_here_is_not_the_parameters_storage() {
        assert!(!local_may_be_param(
            "p : Cell",
            "let d = new Cell(p.n);",
            "d"
        ));
    }

    /// A struct is copied by the binding, so its field write lands in its own
    /// slot.
    #[test]
    fn test_a_struct_copy_of_a_parameter_is_not_its_storage() {
        assert!(!local_may_be_param(
            "p : Plain",
            "var d = copy p; d.x = 1;",
            "d"
        ));
    }

    #[test]
    fn test_an_unrelated_local_does_not_reach_the_parameter() {
        let body = "let other = new Cell(0); let d = other;";
        assert!(!local_may_be_param("p : Cell", body, "d"));
    }

    const ACCESSORS: &str = "
class Cell {
    pub n : i32;
    constructor(n : i32) { self.n = n; }
    pub fn fresh(self) : Cell { return new Cell(self.n); }
}
class Holder {
    pub cell : Cell;
    constructor(own cell : Cell) { self.cell = cell; }
    pub fn inner(self) : Cell { return self.cell; }
}
";

    /// [`local_may_be_param`] over the accessor classes, with or without the
    /// relation following a call result.
    fn local_reaches_param(follow: bool, signature: &str, body: &str, local: &str) -> bool {
        let source = format!(
            "{ACCESSORS}
fn probe({signature}) : void {{
{body}
}}
"
        );
        let program: HirProgram = analyze_code(&source).expect("the fixture must compile");
        let sources = ResultSources::of_program(&program);
        let probe = program
            .functions
            .iter()
            .find(|f| f.name == "probe")
            .expect("`probe`");
        let id = probe
            .locals
            .iter()
            .find(|l| l.name == local)
            .map(|l| l.id)
            .expect("the named local");
        let param = probe.params.first().expect("`p`").id;
        let names = if follow {
            StorageNames::of_function_following(&program, probe, &sources)
        } else {
            StorageNames::of_function(&program, probe)
        };
        names.local_reaches(id, |root| root == StorageName::Param(param))
    }

    #[test]
    fn test_a_getter_result_may_be_its_argument_storage() {
        assert!(local_reaches_param(
            true,
            "p : Holder",
            "var d = p.inner(); d = p.inner();",
            "d"
        ));
    }

    #[test]
    fn test_a_fresh_getter_result_is_not_its_argument_storage() {
        assert!(!local_reaches_param(
            true,
            "p : Cell",
            "var d = p.fresh(); d = p.fresh();",
            "d"
        ));
    }

    #[test]
    fn test_a_call_result_names_nothing_when_calls_are_not_followed() {
        assert!(!local_may_be_param(
            "p : Holder",
            "var d = p.inner(); d = p.inner();",
            "d"
        ));
    }
}
