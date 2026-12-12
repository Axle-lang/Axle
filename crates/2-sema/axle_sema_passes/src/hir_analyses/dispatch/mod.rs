//! Which body a call reaches, and whether it is worth inlining — class and
//! trait dispatch, generic-template identity, and the inline verdict.
//!
//! Every module here answers a question about *which code a call site names*:
//! the subclass closure a vtable must cover, the rows a trait dispatch needs,
//! whether a body is still a generic template, whether a call site can be
//! expanded or an intrinsic lowered in place.

pub(crate) mod atomic_lowering;
pub(crate) mod inline_decision;
pub(crate) mod intrinsic_lowering;
pub(crate) mod site_constructor;
pub(crate) mod subclass_closure;
pub(crate) mod template_body;
pub(crate) mod trait_box_synth;
pub(crate) mod trait_dispatch_rows;
pub(crate) mod trait_impl_closure;
