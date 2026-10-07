//! How many times the unwind arm that replays an owned local's release is
//! emitted, read off the IR.
//!
//! A frame that owns a resource and makes N raising calls replays that
//! resource's release on N unwind edges. The edges that replay the *same* list
//! are one arm, which `drop_insertion` marks by stamping them one set id and
//! codegen branches to a block it already emitted — so the release is written
//! once and reached from several sites.
//!
//! The witness is the block's **predecessor list**: one arm carrying a release
//! and named by more than one predecessor is the sharing, and no number of
//! separately-emitted arms can produce it. Counting releases alone would not
//! say it — the exits that are not post-call polls replay the same local
//! legitimately, and they are what the second assertion leaves alone.

use std::path::Path;

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

/// An async client that owns one `Socket` and makes several raising calls
/// through it — one release, several unwind edges.
const ONE_SOCKET: &str = "tests/samples/compile_pass/concurrency/async_connect_hostname.axle";

const RELEASE: &str = "call void @__axle_stdlib_net_Socket___release";

fn raw() -> String {
    let path = workspace_root().join(ONE_SOCKET);
    emit_ir_raw(&path, OptLevel::O0)
        .unwrap_or_else(|e| panic!("{} must compile: {e:?}", Path::new(ONE_SOCKET).display()))
}

/// The label `post_call.unwind` blocks start with: the cold arm a poll opens.
const UNWIND_ARM_LABEL: &str = "post_call.unwind";

/// One block that replays the release: its label and how many predecessors
/// enter it.
struct ReleaseBlock {
    label: String,
    predecessors: usize,
}

/// Every block that replays the release, with the label it carries.
fn release_blocks(ir: &str) -> Vec<ReleaseBlock> {
    let mut out = Vec::new();
    let mut current = ReleaseBlock {
        label: String::new(),
        predecessors: 0,
    };
    let mut replays = false;
    for line in ir.lines() {
        let Some(at) = line.find("; preds = ") else {
            replays |= line.contains(RELEASE);
            continue;
        };
        if replays {
            out.push(current);
        }
        current = ReleaseBlock {
            label: line.split(':').next().unwrap_or_default().trim().to_owned(),
            predecessors: line[at + "; preds = ".len()..].split(',').count(),
        };
        replays = line.contains(RELEASE);
    }
    if replays {
        out.push(current);
    }
    out
}

/// The arm a set of unwind edges shares is emitted once, is a cold poll arm
/// and not a merged normal exit, and is entered from each of them.
#[test]
fn test_unwind_edges_replaying_one_list_share_an_arm() {
    let blocks = release_blocks(&raw());
    assert!(
        blocks
            .iter()
            .any(|b| b.label.starts_with(UNWIND_ARM_LABEL) && b.predecessors >= 2),
        "no `{UNWIND_ARM_LABEL}` block replaying this release is reached from more          than one site, so each raising call grew its own copy: {:?}",
        blocks
            .iter()
            .map(|b| (&b.label, b.predecessors))
            .collect::<Vec<_>>()
    );
}

/// Non-vacuity: the release is still emitted, and the exits that are not
/// post-call polls still have their own — the sharing must not have swallowed
/// a path that needs the release of its own.
#[test]
fn test_the_release_is_still_emitted_on_the_other_exits() {
    let blocks = release_blocks(&raw());
    assert!(
        blocks.iter().filter(|b| b.predecessors == 1).count() >= 2,
        "the normal exit and the coroutine teardown each release the socket on          their own path: {:?}",
        blocks
            .iter()
            .map(|b| (&b.label, b.predecessors))
            .collect::<Vec<_>>()
    );
}
