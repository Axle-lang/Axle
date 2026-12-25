//! Expression lowering.
//!
//! [`lower_expr`] is the dispatcher every expression form routes through.
//!
//! Surrounding documents add parentheses only where the surface grammar
//! demands them, decided by the precedence table in [`atoms`] against the
//! parser's binding powers, so a reformatted expression re-parses to the
//! same tree (parentheses are not stored on the AST, which makes the
//! precedence reconstruction the load-bearing correctness contract here).

mod atoms;
mod calls;
mod from_source;
mod matching;
mod patterns;

use std::mem;

use axle_ast::expression::{
    BinaryOp, Expression, ExpressionKind, LambdaBody, LambdaParam, StringPart,
    MEMBER_BINDING_POWER, PREFIX_BINDING_POWER,
};
use axle_ast::DataInit;
use axle_lexer::{escape_body, Quote};

use crate::doc::Doc;
use crate::lower::decls::types::{element_str, generics, type_str};
use crate::lower::layout::verbatim::verbatim_expr;
use crate::lower::{authored_layout, lower_block, Layout, LowerCtx};
use atoms::{escape_char, escape_string, expr_prec};
use calls::{lower_args, method_call, struct_init};
use from_source::{array_repeat_doc, float_lit, int_lit};
use patterns::lower_pattern;

/// Lower an expression to a document, preserving the author's parentheses
/// when the source wrote them (`e.parenthesized`). Precedence-driven
/// parentheses are added on top by [`sub`] only when the author did not.
pub fn lower_expr(cx: &mut LowerCtx, e: &Expression) -> Doc {
    let doc = lower_expr_kind(cx, e);
    if e.parenthesized {
        Doc::concat(vec![Doc::text("("), doc, Doc::text(")")])
    } else {
        doc
    }
}

