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
//! to one line. A tree git does not recognise as a checkout — a test fixture —
//! has no ignore rules to apply, and the working tree is the reading. A `git`
//! that cannot be run at all is different: the checks would silently fall back
//! to this disk, which is the machine-dependent answer this module exists to
//! remove, so it is reported and fails the run.

use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

/// The program asked for the ignore list.
const GIT: &str = "git";

/// The repository-relative paths git ignores, `/`-separated, with no trailing
/// separator on a directory.
#[derive(Debug)]
pub struct Ignored {
    paths: HashSet<String>,
    /// Whether `git` could be run. When it could not, `paths` is empty for a
    /// reason that says nothing about the tree.
    git_ran: bool,
}

impl Ignored {
    /// Ask git for the ignored entries under `repo`.
    pub fn load(repo: &Path) -> Self {
        Self::load_with(GIT, repo)
    }

    /// [`Self::load`] through `program`, so a test can name one that does not
    /// exist.
    fn load_with(program: &str, repo: &Path) -> Self {
        let output = Command::new(program)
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
            return Self {
                paths: HashSet::new(),
                git_ran: false,
            };
        };
        // A non-zero exit is git saying `repo` is not a checkout: there are no
        // ignore rules, which is an answer rather than a missing one.
        let paths = if output.status.success() {
            output
                .stdout
                .split(|b| *b == 0)
                .filter(|entry| !entry.is_empty())
                .map(|entry| {
                    String::from_utf8_lossy(entry)
                        .trim_end_matches('/')
                        .to_string()
                })
                .collect()
        } else {
            HashSet::new()
        };
        Self {
            paths,
            git_ran: true,
        }
    }

    /// Whether the ignore list was actually asked for. `false` means every
    /// existence check fell back to this disk.
    pub fn git_ran(&self) -> bool {
        self.git_ran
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_git_that_cannot_run_is_recorded_as_not_run() {
        let ignored = Ignored::load_with("axle-doccheck-no-such-git", Path::new("."));
        assert!(
            !ignored.git_ran(),
            "a missing git must not read as a tree with nothing ignored"
        );
    }

    #[test]
    fn test_a_directory_entry_covers_what_is_under_it() {
        let ignored = Ignored {
            paths: HashSet::from(["web/out".to_string()]),
            git_ran: true,
        };
        assert!(ignored.covers("web/out/index.json"));
        assert!(ignored.covers("web/out/"));
        assert!(!ignored.covers("web/output.md"));
    }
}
