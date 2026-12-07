//! Writing the profile out.
//!
//! Entry: the per-thread trees [`super::snapshot`] collects. Exit: one text
//! file, one line per call path.
//!
//! # The format, and why it carries ids
//!
//! The line layout is [`axle_common::abi::profile_format`]'s, shared with the
//! reader. What this module adds is the path: function **ids**, innermost last.
//!
//! Ids and not names: the runtime has no name table, and putting one in the
//! binary is the thing this design exists to avoid. The compiler already knows
//! every name, so the driver writes the table beside the binary and the reader
//! joins the two.
//!
//! Text rather than a binary format because it is written once, at exit, and
//! read by one consumer — the cost is a rounding error against the run it
//! describes, and a profile a person can open in an editor is worth more than
//! the bytes it saves.

use axle_common::abi::profile_format::{self, NodeCounters, PATH_SEPARATOR};
use axle_common::abi::runtime_env;

use super::tree::{Node, NodeId, ROOT};
use crate::os_env::{self, MAX_VALUE_BYTES};
use crate::sync::Mutex;

/// Where the dump goes when the environment names nothing.
const DEFAULT_PATH: &str = "axle-profile.txt";

/// Permission bits a freshly created dump gets: its owner alone. Ignored on a
/// path that already exists, and on Windows.
const DUMP_MODE: libc::c_int = 0o600;

/// How the dump is opened: created or truncated, never through a symbolic
/// link planted at its name (the open then fails before anything is
/// truncated), and not inherited by a child the profiled program spawns.
#[cfg(unix)]
const DUMP_OPEN_FLAGS: libc::c_int =
    libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC | libc::O_NOFOLLOW | libc::O_CLOEXEC;

/// Windows has neither flag: a link there needs a privilege to create, and the
/// CRT's descriptors are not inherited unless asked.
#[cfg(not(unix))]
const DUMP_OPEN_FLAGS: libc::c_int = libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC;

/// Capacity the dump text starts with: a few hundred call paths of path text
/// and five counters each, so a typical profile is written without regrowth.
const INITIAL_DUMP_BYTES: usize = 1 << 16;

/// `atexit` hook — a program that returned from `main`.
pub(super) extern "C" fn at_exit() {
    write_dump();
}

/// Where the dump will go, resolved once by [`prime`].
///
/// Resolved rather than read on demand, because [`write_dump`] runs from the
/// `atexit` hook or from the writer thread — after a second thread exists,
/// which is precisely when reading the environment is a use-after-free
/// (`crate::os_env`'s header states the rule, and
/// `axle_internal_lint` `env-read-is-not-primed` holds it).
static OUT_PATH: os_env::CachedText<Option<NulPath>> = os_env::CachedText::new();

/// Read the destination from the environment, once, while this process is
/// still single-threaded.
///
/// Called from `super::interrupt::arm_once`, which runs on the first
/// instrumented call and before the interrupt writer is spawned.
pub(super) fn prime() {
    OUT_PATH.fill(runtime_env::PROFILE_OUT_ENV, |raw| {
        NulPath::new(raw.unwrap_or(DEFAULT_PATH))
    });
    #[cfg(windows)]
    STOP_EVENT_NAME.fill(runtime_env::PROFILE_STOP_ENV, |raw| {
        raw.and_then(NulPath::new)
    });
}

/// The name of the event a Windows supervisor sets to ask this run to stop,
/// read in the same single-threaded step as the destination, for the same reason.
#[cfg(windows)]
static STOP_EVENT_NAME: os_env::CachedText<Option<NulPath>> = os_env::CachedText::new();

/// Hand `then` the stop event's name, or `None` when the supervisor named none.
#[cfg(windows)]
pub(super) fn with_stop_event_name<R>(then: impl FnOnce(Option<&NulPath>) -> R) -> R {
    STOP_EVENT_NAME.with_cached(|held| then(held.and_then(Option::as_ref)))
}

/// Held while a dump is written. The `atexit` hook and the stop-request thread can
/// both write the one file at once, and the second `O_TRUNC` would cut the first
/// short; the later writer waits and then writes the same tree again.
static ONE_WRITER: Mutex<()> = Mutex::new(());

