//! The linker lent to `axle_link`: LLD, linked into this compiler and reached
//! through the kernel.
//!
//! `axle_link` builds the link line and names no back end, so the one linker
//! that runs in-process is handed to it from here.

use std::ffi::OsString;

use axle_codegen_llvm_kernel::machine::{self, LldError, LldFlavor};
use axle_link::{CoffLinker, LldRefusal};

/// LLD's COFF driver, run in this process.
pub(crate) struct InProcessLld;

impl CoffLinker for InProcessLld {
    fn link(&self, argv: &[OsString]) -> Result<(), LldRefusal> {
        machine::lld_link(LldFlavor::Coff, argv).map_err(|refusal| match refusal {
            LldError::LinkFailed(report) => LldRefusal::LinkFailed(report),
            LldError::Unusable(report) => LldRefusal::Unusable(report),
        })
    }
}
