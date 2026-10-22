//! Which stream a `print` family call writes to, and whether a newline follows.
//!
//! The per-type format choice is made once in [`super::coerce`]; this module
//! only decides which runtime entry point runs it.

use axle_common::abi::printf_spec::{
    PrintfSpec, EPRINTF_B_SPEC, EPRINTF_CHAR_SPEC, EPRINTF_D_SPEC, EPRINTF_F_SPEC, EPRINTF_LD_SPEC,
    EPRINTF_LU_SPEC, EPRINTF_S_SPEC, PRINTF_B_SPEC, PRINTF_CHAR_SPEC, PRINTF_D_SPEC, PRINTF_F_SPEC,
    PRINTF_LD_SPEC, PRINTF_LU_SPEC, PRINTF_S_SPEC,
};

use crate::error::{internal_err, msg, CodegenError};

/// `PRINT` / `PRINTLN` write stdout, `EPRINT` / `EPRINTLN` write stderr (the
/// four dispatcher rows in `hir_codegen::builtins` each fix one).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::hir_codegen::builtins) enum PrintStream {
    Stdout,
    Stderr,
}

/// What follows the last argument — the only difference between the `print`
/// and `println` halves of each stream's pair.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in crate::hir_codegen::builtins) enum LineEnding {
    /// `print` / `eprint` — nothing follows.
    None,
    /// `println` / `eprintln` — a `\n` follows, folded into the last
    /// argument's format string when there is one.
    Newline,
}

impl PrintStream {
    /// `spec` for this stream: the stdout spec itself, or its `axle_eprintf_*`
    /// twin with the same format string.
    ///
    /// Paired on the **whole spec**, not its symbol: `%c` and `%d` share the
    /// `axle_printf_d` wrapper, so a symbol-keyed lookup would render every
    /// stderr `char` as its numeric code.
    ///
    /// # Errors
    /// [`internal_err`] when a stdout spec has no twin — a `printf_spec` row
    /// added on one side only. Refusing beats printing to the wrong stream or
    /// under the wrong directive, both silent.
    pub(super) fn spec_for(
        self,
        spec: &'static PrintfSpec,
    ) -> Result<&'static PrintfSpec, CodegenError> {
        if self == Self::Stdout {
            return Ok(spec);
        }
        match *spec {
            PRINTF_S_SPEC => Ok(&EPRINTF_S_SPEC),
            PRINTF_LD_SPEC => Ok(&EPRINTF_LD_SPEC),
            PRINTF_LU_SPEC => Ok(&EPRINTF_LU_SPEC),
            PRINTF_F_SPEC => Ok(&EPRINTF_F_SPEC),
            PRINTF_CHAR_SPEC => Ok(&EPRINTF_CHAR_SPEC),
            PRINTF_B_SPEC => Ok(&EPRINTF_B_SPEC),
            PRINTF_D_SPEC => Ok(&EPRINTF_D_SPEC),
            _ => Err(internal_err(msg::printf_spec_has_no_stderr_twin(
                spec.symbol,
                spec.fmt,
            ))),
        }
    }
}
