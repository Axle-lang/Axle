//! What a multiversion copy costs the program around it, read off the emitted IR.
//!
//! A copy earns its place by running a hot loop at a wider level; it costs a
//! switch and a call wherever it is entered. Three invariants keep that trade
//! from reversing, each held over every multiversion sample:
//!
//! - **No call into a copy sits inside a loop of a body that is no copy.** A
//!   caller that loops and enters a copy each pass pays the level test and an
//!   opaque call per iteration, which the build without multiversioning folded
//!   away.
//! - **A copy never steps down a level for a callee that has a copy.** A call
//!   from a copy to the original body of a function that also has that copy
//!   runs the callee at the build's level.
//! - **A copy called from a loop of another copy is demanded inline**, because
//!   a call the inliner cannot see through inside a hot loop is the cost the
//!   copy was made to avoid.
//!
//! The control is the loop finder itself: it is held on hand-written IR, so a
//! finder that reported no loops could not make the three pass in silence.

use std::collections::{HashMap, HashSet};

use axle_codegen::OptLevel;

use super::simd_multiversion_ir::{
    definition, is_copy_header, original_definitions, COPY_SUFFIX, V4_COPY_SUFFIX,
};
use super::support::{emit_ir_raw_for_cpu, workspace_root};

/// Every sample whose module carries copies.
const SAMPLES: [&str; 7] = [
    "tests/samples/compile_pass/simd/multiversion_copy_agrees.axle",
    "tests/samples/compile_pass/simd/multiversion_outlined_loop_agrees.axle",
    "tests/samples/compile_pass/simd/multiversion_method_and_throwing_loop_agree.axle",
    "tests/samples/compile_pass/simd/multiversion_entry_and_inner_copies.axle",
    "tests/samples/compile_pass/simd/multiversion_rematerialised_splat_agrees.axle",
    "tests/samples/compile_pass/simd/multiversion_v4_tier_agrees.axle",
    "tests/samples/compile_pass/simd/multiversion_inlined_callee_agrees.axle",
];

/// The attribute LLVM reads as "inline this call whatever it costs".
const ALWAYS_INLINE: &str = "alwaysinline";

/// The attribute LLVM reads as "never inline this call".
const NEVER_INLINE: &str = "noinline";

/// The label the first block of a definition carries when the IR names none.
const ENTRY_LABEL: &str = "entry";

/// One basic block: its label, its successors and its call targets.
struct Block {
    label: String,
    successors: Vec<String>,
    callees: Vec<String>,
}

/// A label or a callee as the IR spells it, quotes and sigil removed.
fn bare(name: &str) -> String {
    name.trim_start_matches(['%', '@'])
        .trim_matches('"')
        .to_string()
}

/// The labels a line branches to: every `label %x`.
fn branch_targets(line: &str) -> Vec<String> {
    line.match_indices("label %")
        .map(|(at, marker)| {
            let rest = &line[at + marker.len()..];
            let end = rest
                .find(|c: char| c == ',' || c == ']' || c.is_whitespace())
                .unwrap_or(rest.len());
            bare(&rest[..end])
        })
        .collect()
}

/// The symbol a `call` or `invoke` line enters, when it names one.
fn callee(line: &str) -> Option<String> {
    let trimmed = line.trim_start();
    let is_call = trimmed.contains("call ") || trimmed.contains("invoke ");
    if !is_call {
        return None;
    }
    let at = trimmed.find('@')?;
    let rest = &trimmed[at + 1..];
    let end = rest.find('(')?;
    Some(bare(&rest[..end]))
}

/// The blocks of one definition, in order.
fn blocks_of(definition: &str) -> Vec<Block> {
    let mut blocks = vec![Block {
        label: ENTRY_LABEL.to_string(),
        successors: Vec::new(),
        callees: Vec::new(),
    }];

    for line in definition.lines().skip(1) {
        let code = line.split(';').next().unwrap_or_default().trim_end();
        let is_label = !line.starts_with(char::is_whitespace) && code.ends_with(':');
        if is_label {
            blocks.push(Block {
                label: bare(code.trim_end_matches(':')),
                successors: Vec::new(),
                callees: Vec::new(),
            });
            continue;
        }
        let current = blocks.last_mut().expect("the entry block is always there");
        current.successors.extend(branch_targets(line));
        current.callees.extend(callee(line));
    }
    blocks
}

