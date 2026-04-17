//! Control-flow terminator predicates — does every path through a
//! block end in return, throw, or tail expression?

use axle_ast::{Block, Statement, StatementKind};

/// Check if EVERY control-flow path through `block` ends in a value
/// (explicit return / throw, an implicit-return tail expression, a
/// nested block that itself terminates, or a fully-covered if/else).
///
/// This is the sema-side dual of codegen's `ensure_function_terminator`:
/// once this returns `false`, we emit E0001 "missing return" from sema
/// instead of letting codegen silently plug in a default value (BUG-C5).
///
/// Axle allows implicit returns: `fn f() : T { x }` returns `x` if `x`
/// is an expression of type compatible with `T`. We therefore count a
/// trailing `Expression` statement as terminating — the type-compat
/// check is enforced elsewhere by `check_return` / return-type
/// inference.
pub(super) fn block_has_return(block: &Block) -> bool {
    let stmts = &block.statements;
    if stmts.is_empty() {
        return false;
    }
    // Any explicit return or throw anywhere guarantees at least one path exits.
    if stmts
        .iter()
        .any(|s| matches!(s.kind, StatementKind::Return(_) | StatementKind::Throw(_)))
    {
        return true;
    }
    // Otherwise, only the LAST statement can be the terminator-producer.
    let last = stmts.last().expect("non-empty");
    match &last.kind {
        StatementKind::Return(_) | StatementKind::Throw(_) => true,
        // Tail expression = implicit return (Axle semantics).
        StatementKind::Expression(_) => true,
        StatementKind::Block(inner) => block_has_return(inner),
        StatementKind::If {
            then_block,
            else_block,
            else_if,
            ..
        } => {
            let then_ok = block_has_return(then_block);
            let else_ok = if let Some(b) = else_block {
                block_has_return(b)
            } else if let Some(ei) = else_if {
                if_chain_terminates(ei)
            } else {
                false
            };
            then_ok && else_ok
        }
        _ => false,
    }
}

/// Recursive helper: does this `else if` chain terminate on every branch?
pub(super) fn if_chain_terminates(stmt: &Statement) -> bool {
    if let StatementKind::If {
        then_block,
        else_block,
        else_if,
        ..
    } = &stmt.kind
    {
        let then_ok = block_has_return(then_block);
        let else_ok = if let Some(b) = else_block {
            block_has_return(b)
        } else if let Some(ei) = else_if {
            if_chain_terminates(ei)
        } else {
            false
        };
        then_ok && else_ok
    } else {
        false
    }
}
