//! Expression lowering.
//!
//! [`lower_expr`] is the dispatcher every expression form routes through.
//! Surrounding documents add parentheses only where the surface grammar
//! demands them, decided by the precedence table in [`atoms`] against the
//! parser's binding powers, so a reformatted expression re-parses to the
//! same tree (parentheses are not stored on the AST, which makes the
//! precedence reconstruction the load-bearing correctness contract here).

mod atoms;
mod matching;
mod patterns;

use crate::doc::{concat, group, if_break, indent, join, text, Doc};
use crate::lower::types::type_str;
use crate::lower::{lower_block, punctuated, punctuated_with_trailing, LowerCtx};
use atoms::{
    bin_prec, bin_sym, escape_char, escape_in_interp, escape_string, expr_prec, float_lit,
    unary_sym,
};
use axle_ast::{
    BinaryOp, Expression, ExpressionKind, FieldInit, LambdaBody, LambdaParam, StringPart,
};
use patterns::lower_pattern;

/// Lower an expression to a document, preserving the author's parentheses
/// when the source wrote them (`e.parenthesized`). Precedence-driven
/// parentheses are added on top by [`sub`] only when the author did not.
pub fn lower_expr(cx: &mut LowerCtx, e: &Expression) -> Doc {
    let doc = lower_expr_kind(cx, e);
    if e.parenthesized {
        concat(vec![text("("), doc, text(")")])
    } else {
        doc
    }
}