/// Lower the expression's `kind` to a document, without the author's
/// surrounding parentheses (those are re-applied by [`lower_expr`]).
fn lower_expr_kind(cx: &mut LowerCtx, e: &Expression) -> Doc {
    match &e.kind {
        ExpressionKind::IntLiteral(n) => int_lit(cx, e, *n),
        ExpressionKind::FloatLiteral(n) => float_lit(cx, e, *n),
        ExpressionKind::StringLiteral(s) => Doc::text(escape_string(s)),
        ExpressionKind::CharLiteral(c) => Doc::text(escape_char(*c)),
        ExpressionKind::BoolLiteral(b) => Doc::text(if *b { "true" } else { "false" }),
        ExpressionKind::NullLiteral => Doc::text("null"),
        ExpressionKind::StringInterpolation(parts) => interpolation(cx, parts),
        ExpressionKind::Identifier(name) => Doc::text(name.clone()),
        ExpressionKind::SelfExpr => Doc::text("self"),
        ExpressionKind::PrimitiveType(name) => Doc::text(name.spelling()),
        ExpressionKind::Binary { left, op, right } => binary(cx, left, op, right),
        ExpressionKind::Unary { op, operand } => prefix_operator(cx, op.symbol(), operand),
        ExpressionKind::FieldAccess { object, field } => {
            calls::field_access(cx, object, ".", field)
        }
        ExpressionKind::TupleAccess { object, index } => {
            // `a.0.1` lexes `0.1` as one float literal, so a tuple access
            // whose receiver is itself a tuple access must keep parens:
            // `(a.0).1`. The special case is why a tuple access stays
            // terminal in a member chain.
            let obj = if matches!(object.kind, ExpressionKind::TupleAccess { .. }) {
                Doc::concat(vec![Doc::text("("), lower_expr(cx, object), Doc::text(")")])
            } else {
                sub(cx, object, MEMBER_BINDING_POWER, false)
            };
            Doc::concat(vec![obj, Doc::text(format!(".{}", index))])
        }
        ExpressionKind::SafeFieldAccess { object, field } => {
            calls::field_access(cx, object, "?.", field)
        }
        ExpressionKind::IndexAccess { object, index } => calls::index_access(cx, object, index),

        // `Box<i32>::kindName` — the arguments qualify the **namespace**, not
        // the leaf, so they print between it and the `::`. Dropping them is
        // not formatting: `Box` is the template, `Box<i32>` the instantiation,
        // and only the latter has a body to call, so the short form is refused
        // by E0759.
        ExpressionKind::ScopedPath {
            namespace,
            name,
            generic_args,
        } => Doc::concat(vec![
            sub(cx, namespace, MEMBER_BINDING_POWER, false),
            Doc::text(format!("{}::{name}", generics(generic_args))),
        ]),

        // `name: value` — the label prints with the value it labels, so a
        // named argument round-trips through the formatter unchanged.
        ExpressionKind::NamedArg { name, value, .. } => Doc::concat(vec![
            Doc::text(format!("{name}: ")),
            sub(cx, value, MEMBER_BINDING_POWER, false),
        ]),

        // Explicit type arguments where inference *cannot* infer are the
        // only statement of the call's result type: `narrowChecked<i8>(n)`
        // has nowhere else to learn its target, so dropping them does not
        // reformat the call, it deletes that statement.
        ExpressionKind::FunctionCall {
            callee,
            args,
            generic_args,
        } => {
            let head = sub(cx, callee, MEMBER_BINDING_POWER, false);
            let list = lower_args(cx, args);
            Doc::concat(vec![head, Doc::text(generics(generic_args)), list])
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
        ExpressionKind::SizeOf(target_type) => {
            Doc::text(format!("sizeof<{}>()", type_str(target_type)))
        }
        ExpressionKind::OffsetOf { target_type, field } => {
            Doc::text(format!("offsetof({}, {})", type_str(target_type), field))
        }
        ExpressionKind::NewArray {
            element_type,
            count,
            data_init,
        } => Doc::concat(vec![
            Doc::text(format!(
                "new {}{}[",
                match data_init {
                    DataInit::Zeroed => "",
                    DataInit::Unzeroed => "unzeroed ",
                },
                element_str(element_type)
            )),
            lower_expr(cx, count),
            Doc::text("]"),
        ]),
        ExpressionKind::New {
            class_name,
            args,
            generic_args,
        } => {
            let head = Doc::text(format!("new {}{}", class_name, generics(generic_args)));
            Doc::concat(vec![head, lower_args(cx, args)])
        }
        ExpressionKind::ArenaAllocate {
            class_name, args, ..
        } => Doc::concat(vec![
            Doc::text(format!("new {}", class_name)),
            lower_args(cx, args),
        ]),
        ExpressionKind::RefcountIncrement { object }
        | ExpressionKind::RefcountDecrement { object } => lower_expr(cx, object),
        ExpressionKind::Spawn(inner) => keyword_operand(cx, "spawn", inner),
        ExpressionKind::Share(inner) => keyword_operand(cx, "share", inner),
        ExpressionKind::Unshare(inner) => keyword_operand(cx, "unshare", inner),
        ExpressionKind::Downgrade(inner) => keyword_operand(cx, "downgrade", inner),
        ExpressionKind::Upgrade(inner) => keyword_operand(cx, "upgrade", inner),
        ExpressionKind::Copy(inner) => keyword_operand(cx, "copy", inner),
        ExpressionKind::Own(inner) => keyword_operand(cx, "own", inner),
        ExpressionKind::Mutable(inner) => keyword_operand(cx, "mut", inner),
        ExpressionKind::Await(inner) => keyword_operand(cx, "await", inner),
        ExpressionKind::Block(block) => lower_block(cx, block),
        ExpressionKind::StructInit {
            name,
            fields,
            spread,
            ..
        } => struct_init(cx, e.span.start(), name, fields, spread.as_deref()),
        ExpressionKind::ArrayInit(items) => {
            let docs: Vec<Doc> = items.iter().map(|it| lower_expr(cx, it)).collect();
            if items.iter().all(Expression::is_number_literal) {
                return Doc::filled_list(docs, "[", "]", cx.cfg.trailing_comma);
            }
            let layout = items.first().map_or(Layout::ByWidth, |first| {
                if cx.in_interpolation {
                    return Layout::ByWidth;
                }
                let bracket_after = cx
                    .src
                    .get(e.span.start() as usize..)
                    .and_then(|tail| tail.find('['))
                    .map_or(e.span.start(), |i| e.span.start() + i as u32 + 1);
                authored_layout(cx.src, bracket_after, first.span.start())
            });
            Doc::bracketed_list(docs, "[", "]", cx.cfg.trailing_comma, layout)
        }
        ExpressionKind::Spread(inner) => Doc::concat(vec![
            Doc::text("..."),
            sub(cx, inner, PREFIX_BINDING_POWER, false),
        ]),
        ExpressionKind::ArrayRepeat { .. } => array_repeat_doc(cx, e),
        ExpressionKind::TupleInit(items) => {
            let docs: Vec<Doc> = items.iter().map(|it| lower_expr(cx, it)).collect();
            Doc::tuple(docs)
        }
        ExpressionKind::AddressOf(inner) => prefix_operator(cx, "&", inner),
        ExpressionKind::Dereference(inner) => prefix_operator(cx, "*", inner),
        ExpressionKind::Cast { expr, target_type } => Doc::concat(vec![
            sub(cx, expr, 25, false),
            Doc::text(format!(" as {}", type_str(target_type))),
        ]),
        ExpressionKind::TypeCheck { expr, check_type } => Doc::concat(vec![
            sub(cx, expr, 17, false),
            Doc::text(format!(" is {}", type_str(check_type))),
        ]),
        ExpressionKind::Ternary {
            condition,
            then_expr,
            else_expr,
        } => {
            let c = sub(cx, condition, 4, false);
            let t = sub(cx, then_expr, 3, false);
            let f = sub(cx, else_expr, 3, false);
            Doc::concat(vec![c, Doc::text(" ? "), t, Doc::text(" : "), f])
        }
        ExpressionKind::CatchExpr {
            body,
            binding,
            handler,
        } => {
            let bind = binding.clone().unwrap_or_else(|| "_".to_string());
            let body = lower_expr(cx, body);
            let h = lower_block(cx, handler);
            Doc::concat(vec![body, Doc::text(format!(" catch {} ", bind)), h])
        }
        ExpressionKind::Lambda { params, body } => lambda(cx, params, body),
        ExpressionKind::Assignment { target, value } => {
            let t = lower_expr(cx, target);
            let v = sub(cx, value, 2, false);
            Doc::concat(vec![t, Doc::text(" = "), v])
        }
        ExpressionKind::CompoundAssignment { target, op, value } => {
            let t = lower_expr(cx, target);
            let v = sub(cx, value, 2, false);
            Doc::concat(vec![t, Doc::text(format!(" {}= ", op.symbol())), v])
        }
        ExpressionKind::PostIncrement(inner) => {
            Doc::concat(vec![sub(cx, inner, 28, false), Doc::text("++")])
        }
        ExpressionKind::PostDecrement(inner) => {
            Doc::concat(vec![sub(cx, inner, 28, false), Doc::text("--")])
        }
        ExpressionKind::PreIncrement(inner) => prefix_operator(cx, "++", inner),
        ExpressionKind::PreDecrement(inner) => prefix_operator(cx, "--", inner),
        ExpressionKind::Match { value, arms } => match_expr(cx, value, arms),
        ExpressionKind::MatchType { scrutinee, arms } => {
            matching::match_type_expr(cx, scrutinee, arms)
        }
        ExpressionKind::Error => verbatim_expr(cx, e),
    }
}

/// Operator characters that lex into a longer token when two of them touch:
/// `-` `-` is `--`, `&` `&` is `&&`, `+` `+` is `++`.
const FUSING_OPERATOR_CHARS: [char; 3] = ['-', '&', '+'];

/// A prefix operator and its operand bound at the prefix precedence. A space
/// separates them when the operand opens with the character the operator ends
/// on and the two would lex as one token (`- -x`, `& &x`, `- --x`).
fn prefix_operator(cx: &mut LowerCtx, operator: &'static str, operand: &Expression) -> Doc {
    let operand_doc = sub(cx, operand, PREFIX_BINDING_POWER, false);
    let fuses = match (operator.chars().last(), operand_doc.first_char()) {
        (Some(last), Some(first)) => last == first && FUSING_OPERATOR_CHARS.contains(&first),
        _ => false,
    };
    match fuses {
        true => Doc::concat(vec![Doc::text(operator), Doc::text(" "), operand_doc]),
        false => Doc::concat(vec![Doc::text(operator), operand_doc]),
    }
}

/// A word that prefixes its operand (`spawn x`, `await x`): the word, one
/// space, then the operand bound at the prefix precedence.
fn keyword_operand(cx: &mut LowerCtx, keyword: &str, operand: &Expression) -> Doc {
    Doc::concat(vec![
        Doc::text(format!("{keyword} ")),
        sub(cx, operand, PREFIX_BINDING_POWER, false),
    ])
}

/// Lower a sub-expression, wrapping it in parentheses when its precedence
/// is below `threshold` (or at/below it when `inclusive`, the right-hand
/// rule for a left-associative operator).
pub(super) fn sub(cx: &mut LowerCtx, e: &Expression, threshold: u8, inclusive: bool) -> Doc {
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
        Doc::concat(vec![Doc::text("("), d, Doc::text(")")])
    } else {
        d
    }
}

