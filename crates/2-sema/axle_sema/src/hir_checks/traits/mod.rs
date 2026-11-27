//! Trait conformance and dispatch checks.
//!
//! [`trait_conformance`] proves a class honours a trait's methods and its
//! `!` throws set, reading each signature through `trait_binding`;
//! [`trait_field_gate`] (**E0709**), [`trait_handle_dispatch`]
//! (**E0610**) and [`value_trait_use`] (**E0605**) reject the receiver
//! shapes a trait-typed call cannot dispatch to, and [`edge_arity`] holds a
//! class's `: Trait<Args>` clause to the trait's declared parameter count
//! (**E0001**). [`trait_qualified_members`] holds a method that names the
//! trait it serves to a trait the type implements (**E0801**) and asks for one
//! such method per trait when two traits share a name (**E0802**);
//! [`trait_redeclared_methods`] holds a trait's redeclaration of an inherited
//! method to the inherited signature (**E0803**).

pub(crate) mod edge_arity;
mod trait_binding;
pub mod trait_conformance;
pub mod trait_field_gate;
pub(crate) mod trait_handle_dispatch;
pub(crate) mod trait_qualified_members;
pub(crate) mod trait_redeclared_methods;
pub mod value_trait_use;
