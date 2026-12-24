//! The word accesses: `getU32BE(buf, i)`, `setU64LE(buf, i, value)` and siblings.
//!
//! Sema hands the builtin the length of the buffer too. The author never writes
//! it, so it is not part of what is shown.

use axle_common::word::ByteOrder;
use axle_common::word_access::{WordGuard, WordIntrinsic, WordOp};

use super::Operation;

pub(super) fn describe(word: &WordIntrinsic) -> Operation {
    Operation {
        signature: signature(word),
        description: format!("{} {}", effect(word), guard(word)),
    }
}

fn signature(word: &WordIntrinsic) -> String {
    let name = word.surface;
    let value = value_type(word);
    match word.access.op {
        WordOp::Get => format!("fn {name}(buf: u8[], i: i64) : {value}"),
        WordOp::Set => format!("fn {name}(mut buf: u8[], i: i64, value: {value}) : void"),
    }
}

fn value_type(word: &WordIntrinsic) -> String {
    format!("u{}", word.access.width.bits())
}

fn effect(word: &WordIntrinsic) -> String {
    let bytes = word.access.width.bytes();
    let value = value_type(word);
    let order = match word.access.order {
        ByteOrder::Little => "least significant byte first (little-endian)",
        ByteOrder::Big => "most significant byte first (big-endian)",
    };
    match word.access.op {
        WordOp::Get => {
            format!(
                "Reads the {bytes} bytes of `buf` starting at byte `i` as one `{value}`, {order}."
            )
        }
        WordOp::Set => {
            format!("Writes `value` into the {bytes} bytes of `buf` starting at byte `i`, {order}.")
        }
    }
}

fn guard(word: &WordIntrinsic) -> String {
    let bytes = word.access.width.bytes();
    match word.access.guard {
        WordGuard::Checked => {
            format!("The program stops unless all {bytes} bytes lie inside the buffer.")
        }
        WordGuard::Unchecked => format!(
            "Nothing checks the index: the caller guarantees that all {bytes} bytes lie inside \
             the buffer. Allowed only in `unsafe`."
        ),
    }
}

#[cfg(test)]
mod tests {
    use axle_common::word_access::{by_surface, WORD_INTRINSICS};

    use super::*;

    fn described(surface: &str) -> Operation {
        describe(by_surface(surface).expect("the table holds this access"))
    }

    #[test]
    fn test_describe_read_names_its_buffer_its_index_and_its_order() {
        let read = described("getU64LE");
        assert_eq!(read.signature, "fn getU64LE(buf: u8[], i: i64) : u64");
        assert!(read.description.contains("8 bytes"));
        assert!(read.description.contains("little-endian"));
    }

    #[test]
    fn test_describe_write_takes_a_mut_buffer_and_the_value() {
        let write = described("setU32BE");
        assert_eq!(
            write.signature,
            "fn setU32BE(mut buf: u8[], i: i64, value: u32) : void"
        );
        assert!(write.description.contains("big-endian"));
    }

    /// The one difference that can corrupt memory is the one the text must state.
    #[test]
    fn test_describe_every_unchecked_access_says_who_checks() {
        for word in &WORD_INTRINSICS {
            let unchecked = word.access.guard == WordGuard::Unchecked;
            assert_eq!(
                describe(word).description.contains("`unsafe`"),
                unchecked,
                "{}",
                word.surface
            );
        }
    }
}
