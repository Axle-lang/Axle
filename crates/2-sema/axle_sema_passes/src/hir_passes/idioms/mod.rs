//! A multi-statement source shape recognised and fused into one operation: the
//! fill / copy / move loop, the hand-written `realloc`, the lookup followed by its
//! update.

pub mod array_idioms;
pub mod realloc_idiom;
pub mod upsert_idiom;
