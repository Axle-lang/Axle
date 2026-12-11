//! The wording of what fails after lowering: the pass pipeline, object
//! emission, the link and the scratch files. The error type is the lowering
//! crate's `CodegenError`, which both halves return.

pub(crate) mod msg;
