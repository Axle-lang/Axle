//! The part of a body during which a local may still be read.
//!
//! A view held by a name is lost only to what runs while the name is alive. A body is
//! cut into **steps**, one per statement and in source order, and a name is alive from
//! the step that declares it to the last one that reads it:
//!
//! ```text
//!  step 0   h.grow();                                before `p`: harmless
//!  step 1   let p = h.part;      ─┐
//!  step 2   show(p);              │ `p` is alive     what runs here may lose the view
//!  step 3   return p.value;      ─┘
//!  step 4   h.grow();                                after the last read: harmless
//! ```
//!
//! Source order is not the whole story, and each exception makes a life longer:
//!
//! | The name is read | It is alive until |
//! |---|---|
//! | in a loop that does not declare it | the step that ends that loop: the next turn reads it again |
//! | in a `defer` | the end of the body |
//! | in a statement held by an expression (a `match` arm, a block) | the end of the outer statement |
//! | through another name (`let next = p.next`) | that name dies |
//!
//! Whole statements are counted because `p` still waits for the call when `replace` runs in
//! `f(p, replace(h))`. For the same reason the step that declares a name belongs to its
//! life.
//!
//! Entry: one body. Exit: a [`Life`] per local, and [`BodySteps`], the count every walk
//! that compares itself with a life must follow. A local no `let` declares (a pattern's,
//! a loop's) is alive from the start of the body, which costs a leak and never a release
//! under a live name.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId};

use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue, HirMatch};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit};

/// The position of a statement in its body, in source order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::hir_passes::memory) struct Step {
    index: u32,
}

impl Step {
    /// Past every statement of a body.
    const END: Self = Self { index: u32::MAX };
}

/// The steps a walk has passed. Statements an expression holds share the step of the
/// statement that holds the expression.
#[derive(Default)]
pub(in crate::hir_passes::memory) struct BodySteps {
    current: Step,
    expressions_entered: u32,
}

impl BodySteps {
    /// The step the walk is in.
    pub(in crate::hir_passes::memory) fn current(&self) -> Step {
        self.current
    }

    /// The walk reaches a statement.
    pub(in crate::hir_passes::memory) fn enter_stmt(&mut self) {
        if self.expressions_entered == 0 {
            self.current.index += 1;
        }
    }

    /// The walk leaves a loop. Its end is a step of its own, so that a name the next turn
    /// reads outlives the last statement of the body.
    pub(in crate::hir_passes::memory) fn leave_loop(&mut self) {
        self.enter_stmt();
    }

    /// Whether the statement being walked is held by an expression, and shares its step.
    pub(in crate::hir_passes::memory) fn is_held_by_an_expression(&self) -> bool {
        self.expressions_entered > 0
    }

    /// The walk goes down into an expression.
    pub(in crate::hir_passes::memory) fn enter_expr(&mut self) {
        self.expressions_entered += 1;
    }

    /// The walk comes back out of it.
    pub(in crate::hir_passes::memory) fn leave_expr(&mut self) {
        self.expressions_entered -= 1;
    }
}

/// The steps during which one local may be read, both ends included.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::hir_passes::memory) struct Life {
    from: Step,
    until: Step,
}

impl Life {
    /// Whether what runs at `step` runs while the local is alive.
    pub(in crate::hir_passes::memory) fn covers(self, step: Step) -> bool {
        self.from <= step && step <= self.until
    }

    /// Whether the local may be read once what runs at `step` is over.
    pub(in crate::hir_passes::memory) fn goes_past(self, step: Step) -> bool {
        self.from <= step && step < self.until
    }

    /// The shortest life that holds both.
    fn stretched_over(self, other: Self) -> Self {
        Self {
            from: self.from.min(other.from),
            until: self.until.max(other.until),
        }
    }
}

/// The lives of the locals of one body.
#[derive(Default)]
pub(in crate::hir_passes::memory) struct NameLives {
    lives: HashMap<LocalId, Life>,
    relays: Vec<Relay>,
}

impl NameLives {
    pub(in crate::hir_passes::memory) fn of(function: &HirFunction) -> Self {
        let mut reading = Reading::default();
        walk_hir_function(&mut reading, function);
        reading.outlive_what_is_read_out_of_names();
        Self {
            lives: reading.lives,
            relays: reading.relays,
        }
    }

    /// The life of `local`. One the body never mentions is never alive past its start.
    pub(in crate::hir_passes::memory) fn of_name(&self, local: LocalId) -> Life {
        self.lives.get(&local).copied().unwrap_or_default()
    }

    /// Every time a name was given something read out of another one.
    pub(in crate::hir_passes::memory) fn relays(&self) -> &[Relay] {
        &self.relays
    }
}

/// A loop the walk is inside, and the locals it reads that were declared before it.
#[derive(Default)]
struct OpenLoop {
    read_again: HashSet<LocalId>,
}

