//! The reading surface the tier and release suites share.
//!
//! Each probe walks one user function of an analysed program and reports what
//! the passes stamped on it: where every allocation landed, which statements
//! release storage, which locals are bound to arena storage and what each loop
//! decided about its per-iteration scope. The suites assert on these reports and
//! never re-derive a placement from the shape of the source, so a test goes red
//! when a pass changes its answer and not when the fixture is reworded.
//!
//! Entry: an [`HirProgram`] the real front end produced. Exit: plain values
//! (names, counts, tiers); nothing here writes to the program.

use axle_hir_core::ids::{LocalId, TypeId};
use axle_hir_core::verdict::HirAllocStrategy;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use super::{analyze_code_uninlined, user_fn};

/// The classes and callees the fixtures of every tier suite lean on: a plain
/// scalar holder, a container that only reads its two constructor arguments, a
/// callee that lends, a callee that keeps and a callee that hands its parameter
/// back.
pub(super) const CLASSES: &str = "class Wrap {
    pub(file) value : i64;
    constructor(v : i64) { self.value = v; }
}
class Pair {
    pub(file) n : i64;
    constructor(a : Wrap, b : Wrap) { self.n = a.value + b.value; }
}
fn peek(w : Wrap) : i64 { return w.value; }
fn eat(own w : Wrap) : i64 { return w.value; }
fn hand_back(own w : Wrap) : Wrap { return w; }
";

/// Analyse `functions` behind [`CLASSES`], with trivial-function inlining off so
/// a call that exists to lend or keep an argument is still a call afterwards.
pub(super) fn program_with_classes(functions: &str) -> HirProgram {
    analyze_code_uninlined(&[CLASSES, functions].concat())
}

/// The name a class is declared under, or an empty string for an id the program
/// does not hold.
fn class_name(program: &HirProgram, ty: TypeId) -> String {
    program
        .types
        .iter()
        .find(|(id, _)| *id == ty)
        .map(|(_, def)| def.name().to_string())
        .unwrap_or_default()
}

/// One object allocated in the arena, and whether the rewind owes its
/// destructor a registration.
#[derive(Debug)]
pub(super) struct ArenaSite {
    /// The declared name of the allocated class.
    pub class: String,
    /// `true` when the site registers a finalizer the rewinding scope drains.
    pub registers_finalizer: bool,
}

/// Where every allocation of one function landed.
#[derive(Debug, Default)]
pub(super) struct Placements {
    /// Class names of the `HeapAlloc` sites.
    pub heap: Vec<String>,
    /// Class names of the `StackAlloc` sites.
    pub stack: Vec<String>,
    /// The `ArenaAlloc` sites.
    pub arena: Vec<ArenaSite>,
    /// Class names of the `SharedAlloc` sites.
    pub shared: Vec<String>,
    /// The stamped tier of every `new T[n]`, in body order.
    pub arrays: Vec<HirAllocStrategy>,
}

struct CollectPlacements<'p> {
    program: &'p HirProgram,
    found: Placements,
}

impl HirVisit for CollectPlacements<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::HeapAlloc(a) => self.found.heap.push(class_name(self.program, a.ty)),
            HirExprKind::StackAlloc(a) => self.found.stack.push(class_name(self.program, a.ty)),
            HirExprKind::SharedAlloc(a) => self.found.shared.push(class_name(self.program, a.ty)),
            HirExprKind::ArenaAlloc(a) => self.found.arena.push(ArenaSite {
                class: class_name(self.program, a.ty),
                registers_finalizer: a.finalizer.is_some(),
            }),
            HirExprKind::NewArray(array) => self.found.arrays.push(array.strategy),
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

impl Placements {
    /// What the named user function allocates, and where.
    pub(super) fn of(program: &HirProgram, function: &str) -> Self {
        let mut walk = CollectPlacements {
            program,
            found: Self::default(),
        };
        walk_hir_block(&mut walk, &user_fn(program, function).body);
        walk.found
    }

    /// How many heap objects of `class` the body allocates.
    pub(super) fn heap_of(&self, class: &str) -> usize {
        self.heap
            .iter()
            .filter(|name| name.as_str() == class)
            .count()
    }

    /// How many stack objects of `class` the body allocates.
    pub(super) fn stack_of(&self, class: &str) -> usize {
        self.stack
            .iter()
            .filter(|name| name.as_str() == class)
            .count()
    }

    /// The arena sites of `class`.
    pub(super) fn arena_of(&self, class: &str) -> Vec<&ArenaSite> {
        self.arena
            .iter()
            .filter(|site| site.class == class)
            .collect()
    }

    /// The tier of the body's one `new T[n]`; refuses a body that holds any other
    /// number, so a fixture that stopped allocating cannot pass by accident.
    pub(super) fn only_array(&self) -> HirAllocStrategy {
        match self.arrays.as_slice() {
            [only] => *only,
            other => panic!("the fixture allocates exactly one buffer, found {other:?}"),
        }
    }
}

