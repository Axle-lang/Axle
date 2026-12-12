//! A stdlib handle class that carries the handle and nothing that uses it.
//!
//! A handle class is the Axle-side face of an FFI resource: one `handle : i64`
//! field holding what the runtime gave back, and the constructor and methods
//! that acquire, use and release it. A class left with the field alone is the
//! residue of a surface that moved — it declares the resource and offers no way
//! to open or close one, so every reader has to establish that for themselves
//! before concluding the class is dead.
//!
//! # A declaration, not a brace count
//!
//! Counting `{` against `}` finds where a class ends only until a brace sits
//! inside a string literal or a comment, and matching `fn` on a line misses a
//! method whose name is not on the line its signature starts. Here the question
//! is asked of the parsed declaration, by the compiler's own front end — the
//! same one that decides whether the file compiles.
//!
//! # What makes a field a handle
//!
//! The type, not the name. The runtime hands back an `i64`, so that is what a
//! handle is; an `i32` named `handle` is a layout slot and a different thing —
//! `axle_runtime`'s `Object` is the worked example, a marker root whose slot
//! gives the type a body and which deliberately declares no member. Keying on
//! the name alone reports it, and an allowlist entry naming `Object` would be a
//! property replaced by a list.
//!
//! An `extern "C"` class is exempt for the same kind of reason: its shape
//! belongs to the other side of the boundary, so a field with no method beside
//! it is that side's business.

use axle_ast::declaration::{ClassMember, DeclarationKind};
use axle_ast::types::AxleType;

use super::AxlePass;
use crate::axle_corpus::AxleCorpus;
use crate::report::{Finding, Report, Rule};

pub struct VestigialHandle;

/// The field name a handle carrier uses.
const HANDLE: &str = "handle";

impl AxlePass for VestigialHandle {
    fn rule(&self) -> Rule {
        Rule::VestigialHandle
    }

    fn run(&self, corpus: &AxleCorpus, report: &mut Report) {
        for file in corpus.files() {
            for decl in &file.program.declarations {
                // An `exception` carries a class body too and can hold a
                // vestigial `handle : i64` field; neither exemption reaches it
                // — an exception declares no `extern "C"` ABI, and no `when`
                // block absorbs its methods.
                let (keyword, name, members, extern_abi, when_blocks) = match &decl.kind {
                    DeclarationKind::Class(c) => (
                        "class",
                        &c.name,
                        &c.members,
                        c.extern_abi.is_some(),
                        !c.when_blocks.is_empty(),
                    ),
                    DeclarationKind::Exception(e) => {
                        ("exception", &e.name, &e.members, false, false)
                    }
                    DeclarationKind::Function(_)
                    | DeclarationKind::Variable(_)
                    | DeclarationKind::Struct(_)
                    | DeclarationKind::Trait(_)
                    | DeclarationKind::Impl(_)
                    | DeclarationKind::Enum(_)
                    | DeclarationKind::TypeAlias(_)
                    | DeclarationKind::Use(_) => continue,
                };
                if extern_abi {
                    continue;
                }
                let carries_handle = members.iter().any(|m| {
                    matches!(m, ClassMember::Field(f)
                        if f.name == HANDLE && f.field_type == AxleType::I64)
                });
                let has_a_member = members.iter().any(|m| {
                    matches!(
                        m,
                        ClassMember::Method(_)
                            | ClassMember::Constructor(_)
                            | ClassMember::Destructor(_)
                    )
                }) || when_blocks;
                if !carries_handle || has_a_member {
                    continue;
                }
                report.push(Finding {
                    rule: Rule::VestigialHandle,
                    file: file.path.clone(),
                    line: 0,
                    found: format!("{keyword} {name}"),
                    remedy: "a declaration that carries a handle declares the resource \
                             and the operations on it; with neither a constructor nor a \
                             method there is no way to open or release one, so either the \
                             surface is missing or the field is vestigial"
                        .to_string(),
                });
            }
        }
    }
}
