//! CONV-016 — an id or a position is carried by its type, never by a bare integer.
//!
//! A `TypeId` and a `FieldIndex` handed around as two `u32` swap without a word from
//! the compiler, and the address computed from the swap belongs to another field. The
//! types that prevent it are declared in `axle_hir_core::{ids, positions}`.
//!
//! Asked of what a declaration **says**: a field or a parameter whose name announces an
//! id of the HIR (`class_id`, `field_index`, `fids`) and whose type is an integer, alone
//! or inside `Option`, `Vec`, a set, a slice or a reference.
//!
//! What the rule leaves alone:
//!
//! - `next_local_id`: the watermark an allocator starts from is a count;
//! - `argument_index`, `block_id`: no type is declared for those domains;
//! - a kernel, which numbers the nodes of a graph and knows no HIR;
//! - a test helper, which takes the digits its fixtures are written with.
//!
//! Entry: the corpus. Exit: one finding per declaration.

use syn::visit::{self, Visit};
use syn::{GenericArgument, PathArguments, Type};

use super::scope::ID_CARRIERS;
use super::{impl_item_is_test_gated, item_is_test_gated, line_of, Pass};
use crate::corpus::Corpus;
use crate::report::{Finding, Report, Rule};

/// What the last word of a name says it holds.
const ID_WORDS: [&str; 5] = ["id", "ids", "idx", "index", "indices"];

/// The things of the HIR an id or a position type is declared for.
const DOMAINS: [&str; 13] = [
    "type", "class", "trait", "function", "fn", "method", "field", "variant", "local", "param",
    "string", "global", "node",
];

/// Ids written with their initial alone.
const SHORT_NAMES: [&str; 10] = [
    "tid", "fid", "mid", "lid", "pid", "tids", "fids", "mids", "lids", "pids",
];

const INTEGERS: [&str; 4] = ["u32", "u64", "usize", "i64"];

pub struct BareId;

impl Pass for BareId {
    fn rule(&self) -> Rule {
        Rule::BareId
    }

    fn run(&self, corpus: &Corpus, report: &mut Report) {
        for file in corpus.production() {
            if !ID_CARRIERS.covers(file) {
                continue;
            }
            let mut walk = Walk { found: Vec::new() };
            walk.visit_file(&file.ast);
            for bare in walk.found {
                report.push(Finding {
                    rule: Rule::BareId,
                    file: file.path.clone(),
                    line: bare.line,
                    found: format!(
                        "`{}` holds an id or a position as a bare integer",
                        bare.name
                    ),
                    remedy: "give it the type of its domain, from `axle_hir_core::ids` or \
                             `axle_hir_core::positions`. A number that counts something else \
                             wants a name that says what it counts"
                        .to_string(),
                });
            }
        }
    }
}

/// A declaration the rule refuses.
struct BareDeclaration {
    name: String,
    line: usize,
}

struct Walk {
    found: Vec<BareDeclaration>,
}

impl Walk {
    fn judge(&mut self, name: &syn::Ident, ty: &Type) {
        let spelled = name.to_string();
        if announces_an_id(&spelled) && holds_an_integer(ty) {
            self.found.push(BareDeclaration {
                name: spelled,
                line: line_of(name.span()),
            });
        }
    }
}

impl<'ast> Visit<'ast> for Walk {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if !item_is_test_gated(item) {
            visit::visit_item(self, item);
        }
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        if !impl_item_is_test_gated(item) {
            visit::visit_impl_item(self, item);
        }
    }

    fn visit_field(&mut self, field: &'ast syn::Field) {
        if let Some(name) = &field.ident {
            self.judge(name, &field.ty);
        }
        visit::visit_field(self, field);
    }

    /// A parameter, or a `let` that writes its type.
    fn visit_pat_type(&mut self, typed: &'ast syn::PatType) {
        if let syn::Pat::Ident(name) = &*typed.pat {
            self.judge(&name.ident, &typed.ty);
        }
        visit::visit_pat_type(self, typed);
    }
}

/// `true` for a name that says it holds an id or a position of the HIR.
fn announces_an_id(name: &str) -> bool {
    if SHORT_NAMES.contains(&name) {
        return true;
    }
    let mut words = name.rsplit('_');
    let is_id = words.next().is_some_and(|last| ID_WORDS.contains(&last));
    let of_the_hir = words.next().is_some_and(|domain| DOMAINS.contains(&domain));

    is_id && of_the_hir && !name.starts_with("next_")
}

/// `true` for an integer, and for a collection or a reference holding one.
fn holds_an_integer(ty: &Type) -> bool {
    match ty {
        Type::Reference(reference) => holds_an_integer(&reference.elem),
        Type::Slice(slice) => holds_an_integer(&slice.elem),
        Type::Array(array) => holds_an_integer(&array.elem),
        Type::Path(named) => named.path.segments.last().is_some_and(|last| {
            INTEGERS.iter().any(|integer| last.ident == integer) || first_argument_is_one(last)
        }),
        _ => false,
    }
}

/// The first argument alone: `HashMap<u32, T>` is keyed by it, and the value of a map
/// from an id to a number is not the id.
fn first_argument_is_one(segment: &syn::PathSegment) -> bool {
    let PathArguments::AngleBracketed(arguments) = &segment.arguments else {
        return false;
    };
    match arguments.args.first() {
        Some(GenericArgument::Type(inner)) => holds_an_integer(inner),
        _ => false,
    }
}
