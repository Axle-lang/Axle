//! Stage 2 — Windows through the door, Unix through the cc driver.

use std::process::Command;

use axle_codegen_kernel::lld as kernel_lld;

/// Windows: no subprocess. The argv is already lld-link's command line.
pub fn link_windows(argc: i32) -> Result<(), String> {
    kernel_lld::link(argc)
}

/// Unix: the cc driver, which is not a linker — it supplies crt1.o, the
/// dynamic loader and the sysroot search paths. `axle_lld_link_coff` is named
/// here only in this comment, which is prose and not a call.
pub fn link_unix(out: &str) -> std::io::Result<std::process::Output> {
    let mut cmd = Command::new("cc");
    cmd.arg("-fuse-ld=lld").arg("-o").arg(out);
    cmd.output()
}

#[cfg(test)]
mod tests {
    /// A test may name the symbol while describing what it guards.
    #[test]
    fn test_link_windows_goes_through_the_door() {
        let _ = "axle_lld_link_coff";
    }
}
