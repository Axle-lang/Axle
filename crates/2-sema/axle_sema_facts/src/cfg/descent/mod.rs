//! HIR body → `BuiltCfg`: the one structured descent, generic over the payload.
//!
//! Every pass that wants a CFG of a body wants the same graph. Only the **payload** on a node
//! differs. So the control flow is described once to the kernel's [`StructuredBuilder`], and the
//! payload is a type parameter.
//!
//! # A node stands for a *part* of the source, and says which
//!
//! [`Part`] is what the callback receives. An `if`'s node is its condition, and a `for`'s
//! node is its test. A callback handed the whole statement would have to guess the part, and
//! could attribute a value to a node that never evaluates it.
//!
//! # Every approximation loosens, for a *must* question
//!
//! Where the HIR is richer than the graph, the model adds control flow. A missing edge gives a node
//! fewer predecessors, so it looks dominated by more blocks than it is. `do`/`while` is modelled
//! header-first. `try`/`catch` wires the handler from the try's entry, so nothing inside dominates
//! it. `finally` follows the join, and `for` puts its update at the latch.
//!
//! A **may**-analysis reads the missing edge the other way, so it asks for
//! [`HandlerWiring::FromEveryRaise`] and gives each node's raise point ([`Descend::raises`]).
//! Any caller that does neither must refuse `try`/`catch` through [`Descend::admits`].
//!
//! # A refused construct bails the function
//!
//! A `defer`, and a `try`-with-resources that desugars to one, aborts the body ([`descend`] answers
//! `None`). So does any edge the builder refuses. The statement match has no wildcard, so a new
//! `HirStmtKind` breaks this file instead of being wired as straight-line code.
//!
//! Two callers drive the builder themselves, for reasons of their own.
//! `bounds_redundancy::scan` walks the body twice and pairs the walks by sequence number.
//! `relational::graph::cfg` needs to know which guard arm a synthetic node is, and [`Part`]
//! has only one opaque `Synthetic`.

mod choices;
mod handlers;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::pattern::HirPattern;
use axle_hir::stmt::{
    HirBlock, HirElse, HirForLoopStmt, HirIfStmt, HirStmt, HirStmtKind, HirSynchronizedStmt,
    HirTryCatchStmt,
};

use axle_sema_kernel::graph::build::{
    BranchArms, BuiltCfg, ExitRecording, Frontier, Jump, LoopPlan, Shape, StructuredBuilder,
};

pub use handlers::{HandlerWiring, RaisePoint};

