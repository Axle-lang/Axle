//! What the ABI lets a call claim — parameter attributes, reference
//! attributes, the load attributes a declaration carries, and the shape `main`
//! must have to be an entry point, and the calling convention a definition and
//! its calls share.

pub(crate) mod call_convention;
pub(crate) mod load_abi_attrs;
pub(crate) mod main_signature;
pub(crate) mod param_abi_attrs;
pub(crate) mod param_ref_attrs;
mod param_ref_walk;
