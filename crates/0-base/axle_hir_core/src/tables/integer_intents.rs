//! The integer intent methods — what each spelling means when the exact result
//! of an operation does not fit the receiver's width.
//!
//! Pure data, read by sema's numeric-method dispatch: a row names the operation
//! and the [`ArithOverflow`] meaning the lowered node carries. The methods are
//! not rows of `primitive_methods::NUMERIC_METHODS`: they never call a stdlib
//! function, so there is no symbol for that table's resolution test to find.
//!
//! ```text
//!   wrappingAdd  wrappingSub  wrappingMul  wrappingNeg    modulo 2^bits
//!   saturatingAdd saturatingSub saturatingMul             clamp to the type's bounds
//!   checkedAdd   checkedSub   checkedMul                  `T | null`, null on overflow
//! ```

use crate::ops::ArithOp;
use crate::verdict::ArithOverflow;

/// The operation an intent method performs on the receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntentOperation {
    /// `receiver <op> operand`, one operand beside the receiver.
    Binary(ArithOp),
    /// `-receiver`, no operand.
    Negate,
}

impl IntentOperation {
    /// How many arguments the method takes beside its receiver.
    pub fn argument_count(self) -> usize {
        match self {
            IntentOperation::Binary(_) => 1,
            IntentOperation::Negate => 0,
        }
    }
}

/// One integer intent method: the operation and the meaning of its overflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntegerIntent {
    /// What the method computes.
    pub operation: IntentOperation,
    /// What a result outside the receiver's width means.
    pub overflow: ArithOverflow,
}

/// Every intent method, by spelling.
const INTENTS: &[(&str, IntegerIntent)] = &[
    (
        "wrappingAdd",
        IntegerIntent {
            operation: IntentOperation::Binary(ArithOp::Add),
            overflow: ArithOverflow::Wrapping,
        },
    ),
    (
        "wrappingSub",
        IntegerIntent {
            operation: IntentOperation::Binary(ArithOp::Sub),
            overflow: ArithOverflow::Wrapping,
        },
    ),
    (
        "wrappingMul",
        IntegerIntent {
            operation: IntentOperation::Binary(ArithOp::Mul),
            overflow: ArithOverflow::Wrapping,
        },
    ),
    (
        "wrappingNeg",
        IntegerIntent {
            operation: IntentOperation::Negate,
            overflow: ArithOverflow::Wrapping,
        },
    ),
    (
        "saturatingAdd",
        IntegerIntent {
            operation: IntentOperation::Binary(ArithOp::Add),
            overflow: ArithOverflow::Saturating,
        },
    ),
    (
        "saturatingSub",
        IntegerIntent {
            operation: IntentOperation::Binary(ArithOp::Sub),
            overflow: ArithOverflow::Saturating,
        },
    ),
    (
        "saturatingMul",
        IntegerIntent {
            operation: IntentOperation::Binary(ArithOp::Mul),
            overflow: ArithOverflow::Saturating,
        },
    ),
    (
        "checkedAdd",
        IntegerIntent {
            operation: IntentOperation::Binary(ArithOp::Add),
            overflow: ArithOverflow::Reported,
        },
    ),
    (
        "checkedSub",
        IntegerIntent {
            operation: IntentOperation::Binary(ArithOp::Sub),
            overflow: ArithOverflow::Reported,
        },
    ),
    (
        "checkedMul",
        IntegerIntent {
            operation: IntentOperation::Binary(ArithOp::Mul),
            overflow: ArithOverflow::Reported,
        },
    ),
];

/// The intent method spelled `method`, or `None` when it is not one.
pub fn integer_intent(method: &str) -> Option<IntegerIntent> {
    INTENTS
        .iter()
        .find(|(name, _)| *name == method)
        .map(|(_, intent)| *intent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_integer_intent_wrapping_add_is_a_wrapping_sum() {
        let intent = integer_intent("wrappingAdd").expect("a listed method");
        assert_eq!(intent.operation, IntentOperation::Binary(ArithOp::Add));
        assert_eq!(intent.overflow, ArithOverflow::Wrapping);
    }

    #[test]
    fn test_integer_intent_negate_takes_no_argument() {
        let intent = integer_intent("wrappingNeg").expect("a listed method");
        assert_eq!(intent.operation.argument_count(), 0);
    }

    #[test]
    fn test_integer_intent_unknown_method_is_none() {
        assert_eq!(integer_intent("wrappingDiv"), None);
        assert_eq!(integer_intent("abs"), None);
    }

    #[test]
    fn test_integer_intent_names_are_unique() {
        for (i, (name, _)) in INTENTS.iter().enumerate() {
            let duplicate = INTENTS[i + 1..].iter().any(|(other, _)| other == name);
            assert!(!duplicate, "{name} is listed twice");
        }
    }
}