/// What one graph node stands for in the source.
///
/// The descent tells the caller this rather than handing it the enclosing
/// statement, because a compound statement is spread over several nodes and
/// only the descent knows which one is being filled.
#[derive(Clone, Copy)]
pub enum Part<'a> {
    /// A straight-line statement: everything it evaluates runs at this node,
    /// in source order.
    Stmt(&'a HirStmt),
    /// One expression evaluated at its own node because control flow turns on
    /// it or around it — a branch's condition, a loop's test or iterable, a
    /// `for`'s update, a `synchronized`'s lock.
    Expr(&'a HirExpr),
    /// The test of one `match` arm: the scrutinee, evaluated at a node before it, held
    /// against this pattern.
    Pattern(&'a HirPattern),
    /// A block's trailing expression, whose *value* is the block's value.
    /// Split from [`Part::Expr`] because that difference is the whole point for
    /// a caller tracking where a value escapes to.
    Tail(&'a HirExpr),
    /// A node the source does not name: a branch join, a loop guard's arm, a
    /// `try`'s implicit test.
    Synthetic,
}

/// What a caller hangs on each node, and how it fills one.
pub trait Descend {
    /// The per-node payload.
    type Node;

    /// How this caller's question reads the edge into a handler.
    const HANDLERS: HandlerWiring = HandlerWiring::FromTheEntry;

    /// Where the node standing for `part` can raise, asked only under
    /// [`HandlerWiring::FromEveryRaise`].
    fn raises(&mut self, _part: Part<'_>) -> RaisePoint<Self::Node> {
        RaisePoint::AfterItsEffect
    }

    /// What control does on its way into the handlers of `s`, whichever takes it: the scopes
    /// of the protected block have ended. Asked only under [`HandlerWiring::FromEveryRaise`].
    fn enters_handlers_of(&mut self, _s: &HirTryCatchStmt) -> Option<Self::Node> {
        None
    }

    /// The payload for the node standing for `part`.
    fn node(&mut self, part: Part<'_>) -> Self::Node;

    /// Whether this statement's control flow is one the caller can reason
    /// about. Answering `false` bails the function.
    ///
    /// Called for every statement the descent reaches, nested ones included, so
    /// one refusal anywhere in the body abandons the whole graph. That is the
    /// point: a caller that cannot model a `return` cannot model the block that
    /// contains one either.
    fn admits(&mut self, _stmt: &HirStmt) -> bool {
        true
    }
}

/// Drive `body` through the kernel builder, or `None` when anything refused.
pub fn descend<D: Descend>(body: &HirBlock, d: &mut D) -> Option<BuiltCfg<D::Node>> {
    let mut run = Descent {
        builder: StructuredBuilder::new(),
        d,
        open_tries: Vec::new(),
        bailed: false,
    };
    let tail = run.block(body, Frontier::entry());
    run.finish(tail)
}

struct Descent<'a, D: Descend> {
    builder: StructuredBuilder<D::Node>,
    d: &'a mut D,
    /// Per `try` whose block is being built, innermost last, where control
    /// leaves it by raising. A raise reaches every one of them: which handler
    /// catches it depends on its class, which the graph does not model.
    open_tries: Vec<Vec<Frontier>>,
    bailed: bool,
}

impl<D: Descend> Descent<'_, D> {
    fn finish(self, tail: Frontier) -> Option<BuiltCfg<D::Node>> {
        if self.bailed {
            return None;
        }
        let mut builder = self.builder;
        // A tail the builder refuses names a node it never minted: the walk
        // went wrong, and a graph missing an exit proves nothing.
        match builder.record_exits(&tail) {
            ExitRecording::Recorded => Some(builder.finish()),
            ExitRecording::Refused => None,
        }
    }

    fn bail(&mut self) -> Frontier {
        self.bailed = true;
        Frontier::dead()
    }

    fn wire(&mut self, from: &Frontier, shape: Shape<D::Node>) -> Frontier {
        match self.builder.step(from, shape) {
            Ok(step) => step.frontier(),
            Err(_) => self.bail(),
        }
    }

    /// Wire the node standing for `part` with `shape`, and note where it raises.
    fn place(
        &mut self,
        part: Part<'_>,
        entry: &Frontier,
        shape: impl FnOnce(D::Node) -> Shape<D::Node>,
    ) -> Frontier {
        let raises = self.raises(part);
        let payload = self.d.node(part);
        let before = self.builder.node_count();
        let after = self.wire(entry, shape(payload));
        self.note_raise(raises, entry, before);
        after
    }

    fn leaf(&mut self, part: Part<'_>, entry: &Frontier) -> Frontier {
        self.place(part, entry, |payload| Shape::Leaf { payload })
    }

    fn block(&mut self, block: &HirBlock, entry: Frontier) -> Frontier {
        let mut cur = entry;
        for stmt in &block.stmts {
            if self.bailed {
                return Frontier::dead();
            }
            cur = self.stmt(stmt, cur);
        }
        // The tail expression is a statement-shaped effect the HIR keeps
        // outside `stmts` (`{ …; s = malloc }` stores, `{ …; s }` escapes).
        // A descent that skipped it would model a body that does less than it
        // does.
        if let Some(tail) = block.result.as_ref() {
            if !self.bailed {
                cur = self.tail(tail, cur);
            }
        }
        cur
    }

    fn stmt(&mut self, stmt: &HirStmt, entry: Frontier) -> Frontier {
        if !self.d.admits(stmt) {
            return self.bail();
        }
        match &stmt.kind {
            HirStmtKind::If(s) => self.branch(s, entry),
            HirStmtKind::While(s) => self.while_loop(&s.condition, &s.body, entry),
            HirStmtKind::DoWhile(s) => self.do_while(&s.condition, &s.body, entry),
            HirStmtKind::ForLoop(s) => self.for_loop(s, entry),
            HirStmtKind::ForOf(s) => self.while_loop(&s.iterable, &s.body, entry),
            HirStmtKind::TryCatch(s) => self.try_catch(s, entry),
            HirStmtKind::Block(b) => self.block(b, entry),
            HirStmtKind::LeaveTry(outside) => self.outside_try(outside, entry),
            HirStmtKind::Synchronized(s) => self.synchronized(s, entry),
            HirStmtKind::Break => self.wire(&entry, Shape::Jump(Jump::Break)),
            HirStmtKind::Continue => self.wire(&entry, Shape::Jump(Jump::Continue)),
            HirStmtKind::Return(_) | HirStmtKind::Throw(_) => {
                self.place(Part::Stmt(stmt), &entry, |payload| Shape::Terminator {
                    payload,
                })
            }
            // Straight-line: everything the statement evaluates runs here, in
            // source order, and control continues to the next node. The
            // cleanup family belongs here for the same reason a call does — a
            // destructor is an ordinary call, and a call returns.
            HirStmtKind::Expression(value) => match &value.kind {
                HirExprKind::Match(choice) => self.choice(choice, entry),
                _ => self.leaf(Part::Stmt(stmt), &entry),
            },
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_) => self.leaf(Part::Stmt(stmt), &entry),
            // Control flow this descent does not model. `defer` runs its block
            // at every exit of the enclosing scope, and `try`-with-resources
            // wraps one in an implicit handler; wiring a `defer` as a leaf would
            // claim a straight line where there are edges, which is the
            // direction that proves too much. No wildcard follows: a new
            // `HirStmtKind` breaks this match instead of joining them silently.
            // `Error` joins them for a different reason: it is a statement
            // lowering could not build, so there is no control flow to model
            // and the program is already being rejected.
            HirStmtKind::Defer(_) | HirStmtKind::Error => self.bail(),
        }
    }

    /// `synchronized (lock) { … }` — the lock expression is evaluated once,
    /// before the body, and gets its own node so a caller can see what it
    /// reads. Acquiring the lock is a call, so control continues past it.
    fn synchronized(&mut self, s: &HirSynchronizedStmt, entry: Frontier) -> Frontier {
        let after_lock = self.leaf(Part::Expr(&s.lock), &entry);
        if self.bailed {
            return Frontier::dead();
        }
        self.block(&s.body, after_lock)
    }

    fn branch(&mut self, s: &HirIfStmt, entry: Frontier) -> Frontier {
        let arms = self.open_branch(Part::Expr(&s.condition), &entry);
        let then_tail = self.block(&s.then_block, arms.then_arm);
        let else_tail = match &s.else_arm {
            Some(HirElse::Block(b)) => self.block(b, arms.else_arm),
            Some(HirElse::ElseIf(inner)) => self.stmt(inner, arms.else_arm),
            None => arms.else_arm,
        };
        self.join(&[then_tail, else_tail])
    }

    /// Wire the node of the test `part`, and answer where each of its outcomes leads.
    fn open_branch(&mut self, part: Part<'_>, entry: &Frontier) -> BranchArms {
        let raises = self.raises(part);
        let test = self.d.node(part);
        let node = self.builder.node_count();
        match self.builder.open_branch(entry, test) {
            Ok(arms) => {
                self.note_raise(raises, entry, node);
                arms
            }
            Err(_) => BranchArms {
                then_arm: self.bail(),
                else_arm: Frontier::dead(),
            },
        }
    }

    /// The one point the paths ending at `tails` go on from.
    fn join(&mut self, tails: &[Frontier]) -> Frontier {
        if self.bailed {
            return Frontier::dead();
        }
        let join = self.d.node(Part::Synthetic);
        match self.builder.close_branch(tails, join) {
            Ok(joined) => joined,
            Err(_) => self.bail(),
        }
    }

    /// The loop plan every loop form shares: a header that re-tests, the two
    /// guard arms, and the exit join `break` lands on.
    fn plan(&mut self, header: D::Node) -> LoopPlan<D::Node> {
        LoopPlan {
            header,
            guard_true: self.d.node(Part::Synthetic),
            guard_false: self.d.node(Part::Synthetic),
            exit_join: self.d.node(Part::Synthetic),
        }
    }

    /// A `while` / `do`-`while` / `for-of` header: the node is the expression
    /// re-evaluated on entry to every iteration — the condition, or the
    /// iterable a `for-of` steps.
    fn while_loop(&mut self, test: &HirExpr, body: &HirBlock, entry: Frontier) -> Frontier {
        self.run_loop(Some(test), entry, |run, from| run.block(body, from))
    }

    /// `do { b } while (c)` — the body runs before the first test.
    ///
    /// Modelled header-first anyway, so the graph admits zero iterations the
    /// language does not. That loosens: a must-analysis declines to conclude
    /// from a body it thinks may be skipped, and a dominance query dominates
    /// less. The other direction — claiming the body always runs — would let a
    /// caller carry a fact out of a loop it never entered.
    fn do_while(&mut self, test: &HirExpr, body: &HirBlock, entry: Frontier) -> Frontier {
        self.while_loop(test, body, entry)
    }

    /// `for (init; c; update) { b }` — init before the header, update at the
    /// end of the body, where the language puts them.
    fn for_loop(&mut self, s: &HirForLoopStmt, entry: Frontier) -> Frontier {
        let after_init = match &s.init {
            Some(init) => self.stmt(init, entry),
            None => entry,
        };
        if self.bailed {
            return Frontier::dead();
        }
        self.run_loop(s.condition.as_ref(), after_init, |run, from| {
            let tail = run.block(&s.body, from);
            if run.bailed {
                return tail;
            }
            // The update runs on every iteration that reaches the latch, so it
            // gets a node in the body, never the header's — the header
            // post-dominates where the latch does not, so its payload would show
            // a value it never evaluates.
            match &s.update {
                Some(update) => run.leaf(Part::Expr(update), &tail),
                None => tail,
            }
        })
    }

    /// Open a loop over `test`, build its body, close the back edge. A
    /// `for (;;)` has no test to evaluate; its node is still there, because the
    /// loop still has a header the back edge closes on.
    fn run_loop<F>(&mut self, test: Option<&HirExpr>, entry: Frontier, body: F) -> Frontier
    where
        F: FnOnce(&mut Self, Frontier) -> Frontier,
    {
        let part = test.map_or(Part::Synthetic, Part::Expr);
        let raises = match test {
            Some(_) => self.raises(part),
            None => RaisePoint::Nowhere,
        };
        let raises_from_its_entry = matches!(
            raises,
            RaisePoint::BeforeItsEffect | RaisePoint::WithEffect(_)
        );
        if raises_from_its_entry {
            // A header is also entered from the latch, which is not built yet:
            // the state it raises with cannot be named here.
            return self.bail();
        }
        let header = self.d.node(part);
        let plan = self.plan(header);
        let node = self.builder.node_count();
        let opening = match self.builder.open_loop(&entry, plan) {
            Ok(o) => o,
            Err(_) => return self.bail(),
        };
        self.note_raise(raises, &entry, node);
        let tail = body(self, opening.body);
        if self.bailed {
            return Frontier::dead();
        }
        match self.builder.close_loop_with(opening.handle, &tail) {
            Ok(f) => f,
            Err(_) => self.bail(),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_sema_kernel::graph::dominators::{BlockId, DomTree};

    use super::*;
    use crate::test_support::analyze_code;

    /// A payload that records whether each node came from a real statement.
    #[derive(Default)]
    struct Tag {
        real: Vec<bool>,
        refuse_loops: bool,
    }

    impl Descend for Tag {
        type Node = bool;

        fn node(&mut self, part: Part<'_>) -> bool {
            let real = !matches!(part, Part::Synthetic);
            self.real.push(real);
            real
        }

        fn admits(&mut self, stmt: &HirStmt) -> bool {
            !(self.refuse_loops && matches!(stmt.kind, HirStmtKind::While(_)))
        }
    }

    /// Build the CFG of `probe`'s body.
    ///
    /// Every fixture takes parameters and returns a value computed from them:
    /// `analyze_code` runs the whole pipeline, and a body of constant `let`s is
    /// folded away before this descent ever sees it. Testing against the HIR
    /// that actually reaches a consumer is the point — a fixture built to suit
    /// the descent would only prove it agrees with the author's model of sema.
    fn cfg_of(src: &str) -> Option<BuiltCfg<bool>> {
        let hir = analyze_code(src).expect("the guard program must compile");
        let f = hir
            .functions
            .iter()
            .find(|f| f.name == "probe")
            .expect("the guard program declares `probe`");
        descend(&f.body, &mut Tag::default())
    }

    fn dominates(cfg: &BuiltCfg<bool>, a: usize, b: usize) -> bool {
        let entry = cfg.entry().expect("a non-empty body has an entry");
        DomTree::from_preds(cfg.preds(), entry).dominates(BlockId(a as u32), BlockId(b as u32))
    }

    /// The node a merge point occupies: the first with two or more
    /// predecessors.
    fn first_join(cfg: &BuiltCfg<bool>) -> Option<usize> {
        cfg.preds().iter().position(|p| p.len() >= 2)
    }

    fn last_join(cfg: &BuiltCfg<bool>) -> Option<usize> {
        cfg.preds().iter().rposition(|p| p.len() >= 2)
    }

    /// Straight-line code is a chain: each node's only predecessor is the one
    /// before it, and the first has none.
    #[test]
    fn test_descend_wires_straight_line_statements_in_order() {
        let cfg = cfg_of(
            "fn probe(a : i64, b : i64) : i64 {\n    let x : i64 = a + b;\n    let y : i64 = x + a;\n    return y;\n}\n",
        )
        .expect("straight-line code is modellable");
        assert!(cfg.node_count() >= 2, "at least a statement and a return");
        assert!(cfg.preds()[0].is_empty(), "the first node is the entry");
        for n in 1..cfg.node_count() {
            assert_eq!(
                cfg.preds()[n],
                vec![n - 1],
                "node {n} follows node {}",
                n - 1
            );
        }
    }

    /// Both arms of an `if` reach one join, and **neither dominates it** —
    /// which is the whole reason the branch is modelled rather than flattened.
    #[test]
    fn test_descend_joins_both_branch_arms_and_neither_dominates_the_join() {
        let cfg = cfg_of(
            "fn probe(c : bool, a : i64) : i64 {\n    var r : i64 = a;\n    if (c) {\n        r = a + 1;\n    } else {\n        r = a + 2;\n    }\n    return r;\n}\n",
        )
        .expect("modellable");
        let join = first_join(&cfg).expect("the two arms meet");
        assert_eq!(cfg.preds()[join].len(), 2, "one join, two arms");
        for arm in cfg.preds()[join].clone() {
            assert!(
                !dominates(&cfg, arm, join),
                "arm {arm} must not dominate the join it shares"
            );
        }
    }

    /// A loop header is reached twice: from before the loop, and from the
    /// latch. Without the back edge the body would dominate everything after
    /// it, which is the unsafe direction.
    #[test]
    fn test_descend_closes_a_while_loop_with_a_back_edge() {
        let cfg = cfg_of(
            "fn probe(n : i64) : i64 {\n    var i : i64 = 0;\n    while (i < n) {\n        i = i + 1;\n    }\n    return i;\n}\n",
        )
        .expect("modellable");
        assert!(
            !cfg.headers().is_empty(),
            "the builder recorded a loop header"
        );
        let header = cfg.headers()[0];
        assert!(
            cfg.preds()[header].len() >= 2,
            "the header is reached from before the loop and from the latch"
        );
    }

    /// `do`/`while` runs its body first, and the graph deliberately admits
    /// zero iterations: the **latch** — the node that closes the back edge, so
    /// the last of the body — must not dominate the exit. Claiming otherwise
    /// carries a fact out of a loop the analysis thinks always ran.
    #[test]
    fn test_descend_does_not_let_a_do_while_body_dominate_what_follows() {
        let cfg = cfg_of(
            "fn probe(n : i64) : i64 {\n    var i : i64 = 0;\n    do {\n        i = i + 1;\n    } while (i < n);\n    return i;\n}\n",
        )
        .expect("modellable");
        let header = *cfg.headers().first().expect("a loop header");
        // The latch is the header's predecessor that is not the way in.
        let latch = cfg.preds()[header]
            .iter()
            .copied()
            .find(|&p| p > header)
            .expect("a back edge closes the loop");
        let exit = cfg.node_count() - 1;
        assert!(
            !dominates(&cfg, latch, exit),
            "the latch must not dominate the exit"
        );
        assert!(
            dominates(&cfg, header, exit),
            "the header does dominate it — every way out goes through the guard"
        );
    }

    /// A `for`'s init runs before the header and dominates the loop — that is
    /// what makes an induction variable's initial value usable inside it.
    #[test]
    fn test_descend_places_a_for_init_before_the_header() {
        let cfg = cfg_of(
            "fn probe(n : i64) : i64 {\n    var total : i64 = 0;\n    for (var i : i64 = 0; i < n; i = i + 1) {\n        total = total + i;\n    }\n    return total;\n}\n",
        )
        .expect("modellable");
        let header = *cfg.headers().first().expect("a loop header");
        assert!(header > 0, "something runs before the header");
        assert!(
            dominates(&cfg, 0, header),
            "the init dominates the loop it sets up"
        );
    }

    /// The safety case for `try`. Control can leave the protected block at any
    /// point, so the handler hangs off the **entry** of the try. A handler
    /// dominated by the try's body is exactly the claim that licenses eliding a
    /// guard the throw skipped.
    #[test]
    fn test_descend_does_not_let_the_try_body_dominate_the_handler() {
        let cfg = cfg_of(
            "fn boom(a : i64) : i64 ! IllegalStateException {\n    if (a < 0) {\n        throw IllegalStateException(\"neg\");\n    }\n    return a;\n}\nfn probe(a : i64) : i64 {\n    var r : i64 = a;\n    try {\n        r = boom(a);\n        r = r + 1;\n    } catch e : IllegalStateException {\n        r = 0;\n    }\n    return r;\n}\n",
        )
        .expect("modellable");
        let join = first_join(&cfg).expect("the two paths meet");
        // Both paths reach the join; neither dominates it, and in particular no
        // node on the protected path dominates the handler's.
        let arms = cfg.preds()[join].clone();
        assert_eq!(arms.len(), 2, "protected path and handler path");
        assert!(
            !dominates(&cfg, arms[0], arms[1]) && !dominates(&cfg, arms[1], arms[0]),
            "neither path dominates the other"
        );
    }

    /// `finally` runs whichever path was taken, so it follows the join — and
    /// is dominated by it, unlike the handler.
    #[test]
    fn test_descend_puts_finally_after_the_join_of_both_paths() {
        let cfg = cfg_of(
            "fn boom(a : i64) : i64 ! IllegalStateException {\n    if (a < 0) {\n        throw IllegalStateException(\"neg\");\n    }\n    return a;\n}\nfn probe(a : i64) : i64 {\n    var r : i64 = a;\n    try {\n        r = boom(a);\n    } catch e : IllegalStateException {\n        r = 0;\n    } finally {\n        r = r + 5;\n    }\n    return r;\n}\n",
        )
        .expect("modellable");
        // The handler is guarded too: its own join comes first, then the one the
        // `finally` follows, which an exception no clause takes also reaches.
        let join = last_join(&cfg).expect("both paths join");
        let exit = cfg.node_count() - 1;
        assert!(exit > join, "the finally follows the join");
        assert!(
            dominates(&cfg, join, exit),
            "the join dominates the finally, which runs on every path"
        );
    }

    /// A refused construct abandons the whole body. A partial graph is missing
    /// predecessors, and fewer predecessors means *more* dominance — so the
    /// refusal has to travel rather than truncate.
    #[test]
    fn test_descend_bails_the_whole_body_on_a_refused_statement() {
        let hir = analyze_code(
            "fn probe(n : i64) : i64 {\n    var i : i64 = 0;\n    while (i < n) {\n        i = i + 1;\n    }\n    return i;\n}\n",
        )
        .expect("compiles");
        let f = hir
            .functions
            .iter()
            .find(|f| f.name == "probe")
            .expect("probe");
        let mut refuse = Tag {
            refuse_loops: true,
            ..Tag::default()
        };
        assert!(
            descend(&f.body, &mut refuse).is_none(),
            "a refused statement abandons the function"
        );
    }

    /// `break` and `continue` wire edges without minting a node, and the loop
    /// is still a loop afterwards.
    #[test]
    fn test_descend_wires_break_and_continue_without_losing_the_loop() {
        let cfg = cfg_of(
            "fn probe(n : i64) : i64 {\n    var i : i64 = 0;\n    while (i < n) {\n        i = i + 1;\n        if (i > 3) {\n            break;\n        }\n        continue;\n    }\n    return i;\n}\n",
        )
        .expect("modellable");
        assert!(
            !cfg.headers().is_empty(),
            "the loop survives the jumps inside it"
        );
    }

    /// An empty body builds an empty graph rather than refusing — the baseline
    /// a caller needs before reading a `None` as "unmodellable".
    #[test]
    fn test_descend_of_an_empty_body_builds_an_empty_graph() {
        let cfg = cfg_of("fn probe() : void {}\n").expect("an empty body is modellable");
        assert_eq!(cfg.node_count(), 0);
    }

    /// Nested blocks flatten into the enclosing chain: a bare `{ … }` adds no
    /// control flow of its own.
    #[test]
    fn test_descend_flattens_a_nested_block_into_its_enclosing_chain() {
        let flat =
            cfg_of("fn probe(a : i64) : i64 {\n    var r : i64 = a + 1;\n    return r;\n}\n")
                .expect("modellable");
        let nested = cfg_of(
            "fn probe(a : i64) : i64 {\n    var r : i64 = a;\n    {\n        r = a + 1;\n    }\n    return r;\n}\n",
        )
        .expect("modellable");
        assert!(
            nested.preds().iter().all(|p| p.len() <= 1),
            "a bare block introduces no merge"
        );
        assert!(flat.node_count() >= 1);
    }

    /// A payload naming what a node stands for, over the wiring that enters a
    /// handler from each raise. `raises` answers for every statement and test.
    struct Raising {
        point: RaisePoint<&'static str>,
    }

    impl Descend for Raising {
        type Node = &'static str;
        const HANDLERS: HandlerWiring = HandlerWiring::FromEveryRaise;

        fn raises(&mut self, _part: Part<'_>) -> RaisePoint<&'static str> {
            self.point
        }

        fn node(&mut self, part: Part<'_>) -> &'static str {
            match part {
                Part::Stmt(stmt) => match &stmt.kind {
                    HirStmtKind::VariableDecl(_) => "let",
                    HirStmtKind::Return(_) => "return",
                    _ => "stmt",
                },
                Part::Expr(_) | Part::Pattern(_) => "test",
                Part::Tail(_) => "tail",
                Part::Synthetic => "synthetic",
            }
        }
    }

    /// What enters the last `return` of `probe`, the handler's own, when every
    /// node of the protected block raises at `point`.
    fn handler_entered_from(
        src: &str,
        point: RaisePoint<&'static str>,
    ) -> Option<Vec<&'static str>> {
        let hir = analyze_code(src).expect("the fixture must compile");
        let f = hir
            .functions
            .iter()
            .find(|f| f.name == "probe")
            .expect("the fixture declares probe");
        let cfg = descend(&f.body, &mut Raising { point })?;
        let handler = cfg.nodes().iter().rposition(|node| *node == "return")?;
        Some(
            cfg.preds()[handler]
                .iter()
                .map(|&pred| cfg.nodes()[pred])
                .collect(),
        )
    }

    const RETURNING_TRY: &str = "fn boom(n : i64) : i64 ! RuntimeException {
    if (n > 3) { throw RuntimeException(\"boom\"); }
    return n;
}
fn probe(n : i64) : i64 {
    try {
        let x : i64 = boom(n);
        return x;
    } catch e : RuntimeException {
        return 0 - n;
    }
}
";

    /// A raise that follows a node's effect enters the handler from the node; one
    /// that precedes it enters from what came before, here the body's own entry
    /// for the first statement and the `let` for the second.
    #[test]
    fn test_descend_enters_a_handler_from_each_raise() {
        assert_eq!(
            handler_entered_from(RETURNING_TRY, RaisePoint::AfterItsEffect),
            Some(vec!["let", "return"])
        );
        assert_eq!(
            handler_entered_from(RETURNING_TRY, RaisePoint::BeforeItsEffect),
            Some(vec!["let"])
        );
    }

    /// A raise with an effect of its own is a node beside the one that raises: only the
    /// handler follows it.
    #[test]
    fn test_descend_enters_a_handler_from_the_effect_of_the_raise() {
        assert_eq!(
            handler_entered_from(RETURNING_TRY, RaisePoint::WithEffect("raised")),
            Some(vec!["raised", "raised"])
        );
    }

    /// A payload that marks the way into the handlers.
    struct Entering;

    impl Descend for Entering {
        type Node = &'static str;
        const HANDLERS: HandlerWiring = HandlerWiring::FromEveryRaise;

        fn enters_handlers_of(&mut self, _s: &HirTryCatchStmt) -> Option<&'static str> {
            Some("entering")
        }

        fn node(&mut self, part: Part<'_>) -> &'static str {
            match part {
                Part::Stmt(_) => "stmt",
                Part::Expr(_) | Part::Pattern(_) | Part::Tail(_) => "test",
                Part::Synthetic => "synthetic",
            }
        }
    }

    /// Every raise goes through the one node that stands ahead of the handlers, and nothing
    /// that leaves the block without raising does.
    #[test]
    fn test_descend_enters_every_handler_through_the_node_ahead_of_them() {
        let hir = analyze_code(RETURNING_TRY).expect("the fixture must compile");
        let probe = hir.functions.iter().find(|f| f.name == "probe");
        let cfg = descend(&probe.expect("probe").body, &mut Entering).expect("a graph");
        let entering = cfg.nodes().iter().position(|node| *node == "entering");
        let entering = entering.expect("the node ahead of the handler");
        let handler = cfg.nodes().iter().rposition(|node| *node == "stmt");
        assert_eq!(cfg.preds()[entering].len(), 2, "the `let` and the `return`");
        assert_eq!(cfg.preds()[handler.expect("the handler")], [entering]);
    }

    /// A block nothing raises in never enters its handler: the last `return` the
    /// graph holds is the protected one.
    #[test]
    fn test_descend_builds_no_handler_for_a_block_that_cannot_raise() {
        assert_eq!(
            handler_entered_from(RETURNING_TRY, RaisePoint::Nowhere),
            Some(vec!["let"])
        );
    }

    /// A raise in an inner block may be of a class only the outer handler takes.
    #[test]
    fn test_descend_leads_an_inner_raise_to_the_outer_handler() {
        let nested = "fn probe(n : i64) : i64 {
    var r : i64 = 0;
    try {
        try {
            let x : i64 = n / (n - 1);
            return x;
        } catch e : RuntimeException {
            r = n;
        }
    } catch e : RuntimeException {
        return 0 - n;
    }
    return r;
}
";
        let hir = analyze_code(nested).expect("the fixture must compile");
        let f = hir.functions.iter().find(|f| f.name == "probe");
        let mut raising = Raising {
            point: RaisePoint::AfterItsEffect,
        };
        let cfg = descend(&f.expect("probe").body, &mut raising).expect("a graph");
        let returns: Vec<usize> = (0..cfg.node_count())
            .filter(|&node| cfg.nodes()[node] == "return")
            .collect();
        let outer_handler = returns[1];
        let entered: Vec<&str> = cfg.preds()[outer_handler]
            .iter()
            .map(|&pred| cfg.nodes()[pred])
            .collect();
        assert_eq!(entered, ["let", "return", "stmt"]);
    }

    /// Two paths through a `finally` have no edge here, so the body is refused.
    #[test]
    fn test_descend_refuses_a_finally_when_handlers_are_entered_from_each_raise() {
        let src = "fn probe(n : i64) : i64 {
    var r : i64 = n;
    try { r = n / (n - 1); } catch e : RuntimeException { r = 0; } finally { r = r + 1; }
    return r;
}
";
        assert_eq!(handler_entered_from(src, RaisePoint::AfterItsEffect), None);
    }

    /// A loop test that raises before its effect is entered from a latch not
    /// built yet: refused, never entered from half of its predecessors.
    #[test]
    fn test_descend_refuses_a_loop_test_that_raises_before_its_effect() {
        let src = "fn probe(n : i64) : i64 {
    var i : i64 = 0;
    try { while (i < n) { i = i + 1; } } catch e : RuntimeException { return 0; }
    return i;
}
";
        for point in [
            RaisePoint::BeforeItsEffect,
            RaisePoint::WithEffect("raised"),
        ] {
            assert_eq!(handler_entered_from(src, point), None);
        }
    }
}
