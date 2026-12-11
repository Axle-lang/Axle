//! Message templates for the driver's diagnostics, flat-re-exported so call
//! sites stay on `error::msg::FOO`.

mod linker;

pub(crate) use linker::*;
