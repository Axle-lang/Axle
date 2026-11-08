//! Statement lowering.
//!
//! [`lower_stmt`] dispatches every statement form. Simple statements
//! (`let`, `return`, expression statements, `throw`, …) carry their own
//! terminating `;`; compound forms (`if`, loops, `try`, blocks) delegate
//! their bodies to [`lower_block`] and place the opening brace per the
//! `brace_on_same_line` config.

use axle_ast::{
    Block, CatchClause, ExpressionKind, ForPattern, ResourceDecl, Statement, StatementKind,
    VectorizeHint,
};

use crate::doc::{concat, text, Doc};
use crate::lower;
use crate::lower::braces::{attach, else_join, lower_attached};
use crate::lower::decls::{destructure_doc, lower_decl, var_decl_doc, DeclEnd};
use crate::lower::exprs::lower_expr;
use crate::lower::types::type_str;
use crate::lower::{lower_block, punctuated, punctuated_with, LowerCtx};

/// Lower one statement.
pub fn lower_stmt(cx: &mut LowerCtx, stmt: &Statement) -> Doc {
    match &stmt.kind {
        StatementKind::VariableDecl(v) => var_decl_doc(cx, v, DeclEnd::Semicolon),
        StatementKind::Destructure(d) => destructure_doc(cx, d, DeclEnd::Semicolon),
        StatementKind::Expression(e) => {
            // An expression that ends with its own `}` takes no terminator in
            // statement position — the parser refuses a `;` after it, so
            // appending one hands back a source that does not parse. Every
            // other expression statement takes it.
            //
            // Both match forms, because the property is the trailing brace and
            // not the keyword: `match type T { … }` is its own variant, and a
            // guard naming only `Match` let it through to the `else` and wrote
            // `};` into the stdlib's own containers.
            if matches!(
                e.kind,
                ExpressionKind::Match { .. } | ExpressionKind::MatchType { .. }
            ) {
                lower_expr(cx, e)
            } else {
                concat(vec![lower_expr(cx, e), text(";")])
            }
        }
        StatementKind::Return(opt) => match opt {
            Some(e) => concat(vec![text("return "), lower_expr(cx, e), text(";")]),
            None => text("return;"),
        },
        StatementKind::If {
            condition,
            then_block,
            else_block,
            else_if,
        } => if_stmt(cx, condition, then_block, else_block, else_if),
        StatementKind::ForLoop {
            init,
            condition,
            update,
            body,
            vectorize_hint,
        } => hinted(*vectorize_hint, for_loop(cx, init, condition, update, body)),
        StatementKind::ForOf {
            pattern,
            iterable,
            body,
            vectorize_hint,
        } => {
            // Parenthesise the header: a bare `for x of expr {` lets the
            // iterable swallow the body brace as a struct literal
            // (`expr { … }`), so the parens are load-bearing.
            let head = concat(vec![
                text("for ("),
                for_pattern(pattern),
                text(" of "),
                lower_expr(cx, iterable),
                text(")"),
            ]);
            hinted(*vectorize_hint, lower_attached(cx, head, body))
        }
        StatementKind::While {
            condition,
            body,
            vectorize_hint,
        } => {
            let head = concat(vec![text("while ("), lower_expr(cx, condition), text(")")]);
            hinted(*vectorize_hint, lower_attached(cx, head, body))
        }
        StatementKind::DoWhile {
            body,
            condition,
            vectorize_hint,
        } => hinted(*vectorize_hint, do_while(cx, body, condition)),
        StatementKind::Break => text("break;"),
        StatementKind::Continue => text("continue;"),
        StatementKind::Defer(inner) => concat(vec![text("defer "), lower_stmt(cx, inner)]),
        StatementKind::Free(e) => concat(vec![text("free("), lower_expr(cx, e), text(");")]),
        StatementKind::Throw(e) => concat(vec![text("throw "), lower_expr(cx, e), text(";")]),
        StatementKind::SuperCall { args } => {
            let docs: Vec<Doc> = args.iter().map(|a| lower_expr(cx, a)).collect();
            concat(vec![text("super"), punctuated(docs, "(", ")"), text(";")])
        }
        StatementKind::TryCatch {
            try_block,
            catches,
            finally_block,
        } => try_catch(cx, try_block, catches, finally_block),
        StatementKind::TryResources {
            resources,
            body,
            catches,
            finally_block,
        } => try_resources(cx, resources, body, catches, finally_block),
        StatementKind::Synchronized { lock, body } => {
            let head = concat(vec![
                text("synchronized ("),
                lower_expr(cx, lock),
                text(")"),
            ]);
            lower_attached(cx, head, body)
        }
        StatementKind::Block(b) => lower_block(cx, b),
        StatementKind::Unsafe(b) => {
            let body = lower_block(cx, b);
            attach(cx, text("unsafe"), body)
        }
        StatementKind::Declaration(d) => lower_decl(cx, d),
    }
}

