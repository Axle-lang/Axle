//! A source shape recognised and fused into one operation: the fill / copy / move
//! loop, the hand-written `realloc`, the lookup followed by its update, the
//! literal vector list that reads one buffer or reads through raw addresses.

pub mod array_idioms;
pub mod gather_addresses;
pub mod gather_literal;
pub mod realloc_idiom;
pub mod upsert_idiom;
