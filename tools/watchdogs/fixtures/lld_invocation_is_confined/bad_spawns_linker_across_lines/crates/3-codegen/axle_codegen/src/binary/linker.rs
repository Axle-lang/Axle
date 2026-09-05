//! A linker spawned as a subprocess, in the shape rustfmt writes once the
//! call runs past the line width.

use std::process::Command;

pub fn link(objects: &[String]) -> std::io::Result<()> {
    let mut cmd = Command::new(
        "lld-link",
    );
    cmd.args(objects);
    cmd.status().map(|_| ())
}
