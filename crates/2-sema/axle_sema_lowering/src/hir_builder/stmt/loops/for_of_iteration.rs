//! The iterator and slot-cursor `for-of` desugar — `for (x of it)` as the
//! `while` loop an author would otherwise write by hand.
//!
//! # Pipeline role
//!
//! Entry: an already-lowered iterable whose class speaks one of the
//! [`IterationProtocol`]s. Exit: an ordinary `Block` of ordinary statements — no
//! new `HirStmtKind`, so codegen keeps its loop lowerings and there is no
//! second emission path to keep in step with them.
//!
//! ```text
//! for (x of it) { … }              // Iterator
//! ⇒  {
//!        while (it.hasNext()) {
//!            let x = it.next();
//!            …
//!        }
//!    }
//!
//! for (x of it) { … }              // SlotCursor
//! ⇒  {
//!        let mut $for_cursor : i64 = 0;
//!        while (true) {
//!            let $for_slot : i64 = it.nextSlot($for_cursor);
//!            if ($for_slot < 0) { break; }
//!            $for_cursor = $for_slot + 1;
//!            let x = it.elementAt($for_slot);
//!            …
//!        }
//!    }
//! ```
//!
//! The loop is written as **AST** and lowered through the same door a written
//! loop takes, so typing the element (`x` is whatever `next()` /
//! `elementAt()` returns), overload resolution, throws, narrowing, scoping and
//! ownership are the ones a hand-written loop gets, and there is no rule here
//! that could disagree with them. Only the iterable is HIR: it was lowered once
//! to learn its type, and lowering it again would double its diagnostics.
//!
//! # Evaluating the iterable
//!
//! A path to a binding (`it`, `self.items`) is read where it is written, at each
//! use, exactly as the hand-written loop does — binding it would move it out of
//! the author's variable, and `drop_insertion` would free it at the end of the
//! loop while the author still holds it. Anything else (a call, a `new`) is
//! evaluated once into a `$for_iterator` binding, which `drop_insertion`
//! releases on every exit from the loop like any other owned local. The
//! compiler-written names start with `$` because the loop is AST and reaches
//! them through an identifier lookup, which refuses a `__` name in user code
//! (`naming::SYNTHETIC_LOCAL_PREFIX`).
//!
//! # Why the slot loop re-searches each iteration
//!
//! The search runs before the read, in the same iteration, so a slot is
//! validated against the collection as it stands at the moment of the read.
//! Advancing ahead of the body instead would leave the next read pointing at
//! whatever the body did to the collection in between.

use axle_ast::declaration::DestructureBinding;
use axle_ast::declaration::{DestructureDecl, Mutability, VariableDecl};
use axle_ast::expression::{BinaryOp, Expression, ExpressionKind};
use axle_ast::pattern::ForPattern;
use axle_ast::statement::{Block, Statement, StatementKind};
use axle_ast::types::AxleType;
use axle_common::NodeId;
use axle_diagnostics::Span;
use axle_hir::expr::HirExpr;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir_core::naming;

use super::for_of_protocol::IterationProtocol;
use super::synthetic::LoopLocal;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::stmt::convert_statement_seq;

/// The `for-of` as written: what the desugar reads off the AST.
pub(super) struct IterationSite<'a> {
    pub(super) pattern: &'a ForPattern,
    pub(super) iterable: &'a Expression,
    pub(super) body: &'a Block,
    pub(super) span: Span,
}

impl IterationSite<'_> {
    /// Lower `for (<pattern> of <iterable>) <body>` into the loop above.
    /// `iterable` is the already-lowered iterable.
    pub(super) fn desugar(
        &self,
        ctx: &mut LowerCtx,
        protocol: IterationProtocol,
        iterable: HirExpr,
    ) -> HirStmt {
        let synth = Synth { span: self.span };
        let stmts = ctx.with_scope(|ctx| {
            let mut lowered: Vec<HirStmt> = Vec::new();
            let receiver = if self.iterable.is_place_path() {
                // One copy per use: each is lowered once, so the copies stay
                // distinct nodes.
                self.iterable.clone()
            } else {
                lowered.push(self.bind_iterable(ctx, iterable));
                synth.name(naming::FOR_ITERATOR_LOCAL)
            };
            let source = match protocol {
                IterationProtocol::Iterator => synth.iterator_loop(self, &receiver),
                IterationProtocol::SlotCursor => synth.slot_loop(self, &receiver),
            };
            lowered.extend(source.iter().flat_map(|s| convert_statement_seq(ctx, s)));
            lowered
        });
        HirStmt::new(
            HirStmtKind::Block(HirBlock::new(stmts, self.span)),
            self.span,
        )
    }

    /// Park an already-lowered iterable in the loop's own binding, declared in
    /// the scope frame the loop's statements are lowered in so they can name it.
    ///
    /// Mutable because an iterator's `next` advances it; the binding is never
    /// reachable from the author's source, so nothing else can write it.
    fn bind_iterable(&self, ctx: &mut LowerCtx, iterable: HirExpr) -> HirStmt {
        let held = LoopLocal::mutable(naming::FOR_ITERATOR_LOCAL, iterable.ty.clone(), self.span);
        let local = held.register_nameable(ctx);
        held.declaration(local, Some(iterable))
    }
}