/// The labels of the blocks that lie on a cycle: a block that can reach itself.
fn loop_labels(blocks: &[Block]) -> HashSet<String> {
    let edges: HashMap<&str, &Vec<String>> = blocks
        .iter()
        .map(|block| (block.label.as_str(), &block.successors))
        .collect();

    let reaches_itself = |start: &str| {
        let mut seen: HashSet<&str> = HashSet::new();
        let mut pending: Vec<&str> = edges
            .get(start)
            .map(|targets| targets.iter().map(String::as_str).collect())
            .unwrap_or_default();

        while let Some(label) = pending.pop() {
            if label == start {
                return true;
            }
            if !seen.insert(label) {
                continue;
            }
            if let Some(targets) = edges.get(label) {
                pending.extend(targets.iter().map(String::as_str));
            }
        }
        false
    };

    blocks
        .iter()
        .filter(|block| reaches_itself(&block.label))
        .map(|block| block.label.clone())
        .collect()
}

/// The callees entered from inside a loop of `definition`.
fn callees_in_loops(definition: &str) -> Vec<String> {
    let blocks = blocks_of(definition);
    let looping = loop_labels(&blocks);

    blocks
        .iter()
        .filter(|block| looping.contains(&block.label))
        .flat_map(|block| block.callees.iter().cloned())
        .collect()
}

fn is_copy_symbol(name: &str) -> bool {
    name.ends_with(COPY_SUFFIX) || name.ends_with(V4_COPY_SUFFIX)
}

/// The symbol a definition header defines.
fn defined_name(definition: &str) -> String {
    let header = definition.lines().next().unwrap_or_default();
    let at = header.find('@').expect("a definition names its symbol");
    let rest = &header[at + 1..];
    bare(&rest[..rest.find('(').expect("a definition has parameters")])
}

fn ir_of(sample: &str) -> String {
    emit_ir_raw_for_cpu(&workspace_root().join(sample), OptLevel::O2, None)
        .unwrap_or_else(|_| panic!("{sample} must compile"))
}

/// Every definition of `ir`, header included.
fn definitions_of(ir: &str) -> Vec<&str> {
    ir.match_indices("define ")
        .filter_map(|(start, _)| {
            let rest = &ir[start..];
            let end = rest.find("\n}")?;
            Some(&rest[..end])
        })
        .collect()
}

/// The labels carry the `; preds = ...` comment LLVM prints after them, which the
/// finder must read past.
const HAND_WRITTEN_LOOP: &str = "define void @looped(i32 %n) {
  br label %header
header:                                           ; preds = %body, %0
  %done = icmp eq i32 %n, 0
  br i1 %done, label %exit, label %body
body:                                             ; preds = %header
  call void @inner$v3(i32 %n)
  br label %header
exit:                                             ; preds = %header
  call void @after()
  ret void
}";

#[test]
fn test_loop_finder_names_the_blocks_on_a_cycle_and_only_those() {
    let blocks = blocks_of(HAND_WRITTEN_LOOP);
    let looping = loop_labels(&blocks);

    assert!(
        looping.contains("header") && looping.contains("body"),
        "{looping:?}"
    );
    assert!(
        !looping.contains("exit") && !looping.contains(ENTRY_LABEL),
        "{looping:?}"
    );
}

#[test]
fn test_loop_finder_reports_the_callee_in_the_loop_and_not_the_one_after_it() {
    let callees = callees_in_loops(HAND_WRITTEN_LOOP);

    assert_eq!(callees, vec!["inner$v3".to_string()]);
}

