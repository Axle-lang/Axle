//! What a signature may state about the values that cross it.

mod nullability;
mod receiver;
mod return_claim;

pub use nullability::PointerNullability;
pub use receiver::SelfAbiKind;
pub use return_claim::ReturnPointerClaim;
