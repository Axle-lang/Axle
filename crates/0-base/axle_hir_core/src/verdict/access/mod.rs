//! What an indexed access must check before it touches a buffer, and how its
//! index is widened.

mod access_bytes;
mod bounds_check;
mod bulk;
mod copy_bounds;
mod field_load;
mod index_signedness;
mod len_source;
mod precheck_window;

pub use access_bytes::AccessBytes;
pub use bounds_check::BoundsCheckPolicy;
pub use bulk::{ArrayBulkMode, BulkBounds};
pub use copy_bounds::CopyBounds;
pub use field_load::{FieldReceiverStorage, LoadAbiAttrs};
pub use index_signedness::IndexSignedness;
pub use len_source::HirLenSource;
pub use precheck_window::HirPrecheckWindow;
