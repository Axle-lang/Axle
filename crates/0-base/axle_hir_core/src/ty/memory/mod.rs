//! What a type says about memory: the storage tier of its values, who may
//! release what it names, what it gives access to, which types never alias, and
//! what is known of a class-shaped element.

pub mod addressed;
pub mod alias;
pub mod element_class;
pub mod ownership;
pub mod parts;
pub mod reach;
pub mod tier;
