//! Fixture consumer: names both labels and the message.

use crate::error::msg;
use crate::labels;

fn emit(i: usize) -> (&'static str, String, &'static str) {
    (
        labels::LL_EMITTED_BLOCK,
        labels::ll_indexed_block(i),
        msg::REACHED_CODEGEN,
    )
}
