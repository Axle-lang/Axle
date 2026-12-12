//! User-type definitions: the shapes a definition takes, what each is asked,
//! how it crosses a parameter boundary, which classes carry a destructor or own
//! children, and the trait bodies recorded for value receivers.

pub mod destructors;
pub mod dispatch_tables;
pub mod owned_children;
pub mod type_def;
pub mod type_def_accessors;
pub mod type_def_param_abi;