/// Every statement of one function that releases storage.
#[derive(Debug, Default)]
pub(super) struct Releases {
    /// `DropOwnedObject` statements: a heap object's destructor, then its free.
    pub drop_object: usize,
    /// `StackDtor` statements: a stack object's destructor alone.
    pub stack_dtor: usize,
    /// Bare `Free` statements.
    pub free: usize,
    /// `FreeArray` statements: a buffer released after a per-slot walk.
    pub free_array: usize,
    /// `DropArray` statements: a buffer released whole.
    pub drop_array: usize,
    /// `DropTraitObject` statements.
    pub drop_trait: usize,
    /// The local each release names, when its operand is one.
    pub operands: Vec<LocalId>,
    /// The exact byte size a `DropArray` hands the huge-tier free.
    pub huge_free_sizes: Vec<u64>,
}

impl HirVisit for Releases {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        let operand = match &stmt.kind {
            HirStmtKind::DropOwnedObject { ptr, .. } => {
                self.drop_object += 1;
                Some(ptr)
            }
            HirStmtKind::StackDtor { ptr, .. } => {
                self.stack_dtor += 1;
                Some(ptr)
            }
            HirStmtKind::Free(ptr) => {
                self.free += 1;
                Some(ptr)
            }
            HirStmtKind::FreeArray { ptr, .. } => {
                self.free_array += 1;
                Some(ptr)
            }
            HirStmtKind::DropArray { ptr, free_size, .. } => {
                self.drop_array += 1;
                if let Some(size) = free_size {
                    self.huge_free_sizes.push(*size);
                }
                Some(ptr)
            }
            HirStmtKind::DropTraitObject { ptr, .. } => {
                self.drop_trait += 1;
                Some(ptr)
            }
            _ => None,
        };
        if let Some(HirExprKind::Local(id)) = operand.map(|e| &e.peel_transparent().kind) {
            self.operands.push(*id);
        }
        walk_hir_stmt(self, stmt);
    }
}

impl Releases {
    /// The releases the named user function's body carries.
    pub(super) fn of(program: &HirProgram, function: &str) -> Self {
        let mut found = Self::default();
        walk_hir_block(&mut found, &user_fn(program, function).body);
        found
    }

    /// Every release of a single object, whatever its tier.
    pub(super) fn object_total(&self) -> usize {
        self.drop_object + self.stack_dtor + self.free + self.drop_trait
    }

    /// Every release of an array buffer.
    pub(super) fn array_total(&self) -> usize {
        self.free_array + self.drop_array
    }
}

/// The locals a body binds straight to arena storage: an `ArenaAlloc` object or
/// a `new T[n]` routed to the arena.
#[derive(Default)]
struct ArenaBound {
    locals: Vec<LocalId>,
}

impl HirVisit for ArenaBound {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let in_arena =
                decl.init
                    .as_ref()
                    .is_some_and(|init| match &init.peel_transparent().kind {
                        HirExprKind::ArenaAlloc(_) => true,
                        HirExprKind::NewArray(array) => {
                            array.strategy == HirAllocStrategy::ArenaBump
                        }
                        _ => false,
                    });
            if in_arena {
                self.locals.push(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

/// The locals the named function binds to arena storage.
pub(super) fn arena_locals(program: &HirProgram, function: &str) -> Vec<LocalId> {
    let mut found = ArenaBound::default();
    walk_hir_block(&mut found, &user_fn(program, function).body);
    found.locals
}

/// The arena locals of the named function that some release statement names:
/// the rewind is their only release, so any entry here is a double free.
pub(super) fn released_arena_locals(program: &HirProgram, function: &str) -> Vec<LocalId> {
    let arena = arena_locals(program, function);
    Releases::of(program, function)
        .operands
        .into_iter()
        .filter(|id| arena.contains(id))
        .collect()
}

/// The per-iteration arena verdict of every loop of a body.
#[derive(Default)]
struct LoopScopes {
    stamps: Vec<bool>,
}

impl HirVisit for LoopScopes {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        let stamp = match &stmt.kind {
            HirStmtKind::While(w) => Some(w.meta.arena_per_iteration),
            HirStmtKind::DoWhile(w) => Some(w.meta.arena_per_iteration),
            HirStmtKind::ForLoop(f) => Some(f.meta.arena_per_iteration),
            HirStmtKind::ForOf(f) => Some(f.meta.arena_per_iteration),
            _ => None,
        };
        self.stamps.extend(stamp);
        walk_hir_stmt(self, stmt);
    }
}

/// The per-iteration arena verdict of every loop of the named function, outer
/// loops before the loops they hold.
pub(super) fn loop_scopes(program: &HirProgram, function: &str) -> Vec<bool> {
    let mut found = LoopScopes::default();
    walk_hir_block(&mut found, &user_fn(program, function).body);
    found.stamps
}