/// The AST id every node of the desugar carries: they come from no parse, so no
/// id of the parser's numbering names them, and the HIR nodes they lower to mint
/// their own.
const SYNTHESISED_NODE_ID: NodeId = NodeId::new(0);

/// Builds the synthetic AST. Every node carries the loop's own span, so a
/// diagnostic about a call the author never wrote points at the loop.
struct Synth {
    span: Span,
}

impl Synth {
    fn expr(&self, kind: ExpressionKind) -> Expression {
        Expression::new(kind, self.span, SYNTHESISED_NODE_ID)
    }

    fn stmt(&self, kind: StatementKind) -> Statement {
        Statement::new(kind, self.span, SYNTHESISED_NODE_ID)
    }

    fn name(&self, name: &str) -> Expression {
        self.expr(ExpressionKind::Identifier(name.to_string()))
    }

    fn int(&self, value: i128) -> Expression {
        self.expr(ExpressionKind::IntLiteral(value))
    }

    fn binary(&self, left: Expression, op: BinaryOp, right: Expression) -> Expression {
        self.expr(ExpressionKind::Binary {
            left: Box::new(left),
            op,
            right: Box::new(right),
        })
    }

    fn method_call(
        &self,
        receiver: &Expression,
        method: &str,
        args: Vec<Expression>,
    ) -> Expression {
        self.expr(ExpressionKind::MethodCall {
            object: Box::new(receiver.clone()),
            method: method.to_string(),
            method_span: self.span,
            args,
            generic_args: Vec::new(),
        })
    }

    fn declare(
        &self,
        name: &str,
        mutability: Mutability,
        ty: Option<AxleType>,
        init: Expression,
    ) -> Statement {
        self.stmt(StatementKind::VariableDecl(VariableDecl {
            name: name.to_string(),
            var_type: ty,
            initializer: Some(init),
            mutability,
            span: self.span,
        }))
    }

    /// Bind the loop's pattern to the element `value` reads: a name is a
    /// `let`, a name list the tuple destructuring `let (a, b) = …` it spells.
    fn element(&self, pattern: &ForPattern, value: Expression) -> Statement {
        match pattern {
            ForPattern::Identifier(name) => self.declare(name, Mutability::Immutable, None, value),
            ForPattern::Destructure(names) => {
                self.stmt(StatementKind::Destructure(DestructureDecl {
                    bindings: names
                        .iter()
                        .map(|name| DestructureBinding {
                            name: name.clone(),
                            span: self.span,
                        })
                        .collect(),
                    initializer: value,
                    mutability: Mutability::Immutable,
                    span: self.span,
                }))
            }
        }
    }

    /// `while (<guard>) { <prologue> <the author's body> }`.
    fn while_loop(
        &self,
        guard: Expression,
        mut prologue: Vec<Statement>,
        site: &IterationSite<'_>,
    ) -> Statement {
        // The wrapper owns its statements; the source body is borrowed from the
        // tree being lowered.
        prologue.extend(site.body.statements.iter().cloned());
        self.stmt(StatementKind::While {
            condition: guard,
            body: Block::new(prologue, site.body.span),
            vectorize_hint: None,
        })
    }

    fn iterator_loop(&self, site: &IterationSite<'_>, receiver: &Expression) -> Vec<Statement> {
        let guard = self.method_call(receiver, naming::HAS_NEXT_METHOD, Vec::new());
        let step = self.method_call(receiver, naming::NEXT_METHOD, Vec::new());
        vec![self.while_loop(guard, vec![self.element(site.pattern, step)], site)]
    }

    fn slot_loop(&self, site: &IterationSite<'_>, receiver: &Expression) -> Vec<Statement> {
        let cursor = || self.name(naming::FOR_CURSOR_LOCAL);
        let slot = || self.name(naming::FOR_SLOT_LOCAL);

        let start = self.declare(
            naming::FOR_CURSOR_LOCAL,
            Mutability::Mutable,
            Some(AxleType::I64),
            self.int(0),
        );
        let find = self.declare(
            naming::FOR_SLOT_LOCAL,
            Mutability::Immutable,
            Some(AxleType::I64),
            self.method_call(receiver, naming::NEXT_SLOT_METHOD, vec![cursor()]),
        );
        let stop_when_exhausted = self.stmt(StatementKind::If {
            condition: self.binary(slot(), BinaryOp::Less, self.int(0)),
            then_block: Block::new(vec![self.stmt(StatementKind::Break)], self.span),
            else_block: None,
            else_if: None,
        });
        let resume_past_it = self.stmt(StatementKind::Expression(self.expr(
            ExpressionKind::Assignment {
                target: Box::new(cursor()),
                value: Box::new(self.binary(slot(), BinaryOp::Add, self.int(1))),
            },
        )));
        let read = self.method_call(receiver, naming::ELEMENT_AT_METHOD, vec![slot()]);

        let always = self.expr(ExpressionKind::BoolLiteral(true));
        let prologue = vec![
            find,
            stop_when_exhausted,
            resume_past_it,
            self.element(site.pattern, read),
        ];
        vec![start, self.while_loop(always, prologue, site)]
    }
}