/// Write every thread's tree, merged into one set of paths.
pub(super) fn write_dump() {
    let _one_writer = ONE_WRITER.lock();
    let mut out = String::with_capacity(INITIAL_DUMP_BYTES);
    out.push_str(profile_format::HEADER);
    out.push('\n');

    for nodes in super::snapshot() {
        for (index, node) in nodes.iter().enumerate() {
            // A node nothing ever entered carries no measurement and no path
            // worth a line.
            if node.calls == 0 && node.alloc_bytes == 0 {
                continue;
            }
            let Some(path) = render_path(&nodes, NodeId(index as u32)) else {
                continue;
            };
            profile_format::write_node(
                &mut out,
                &path,
                NodeCounters {
                    calls: node.calls,
                    self_ns: node.self_ns,
                    alloc_bytes: node.alloc_bytes,
                    live_bytes: node.live_bytes.max(0) as u64,
                    peak_live: node.peak_live,
                },
            );
        }
    }
    // Under the lock rather than copied out of it: the buffer holds path text only, and
    // nothing contends here — one writer, at exit.
    OUT_PATH.with_cached(|held| match held.and_then(Option::as_ref) {
        Some(path) => write_file(path, out.as_bytes()),
        // `prime` never ran, or named a path that did not fit. Neither is a
        // reason to lose the measurements, and the default needs no
        // environment read to build.
        None => {
            if let Some(path) = NulPath::new(DEFAULT_PATH) {
                write_file(&path, out.as_bytes());
            }
        }
    });
}

/// A filesystem path in the NUL-terminated form libc takes.
///
/// Sized off [`MAX_VALUE_BYTES`], the bound `os_env` already enforces on the
/// value this is built from, plus the terminator.
pub(super) struct NulPath {
    bytes: [u8; MAX_VALUE_BYTES + 1],
}

impl NulPath {
    /// `None` when `path` does not fit, or contains an interior NUL — which
    /// would make libc see a shorter path than the caller named.
    pub(super) fn new(path: &str) -> Option<Self> {
        let src = path.as_bytes();
        if src.contains(&0) {
            return None;
        }
        let mut bytes = [0u8; MAX_VALUE_BYTES + 1];
        // Strictly shorter than the buffer, not merely fitting: a path that
        // filled it would leave no byte for the terminator, and `as_ptr` would
        // hand libc a string with no end. The `// SAFETY:` on `write_file`
        // rests on this line.
        if src.len() >= bytes.len() {
            return None;
        }
        bytes.get_mut(..src.len())?.copy_from_slice(src);
        Some(Self { bytes })
    }

    pub(super) fn as_ptr(&self) -> *const libc::c_char {
        self.bytes.as_ptr().cast()
    }
}

/// Whether the last write failed because a signal interrupted it.
///
/// A unix question. A signal can land mid-`write(2)` and the call reports
/// `EINTR` having transferred nothing, which is meant to be retried — and one
/// of [`write_file`]'s two callers is the thread a `SIGINT` wakes, so that is
/// the ordinary case here rather than the exotic one.
#[cfg(target_os = "linux")]
fn last_error_was_interrupt() -> bool {
    // SAFETY: `__errno_location` answers this thread's own `errno` slot, live
    // for the life of the thread.
    unsafe { *libc::__errno_location() == libc::EINTR }
}

/// See the Linux arm — `__error` is the same accessor on the BSDs and macOS.
#[cfg(all(unix, not(target_os = "linux")))]
fn last_error_was_interrupt() -> bool {
    // SAFETY: as the Linux arm.
    unsafe { *libc::__error() == libc::EINTR }
}

/// Never, on Windows: the CRT's `_write` does not report `EINTR`, and the
/// signals that would cause one do not interrupt a file write there.
#[cfg(not(unix))]
fn last_error_was_interrupt() -> bool {
    false
}

/// Create `path` and write `data` to it, or give up quietly.
///
/// Every failure is silent by design: this runs from an `atexit` hook and
/// from a signal-driven writer thread, where the program is already leaving
/// and a diagnostic about a missing profile would replace the exit status the
/// user is waiting on.
fn write_file(path: &NulPath, data: &[u8]) {
    // SAFETY: `path` is NUL-terminated by construction. The descriptor is
    // either valid or -1, which the check below rejects.
    let fd = unsafe { libc::open(path.as_ptr(), DUMP_OPEN_FLAGS, DUMP_MODE) };
    if fd < 0 {
        return;
    }
    let mut written = 0usize;
    while written < data.len() {
        let Some(rest) = data.get(written..) else {
            break;
        };
        // SAFETY: `fd` is open, and `rest` is a live slice of `data`.
        let n = unsafe { libc::write(fd, rest.as_ptr().cast(), rest.len() as _) };
        if n < 0 {
            // A write interrupted by a signal has written nothing and is meant
            // to be retried — and one of this function's two callers is the
            // thread a `SIGINT` wakes, so an interrupted write here is the
            // ordinary case rather than the exotic one. Anything else is a
            // real failure and leaves the dump partial.
            if last_error_was_interrupt() {
                continue;
            }
            break;
        }
        if n == 0 {
            // No progress and no error: retrying would spin.
            break;
        }
        written = written.saturating_add(n as usize);
    }
    // SAFETY: `fd` was opened above and is not used after this.
    unsafe { libc::close(fd) };
}

