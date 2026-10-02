//! What a checkout of the repository does not have, so a reference resolves the
//! same on every machine.
//!
//! A path check that asks the working tree is answered by whatever happens to
//! be on this disk. Generated output — `axle_doc`'s reference JSON, a build's
//! `target/` — is there after a local build and absent from a CI checkout; so
//! are a contributor's own untracked trees beside the sources, and the contents
//! of a submodule CI does not initialise. A page citing any of them passes here
//! and fails there, and the green result a contributor saw was a property of
//! their machine. Such a path is therefore treated as absent, whether or not
//! the file exists. A new file resolves once it is in the index (`git add`),
//! which is where a commit takes it from.
//!
//! The set comes from two readings: `git ls-files --others --directory`, every
//! entry git does not track — ignored or not — with an untracked directory
//! collapsed to one line; and the gitlink entries of `git ls-files --stage`,
//! each a submodule whose files belong to another repository. A tree git does
//! not recognise as a checkout — a test fixture — has nothing to subtract, and
//! the working tree is the reading. A `git` that cannot be run at all is
//! different: the checks would silently fall back to this disk, which is the
//! machine-dependent answer this module exists to remove, so it is reported
//! and fails the run.

use std::collections::HashSet;
use std::path::Path;
use std::process::{Command, Output};

/// The program asked for both readings.
const GIT: &str = "git";

/// The index mode git gives a submodule's entry.
const GITLINK_MODE: &str = "160000";

/// The repository-relative paths a checkout does not carry, `/`-separated, with
/// no trailing separator on a directory.
#[derive(Debug)]
pub struct Untracked {
    paths: HashSet<String>,
    /// Whether `git` could be run. When it could not, `paths` is empty for a
    /// reason that says nothing about the tree.
    git_ran: bool,
}

impl Untracked {
    /// Ask git what `repo`'s checkout lacks.
    pub fn load(repo: &Path) -> Self {
        Self::load_with(GIT, repo)
    }

    /// [`Self::load`] through `program`, so a test can name one that does not
    /// exist.
    fn load_with(program: &str, repo: &Path) -> Self {
        let git = |args: &[&str]| {
            Command::new(program)
                .arg("-C")
                .arg(repo)
                .args(args)
                .output()
        };
        let (Ok(others), Ok(stage)) = (
            git(&["ls-files", "-z", "--others", "--directory"]),
            git(&["ls-files", "-z", "--stage"]),
        ) else {
            return Self {
                paths: HashSet::new(),
                git_ran: false,
            };
        };
        let mut paths: HashSet<String> = entries(&others)
            .map(|entry| entry.trim_end_matches('/').to_string())
            .collect();
        paths.extend(entries(&stage).filter_map(submodule_path));
        Self {
            paths,
            git_ran: true,
        }
    }

    /// Whether `git` was actually asked. `false` means every existence check
    /// fell back to this disk.
    pub fn git_ran(&self) -> bool {
        self.git_ran
    }

    /// Whether `rel` — repository-relative, `/`-separated — is outside the
    /// checkout, itself or through a directory above it.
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

/// The NUL-separated entries of a `-z` listing. A non-zero exit is git saying
/// the directory is not a checkout: there is nothing to subtract, which is an
/// answer rather than a missing one.
fn entries(output: &Output) -> impl Iterator<Item = String> + '_ {
    let stdout: &[u8] = if output.status.success() {
        &output.stdout
    } else {
        &[]
    };
    stdout
        .split(|b| *b == 0)
        .filter(|entry| !entry.is_empty())
        .map(|entry| String::from_utf8_lossy(entry).into_owned())
}

/// The path of a `--stage` entry when it is a submodule:
/// `<mode> <object> <stage>\t<path>`.
fn submodule_path(entry: String) -> Option<String> {
    let (meta, path) = entry.split_once('\t')?;
    meta.starts_with(GITLINK_MODE).then(|| path.to_string())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn git(repo: &Path, args: &[&str]) {
        let status = Command::new(GIT)
            .arg("-C")
            .arg(repo)
            .args(args)
            .status()
            .expect("git runs in the test environment");
        assert!(status.success(), "git {args:?} failed");
    }

    #[test]
    fn test_a_git_that_cannot_run_is_recorded_as_not_run() {
        let untracked = Untracked::load_with("axle-doccheck-no-such-git", Path::new("."));
        assert!(
            !untracked.git_ran(),
            "a missing git must not read as a tree with nothing untracked"
        );
    }

    #[test]
    fn test_a_directory_entry_covers_what_is_under_it() {
        let untracked = Untracked {
            paths: HashSet::from(["web/out".to_string()]),
            git_ran: true,
        };
        assert!(untracked.covers("web/out/index.json"));
        assert!(untracked.covers("web/out/"));
        assert!(!untracked.covers("web/output.md"));
    }

    /// A tree beside the sources that nobody added is absent from every other
    /// checkout, ignore rule or not; a file in the index is not.
    #[test]
    fn test_load_an_untracked_tree_is_absent_and_an_added_file_is_not() {
        let dir = tempfile::tempdir().expect("a temporary directory is creatable");
        let repo = dir.path();
        git(repo, &["init", "-q"]);
        fs::create_dir_all(repo.join("programs/own/src")).expect("the tree is creatable");
        fs::write(repo.join("programs/own/src/lib.axle"), "").expect("the file is writable");
        fs::write(repo.join("added.md"), "").expect("the file is writable");
        git(repo, &["add", "added.md"]);

        let untracked = Untracked::load(repo);
        assert!(untracked.git_ran());
        assert!(untracked.covers("programs/own/src/lib.axle"));
        assert!(!untracked.covers("added.md"));
    }

    #[test]
    fn test_submodule_path_reads_only_a_gitlink_entry() {
        assert_eq!(
            submodule_path("160000 2a1dbd29ec3d 0\ttests/programs/smalt".to_string()),
            Some("tests/programs/smalt".to_string())
        );
        assert_eq!(
            submodule_path("100644 2a1dbd29ec3d 0\tsrc/lib.rs".to_string()),
            None
        );
    }
}
