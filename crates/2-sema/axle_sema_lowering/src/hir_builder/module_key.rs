//! Which module a declaration belongs to.
//!
//! A module is a **file**: the language has no `mod` keyword, and
//! `axle_project` resolves an import to one file. So the key a visibility
//! check compares is the file a declaration was lowered from, paired with
//! the crate that owns it.
//!
//! The pair rather than the `SourceId` alone, for a reason worth stating:
//! sema's own workspace tests build every crate through `tokenize`, which
//! stamps `SourceId::ANONYMOUS` on all of them. A key made of the id
//! alone would make every crate one module and silently retire the
//! cross-crate refusal in the very tests that assert it. Carrying the
//! crate means the key is never *weaker* than the crate boundary already
//! enforced, whatever the front end supplies.
//!
//! The stdlib is stamped, never derived. A stdlib class is materialised
//! at the `use` site that named it, so the span on its `HirTypeDef`
//! points at the **user's** file; a key read off that span would report
//! the user's own module and let user code reach into a container's
//! implementation.

use axle_diagnostics::SourceId;
use axle_hir_core::ids::CrateId;

/// The module a declaration belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ModuleKey {
    /// A standard-library module. Stamped by the stdlib synthesiser, so
    /// it never depends on a span that points at user code.
    Stdlib,
    /// A user module: the crate that owns it, and the file it is in.
    User { krate: CrateId, file: SourceId },
}

impl Default for ModuleKey {
    /// One module, which is what a single-file compilation and a
    /// hand-built context both are. A test that stamps nothing therefore
    /// sees no refusal it cannot explain.
    fn default() -> Self {
        ModuleKey::User {
            krate: CrateId::ROOT,
            file: SourceId::ANONYMOUS,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_the_stdlib_is_never_equal_to_a_user_module() {
        assert_ne!(ModuleKey::Stdlib, ModuleKey::default());
        assert_ne!(
            ModuleKey::Stdlib,
            ModuleKey::User {
                krate: CrateId::ROOT,
                file: SourceId::new(3),
            }
        );
    }

    /// The reason the key carries the crate: two crates whose files were
    /// never registered still differ, so a workspace keeps its boundary
    /// even when every span says `ANONYMOUS`.
    #[test]
    fn test_two_crates_differ_even_with_the_same_anonymous_file() {
        let a = ModuleKey::User {
            krate: CrateId::ROOT,
            file: SourceId::ANONYMOUS,
        };
        let b = ModuleKey::User {
            krate: CrateId::new(1),
            file: SourceId::ANONYMOUS,
        };
        assert_ne!(a, b);
    }

    #[test]
    fn test_two_files_of_one_crate_differ() {
        let a = ModuleKey::User {
            krate: CrateId::ROOT,
            file: SourceId::new(0),
        };
        let b = ModuleKey::User {
            krate: CrateId::ROOT,
            file: SourceId::new(1),
        };
        assert_ne!(a, b);
    }
}
