//! Layer: L4 — Handlers.
//!
//! The artefact kinds `axle_build` can produce, read from the request's `emit`
//! before anything is compiled or written, so a bad spelling never leaves a
//! sandbox directory behind.
//!
//! Entry: `EmitKind::of_args`. Exit: a kind, or a sentence naming the value.

use std::env::consts;

use serde_json::Value;

/// What `axle_build` can emit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EmitKind {
    /// A linked native executable.
    Binary,
    /// A relocatable object file.
    Object,
    /// LLVM bitcode.
    Bitcode,
}

impl EmitKind {
    /// The request's `emit`: absent is a linked binary, any other shape or
    /// spelling is refused.
    pub(super) fn of_args(args: &Value) -> Result<Self, String> {
        match args.get("emit") {
            None | Some(Value::Null) => Ok(Self::Binary),
            Some(Value::String(label)) => match label.as_str() {
                "binary" => Ok(Self::Binary),
                "object" => Ok(Self::Object),
                "bitcode" => Ok(Self::Bitcode),
                other => Err(format!(
                    "unknown emit `{other}` (expected: binary | object | bitcode)"
                )),
            },
            Some(other) => Err(format!(
                "`emit` must be a string (binary | object | bitcode), got {other}"
            )),
        }
    }

    /// The spelling the request uses, echoed in the answer.
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Binary => "binary",
            Self::Object => "object",
            Self::Bitcode => "bitcode",
        }
    }

    /// The suffix of a generated artefact of this kind.
    pub(super) fn extension(self) -> &'static str {
        match self {
            Self::Binary => consts::EXE_SUFFIX,
            Self::Object => match cfg!(windows) {
                true => ".obj",
                false => ".o",
            },
            Self::Bitcode => ".bc",
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn test_emit_kind_absent_is_a_binary_and_each_spelling_round_trips() {
        assert_eq!(EmitKind::of_args(&json!({})), Ok(EmitKind::Binary));
        for kind in [EmitKind::Binary, EmitKind::Object, EmitKind::Bitcode] {
            let read = EmitKind::of_args(&json!({ "emit": kind.label() }));
            assert_eq!(read, Ok(kind));
        }
    }

    #[test]
    fn test_emit_kind_unknown_spelling_and_wrong_type_are_refused() {
        let spelled = EmitKind::of_args(&json!({"emit": "exe"})).expect_err("unknown spelling");
        assert!(spelled.contains("`exe`"), "{spelled}");
        assert!(EmitKind::of_args(&json!({"emit": 3})).is_err());
    }
}
