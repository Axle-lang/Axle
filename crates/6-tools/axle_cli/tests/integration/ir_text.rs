//! Readers over the textual IR a compile produced: slicing a basic block, a
//! function body, a symbol's call sites or the post-call failure checks out of
//! the module, so a guard asserts against the shape it means rather than a
//! substring a neighbouring construct could also carry.
//!
//! These read the module; they neither compile nor run one — that plumbing is
//! [`super::support`]'s, and these are re-exported through it so a guard still
//! reaches every helper at `super::support::*`.

use axle_codegen::OptLevel;

use axle_common::abi::symbol;

use axle_codegen_lowering::labels;

use super::support::{ir_at, raw_ir};
use crate::ir_counts::{self, IrCounts};

/// Whether one IR line **is** a post-call failure check: the probe of the
/// runtime slot, or the test of the tag a callee that carries its failure
/// returns.
///
/// The question both transports answer, so a guard on "does this site ask?"
/// counts both. Each needle is the line that *defines* the check and not the
/// name it defines, so the branch testing it is not counted beside it — the
/// two lines a tag site emits are one check.
pub(crate) fn is_failure_check(line: &str) -> bool {
    line.contains(&format!("call i1 @{}", symbol::HAS_EXCEPTION))
        || (line.contains(" = icmp") && line.contains(labels::LL_FAIL_GUARD))
}

/// The failure checks a whole module carries — see [`is_failure_check`].
pub(crate) fn failure_checks(ir: &str) -> usize {
    ir.lines().filter(|line| is_failure_check(line)).count()
}

/// The lines of `body` that call `symbol`, so an assertion reads one line and a
/// `declare` elsewhere in the module cannot be mistaken for a site.
pub(crate) fn call_sites(body: &str, symbol: &str) -> Vec<String> {
    body.lines()
        .filter(|line| line.contains("call ") && line.contains(symbol))
        .map(str::to_owned)
        .collect()
}

/// The basic block of `ir` holding `needle`.
///
/// Blocks are blank-line separated in the textual module, which is what makes
/// this a block and not a window: a needle that appears in the *branch* to a
/// block would otherwise be read as that block's body.
pub(crate) fn block_with<'a>(ir: &'a str, needle: &str) -> &'a str {
    ir.split("\n\n")
        .find(|b| b.contains(needle))
        .unwrap_or_else(|| panic!("no block contains `{needle}`:\n{ir}"))
}

/// The block whose label is `label` — `block_with` anchored on the `label:`
/// form, so a branch naming it is not the block itself.
pub(crate) fn block_named<'a>(ir: &'a str, label: &str) -> &'a str {
    block_with(ir, &format!("{label}:"))
}

/// The block labelled `label`, or the copy of it an inlined call leaves behind.
///
/// The inliner suffixes every block it clones (`label.i`, `label.i.i`), so the
/// `label:` form of [`block_named`] finds the block only while its function
/// stays out of line, and which side of that line a callee falls on is the
/// inliner's call, not the property a guard holds.
pub(crate) fn block_labelled<'a>(ir: &'a str, label: &str) -> &'a str {
    ir.split("\n\n")
        .find(|block| block.lines().any(|line| names_block(line, label)))
        .unwrap_or_else(|| panic!("no block is labelled `{label}`:\n{ir}"))
}

/// Whether `line` is the label of `label` or of an inlined copy of it.
fn names_block(line: &str, label: &str) -> bool {
    line.strip_prefix(label)
        .and_then(|rest| rest.split_once(':'))
        .is_some_and(|(suffix, _)| suffix.chars().all(|c| c == '.' || c == 'i'))
}

/// The body of the thunk a launch runs — `spawn_thunk_name`'s first site, the
/// one every single-launch module reaches.
pub(crate) fn spawn_thunk_body(ir: &str) -> &str {
    function_body(ir, &symbol::spawn_thunk_name(1))
}

/// The needle that finds a call to `name` in the textual IR, so a search cannot
/// match a symbol that merely starts with it.
pub(crate) fn call_needle(name: &str) -> String {
    format!("@{name}(")
}

/// Every function `define`d in `ir`, one body each — the frame a fact sits in
/// found by what it holds, so a test does not have to know which function a
/// transform left the code in.
pub(crate) fn function_bodies(ir: &str) -> Vec<String> {
    let mut bodies = Vec::new();
    let mut lines = ir.lines();
    while let Some(line) = lines.next() {
        if !line.starts_with("define") {
            continue;
        }
        let mut body = vec![line];
        body.extend(lines.by_ref().take_while(|line| *line != "}"));
        bodies.push(body.join("\n"));
    }
    bodies
}

