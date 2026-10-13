//! Build the `axle build <input> -O <n> -o <output>` argv used by
//! the runner and profiler subprocesses.
//!
//! Centralised here so the subcommand / flag tokens live in
//! [`crate::consts`] rather than spread across `runner.rs` and
//! `profile.rs`.

use std::path::Path;

use crate::consts::{AXLE_SUBCMD_BUILD, FLAG_OPT_SHORT, FLAG_OUTPUT_SHORT, FLAG_TARGET_CPU};

/// Build the argv vector for an `axle build` invocation. `target_cpu` is
/// passed through as `--target-cpu`; without it the build keeps the compiler's
/// portable baseline.
pub fn build_axle_build_command(
    axle_bin: &Path,
    input: &Path,
    output: &Path,
    opt_level: u8,
    target_cpu: Option<&str>,
) -> Vec<String> {
    let mut command = vec![
        axle_bin.display().to_string(),
        AXLE_SUBCMD_BUILD.to_string(),
        input.display().to_string(),
        FLAG_OPT_SHORT.to_string(),
        opt_level.min(3).to_string(),
        FLAG_OUTPUT_SHORT.to_string(),
        output.display().to_string(),
    ];
    if let Some(cpu) = target_cpu {
        command.extend([FLAG_TARGET_CPU.to_string(), cpu.to_string()]);
    }
    command
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn axle_build_command_shape() {
        let bin = PathBuf::from("/usr/local/bin/axle");
        let input = PathBuf::from("/tmp/hello.axle");
        let output = PathBuf::from("/tmp/hello");
        let cmd = build_axle_build_command(&bin, &input, &output, 2, None);
        assert_eq!(cmd[1], AXLE_SUBCMD_BUILD);
        assert!(cmd.iter().any(|a| a == FLAG_OPT_SHORT));
        assert!(cmd.iter().any(|a| a == "2"));
        assert!(cmd.iter().any(|a| a == FLAG_OUTPUT_SHORT));
        assert!(!cmd.iter().any(|a| a == FLAG_TARGET_CPU));
    }

    #[test]
    fn axle_build_command_forwards_the_target_cpu() {
        let cmd = build_axle_build_command(
            &PathBuf::from("axle"),
            &PathBuf::from("a.axle"),
            &PathBuf::from("a"),
            3,
            Some("native"),
        );
        let at = cmd
            .iter()
            .position(|a| a == FLAG_TARGET_CPU)
            .expect("the flag is present");
        assert_eq!(cmd[at + 1], "native");
    }
}
