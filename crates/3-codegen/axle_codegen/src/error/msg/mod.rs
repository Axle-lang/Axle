//! Message templates for the driver's diagnostics, flat-re-exported so call
//! sites stay on `error::msg::FOO`.

mod linker;
mod target;

pub(crate) use linker::*;
pub(crate) use target::*;