/// The `fn_id` chain from the root down to `node`, `;`-separated.
///
/// `None` when the chain does not terminate — a parent index that is not a
/// node, which nothing produces but which would otherwise be an unbounded
/// walk over a corrupted tree.
pub(super) fn render_path(nodes: &[Node], node: NodeId) -> Option<String> {
    let mut ids = Vec::new();
    let mut cursor = node;
    // The walk is bounded by the node count: a well-formed chain is strictly
    // decreasing (a child is pushed after its parent), so more steps than
    // there are nodes means the tree is not one.
    for _ in 0..=nodes.len() {
        let n = nodes.get(cursor.index())?;
        ids.push(n.fn_id);
        if n.parent == ROOT {
            let mut path = String::new();
            for (i, id) in ids.iter().rev().enumerate() {
                if i > 0 {
                    path.push(PATH_SEPARATOR);
                }
                profile_format::push_decimal(&mut path, u64::from(id.0));
            }
            return Some(path);
        }
        cursor = n.parent;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::render_path;
    use crate::profile::tree::{FunctionId, Node, NodeId, ROOT};

    fn node(parent: NodeId, fn_id: u32) -> Node {
        Node {
            parent,
            fn_id: FunctionId(fn_id),
            calls: 1,
            self_ns: 0,
            alloc_bytes: 0,
            live_bytes: 0,
            peak_live: 0,
        }
    }

    #[test]
    fn test_render_path_walks_to_the_root() {
        let nodes = vec![node(ROOT, 9), node(NodeId(0), 4), node(NodeId(1), 7)];
        assert_eq!(render_path(&nodes, NodeId(2)).as_deref(), Some("9;4;7"));
        assert_eq!(render_path(&nodes, NodeId(0)).as_deref(), Some("9"));
    }

    /// A fresh scratch directory, named for the test that owns it.
    #[cfg(unix)]
    fn scratch_dir(test: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("axle_dump_{test}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).expect("a scratch directory");
        dir
    }

    /// `write_file` aimed at `target`.
    #[cfg(unix)]
    fn write_dump_to(target: &std::path::Path) {
        use super::{write_file, NulPath};

        let path = NulPath::new(target.to_str().expect("a UTF-8 path")).expect("a short path");
        write_file(&path, b"overwritten");
    }

    #[cfg(unix)]
    #[test]
    fn test_write_file_does_not_follow_a_symbolic_link_at_its_name() {
        use std::fs;
        use std::os::unix::fs::symlink;

        const VICTIM_TEXT: &str = "precious";
        let dir = scratch_dir("link");
        let victim = dir.join("victim");
        let planted = dir.join("axle-profile.txt");
        fs::write(&victim, VICTIM_TEXT).expect("a file to protect");
        symlink(&victim, &planted).expect("a planted link");

        write_dump_to(&planted);

        let kept = fs::read_to_string(&victim).expect("the victim stays readable");
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(
            kept, VICTIM_TEXT,
            "the dump followed the link and overwrote its target"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_write_file_creates_a_dump_only_its_owner_can_read() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        const GROUP_AND_OTHERS: u32 = 0o077;
        let dir = scratch_dir("mode");
        let file = dir.join("axle-profile.txt");

        write_dump_to(&file);

        let mode = fs::metadata(&file)
            .expect("the dump exists")
            .permissions()
            .mode();
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(
            mode & GROUP_AND_OTHERS,
            0,
            "mode {mode:o} lets others read the dump"
        );
    }

    #[test]
    fn test_render_path_refuses_a_chain_that_does_not_end() {
        // A parent pointing at itself is not a tree; the walk must stop
        // rather than run forever.
        let nodes = vec![node(NodeId(0), 1)];
        assert_eq!(render_path(&nodes, NodeId(0)), None);
    }

    #[test]
    fn test_render_path_refuses_a_parent_that_is_not_a_node() {
        let nodes = vec![node(NodeId(42), 1)];
        assert_eq!(render_path(&nodes, NodeId(0)), None);
    }
}
