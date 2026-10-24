//! Directory-tree policy of the filesystem shims: creating every missing
//! ancestor, and removing a tree without ever following a link.
//!
//! Entry: a [`CPath`] already validated by the ABI layer. Exit: a verdict, never
//! a panic; the removal walk is bounded by [`MAX_REMOVE_DEPTH`] and acts on
//! directory descriptors, so a tree changing under it cannot redirect it.

use super::path::CPath;
use super::sys::{self, is_separator};
use super::{Kind, MAX_REMOVE_DEPTH};

/// Create `path` and every missing ancestor.
///
/// An ancestor's verdict is deliberately unread — one that already exists
/// fails to be created and is nonetheless what was wanted. Only the last
/// verdict counts, and it admits the same tolerance.
pub(super) fn create_dir_all(path: &CPath) -> bool {
    let bytes = path.as_bytes();
    if bytes.is_empty() {
        // Nothing named is nothing to create — `std::fs::create_dir_all`'s
        // own answer for the empty path, which is what `Path::from("")`
        // reaches here.
        return true;
    }
    // From 1, so a leading separator stays part of the first ancestor.
    for idx in 1..bytes.len() {
        if !bytes.get(idx).copied().is_some_and(is_separator) {
            continue;
        }
        if let Some(ancestor) = path.prefix(idx) {
            let _created = sys::create_dir(&ancestor);
        }
    }
    sys::create_dir(path) || sys::kind(path) == Kind::Directory
}

/// What one entry's removal produced.
///
/// Three states and not a `bool`, because "there was nothing there" is the
/// goal state for a child and a failure for the path the caller named, and one
/// verdict cannot be both. Collapsing them made an entry that vanished
/// concurrently — another process's removal, a self-deleting temporary — fail
/// its parent's walk, which then skipped the parent's own `rmdir` and reported
/// a tree it had successfully emptied as one it could not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Removed {
    /// It is gone, and this call is what removed it.
    Yes,
    /// Nothing was there to remove.
    Nothing,
    /// It is still there.
    No,
}

/// Remove whatever the caller named — the one step that still has to be taken
/// by path, because a descent needs a directory to start from.
///
/// A directory is opened `O_DIRECTORY | O_NOFOLLOW` and emptied through that
/// descriptor; anything else, including a symlink to a directory, is unlinked
/// as the entry it is. The open is what classifies: a path that is a link
/// fails it and falls to the entry arm, which is the reading a separate
/// `lstat` would give, and the two cannot disagree.
pub(super) fn remove_named_path(path: &CPath) -> Removed {
    if let Some(dir) = sys::open_dir_nofollow(path) {
        // Emptied through the descriptor, then removed by the only name it
        // has. The removal is by path because the root has no parent this
        // walk holds — and it is a `rmdir`, which never follows a link even
        // if one took the name in the meantime.
        if empty_dir(&dir, MAX_REMOVE_DEPTH) && sys::remove_empty_dir(path) {
            return Removed::Yes;
        }
        return Removed::No;
    }
    // Not a directory this process can descend: a file, a socket, a symlink
    // of either kind, or nothing at all.
    match sys::link_kind(path) {
        Kind::Missing => Removed::Nothing,
        // A directory the open refused — a permission, a descriptor limit —
        // is still there, and saying so is what keeps the caller from
        // reading a refusal as a removal.
        Kind::Directory => Removed::No,
        Kind::File | Kind::Other => {
            if sys::remove_entry(path) {
                Removed::Yes
            } else {
                Removed::No
            }
        }
    }
}

/// Empty `dir`, descending at most `depth` more levels. `true` when nothing
/// is left in it.
///
/// Every entry is classified and removed **through `dir`'s descriptor**, so
/// the name a removal acts on is the one the listing produced, resolved
/// against a directory this process is holding open. That is the property the
/// path-addressed walk could not have: there is no second resolution of the
/// same name for a writer to redirect.
fn empty_dir(dir: &sys::DirHandle, depth: u32) -> bool {
    let mut emptied = true;
    let listed = sys::read_dir_in(dir, &mut |name| {
        if !remove_child(dir, name, depth) {
            // Not removable, so this directory will not be either. Listing
            // continues: the rest of the tree still goes and the failure is
            // reported once, at the top.
            emptied = false;
        }
        true
    });
    emptied && listed
}

/// Remove the entry `name` of `dir`. `true` when it is gone — which includes
/// an entry that was already not there, since a child that vanished under the
/// walk is the state this walk wanted.
fn remove_child(dir: &sys::DirHandle, name: &[u8], depth: u32) -> bool {
    match sys::child_link_kind(dir, name) {
        // Concurrently removed, by another process or by a self-deleting
        // temporary. The goal state for a child, and only the path the
        // caller named reports it as a failure.
        Kind::Missing => true,
        Kind::Directory => {
            let Some(deeper) = depth.checked_sub(1) else {
                return false;
            };
            // Opened, not merely classified: if the name is a symlink by the
            // time this runs, `O_NOFOLLOW` refuses it and nothing under the
            // target is touched. The `unlinkat` below then removes the link.
            let Some(child) = sys::open_child_dir_nofollow(dir, name) else {
                return sys::unlink_child(dir, name);
            };
            let emptied = empty_dir(&child, deeper);
            // Closed before the removal: a descriptor does not have to be
            // released for `unlinkat` to work on unix, but holding it past
            // the call keeps a bounded recursion's descriptor count at one
            // per level rather than one per level plus its children.
            drop(child);
            emptied && sys::remove_child_dir(dir, name)
        }
        // A file, a socket, a device — and a symlink of either kind,
        // unlinked as the entry it is.
        Kind::File | Kind::Other => sys::unlink_child(dir, name),
    }
}
