//! Integer intent-method diagnostics — `a.wrappingAdd(b)`, `a.saturatingMul(b)`,
//! `a.checkedSub(b)` called with an operand that is not the receiver's own type,
//! or with the wrong number of arguments.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        integer_intent_operand_mismatch(method: &str, receiver: &str, operand: &str) = E0810,
        "`{method}` needs an operand of the receiver's own type `{receiver}`, but got `{operand}`",
        label = "a `{operand}`, not a `{receiver}`",
        hint = "Convert the operand with `as {receiver}` first. The method never widens \
                an operand, so both sides must have the same integer width."
    );

    def_error!(
        integer_intent_arity(method: &str, expected: usize, found: usize) = E0811,
        "`{method}` takes {expected} argument(s), but got {found}",
        label = "{found} argument(s) given",
        hint = "Pass {expected} argument(s). `wrappingAdd`, `saturatingMul`, `checkedSub` \
                and similar methods take one other operand, and `wrappingNeg` takes none."
    );
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::error::ErrorCode;

    #[test]
    fn test_integer_intent_diagnostics_carry_their_codes() {
        let span = Span::new(0, 1);
        let mismatch =
            SemanticError::integer_intent_operand_mismatch("wrappingAdd", "u8", "i32", span);
        assert_eq!(mismatch.code, ErrorCode::E0810);
        let arity = SemanticError::integer_intent_arity("wrappingNeg", 0, 1, span);
        assert_eq!(arity.code, ErrorCode::E0811);
    }

    #[test]
    fn test_integer_intent_mismatch_names_both_types() {
        let e = SemanticError::integer_intent_operand_mismatch(
            "checkedAdd",
            "i32",
            "i64",
            Span::new(0, 1),
        );
        assert!(e.message.contains("i32") && e.message.contains("i64"));
    }
}
