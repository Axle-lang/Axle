//! What a caller owes for a closure environment handed back to it.
//!
//! # Pipeline role
//!
//! A function whose every return yields a **heap-environment** closure nobody
//! else holds — made where it is returned, kept in a name of its own, or handed
//! over by another such function — makes its caller that environment's sole
//! owner. One return of a value somebody else holds (a parameter, a field) and
//! the caller owes nothing. This module answers that question per function and, when the answer
//! is yes, describes the teardown: the env-struct field types codegen needs to
//! GEP, and the co-owned `Shared<T>` captures the free must release first.
//! [`driver`] computes the table once and `walk::walker::Walker` reads it when a
//! binding registers its scope-exit cleanup.
//!
//! # Entry / exit invariants
//!
//! Entry: escape analysis has stamped each closure's `env_tier` and each
//! capture's `refcount_on_capture` — both are read here, never re-derived.
//! Exit: a `Some` layout means one release, filed at one site, covers every
//! path; a `None` means no teardown is registered at all, which leaks the
//! environment and never double-frees it.

use std::collections::HashMap;

use axle_hir_core::ids::LocalId;
use axle_hir_core::positions::FieldIndex;
use axle_hir_core::ty::HirType;

use axle_hir::expr::{EnvTier, HirCallTarget, HirClosure, HirExpr, HirExprKind, OwnedEnvField};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor;
use axle_hir::visitor::HirVisit;

use axle_sema_facts::ownership::retention::OwnershipFacts;

use crate::hir_passes::memory::drop_insertion::decision::journal::{
    note_environment_release, ReleaseSite,
};

/// The environment-teardown layout a caller's `DropClosureEnv` needs: the
/// full env-struct field types (so codegen builds the struct type to GEP)
/// and the co-owned `Shared<T>` fields to `RefcountDec` before freeing the
/// buffer. A scalar-only environment carries both empty — the free needs
/// no layout.
#[derive(Debug, Clone, Default, PartialEq)]
pub(in super::super) struct ClosureEnvDrop {
    pub(in super::super) field_tys: Vec<HirType>,
    pub(in super::super) owned_fields: Vec<OwnedEnvField>,
}

/// What the functions of the program hand their callers, read while the table
/// is still being built and once it is.
#[derive(Clone, Copy)]
pub(in super::super) struct ClosureReturns<'a> {
    pub(in super::super) facts: &'a OwnershipFacts,
    /// By `FunctionId`.
    pub(in super::super) environments: &'a [Option<ClosureEnvDrop>],
}

/// Per-function `returns_owned_closure[fid.index()]`: the teardown a caller owes for
/// the environment of the function value it is handed, `None` when some return
/// may hand back an environment another name releases, or when none has one.
///
/// A function may return what another one made (`return make(k);`), so the table
/// grows until a round adds nothing: a verdict only ever goes from `None` to
/// `Some`.
pub(super) fn compute_returns_owned_closure(
    program: &HirProgram,
    facts: &OwnershipFacts,
) -> Vec<Option<ClosureEnvDrop>> {
    let mut environments = vec![None; program.functions.len()];
    loop {
        let returns = ClosureReturns {
            facts,
            environments: &environments,
        };
        let next: Vec<Option<ClosureEnvDrop>> = program
            .functions
            .iter()
            .map(|f| match f.return_type {
                HirType::Function(_) => ClosureNames::of(f, returns).returned(),
                _ => None,
            })
            .collect();
        if next == environments {
            break;
        }
        environments = next;
    }
    for f in &program.functions {
        if matches!(f.return_type, HirType::Function(_)) {
            let handed_over = environments[f.id.index()].is_some();
            note_environment_release(ReleaseSite::Function(f.id), handed_over);
        }
    }
    environments
}

/// Where the environment of one function value comes from.
#[derive(Clone, Debug, PartialEq)]
enum ClosureSource {
    /// Made here, or handed over by a callee: whoever holds it releases it.
    Owned(ClosureEnvDrop),
    /// A plain function, whose environment is null.
    NoEnvironment,
    /// The value a local holds.
    Name(LocalId),
    /// A parameter, a field, a capture, a stack environment: not this value's
    /// holder's to release.
    Foreign,
}

impl ClosureReturns<'_> {
    fn source_of(self, value: &HirExpr) -> ClosureSource {
        match &value.kind {
            HirExprKind::Closure(closure) => match closure.env_tier {
                EnvTier::Heap => ClosureSource::Owned(closure_env_drop(closure)),
                EnvTier::Stack | EnvTier::Shared => ClosureSource::Foreign,
            },
            HirExprKind::FnValue(_) => ClosureSource::NoEnvironment,
            HirExprKind::Local(local) => ClosureSource::Name(*local),
            HirExprKind::Call(call) => self
                .facts
                .resolve(&call.target)
                .and_then(|fid| self.environments.get(fid.index())?.clone())
                .map_or(ClosureSource::Foreign, ClosureSource::Owned),
            _ => ClosureSource::Foreign,
        }
    }

    /// The source of every value `value` may be. A branch that never yields one
    /// counts for nothing.
    fn sources_of(self, value: &HirExpr) -> Vec<ClosureSource> {
        value
            .value_leaves_through_casts()
            .into_iter()
            .filter(|leaf| !leaf.leaves_join())
            .map(|leaf| self.source_of(leaf))
            .collect()
    }
}