#[test]
fn test_samples_carry_copies_and_entries_for_the_invariants_to_read() {
    let mut copies = 0;
    let mut entries = 0;
    let mut looping_blocks = 0;

    for sample in SAMPLES {
        let ir = ir_of(sample);
        copies += definitions_of(&ir)
            .iter()
            .filter(|definition| is_copy_header(definition.lines().next().unwrap_or_default()))
            .count();
        entries += original_definitions(&ir)
            .iter()
            .filter(|definition| {
                blocks_of(definition)
                    .iter()
                    .flat_map(|block| block.callees.iter())
                    .any(|callee| is_copy_symbol(callee))
            })
            .count();
        looping_blocks += definitions_of(&ir)
            .iter()
            .map(|definition| loop_labels(&blocks_of(definition)).len())
            .sum::<usize>();
    }

    assert!(
        copies > 0,
        "no sample defines a copy: the invariants would read nothing"
    );
    assert!(
        entries > 0,
        "no original body enters a copy: the first invariant would read nothing"
    );
    assert!(
        looping_blocks > 0,
        "the loop finder sees no loop in any sample: the invariants would read nothing"
    );
}

#[test]
fn test_no_original_body_enters_a_copy_from_inside_a_loop() {
    for sample in SAMPLES {
        let ir = ir_of(sample);

        for body in original_definitions(&ir) {
            let entered: Vec<String> = callees_in_loops(body)
                .into_iter()
                .filter(|callee| is_copy_symbol(callee))
                .collect();

            assert!(
                entered.is_empty(),
                "{sample}: `{}` enters {entered:?} on every pass of a loop, paying the level test \
                 and an opaque call each time",
                defined_name(body)
            );
        }
    }
}

#[test]
fn test_a_copy_never_steps_down_to_a_callee_that_has_the_same_copy() {
    for sample in SAMPLES {
        let ir = ir_of(sample);
        let defined: HashSet<String> = definitions_of(&ir)
            .iter()
            .map(|d| defined_name(d))
            .collect();

        for body in definitions_of(&ir) {
            let name = defined_name(body);
            let Some(suffix) = [COPY_SUFFIX, V4_COPY_SUFFIX]
                .into_iter()
                .find(|suffix| name.ends_with(suffix))
            else {
                continue;
            };

            for callee in blocks_of(body)
                .iter()
                .flat_map(|block| block.callees.iter())
            {
                let same_level_copy = format!("{callee}{suffix}");
                assert!(
                    !defined.contains(&same_level_copy),
                    "{sample}: `{name}` calls `{callee}` although `{same_level_copy}` exists"
                );
            }
        }
    }
}

#[test]
fn test_a_copy_called_from_a_copys_loop_is_demanded_inline() {
    for sample in SAMPLES {
        let ir = ir_of(sample);

        for body in definitions_of(&ir) {
            let caller = defined_name(body);
            if !is_copy_symbol(&caller) {
                continue;
            }

            for callee in callees_in_loops(body) {
                let hot_copy = is_copy_symbol(&callee) && callee != caller;
                if !hot_copy {
                    continue;
                }
                let target = definition(&ir, &format!("@\"{callee}\"("))
                    .or_else(|| definition(&ir, &format!("@{callee}(")))
                    .unwrap_or_else(|| {
                        panic!("{sample}: `{caller}` calls `{callee}`, defined nowhere")
                    });
                let header = target.lines().next().unwrap_or_default();
                let attribute = header
                    .rsplit_once(" #")
                    .map(|(_, id)| {
                        id.chars()
                            .take_while(char::is_ascii_digit)
                            .collect::<String>()
                    })
                    .and_then(|id| {
                        ir.lines()
                            .find(|line| line.starts_with(&format!("attributes #{id} = ")))
                    })
                    .unwrap_or_default();

                // A callee the program forbids to inline (`@inline(never)`) is
                // the author's choice, not a cost the build failed to remove.
                if attribute.contains(NEVER_INLINE) {
                    continue;
                }
                assert!(
                    header.contains(ALWAYS_INLINE) || attribute.contains(ALWAYS_INLINE),
                    "{sample}: `{caller}` loops over a call to `{callee}`, which is not inlined"
                );
            }
        }
    }
}
