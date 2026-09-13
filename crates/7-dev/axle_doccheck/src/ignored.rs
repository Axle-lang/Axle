//! What git ignores, so a reference resolves the same on every checkout.
//!
//! A path check that asks the working tree is answered by whatever happens to
//! be on this disk. Generated output — `axle_doc`'s reference JSON, a build's
//! `target/` — is there after a local build and absent from a CI checkout, so a
//! page citing it passes here and fails there, and the green result a
//! contributor saw was a property of their machine. A path git ignores is
//! therefore treated as absent, whether or not the file exists.
//!
//! The set comes from `git ls-files --others --ignored --exclude-standard
//! --directory`: the ignored entries that exist, an ignored directory collapsed
//! to one line. Outside a git checkout — a source tarball, a test fixture — git
//! answers nothing, the set is empty, and the working tree is the only reading
//! there is.

use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

/// The repository-relative paths git ignores, `/`-separated, with no trailing
/// separator on a directory.
#[derive(Debug, Default)]
pub struct Ignored {
    paths: HashSet<String>,
}

impl Ignored {
    /// Ask git for the ignored entries under `repo`. Empty when `repo` is not
    /// a git checkout or git cannot be run.
    pub fn load(repo: &Path) -> Self {
        let output = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args([
                "ls-files",
                "-z",
                "--others",
                "--ignored",
                "--exclude-standard",
                "--directory",
            ])
            .output();
        let Ok(output) = output else {
            return Self::default();
        };
        if !output.status.success() {
            return Self::default();
        }
        let paths = output
            .stdout
            .split(|b| *b == 0)
            .filter(|entry| !entry.is_empty())
            .map(|entry| {
                String::from_utf8_lossy(entry)
                    .trim_end_matches('/')
                    .to_string()
            })
            .collect();
        Self { paths }
    }

    /// Whether `rel` — repository-relative, `/`-separated — is ignored, itself
    /// or through a directory above it.
    pub fn covers(&self, rel: &str) -> bool {
        let rel = rel.trim_end_matches('/');
        if self.paths.is_empty() {
            return false;
        }
        let mut prefix = rel;
        loop {
            if self.paths.contains(prefix) {
                return true;
            }
            match prefix.rfind('/') {
                Some(at) => prefix = &prefix[..at],
                None => return false,
            }
        }
    }
}
