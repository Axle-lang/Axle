//! The driver of a whole sema run — [`orchestrate::SemaPipeline`]: the
//! lowering of every crate, then the hand-over of the lowered program to the
//! pass pipeline.

mod orchestrate;

pub(crate) use orchestrate::SemaPipeline;
