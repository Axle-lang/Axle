//! Symbol navigation: goto, references, rename, highlight and the type and
//! call hierarchies, all resolved against one cursor identity.

pub mod call_hierarchy;
pub(crate) mod call_sites;
pub(crate) mod declaration_heads;
pub(crate) mod declaration_index;
pub mod goto;
pub mod highlight;
pub mod identifier_at;
pub(crate) mod name_window;
pub(crate) mod ref_target_name;
pub(crate) mod reference_collector;
pub mod references;
pub mod rename;
pub mod rename_plan;
pub mod type_hierarchy;
pub mod type_nav;
pub(crate) mod type_refs;
pub(crate) mod unit_view;
