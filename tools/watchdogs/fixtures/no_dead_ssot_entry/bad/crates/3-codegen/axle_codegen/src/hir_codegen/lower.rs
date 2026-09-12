//! Fixture consumer: names one label and one message.

use crate::error::msg;
use crate::labels;

fn emit() -> (&'static str, &'static str) {
    (labels::LL_EMITTED_BLOCK, msg::REACHED_CODEGEN)
}