/// A `binary` expression: range operators bind their bounds with no
/// surrounding spaces and never break, every other operator keeps one space
/// on each side and moves to the head of the next line when the expression
/// overflows.
///
/// The break is what lets an operator chain wrap at all: without it an author's
/// wrap around `||` or a `+` of strings would be joined back into a line the
/// formatter could not split again.
fn binary(cx: &mut LowerCtx, left: &Expression, op: &BinaryOp, right: &Expression) -> Doc {
    let prec = op.binding_power();
    let l = sub(cx, left, prec, false);
    let r = sub(cx, right, prec, true);
    if matches!(op, BinaryOp::Range | BinaryOp::RangeInclusive) {
        Doc::concat(vec![l, Doc::text(op.symbol()), r])
    } else {
        Doc::concat(vec![
            l,
            Doc::concat(vec![Doc::Line, Doc::text(format!("{} ", op.symbol())), r]).indent(),
        ])
        .group()
    }
}

/// A lambda `(params) => body`.
fn lambda(cx: &mut LowerCtx, params: &[LambdaParam], body: &LambdaBody) -> Doc {
    let ps: Vec<Doc> = params
        .iter()
        .map(|p| match &p.param_type {
            Some(ty) => Doc::text(format!("{}: {}", p.name, type_str(ty))),
            None => Doc::text(p.name.clone()),
        })
        .collect();
    let head = Doc::concat(vec![Doc::punctuated(ps, "(", ")"), Doc::text(" => ")]);
    let tail = match body {
        LambdaBody::Expression(e) => lower_expr(cx, e),
        LambdaBody::Block(b) => lower_block(cx, b),
    };
    Doc::concat(vec![head, tail])
}

