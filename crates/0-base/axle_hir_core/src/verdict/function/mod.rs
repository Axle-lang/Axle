//! What is settled about a function as a whole: whether a build can run it,
//! the contracts an annotation or a pass states for every call of it, and the
//! part a local it declares plays.

mod hints;
mod kind;
mod local_role;
mod reach;

pub use hints::{
    CallConvention, FailureRecord, FpMode, FunctionAddress, Heat, InlineHint, InlineRequest, Wait,
};
pub use kind::HirFunctionKind;
pub use local_role::LocalRole;
pub use reach::Reach;