/// The one teardown that releases whichever of `sources` a name holds, `None`
/// when no single one does.
///
/// A scalar-only free needs no layout and frees a null environment harmlessly,
/// so such sources agree whatever their shapes. A teardown that lowers counts
/// reads the environment first: every source must then have that very layout.
fn one_teardown(sources: impl IntoIterator<Item = ClosureSource>) -> Option<ClosureEnvDrop> {
    let mut owned: Vec<ClosureEnvDrop> = Vec::new();
    let mut may_be_null = false;
    for source in sources {
        match source {
            ClosureSource::Owned(teardown) => owned.push(teardown),
            ClosureSource::NoEnvironment => may_be_null = true,
            ClosureSource::Name(_) | ClosureSource::Foreign => return None,
        }
    }
    let first = owned.first()?;
    let frees_only = owned
        .iter()
        .all(|teardown| teardown.owned_fields.is_empty());
    match frees_only {
        true => Some(ClosureEnvDrop::default()),
        false => {
            (!may_be_null && owned.iter().all(|teardown| teardown == first)).then(|| first.clone())
        }
    }
}

/// What one body does with the function values it names.
///
/// ```text
/// let add = (x : i32) => x + k;   // put in `add`
/// add(1);                         // called: the environment stays `add`'s
/// apply(add);                     // lent to a callee that keeps nothing: same
/// return add;                     // handed to the caller
/// ```
///
/// Any other read (a copy into another name, a store, a capture) gives the
/// environment a second holder, and the name then releases nothing.
pub(in super::super) struct ClosureNames<'a> {
    returns: ClosureReturns<'a>,
    /// The sources of what each name is given, one entry per declaration or
    /// store.
    given: HashMap<LocalId, Vec<Vec<ClosureSource>>>,
    /// How many times each name is read, and how many of those reads leave the
    /// environment with it.
    reads: HashMap<LocalId, NameReads>,
    returned: Vec<ClosureSource>,
}

#[derive(Default, Clone, Copy)]
struct NameReads {
    all: usize,
    harmless: usize,
}

impl<'a> ClosureNames<'a> {
    pub(in super::super) fn of(f: &HirFunction, returns: ClosureReturns<'a>) -> Self {
        let mut names = Self {
            returns,
            given: HashMap::new(),
            reads: HashMap::new(),
            returned: Vec::new(),
        };
        names.visit_block(&f.body);
        if let Some(tail) = &f.body.result {
            names.note_returned(tail);
        }
        names
    }

    /// The names that are the only holder of the environment they are given
    /// once, with its teardown.
    pub(in super::super) fn kept_to_themselves(&self) -> HashMap<LocalId, ClosureEnvDrop> {
        self.given
            .keys()
            .filter_map(|name| Some((*name, self.teardown_kept_by(*name)?)))
            .collect()
    }

    fn teardown_kept_by(&self, name: LocalId) -> Option<ClosureEnvDrop> {
        let reads = self.reads.get(&name).copied().unwrap_or_default();
        match self.given.get(&name)?.as_slice() {
            [once] if reads.all == reads.harmless => one_teardown(once.iter().cloned()),
            _ => None,
        }
    }

    /// What the caller owes for the function value this body returns.
    fn returned(&self) -> Option<ClosureEnvDrop> {
        one_teardown(self.returned.iter().map(|source| {
            match source {
                ClosureSource::Name(name) => self
                    .teardown_kept_by(*name)
                    .map_or(ClosureSource::Foreign, ClosureSource::Owned),
                ClosureSource::Owned(_) | ClosureSource::NoEnvironment | ClosureSource::Foreign => {
                    source.clone()
                }
            }
        }))
    }

    fn give(&mut self, name: LocalId, value: &HirExpr) {
        if matches!(value.ty, HirType::Function(_)) {
            let sources = self.returns.sources_of(value);
            self.given.entry(name).or_default().push(sources);
        }
    }

    fn note_returned(&mut self, value: &HirExpr) {
        self.returned.extend(self.returns.sources_of(value));
        for leaf in value.value_leaves_through_casts() {
            self.note_harmless(leaf);
        }
    }

    /// `value`, when it is a bare name, is read without a second holder.
    fn note_harmless(&mut self, value: &HirExpr) {
        if let HirExprKind::Local(name) = &value.kind {
            self.reads.entry(*name).or_default().harmless += 1;
        }
    }
}