/// Put a loop's `@vectorize` / `@unroll` decorator back above it.
///
/// The hint is not a general annotation: the parser folds it into a field on
/// the loop statement, so nothing in the annotation path re-emits it, and a
/// renderer that ignores the field drops the decorator. What is lost is a
/// directive the back-end acts on — the loop keeps compiling, and quietly
/// vectorises or unrolls against the author's instruction.
///
/// `UnrollDisable` is deliberately not printed: codegen attaches it to loops it
/// chose itself, it has no source spelling, and inventing one would write a
/// decorator the parser cannot read back.
fn hinted(hint: Option<VectorizeHint>, loop_doc: Doc) -> Doc {
    let spelling = match hint {
        Some(VectorizeHint::Enable) => "@vectorize".to_string(),
        Some(VectorizeHint::Disable) => "@vectorize(disable)".to_string(),
        Some(VectorizeHint::Width(n)) => format!("@vectorize(width: {n})"),
        Some(VectorizeHint::Unroll(n)) => format!("@unroll({n})"),
        Some(VectorizeHint::UnrollDisable) | None => return loop_doc,
    };
    concat(vec![text(spelling), Doc::HardLine, loop_doc])
}

/// An `if (cond) { … }` chain with its `else if` / `else` tails.
fn if_stmt(
    cx: &mut LowerCtx,
    condition: &axle_ast::Expression,
    then_block: &Block,
    else_block: &Option<Block>,
    else_if: &Option<Box<Statement>>,
) -> Doc {
    // A short, single-statement `if` with no else tail may stay on one line
    // (`if (cond) { stmt; }`) when the project enables the rule and the flat
    // form fits its width budget — a guard clause reads better compact.
    if else_if.is_none() && else_block.is_none() {
        if let Some(compact) = compact_if(cx, condition, then_block) {
            return compact;
        }
    }
    let head = concat(vec![text("if ("), lower_expr(cx, condition), text(")")]);
    let mut doc = lower_attached(cx, head, then_block);
    if let Some(eif) = else_if {
        doc = concat(vec![doc, else_join(cx), lower_stmt(cx, eif)]);
    }
    if let Some(eb) = else_block {
        doc = concat(vec![doc, else_join(cx), lower_block(cx, eb)]);
    }
    doc
}

/// Try to render `if (cond) { stmt; }` on a single line. The rule is
/// one-directional — it preserves an author's inline `if`, never collapses
/// a split one — so this returns `None` (deferring to the multi-line form)
/// unless the rule is enabled, the body holds exactly one simple statement
/// with no interior comment, the author already wrote it on a single line,
/// and the whole flat form fits `single_line_if_max_width`. Lowering the
/// condition and statement has no trivia side effects, so a `None` here is
/// re-lowered safely by the caller.
fn compact_if(
    cx: &mut LowerCtx,
    condition: &axle_ast::Expression,
    then_block: &Block,
) -> Option<Doc> {
    let limit = cx.cfg.single_line_if_max_width;
    if limit == 0 {
        return None;
    }
    let [stmt] = then_block.statements.as_slice() else {
        return None;
    };
    if !is_compactable_stmt(stmt) || cx.trivia.has_comment_before(then_block.span.end()) {
        return None;
    }
    // One-directional: only keep an `if` inline when the author already
    // wrote its body on a single line. A body the author split across lines
    // stays split — the formatter collapses nothing, it only refrains from
    // expanding what was already compact.
    let written_start = condition.span.start() as usize;
    let written_end = then_block.span.end() as usize;
    if cx
        .src
        .get(written_start..written_end)
        .is_none_or(|s| s.contains('\n'))
    {
        return None;
    }
    let doc = concat(vec![
        text("if ("),
        lower_expr(cx, condition),
        text(") { "),
        lower_stmt(cx, stmt),
        text(" }"),
    ]);
    match lower::flat_width(&doc, cx.cfg, cx.cfg.max_line_width) {
        Some(w) if w <= limit => Some(doc),
        _ => None,
    }
}

/// Whether a statement is simple enough to inline into a one-line `if`:
/// a guard's `return` / `break` / `continue`, a single side-effecting
/// expression, a `throw`, or a `free`. Anything that owns its own block
/// (`if`, loops, `try`, a nested block) stays expanded.
fn is_compactable_stmt(stmt: &Statement) -> bool {
    matches!(
        stmt.kind,
        StatementKind::Return(_)
            | StatementKind::Expression(_)
            | StatementKind::Throw(_)
            | StatementKind::Break
            | StatementKind::Continue
            | StatementKind::Free(_)
    )
}

