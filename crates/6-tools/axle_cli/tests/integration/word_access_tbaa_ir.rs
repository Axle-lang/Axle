//! IR-text guard: a word access into a byte buffer carries the byte's alias
//! tag.
//!
//! The tag is what lets the optimiser keep a writer's `i64` accumulator in a
//! register across a word store; untagged, the store may alias every field.
//! It must be the *byte's* tag, the one every other access to those bytes
//! carries: a tag naming the wide type would tell the optimiser the byte reads
//! cannot see the word, which is the punning miscompile.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/arrays/word_access_roundtrip.axle";

/// The type name a `!tbaa !N` attachment on `line` resolves to.
fn tbaa_type<'a>(ir: &'a str, line: &str) -> Option<&'a str> {
    let tag = line.split("!tbaa ").nth(1)?.split([',', ' ']).next()?;
    let tag_node = ir.lines().find(|l| l.starts_with(&format!("{tag} = ")))?;
    let type_ref = tag_node.split('{').nth(1)?.split(',').next()?.trim();
    let type_node = ir
        .lines()
        .find(|l| l.starts_with(&format!("{type_ref} = ")))?;
    type_node.split('"').nth(1)
}

#[test]
fn test_word_access_carries_the_byte_alias_tag() {
    let sample = workspace_root().join(SAMPLE);
    let ir = emit_ir_raw(&sample, OptLevel::O1).expect("O1 emit of the word sample");
    let words: Vec<&str> = ir
        .lines()
        .filter(|l| {
            (l.contains("store i32") || l.contains("load i32") || l.contains("store i16"))
                && l.contains("align 1")
        })
        .collect();
    assert!(
        !words.is_empty(),
        "the sample must emit unaligned word accesses, or nothing is checked:\n{ir}"
    );
    for line in words {
        assert_eq!(
            tbaa_type(&ir, line),
            Some("axle_i8"),
            "a word access is tagged as the bytes it touches: {line}"
        );
    }
}
