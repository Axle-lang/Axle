//! The calls the compiler turns into a plain node: `getUnchecked(buf, i)` is an
//! element read, `a.wrappingAdd(b)` an addition.
//!
//! The node no longer says it was a call, so it is recognised by the word under
//! the cursor, checked against the node that word makes.

use axle_hir_core::naming;
use axle_hir_core::tables::integer_intents::{integer_intent, IntegerIntent, IntentOperation};
use axle_hir_core::verdict::ArithOverflow;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;

use crate::hover::render;

use super::Operation;

/// Describe the call written `name` that became `expr`.
pub(super) fn describe(hir: &HirProgram, expr: &HirExpr, name: &str) -> Option<Operation> {
    let ty = render::render_type(hir, &expr.ty);
    let (signature, description) = match (name, &expr.kind) {
        (naming::GET_UNCHECKED, HirExprKind::Index(_)) => (
            format!("fn getUnchecked(arr: {ty}[], i: i64) : {ty}"),
            "The element at `i`. Nothing checks the index: the caller guarantees it lies inside \
             the array. Allowed only in `unsafe`.",
        ),
        (naming::SET_UNCHECKED, HirExprKind::Assign(assign)) => {
            let element = render::render_type(hir, &assign.value.ty);
            (
                format!("fn setUnchecked(mut arr: {element}[], i: i64, value: {element}) : void"),
                "Writes `value` at `i`. Nothing checks the index: the caller guarantees it lies \
                 inside the array. Allowed only in `unsafe`.",
            )
        }
        (naming::NARROW_CHECKED, _) => (
            format!("fn narrowChecked<{ty}>(x) : {ty}"),
            "`x` as the narrower type, when it fits; the program stops when it does not. `as` \
             keeps the low bits instead.",
        ),
        (naming::FUTURE_ALL_METHOD, HirExprKind::JoinCreate(_)) => (
            format!("static fn Future::all(futures) : {ty}"),
            "One future for a whole list of them. Awaiting it gives every result, in the order \
             of the list.",
        ),
        (naming::IS_ALIVE_METHOD, HirExprKind::HandleIsAlive(_)) => (
            "fn Future.isAlive() : bool".to_string(),
            "Whether the task still runs. It neither waits nor consumes the future.",
        ),
        (naming::TIMEOUT_METHOD, HirExprKind::AwaitTimeout(_)) => (
            format!("fn Future.timeout(ms: i64) : {ty}"),
            "Bounds the `await` it is written in: it raises `TimeoutException` when the result \
             is not there after `ms` milliseconds.",
        ),
        _ => return integer_intent(name).map(|intent| intent_method(name, intent, &ty)),
    };
    Some(Operation {
        signature,
        description: description.to_string(),
    })
}

/// An arithmetic method, which says what a result too large for the type becomes.
fn intent_method(name: &str, intent: IntegerIntent, result: &str) -> Operation {
    let receiver = result.trim_end_matches(" | null");
    let parameters = match intent.operation {
        IntentOperation::Binary(_) => format!("other: {receiver}"),
        IntentOperation::Negate => String::new(),
    };
    let overflow = match intent.overflow {
        ArithOverflow::Wrapping => "wraps around",
        ArithOverflow::Saturating => "becomes the closest bound of the type",
        ArithOverflow::Reported => "is reported as `null`",
        ArithOverflow::Exact => "behaves as with the plain operator",
    };
    Operation {
        signature: format!("fn {receiver}.{name}({parameters}) : {result}"),
        description: format!("A result that does not fit `{receiver}` {overflow}."),
    }
}
