//! What the ABI lets a call claim — parameter attributes, reference
//! attributes, the load attributes a declaration carries, and the shape `main`
//! must have to be an entry point, the calling convention a definition and
//! its calls share, what a return may claim about the pointer it hands back,
//! which bounded integers a function may state to the back end as a value range,
//! and the symbol a dependency crate's function links under.

pub(crate) mod call_convention;
pub(crate) mod crate_symbols;
pub(crate) mod load_abi_attrs;
pub(crate) mod main_signature;
pub(crate) mod param_abi_attrs;
pub(crate) mod param_ref_attrs;
mod param_ref_walk;
pub(crate) mod read_only_forwarding;
pub(crate) mod return_pointer_claim;
pub(crate) mod window_claims;