/// A classic `for (init; cond; update) { … }` loop; any empty clause
/// renders as nothing between its semicolons.
fn for_loop(
    cx: &mut LowerCtx,
    init: &Option<Box<Statement>>,
    condition: &Option<axle_ast::Expression>,
    update: &Option<axle_ast::Expression>,
    body: &Block,
) -> Doc {
    let init_d = match init {
        Some(s) => for_init(cx, s),
        None => Doc::Nil,
    };
    let cond_d = match condition {
        Some(e) => lower_expr(cx, e),
        None => Doc::Nil,
    };
    let upd_d = match update {
        Some(e) => lower_expr(cx, e),
        None => Doc::Nil,
    };
    let head = concat(vec![
        text("for ("),
        init_d,
        text("; "),
        cond_d,
        text("; "),
        upd_d,
        text(")"),
    ]);
    lower_attached(cx, head, body)
}

/// A `for`-header initialiser, lowered without its trailing `;` (the loop
/// header supplies the clause separators).
fn for_init(cx: &mut LowerCtx, stmt: &Statement) -> Doc {
    match &stmt.kind {
        StatementKind::VariableDecl(v) => var_decl_doc(cx, v, DeclEnd::Open),
        StatementKind::Destructure(d) => destructure_doc(cx, d, DeclEnd::Open),
        StatementKind::Expression(e) => lower_expr(cx, e),
        // No other statement form parses into a `for` header; their ordinary
        // statement rendering keeps the match exhaustive instead of trusting
        // a wildcard to stay harmless when the grammar grows.
        StatementKind::Return(_)
        | StatementKind::If { .. }
        | StatementKind::ForLoop { .. }
        | StatementKind::ForOf { .. }
        | StatementKind::While { .. }
        | StatementKind::DoWhile { .. }
        | StatementKind::Break
        | StatementKind::Continue
        | StatementKind::Defer(_)
        | StatementKind::Free(_)
        | StatementKind::Throw(_)
        | StatementKind::SuperCall { .. }
        | StatementKind::TryCatch { .. }
        | StatementKind::TryResources { .. }
        | StatementKind::Synchronized { .. }
        | StatementKind::Block(_)
        | StatementKind::Unsafe(_)
        | StatementKind::Declaration(_) => lower_stmt(cx, stmt),
    }
}

/// A `do { … } while (cond);` loop.
fn do_while(cx: &mut LowerCtx, body: &Block, condition: &axle_ast::Expression) -> Doc {
    let body_doc = lower_block(cx, body);
    let head = attach(cx, text("do"), body_doc);
    concat(vec![
        head,
        text(" while ("),
        lower_expr(cx, condition),
        text(");"),
    ])
}

/// A `try { … }` with its `catch` clauses and optional `finally`.
fn try_catch(
    cx: &mut LowerCtx,
    try_block: &Block,
    catches: &[CatchClause],
    finally_block: &Option<Block>,
) -> Doc {
    let doc = lower_attached(cx, text("try"), try_block);
    catch_tail(cx, doc, catches, finally_block)
}

/// Append a `catch` / `finally` tail to an already-lowered `try` head.
///
/// Both `try` forms take the same tail, in the same order, so they share the
/// one renderer rather than each spelling it.
fn catch_tail(
    cx: &mut LowerCtx,
    mut doc: Doc,
    catches: &[CatchClause],
    finally_block: &Option<Block>,
) -> Doc {
    for clause in catches {
        let head = catch_head(clause);
        let body = lower_block(cx, &clause.body);
        doc = concat(vec![doc, attach(cx, head, body)]);
    }
    if let Some(fb) = finally_block {
        let body = lower_block(cx, fb);
        doc = concat(vec![doc, attach(cx, text(" finally"), body)]);
    }
    doc
}

/// The ` catch name [: T1 | T2]` head that follows a `try`/`catch` block.
fn catch_head(clause: &CatchClause) -> Doc {
    if clause.exception_types.is_empty() {
        return text(format!(" catch {}", clause.variable_name));
    }
    let types: Vec<String> = clause.exception_types.iter().map(type_str).collect();
    text(format!(
        " catch {} : {}",
        clause.variable_name,
        types.join(" | ")
    ))
}

/// A `try (res : T = init; …) { … }` resource block, with the `catch` /
/// `finally` tail it may carry on the same `try`.
///
/// The separator is a `;`, which is what the resource grammar takes — the
/// `,` a value list uses would not re-parse.
fn try_resources(
    cx: &mut LowerCtx,
    resources: &[ResourceDecl],
    body: &Block,
    catches: &[CatchClause],
    finally_block: &Option<Block>,
) -> Doc {
    let docs: Vec<Doc> = resources
        .iter()
        .map(|r| {
            let init = lower_expr(cx, &r.initializer);
            concat(vec![
                text(format!("{} : {} = ", r.name, type_str(&r.resource_type))),
                init,
            ])
        })
        .collect();
    let head = concat(vec![text("try "), punctuated_with(docs, "(", ")", ";")]);
    let doc = lower_attached(cx, head, body);
    catch_tail(cx, doc, catches, finally_block)
}

/// Render a for-loop binding pattern.
fn for_pattern(pattern: &ForPattern) -> Doc {
    match pattern {
        ForPattern::Identifier(name) => text(name.clone()),
        ForPattern::Destructure(names) => text(format!("[{}]", names.join(", "))),
    }
}
