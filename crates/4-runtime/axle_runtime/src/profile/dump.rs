//! Writing the profile out.
//!
//! Entry: the per-thread trees [`super::snapshot`] collects. Exit: one text
//! file, one line per call path.
//!
//! # The format, and why it carries ids
//!
//! ```text
//! # axle-profile 1
//! node 12;7;3 1200 5000000 4096 2048
//! #    path    calls self_ns alloc live
//! ```
//!
//! The path is function **ids**, innermost last, and not names: the runtime
//! has no name table and putting one in the binary is the thing this design
//! exists to avoid. The compiler already knows every name, so the driver
//! writes the table beside the binary and the reader joins the two.
//!
//! Text rather than a binary format because it is written once, at exit, and
//! read by one consumer — the cost is a rounding error against the run it
//! describes, and a profile a person can open in an editor is worth more than
//! the bytes it saves.

use std::io::Write;

/// Where the dump goes when the environment names nothing.
const DEFAULT_PATH: &str = "axle-profile.txt";

/// The environment variable the driver sets to place the dump.
const ENV_OUT: &str = "AXLE_PROFILE_OUT";

/// Format marker, so a reader can refuse a file it does not understand.
const HEADER: &str = "# axle-profile 1";

/// `atexit` hook — a program that returned from `main`.
pub(super) extern "C" fn at_exit() {
    write_dump();
}

/// Write every thread's tree, merged into one set of paths.
pub(super) fn write_dump() {
    let path = std::env::var(ENV_OUT).unwrap_or_else(|_| DEFAULT_PATH.to_string());
    let Ok(mut file) = std::fs::File::create(&path) else {
        return;
    };
    let mut out = String::with_capacity(1 << 16);
    out.push_str(HEADER);
    out.push('\n');

    for nodes in super::snapshot() {
        for (index, node) in nodes.iter().enumerate() {
            // A node nothing ever entered carries no measurement and no path
            // worth a line.
            if node.calls == 0 && node.alloc_bytes == 0 {
                continue;
            }
            let Some(path) = render_path(&nodes, index as u32) else {
                continue;
            };
            let live = node.live_bytes.max(0) as u64;
            out.push_str("node ");
            out.push_str(&path);
            out.push(' ');
            push_u64(&mut out, node.calls);
            out.push(' ');
            push_u64(&mut out, node.self_ns);
            out.push(' ');
            push_u64(&mut out, node.alloc_bytes);
            out.push(' ');
            push_u64(&mut out, live);
            out.push(' ');
            push_u64(&mut out, node.peak_live);
            out.push('\n');
        }
    }
    let _ = file.write_all(out.as_bytes());
    let _ = file.flush();
}

/// The `fn_id` chain from the root down to `node`, `;`-separated.
///
/// `None` when the chain does not terminate — a parent index that is not a
/// node, which nothing produces but which would otherwise be an unbounded
/// walk over a corrupted tree.
fn render_path(nodes: &[super::Node], node: u32) -> Option<String> {
    let mut ids = Vec::new();
    let mut cursor = node;
    // The walk is bounded by the node count: a well-formed chain is strictly
    // decreasing (a child is pushed after its parent), so more steps than
    // there are nodes means the tree is not one.
    for _ in 0..=nodes.len() {
        let n = nodes.get(cursor as usize)?;
        ids.push(n.fn_id);
        if n.parent == super::ROOT {
            let mut path = String::new();
            for (i, id) in ids.iter().rev().enumerate() {
                if i > 0 {
                    path.push(';');
                }
                push_u64(&mut path, u64::from(*id));
            }
            return Some(path);
        }
        cursor = n.parent;
    }
    None
}

/// Append a decimal integer without `format!`.
///
/// The same discipline the rest of this crate's diagnostics keep: naming
/// `format!` pulls the formatting machinery into the link line of every
/// binary that touches this module.
fn push_u64(out: &mut String, mut value: u64) {
    if value == 0 {
        out.push('0');
        return;
    }
    let mut digits = [0u8; 20];
    let mut len = 0;
    while value > 0 {
        digits[len] = b'0' + (value % 10) as u8;
        value /= 10;
        len += 1;
    }
    for i in (0..len).rev() {
        out.push(digits[i] as char);
    }
}

#[cfg(test)]
mod tests {
    use super::{push_u64, render_path};
    use crate::profile::{Node, ROOT};

    fn node(parent: u32, fn_id: u32) -> Node {
        Node {
            parent,
            fn_id,
            calls: 1,
            self_ns: 0,
            alloc_bytes: 0,
            live_bytes: 0,
            peak_live: 0,
        }
    }

    #[test]
    fn test_push_u64_writes_the_decimal() {
        let mut s = String::new();
        push_u64(&mut s, 0);
        push_u64(&mut s, 1);
        push_u64(&mut s, 1234567890);
        assert_eq!(s, "011234567890");
    }

    #[test]
    fn test_render_path_walks_to_the_root() {
        let nodes = vec![node(ROOT, 9), node(0, 4), node(1, 7)];
        assert_eq!(render_path(&nodes, 2).as_deref(), Some("9;4;7"));
        assert_eq!(render_path(&nodes, 0).as_deref(), Some("9"));
    }

    #[test]
    fn test_render_path_refuses_a_chain_that_does_not_end() {
        // A parent pointing at itself is not a tree; the walk must stop
        // rather than run forever.
        let nodes = vec![node(0, 1)];
        assert_eq!(render_path(&nodes, 0), None);
    }

    #[test]
    fn test_render_path_refuses_a_parent_that_is_not_a_node() {
        let nodes = vec![node(42, 1)];
        assert_eq!(render_path(&nodes, 0), None);
    }
}
