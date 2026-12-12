//! What a class definition is, how its instances are laid out and how one
//! is constructed.

mod ctor;
mod definition;
mod upsert;

pub use ctor::CtorDisposition;
pub use definition::{ClassOrigin, DtorOrigin, Finalization, RttiLayout};
pub use upsert::{MapUpsertOps, UpsertRole};