/// Lower the expression's `kind` to a document, without the author's
/// surrounding parentheses (those are re-applied by [`lower_expr`]).
fn lower_expr_kind(cx: &mut LowerCtx, e: &Expression) -> Doc {
    match &e.kind {
        ExpressionKind::IntLiteral(n) => int_lit(cx, e, *n),
        ExpressionKind::FloatLiteral(n) => text(float_lit(*n)),
        ExpressionKind::StringLiteral(s) => text(escape_string(s)),
        ExpressionKind::CharLiteral(c) => text(escape_char(*c)),
        ExpressionKind::BoolLiteral(b) => text(if *b { "true" } else { "false" }),
        ExpressionKind::NullLiteral => text("null"),
        ExpressionKind::StringInterpolation(parts) => interpolation(cx, parts),
        ExpressionKind::Identifier(name) => text(name.clone()),
        ExpressionKind::SelfExpr => text("self"),
        ExpressionKind::Binary { left, op, right } => binary(cx, left, op, right),
        ExpressionKind::Unary { op, operand } => {
            concat(vec![text(unary_sym(op)), sub(cx, operand, 27, false)])
        }
        ExpressionKind::FieldAccess { object, field } => concat(vec![
            sub(cx, object, 29, false),
            text(format!(".{}", field)),
        ]),
        ExpressionKind::TupleAccess { object, index } => {
            // `a.0.1` lexes `0.1` as one float literal, so a tuple access
            // whose receiver is itself a tuple access must keep parens:
            // `(a.0).1`.
            let obj = if matches!(object.kind, ExpressionKind::TupleAccess { .. }) {
                concat(vec![text("("), lower_expr(cx, object), text(")")])
            } else {
                sub(cx, object, 29, false)
            };
            concat(vec![obj, text(format!(".{}", index))])
        }
        ExpressionKind::SafeFieldAccess { object, field } => concat(vec![
            sub(cx, object, 29, false),
            text(format!("?.{}", field)),
        ]),
        ExpressionKind::IndexAccess { object, index } => {
            let obj = sub(cx, object, 29, false);
            let idx = lower_expr(cx, index);
            concat(vec![obj, text("["), idx, text("]")])
        }
        ExpressionKind::ScopedPath { namespace, name } => concat(vec![
            sub(cx, namespace, 29, false),
            text(format!("::{}", name)),
        ]),
        // `name: value` — the label prints with the value it labels, so a
        // named argument round-trips through the formatter unchanged.
        ExpressionKind::NamedArg { name, value, .. } => {
            concat(vec![text(format!("{name}: ")), sub(cx, value, 29, false)])
        }
        ExpressionKind::FunctionCall { callee, args, .. } => {
            let head = sub(cx, callee, 29, false);
            let list = lower_args(cx, args);
            concat(vec![head, list])
        }
        ExpressionKind::MethodCall {
            object,
            method,
            args,
            ..
        } => method_call(cx, object, method, args, "."),
        ExpressionKind::SafeMethodCall {
            object,
            method,
            args,
            ..
        } => method_call(cx, object, method, args, "?."),
        ExpressionKind::SizeOf(target_type) => text(format!("sizeof<{}>()", type_str(target_type))),
        ExpressionKind::OffsetOf { target_type, field } => {
            text(format!("offsetof({}, {})", type_str(target_type), field))
        }
        ExpressionKind::Malloc { target_type, count } => {
            let ty = type_str(target_type);
            let prefix = if ty.is_empty() {
                "malloc(".to_string()
            } else {
                format!("malloc<{}>(", ty)
            };
            let count = lower_expr(cx, count);
            concat(vec![text(prefix), count, text(")")])
        }
        ExpressionKind::New {
            class_name,
            args,
            generic_args,
            shared,
        } => {
            let kw = if *shared { "new shared " } else { "new " };
            let gens = if generic_args.is_empty() {
                String::new()
            } else {
                let inner: Vec<String> = generic_args.iter().map(type_str).collect();
                format!("<{}>", inner.join(", "))
            };
            let head = text(format!("{}{}{}", kw, class_name, gens));
            concat(vec![head, lower_args(cx, args)])
        }
        ExpressionKind::ArenaAllocate {
            class_name, args, ..
        } => concat(vec![
            text(format!("new {}", class_name)),
            lower_args(cx, args),
        ]),
        ExpressionKind::RefcountIncrement { object }
        | ExpressionKind::RefcountDecrement { object } => lower_expr(cx, object),
        ExpressionKind::Spawn(inner) => concat(vec![text("spawn "), sub(cx, inner, 27, false)]),
        ExpressionKind::Await(inner) => concat(vec![text("await "), sub(cx, inner, 27, false)]),
        ExpressionKind::AwaitAll(futures) => {
            concat(vec![text("await all "), sub(cx, futures, 27, false)])
        }
        ExpressionKind::AsyncBlock(block) => concat(vec![text("async "), lower_block(cx, block)]),
        ExpressionKind::Block(block) => lower_block(cx, block),
        ExpressionKind::StructInit { name, fields, .. } => struct_init(cx, name, fields),
        ExpressionKind::ArrayInit(items) => {
            let docs: Vec<Doc> = items.iter().map(|it| lower_expr(cx, it)).collect();
            punctuated_with_trailing(cx, docs, "[", "]")
        }
        ExpressionKind::Spread(inner) => concat(vec![text("..."), sub(cx, inner, 27, false)]),
        ExpressionKind::ArrayRepeat { .. } => array_repeat_doc(cx, e),
        ExpressionKind::TupleInit(items) => {
            let docs: Vec<Doc> = items.iter().map(|it| lower_expr(cx, it)).collect();
            punctuated(cx, docs, "(", ")")
        }
        ExpressionKind::AddressOf(inner) => concat(vec![text("&"), sub(cx, inner, 27, false)]),
        ExpressionKind::Dereference(inner) => concat(vec![text("*"), sub(cx, inner, 27, false)]),
        ExpressionKind::Cast { expr, target_type } => concat(vec![
            sub(cx, expr, 25, false),
            text(format!(" as {}", type_str(target_type))),
        ]),
        ExpressionKind::TypeCheck { expr, check_type } => concat(vec![
            sub(cx, expr, 17, false),
            text(format!(" is {}", type_str(check_type))),
        ]),
        ExpressionKind::Ternary {
            condition,
            then_expr,
            else_expr,
        } => {
            let c = sub(cx, condition, 4, false);
            let t = sub(cx, then_expr, 3, false);
            let f = sub(cx, else_expr, 3, false);
            concat(vec![c, text(" ? "), t, text(" : "), f])
        }
        ExpressionKind::TryPropagate(inner) => concat(vec![sub(cx, inner, 28, false), text("?")]),
        ExpressionKind::CatchExpr {
            body,
            binding,
            handler,
        } => {
            let bind = binding.clone().unwrap_or_else(|| "_".to_string());
            let body = lower_expr(cx, body);
            let h = lower_block(cx, handler);
            concat(vec![body, text(format!(" catch {} ", bind)), h])
        }
        ExpressionKind::Lambda {
            params,
            body,
            is_async,
        } => lambda(cx, params, body, *is_async),
        ExpressionKind::Assignment { target, value } => {
            let t = lower_expr(cx, target);
            let v = sub(cx, value, 2, false);
            concat(vec![t, text(" = "), v])
        }
        ExpressionKind::CompoundAssignment { target, op, value } => {
            let t = lower_expr(cx, target);
            let v = sub(cx, value, 2, false);
            concat(vec![t, text(format!(" {}= ", bin_sym(op))), v])
        }
        ExpressionKind::PostIncrement(inner) => concat(vec![sub(cx, inner, 28, false), text("++")]),
        ExpressionKind::PostDecrement(inner) => concat(vec![sub(cx, inner, 28, false), text("--")]),
        ExpressionKind::PreIncrement(inner) => concat(vec![text("++"), sub(cx, inner, 27, false)]),
        ExpressionKind::PreDecrement(inner) => concat(vec![text("--"), sub(cx, inner, 27, false)]),
        ExpressionKind::Match { value, arms } => match_expr(cx, value, arms),
        ExpressionKind::MatchType { scrutinee, arms } => {
            matching::match_type_expr(cx, scrutinee, arms)
        }
        ExpressionKind::Error => verbatim(cx, e),
    }
}