/// A `match value { pat => body, … }` expression.
fn match_expr(
    cx: &mut LowerCtx,
    value: &Expression,
    arms: &[axle_ast::statement::MatchArm],
) -> Doc {
    let head = lower_expr(cx, value);
    let mut arm_docs: Vec<Doc> = Vec::new();
    for arm in arms {
        let pat = lower_pattern(cx, &arm.pattern);
        let guard = match &arm.guard {
            Some(g) => {
                let gd = lower_expr(cx, g);
                Doc::concat(vec![Doc::text(" if "), gd])
            }
            None => Doc::Nil,
        };
        let body = lower_expr(cx, &arm.body);
        arm_docs.push(Doc::concat(vec![
            pat,
            guard,
            Doc::text(" => "),
            body,
            Doc::text(","),
        ]));
    }
    Doc::concat(vec![
        Doc::text("match "),
        head,
        Doc::text(" {"),
        Doc::concat(vec![Doc::HardLine, Doc::join(arm_docs, Doc::HardLine)]).indent(),
        Doc::HardLine,
        Doc::text("}"),
    ])
}

/// An interpolated string, its text and the code of its `${…}` holes.
///
/// A hole is lowered like any other expression and then laid out as one line
/// ([`Doc::one_line`]): it sits inside a token, where a break would be an edit
/// to the program and not a layout choice.
///
/// Between double quotes, a string written in a hole would close the one around
/// it, so such an interpolation takes backticks.
fn interpolation(cx: &mut LowerCtx, parts: &[StringPart]) -> Doc {
    let parts: Vec<LoweredPart> = parts
        .iter()
        .map(|part| match part {
            StringPart::Literal(text) => LoweredPart::Text(text),
            StringPart::Expression(code) => LoweredPart::Hole(hole_code(cx, code)),
        })
        .collect();
    let holds_a_string = |part: &LoweredPart| match part {
        LoweredPart::Text(_) => false,
        LoweredPart::Hole(code) => code.contains('"'),
    };
    let quote = match parts.iter().any(holds_a_string) {
        true => Quote::Backtick,
        false => Quote::Double,
    };
    let body: String = parts.iter().map(|part| part.written(quote)).collect();
    let mark = quote.character();
    Doc::text(format!("{mark}{body}{mark}"))
}

fn hole_code(cx: &mut LowerCtx, code: &Expression) -> String {
    let around = mem::replace(&mut cx.in_interpolation, true);
    let code = lower_expr(cx, code).one_line();
    cx.in_interpolation = around;
    code
}

/// A part of an interpolated string, before its quotes are chosen.
enum LoweredPart<'a> {
    Text(&'a str),
    Hole(String),
}

impl LoweredPart<'_> {
    /// This part as written in a string between `quote`s.
    fn written(&self, quote: Quote) -> String {
        match self {
            Self::Text(text) => escape_body(text, quote),
            Self::Hole(code) => {
                let mark = quote.character();
                format!("${{{}}}", code.replace(mark, &format!("\\{mark}")))
            }
        }
    }
}