impl HirVisit for ClosureNames<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = &decl.init {
                self.give(decl.local, init);
            }
        }
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            self.note_returned(value);
        }
        visitor::walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(name) = &expr.kind {
            self.reads.entry(*name).or_default().all += 1;
        }
        if let HirExprKind::Assign(store) = &expr.kind {
            if let Some(name) = store.target.as_local() {
                self.give(name, &store.value);
            }
        }
        if let HirExprKind::Call(call) = &expr.kind {
            if let HirCallTarget::Indirect(callee) = &call.target {
                self.note_harmless(callee);
            }
            let facts = self.returns.facts;
            for (position, argument) in call.args.iter().enumerate() {
                if facts.lends_arg(&call.target, position, &expr.ty) {
                    self.note_harmless(argument);
                }
            }
        }
        visitor::walk_hir_expr(self, expr);
    }
}

/// Build the teardown layout of one heap-env closure: its ordered field
/// types plus the co-owned `Shared<T>` fields (`refcount_on_capture`) that
/// the env teardown must `RefcountDec`. Ownership and null guard are read off
/// the capture's stamps, never re-derived from the field type.
pub(super) fn closure_env_drop(c: &HirClosure) -> ClosureEnvDrop {
    let field_tys = c.captures.iter().map(|cap| cap.ty.clone()).collect();
    let owned_fields = FieldIndex::numbered(&c.captures)
        .filter(|(_, cap)| cap.refcount_on_capture)
        .map(|(index, cap)| OwnedEnvField {
            index,
            class_id: cap.ty.peel_class_id(),
            nullability: cap.nullability,
        })
        .collect();
    ClosureEnvDrop {
        field_tys,
        owned_fields,
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::program::HirProgram;

    use super::*;
    use crate::hir_passes::memory::drop_insertion::test_support::with_program_tables;
    use crate::tests;

    /// `true` when the callers of `name` are told to free what it returns.
    fn hands_an_environment_over(program: &HirProgram, name: &str) -> bool {
        let function = program
            .functions
            .iter()
            .find(|f| f.name == name)
            .expect("the fixture declares the function");
        with_program_tables(program, |tables| {
            tables.returns_owned_closure[function.id.index()].is_some()
        })
    }

    fn verdict_of(body: &str) -> bool {
        let source = format!(
            "fn made(k : i64) : (i64) => i64 {{ return (x : i64) => x + k; }}
fn plain(x : i64) : i64 {{ return x; }}
fn subject(c : i64, k : i64, theirs : (i64) => i64) : (i64) => i64 {{ {body} }}
"
        );
        hands_an_environment_over(&tests::analyze_code_uninlined(&source), "subject")
    }

    #[test]
    fn test_closure_env_every_way_to_return_a_closure_of_ones_own_hands_it_over() {
        for body in [
            "return (x : i64) => x + k;",
            "let add = (x : i64) => x + k; return add;",
            "let add = (x : i64) => x + k; let r = add(1); return add;",
            "return made(k);",
            "let relayed = made(k); return relayed;",
            "return c > 0 ? (x : i64) => x + k : made(c);",
            "if (c > 0) { return made(k); } return (x : i64) => x * k;",
            "return c > 0 ? plain : made(k);",
        ] {
            assert!(verdict_of(body), "handed over: {body}");
        }
    }

    /// One return of a value the caller already holds, and freeing the result
    /// would free it twice.
    #[test]
    fn test_closure_env_a_return_of_somebody_elses_closure_hands_nothing_over() {
        for body in [
            "return theirs;",
            "if (c > 0) { return theirs; } return (x : i64) => x + k;",
            "return c > 0 ? theirs : made(k);",
            "var held = made(k); if (c > 0) { held = theirs; } return held;",
        ] {
            assert!(!verdict_of(body), "not handed over: {body}");
        }
    }

    #[test]
    fn test_closure_env_a_plain_function_has_no_environment_to_hand_over() {
        assert!(!verdict_of("return plain;"));
    }

    fn counting(field: u32) -> ClosureEnvDrop {
        ClosureEnvDrop {
            field_tys: vec![HirType::I64; field as usize + 1],
            owned_fields: vec![OwnedEnvField {
                index: FieldIndex::new(field),
                class_id: None,
                nullability: Default::default(),
            }],
        }
    }

    #[test]
    fn test_closure_env_one_teardown_needs_one_layout_once_a_count_is_lowered() {
        let owned = ClosureSource::Owned;
        assert_eq!(
            one_teardown([owned(counting(0)), owned(counting(0))]),
            Some(counting(0))
        );
        assert_eq!(one_teardown([owned(counting(0)), owned(counting(1))]), None);
        assert_eq!(
            one_teardown([owned(counting(0)), ClosureSource::NoEnvironment]),
            None,
            "the teardown would read a null environment"
        );
        assert_eq!(
            one_teardown([
                owned(ClosureEnvDrop::default()),
                ClosureSource::NoEnvironment
            ]),
            Some(ClosureEnvDrop::default())
        );
        assert_eq!(one_teardown([ClosureSource::NoEnvironment]), None);
        assert_eq!(one_teardown([]), None);
    }
}
