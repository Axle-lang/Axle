//! What a signature may state about the values that cross it.

mod nullability;
mod param_passing;
mod param_rc_convention;
mod param_slot;
mod readonly_arg_source;
mod receiver;
mod return_claim;

pub use nullability::PointerNullability;
pub use param_passing::ParamPassing;
pub use param_rc_convention::ParamRcConvention;
pub use param_slot::{ParamAbiAttrs, SlotClass};
pub use readonly_arg_source::ReadOnlyArgSource;
pub use receiver::SelfAbiKind;
pub use return_claim::ReturnPointerClaim;
