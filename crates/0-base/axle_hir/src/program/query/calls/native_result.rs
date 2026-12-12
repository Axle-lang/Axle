//! What the stdlib declares a bodiless function's result is.
//!
//! A stdlib function reaches a compilation as a bodiless stub, and a bodiless
//! result reads as a value the call obtained. The stdlib build saw the body
//! and says when that reading is wrong: the result is one of its arguments
//! whole (a fluent `return self`), or a field of its receiver. Every reader
//! asks [`HirProgram::declared_native_result`], so none composes the two
//! tables its own way and drifts from the others.
//!
//! Entry: the tables `stdlib_class` filled from each export. Exit: one
//! verdict per function.

use axle_hir_core::ids::FunctionId;

use crate::program::HirProgram;

/// What a bodiless function's result is, as the stdlib build declared it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeclaredNativeResult {
    /// A value the call obtained: the reading every undeclared result gets.
    Minted,
    /// The argument at this position, whole (a method's receiver is `0`).
    Argument(usize),
    /// A field of its receiver, which the receiver still holds.
    ReceiverField,
}

/// What the build that saw a stdlib function's body recorded about its result,
/// as the stub builders hand it to [`HirProgram::declare_stdlib_result`].
///
/// The two claims are independent — a body can hand back its receiver whole
/// and be recorded as reading a field of it — so they travel as two fields and
/// [`HirProgram::declared_native_result`] is where one answer is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeResultClaims {
    /// The result is a field of the receiver.
    pub returns_receiver_field: bool,
    /// The result is the argument at this position, whole.
    pub returned_argument: Option<usize>,
}

impl HirProgram {
    /// What `function`'s result is, as the stdlib build declared it. A
    /// returned argument outranks a borrowed field: the build records the
    /// first only when the body hands the argument back whole.
    pub fn declared_native_result(&self, function: FunctionId) -> DeclaredNativeResult {
        if let Some(&position) = self.stdlib_returned_arguments.get(&function) {
            return DeclaredNativeResult::Argument(position);
        }
        match self.stdlib_opaque_returns.contains(&function) {
            true => DeclaredNativeResult::ReceiverField,
            false => DeclaredNativeResult::Minted,
        }
    }

    /// Every function whose result the stdlib declared is not one the call
    /// obtained: the functions [`Self::declared_native_result`] does not answer
    /// [`DeclaredNativeResult::Minted`] for.
    pub fn unminted_stdlib_results(&self) -> impl Iterator<Item = FunctionId> + '_ {
        self.stdlib_returned_arguments
            .keys()
            .chain(&self.stdlib_opaque_returns)
            .copied()
    }

    /// Record what the stdlib build declared of `function`'s result: the one
    /// door the stub builders write the two tables through.
    pub fn declare_stdlib_result(&mut self, function: FunctionId, declared: NativeResultClaims) {
        if declared.returns_receiver_field {
            self.stdlib_opaque_returns.insert(function);
        }
        if let Some(position) = declared.returned_argument {
            self.stdlib_returned_arguments.insert(function, position);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLUENT: FunctionId = FunctionId::new(1);
    const GETTER: FunctionId = FunctionId::new(2);
    const MAKER: FunctionId = FunctionId::new(3);
    const BOTH: FunctionId = FunctionId::new(4);
    const RECEIVER: usize = 0;

    #[test]
    fn test_declared_native_result_reads_each_table_once() {
        let mut program = HirProgram::default();
        program.stdlib_returned_arguments.insert(FLUENT, RECEIVER);
        program.stdlib_opaque_returns.insert(GETTER);
        program.stdlib_returned_arguments.insert(BOTH, RECEIVER);
        program.stdlib_opaque_returns.insert(BOTH);
        assert_eq!(
            program.declared_native_result(FLUENT),
            DeclaredNativeResult::Argument(RECEIVER)
        );
        assert_eq!(
            program.declared_native_result(GETTER),
            DeclaredNativeResult::ReceiverField
        );
        assert_eq!(
            program.declared_native_result(MAKER),
            DeclaredNativeResult::Minted
        );
        assert_eq!(
            program.declared_native_result(BOTH),
            DeclaredNativeResult::Argument(RECEIVER),
            "a returned argument outranks a borrowed field"
        );
    }

    #[test]
    fn test_declare_stdlib_result_writes_each_claim_to_its_table() {
        let mut program = HirProgram::default();
        program.declare_stdlib_result(
            BOTH,
            NativeResultClaims {
                returns_receiver_field: true,
                returned_argument: Some(RECEIVER),
            },
        );
        program.declare_stdlib_result(
            MAKER,
            NativeResultClaims {
                returns_receiver_field: false,
                returned_argument: None,
            },
        );
        assert!(program.stdlib_opaque_returns.contains(&BOTH));
        assert_eq!(
            program.stdlib_returned_arguments.get(&BOTH),
            Some(&RECEIVER)
        );
        assert_eq!(
            program.declared_native_result(MAKER),
            DeclaredNativeResult::Minted
        );
    }
}