/// The body of the function whose `define` line declares `name`, up to its
/// closing brace.
///
/// Anchored on `define ` and not on the first occurrence of the name: a call
/// site mentions it too, and a probe that sliced from there would measure a
/// different function and pass. The name must also begin a symbol, not end a
/// longer one: a bare `main(` is a substring of `@remain(`, so a match without
/// that boundary would slice the wrong function and still pass. Shared by the
/// IR-text guards, which each assert a per-function count.
pub fn function_body<'a>(ir: &'a str, name: &str) -> &'a str {
    // A name holding a `$` is printed between quotes: `@"f$machine"(`.
    let needles = [format!("{name}("), format!("{name}\"(")];
    let start = ir
        .match_indices("define ")
        .map(|(at, _)| at)
        .find(|&at| {
            let line = ir[at..].lines().next().unwrap_or_default();
            needles
                .iter()
                .flat_map(|needle| line.match_indices(needle))
                .any(|(hit, _)| at_symbol_boundary(&line[..hit]))
        })
        .unwrap_or_else(|| panic!("`{name}` is defined in the module:\n{ir}"));
    let rest = &ir[start..];
    let end = rest.find("\n}\n").map(|i| i + 2).unwrap_or(rest.len());
    &rest[..end]
}

/// Whether the text preceding a name occurrence ends at a symbol boundary —
/// `@` for a bare symbol, `"` inside the quotes of a mangled one, `.` before a
/// method — rather than mid-identifier, which is what makes `main` a false hit
/// inside `remain`.
fn at_symbol_boundary(before: &str) -> bool {
    before
        .chars()
        .next_back()
        .is_some_and(|c| !(c.is_alphanumeric() || c == '_'))
}

/// The attribute group a `declare` line names (`#N` → the text of
/// `attributes #N = { … }`), empty when the line names none.
pub(crate) fn attribute_group(ir: &str, declare: &str) -> String {
    declare
        .split_whitespace()
        .find(|token| token.starts_with('#'))
        .and_then(|id| {
            let header = format!("attributes {id} = ");
            ir.lines()
                .find_map(|l| l.trim().strip_prefix(header.as_str()))
        })
        .unwrap_or_default()
        .to_owned()
}

/// Bounds-trap call sites left in `sample` at `opt` — the figure a guard-elision
/// pair compares: a trap is either emitted or proven away.
pub(crate) fn bounds_traps_at(sample: &str, opt: OptLevel) -> usize {
    IrCounts::of(&ir_at(sample, opt)).traps
}

/// The bounded reads of `function` in `sample` that no proof discharged, in the
/// module codegen emitted — the figure a bounded-read elision pair compares: a
/// guard is either emitted or proven away.
///
/// Read before the optimiser runs, because LLVM folds a guard that a dominating
/// compare repeats, and a fold it owes to the source would pass for a proof.
/// Scoped to the reading function because the linked stdlib bodies hold ternaries
/// of their own.
pub(crate) fn unproven_reads_in(sample: &str, function: &str) -> usize {
    ir_counts::unproven_reads(function_body(&raw_ir(sample), function))
}

/// The property nodes (`!{!"llvm.loop.unroll.count", i32 8}`, as text) that the
/// `!llvm.loop` metadata on the branches of `function` carries.
///
/// A key's presence anywhere in the module says nothing about which loop holds
/// it: the stdlib bodies linked into a module carry loop metadata of their own.
/// Following the branch to its loop node scopes the question to one function.
pub(crate) fn loop_properties_in(ir: &str, function: &str) -> Vec<String> {
    function_body(ir, function)
        .lines()
        .filter_map(|line| metadata_ref(line.split_once("!llvm.loop ")?.1))
        .filter_map(|loop_id| {
            let node = metadata_definition(ir, loop_id)?;
            let properties: Vec<String> = node
                .match_indices('!')
                .filter_map(|(at, _)| metadata_ref(&node[at..]))
                .filter(|reference| *reference != loop_id)
                .filter_map(|reference| metadata_definition(ir, reference))
                .map(str::to_owned)
                .collect();
            Some(properties)
        })
        .flatten()
        .collect()
}

/// A metadata reference (`!12`) opening `text`, if one does. A metadata string
/// (`!"…"`) is not one.
fn metadata_ref(text: &str) -> Option<&str> {
    let digits = text
        .strip_prefix('!')?
        .bytes()
        .take_while(u8::is_ascii_digit)
        .count();
    (digits > 0).then(|| &text[..=digits])
}

/// What the module defines `id` as — the text after `!N = `.
fn metadata_definition<'a>(ir: &'a str, id: &str) -> Option<&'a str> {
    let head = format!("{id} = ");
    ir.lines().find_map(|line| line.strip_prefix(head.as_str()))
}