/// The walk of one body.
#[derive(Default)]
struct Reading {
    steps: BodySteps,
    lives: HashMap<LocalId, Life>,
    loops: Vec<OpenLoop>,
    /// How many loops enclose the declaration of each local.
    declared_under: HashMap<LocalId, usize>,
    /// How many `defer` bodies enclose the walk.
    deferred: u32,
    relays: Vec<Relay>,
}

/// `holder` was given something read out of `source`, which must live as long.
#[derive(Clone, Copy)]
pub(in crate::hir_passes::memory) struct Relay {
    pub(in crate::hir_passes::memory) source: LocalId,
    pub(in crate::hir_passes::memory) holder: LocalId,
    /// The expression `holder` was given.
    pub(in crate::hir_passes::memory) value: HirNodeId,
}

/// The names a value may still lead into. What a number was read out of is behind it.
#[derive(Default)]
pub(in crate::hir_passes::memory) struct NamesLedInto {
    names: Vec<LocalId>,
}

impl NamesLedInto {
    pub(in crate::hir_passes::memory) fn of(value: &HirExpr) -> Vec<LocalId> {
        let mut led_into = Self::default();
        led_into.visit_expr(value);
        led_into.names
    }
}

impl HirVisit for NamesLedInto {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if expr.ty.is_primitive_or_void() {
            return;
        }
        if let HirExprKind::Local(local) = &expr.kind {
            self.names.push(*local);
        }
        walk_hir_expr(self, expr);
    }
}

impl Reading {
    fn declare(&mut self, local: LocalId) {
        let step = self.steps.current();
        let life = Life {
            from: step,
            until: step,
        };
        self.lives.insert(local, life);
        self.declared_under.insert(local, self.loops.len());
    }

    fn read(&mut self, local: LocalId) {
        let until = match self.deferred {
            0 => self.steps.current(),
            _ => Step::END,
        };
        self.extend_to(local, until);
        let declared_under = self.declared_under.get(&local).copied().unwrap_or(0);
        if let Some(outermost) = self.loops.get_mut(declared_under) {
            outermost.read_again.insert(local);
        }
    }

    fn extend_to(&mut self, local: LocalId, step: Step) {
        let life = self.lives.entry(local).or_default();
        life.until = life.until.max(step);
    }

    /// Each of `holders` was given `value`.
    fn relay(&mut self, value: &HirExpr, holders: &[LocalId]) {
        let sources = NamesLedInto::of(value);
        self.relays.extend(sources.iter().flat_map(|&source| {
            holders.iter().map(move |&holder| Relay {
                source,
                holder,
                value: value.id,
            })
        }));
    }

    /// `store` gives its value to the name it assigns, or to the one whose field or slot
    /// it fills.
    fn relay_store(&mut self, store: &HirAssignExpr) {
        match &store.target {
            HirLValue::Local(local) => self.relay(&store.value, &[*local]),
            HirLValue::Field { receiver, .. } | HirLValue::Index { receiver, .. } => {
                self.relay(&store.value, &NamesLedInto::of(receiver));
            }
            HirLValue::Param(_) | HirLValue::Deref(_) | HirLValue::Error => {}
        }
    }

    fn relay_match(&mut self, matched: &HirMatch) {
        let arms = matched.arms.iter();
        let binders: Vec<LocalId> = arms.flat_map(|arm| arm.pattern.bound_locals()).collect();
        self.relay(&matched.scrutinee, &binders);
    }

    /// Stretch the life of each name over those of the names read out of it. A life only
    /// grows, and to the end of another one, so the rounds end.
    fn outlive_what_is_read_out_of_names(&mut self) {
        let mut changed = true;
        while changed {
            changed = false;
            for Relay { source, holder, .. } in &self.relays {
                let Some(held) = self.lives.get(holder).copied() else {
                    continue;
                };
                let life = self.lives.entry(*source).or_insert(held);
                let stretched = life.stretched_over(held);
                changed |= stretched != *life;
                *life = stretched;
            }
        }
    }

    fn close_loop(&mut self) {
        self.steps.leave_loop();
        let end = self.steps.current();
        for local in self.loops.pop().unwrap_or_default().read_again {
            self.extend_to(local, end);
        }
    }
}

impl HirVisit for Reading {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.steps.enter_stmt();
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.declare(decl.local);
            if let Some(init) = &decl.init {
                self.relay(init, &[decl.local]);
            }
        }
        let is_deferred = matches!(stmt.kind, HirStmtKind::Defer(_));
        let is_loop = stmt.kind.as_loop().is_some();

        if is_deferred {
            self.deferred += 1;
        }
        if is_loop {
            self.loops.push(OpenLoop::default());
        }
        walk_hir_stmt(self, stmt);
        if is_loop {
            self.close_loop();
        }
        if is_deferred {
            self.deferred -= 1;
        }
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        self.steps.enter_expr();
        if let HirExprKind::Local(local) = &expr.kind {
            self.read(*local);
        }
        if let HirExprKind::Assign(store) = &expr.kind {
            self.relay_store(store);
        }
        if let HirExprKind::Match(matched) = &expr.kind {
            self.relay_match(matched);
        }
        walk_hir_expr(self, expr);
        self.steps.leave_expr();
    }
}
