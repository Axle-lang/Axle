//! Building the program a profile runs — the same request of `axle build` on
//! every platform.
//!
//! Entry: a [`ProfileSpec`] and the scratch path the binary goes to. Exit: that
//! binary, with its symbols, and with the entry / exit hooks when the run is
//! instrumented.

use std::path::Path;
use std::process::Command;

use super::ProfileSpec;
use crate::consts::{
    AXLE_SUBCMD_BUILD, ENV_AXLE_DEBUG_INFO, ENV_TRUTHY, FLAG_FEATURES, FLAG_OPT_SHORT,
    FLAG_OUTPUT_SHORT, FLAG_PROFILE_HOOKS, LANG_AXLE,
};
use crate::error::{msg, BenchError};

/// Build `spec.input` to `bin_path`.
///
/// `spec.input` is handed over as written: `axle build` already tells a `.axle`
/// file from a project directory from an omitted path, and duplicating that
/// decision here is how the two would come to disagree. `AXLE_DEBUG_INFO` keeps
/// the symbols — `.symtab` on Linux, a sidecar PDB on Windows — without which
/// every sample resolves to a bare address. It is set on this build only: the
/// artefact a release produces is not this one.
pub(super) fn compile(spec: &ProfileSpec<'_>, bin_path: &Path) -> Result<(), BenchError> {
    let input = spec
        .input
        .to_str()
        .ok_or_else(|| BenchError::CompilerNotFound(msg::axle_input_not_utf8()))?;
    let opt_level = spec.opt_level.min(3).to_string();
    let mut command = Command::new(spec.axle_bin);
    command
        .env(ENV_AXLE_DEBUG_INFO, ENV_TRUTHY)
        .args([
            AXLE_SUBCMD_BUILD,
            input,
            FLAG_OPT_SHORT,
            opt_level.as_str(),
            FLAG_OUTPUT_SHORT,
        ])
        .arg(bin_path);
    if !spec.features.is_empty() {
        command.arg(FLAG_FEATURES).arg(spec.features.join(","));
    }
    if spec.instrument {
        command.arg(FLAG_PROFILE_HOOKS);
    }
    let output = command.output()?;
    if !output.status.success() {
        return Err(BenchError::CompileFailed {
            lang: LANG_AXLE.to_string(),
            code: output.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    Ok(())
}