/// Emit an integer literal exactly as written — preserving the `0x` / `0b`
/// / `0o` base and any `_` digit separators — by reading it back from the
/// source span. The AST keeps only the decoded `i64`, so re-printing `n`
/// would rewrite `0xFFFFFFFF` to `4294967295`; a mask must stay a mask.
/// Falls back to the decimal value if the span doesn't cover a literal.
fn int_lit(cx: &LowerCtx, e: &Expression, n: i128) -> Doc {
    let (s, t) = (e.span.start() as usize, e.span.end() as usize);
    match cx.src.get(s..t) {
        Some(raw) if is_int_literal_text(raw) => text(raw.to_string()),
        _ => text(n.to_string()),
    }
}

/// Whether `s` is the surface form of an integer literal: a leading digit
/// followed only by digits, a base prefix letter (`x`/`b`/`o` and hex
/// digits), or `_` separators. Guards [`int_lit`] against a span that does
/// not line up on the literal token.
fn is_int_literal_text(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Lower a sub-expression, wrapping it in parentheses when its precedence
/// is below `threshold` (or at/below it when `inclusive`, the right-hand
/// rule for a left-associative operator).
fn sub(cx: &mut LowerCtx, e: &Expression, threshold: u8, inclusive: bool) -> Doc {
    let p = expr_prec(&e.kind);
    let below = if inclusive {
        p <= threshold
    } else {
        p < threshold
    };
    // When the author already parenthesised `e`, `lower_expr` re-emits those
    // parentheses, so the precedence-driven pair would be redundant — skip it.
    let needs = below && !e.parenthesized;
    let d = lower_expr(cx, e);
    if needs {
        concat(vec![text("("), d, text(")")])
    } else {
        d
    }
}

/// A `binary` expression: range operators bind their bounds with no
/// surrounding spaces, every other operator with one space on each side.
fn binary(cx: &mut LowerCtx, left: &Expression, op: &BinaryOp, right: &Expression) -> Doc {
    let prec = bin_prec(op);
    let l = sub(cx, left, prec, false);
    let r = sub(cx, right, prec, true);
    if matches!(op, BinaryOp::Range | BinaryOp::RangeInclusive) {
        concat(vec![l, text(bin_sym(op)), r])
    } else {
        concat(vec![l, text(format!(" {} ", bin_sym(op))), r])
    }
}

/// A method call `object<sep>method(args)`.
fn method_call(
    cx: &mut LowerCtx,
    object: &Expression,
    method: &str,
    args: &[Expression],
    sep: &str,
) -> Doc {
    let obj = sub(cx, object, 29, false);
    let list = lower_args(cx, args);
    concat(vec![obj, text(format!("{}{}", sep, method)), list])
}

/// A parenthesised, breakable argument list.
fn lower_args(cx: &mut LowerCtx, args: &[Expression]) -> Doc {
    let docs: Vec<Doc> = args.iter().map(|a| lower_expr(cx, a)).collect();
    punctuated(cx, docs, "(", ")")
}

/// A `Name { field: value, … }` struct literal.
fn struct_init(cx: &mut LowerCtx, name: &str, fields: &[FieldInit]) -> Doc {
    if fields.is_empty() {
        return text(format!("{} {{}}", name));
    }
    let docs: Vec<Doc> = fields
        .iter()
        .map(|f| {
            let v = lower_expr(cx, &f.value);
            concat(vec![text(format!("{}: ", f.name)), v])
        })
        .collect();
    let body = join(docs, concat(vec![text(","), Doc::Line]));
    let tail = if cx.cfg.trailing_comma {
        if_break(text(","), Doc::Nil)
    } else {
        Doc::Nil
    };
    group(concat(vec![
        text(format!("{} {{", name)),
        indent(concat(vec![Doc::Line, body, tail])),
        Doc::Line,
        text("}"),
    ]))
}

/// A lambda `(params) => body`, optionally `async`.
fn lambda(cx: &mut LowerCtx, params: &[LambdaParam], body: &LambdaBody, is_async: bool) -> Doc {
    let ps: Vec<Doc> = params
        .iter()
        .map(|p| match &p.param_type {
            Some(ty) => text(format!("{}: {}", p.name, type_str(ty))),
            None => text(p.name.clone()),
        })
        .collect();
    let head = concat(vec![
        text(if is_async { "async " } else { "" }),
        punctuated(cx, ps, "(", ")"),
        text(" => "),
    ]);
    let tail = match body {
        LambdaBody::Expression(e) => lower_expr(cx, e),
        LambdaBody::Block(b) => lower_block(cx, b),
    };
    concat(vec![head, tail])
}

/// A `match value { pat => body, … }` expression.
fn match_expr(cx: &mut LowerCtx, value: &Expression, arms: &[axle_ast::MatchArm]) -> Doc {
    let head = lower_expr(cx, value);
    let mut arm_docs: Vec<Doc> = Vec::new();
    for arm in arms {
        let pat = lower_pattern(cx, &arm.pattern);
        let guard = match &arm.guard {
            Some(g) => {
                let gd = lower_expr(cx, g);
                concat(vec![text(" if "), gd])
            }
            None => Doc::Nil,
        };
        let body = lower_expr(cx, &arm.body);
        arm_docs.push(concat(vec![pat, guard, text(" => "), body, text(",")]));
    }
    concat(vec![
        text("match "),
        head,
        text(" {"),
        indent(concat(vec![Doc::HardLine, join(arm_docs, Doc::HardLine)])),
        Doc::HardLine,
        text("}"),
    ])
}

/// Reconstruct an interpolated string `"…${expr}…"` from its parts.
fn interpolation(cx: &mut LowerCtx, parts: &[StringPart]) -> Doc {
    let mut out = vec![text("\"")];
    for part in parts {
        match part {
            StringPart::Literal(s) => out.push(text(escape_in_interp(s))),
            StringPart::Expression(e) => {
                let inner = lower_expr(cx, e);
                out.push(concat(vec![text("${"), inner, text("}")]));
            }
        }
    }
    out.push(text("\""));
    concat(out)
}

/// Reconstruct a `T[count]` / `T[count](value)` array constructor from the
/// source. Its AST loses the fidelity needed to rebuild it — a zero-init
/// form keeps the element type only as a synthesised default value, and
/// the constructor's span covers only the element-type token — so the
/// surface text is recovered directly: from the type token, balance the
/// `[ … ]` count and any following `( … )` fill.
fn array_repeat_doc(cx: &LowerCtx, e: &Expression) -> Doc {
    let bytes = cx.src.as_bytes();
    let len = bytes.len();
    let start = e.span.start() as usize;
    let open = match (start..len).find(|&i| bytes[i] == b'[') {
        Some(i) => i,
        None => return verbatim(cx, e),
    };
    let mut end = match balanced(bytes, open, b'[', b']') {
        Some(i) => i,
        None => return verbatim(cx, e),
    };
    let mut k = end;
    while k < len && (bytes[k] == b' ' || bytes[k] == b'\t') {
        k += 1;
    }
    if k < len && bytes[k] == b'(' {
        if let Some(close) = balanced(bytes, k, b'(', b')') {
            end = close;
        }
    }
    match cx.src.get(start..end) {
        Some(slice) => text(slice.trim().to_string()),
        None => verbatim(cx, e),
    }
}

/// Index just past the delimiter that closes the `open`/`close` pair
/// opened at byte `from` (which must hold `open`), balancing nesting.
fn balanced(bytes: &[u8], from: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] == open {
            depth += 1;
        } else if bytes[i] == close {
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        }
        i += 1;
    }
    None
}

/// Emit a node verbatim from the source — a last-resort fallback for a
/// shape the AST cannot reconstruct when even its span is unusable.
fn verbatim(cx: &LowerCtx, e: &Expression) -> Doc {
    let (start, end) = (e.span.start() as usize, e.span.end() as usize);
    match cx.src.get(start..end) {
        Some(slice) => text(slice.trim().to_string()),
        None => Doc::Nil,
    }
}
