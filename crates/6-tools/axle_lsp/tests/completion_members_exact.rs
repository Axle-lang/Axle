//! `completion::members` — exact member sets for `receiver.` completion.
//!
//! Each test asserts the *complete* item list (not just "contains"), so a
//! filtered-out member, a wrongly-kinded item, or a leaked static/internal
//! symbol makes the assertion fail rather than silently pass.

use tower_lsp::lsp_types::{CompletionItem, CompletionItemKind, Position};

use axle_lsp::analysis::analyze_once;
use axle_lsp::completion;
use axle_lsp::document::Document;

const PATH: &str = "/tmp/scratch.axle";

fn doc_with(src: &str) -> Document {
    let mut d = Document::new(src, 1);
    d.report = Some(analyze_once(src, PATH));
    d
}

/// `Position` of the cursor right after `needle` in `src` (multi-line safe).
fn pos_after(src: &str, needle: &str) -> Position {
    let idx = src.find(needle).expect("needle present") + needle.len();
    let prefix = &src[..idx];
    let line = prefix.matches('\n').count() as u32;
    let col = prefix.rsplit('\n').next().unwrap().chars().count() as u32;
    Position::new(line, col)
}

/// `(label, kind, detail)` triples, sorted by label so the assertion is
/// independent of the underlying enumeration order.
fn sorted_triples(
    items: &[CompletionItem],
) -> Vec<(String, Option<CompletionItemKind>, Option<String>)> {
    let mut v: Vec<_> = items
        .iter()
        .map(|i| (i.label.clone(), i.kind, i.detail.clone()))
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

#[test]
fn test_member_completion_plain_class_fields_and_instance_method_exact() {
    // Two fields, one instance method (`self` receiver), one static method.
    // The static method must not be proposed on an instance receiver.
    let src = "class Point {\n  \
                 x : i32,\n  \
                 y : i32,\n  \
                 constructor() { self.x = 0; self.y = 0; }\n  \
                 fn norm(self) : i32 { return 0; }\n  \
                 static fn origin() : Point { return new Point(); }\n\
               }\n\
               fn main() : void {\n  \
                 let mut p = new Point();\n  \
                 let mut q = p.x;\n\
               }\n";
    let doc = doc_with(src);
    let items = completion::items(&doc, pos_after(src, "p."), false);
    let got = sorted_triples(&items);
    assert_eq!(
        got,
        vec![
            (
                "norm".to_string(),
                Some(CompletionItemKind::METHOD),
                Some("fn Point.norm() : i32".to_string())
            ),
            (
                "x".to_string(),
                Some(CompletionItemKind::FIELD),
                Some("i32".to_string())
            ),
            (
                "y".to_string(),
                Some(CompletionItemKind::FIELD),
                Some("i32".to_string())
            ),
        ],
        "exact instance member set for Point, got {got:?}"
    );
}

#[test]
fn test_member_completion_inherits_instance_method_from_base_class() {
    // `Animal` declares no fields, so the derived class's own (sema-
    // flattened) field list carries nothing to double-count; `speak` is
    // inherited and must appear exactly once, `create` (static) must not
    // appear at all.
    let src = "class Animal {\n  \
                 fn speak(self) : string { return \"...\"; }\n  \
                 static fn create() : Animal { return new Animal(); }\n\
               }\n\
               class Dog : Animal { bark : bool }\n\
               fn main() : void {\n  \
                 let d = new Dog();\n  \
                 let mut q = d.bark;\n\
               }\n";
    let doc = doc_with(src);
    let items = completion::items(&doc, pos_after(src, "d."), false);
    let got = sorted_triples(&items);
    assert_eq!(
        got,
        vec![
            (
                "bark".to_string(),
                Some(CompletionItemKind::FIELD),
                Some("bool".to_string())
            ),
            (
                "speak".to_string(),
                Some(CompletionItemKind::METHOD),
                Some("fn Animal.speak() : string".to_string())
            ),
        ],
        "Dog must inherit `speak` once and never propose the static `create`, got {got:?}"
    );
}

#[test]
fn test_member_completion_trait_default_method_exact() {
    // `Dog` mixes in `Greet` without overriding its default-bodied
    // `hello` — the trait's own method surfaces exactly once.
    let src = "trait Greet {\n  \
                 fn hello(self) : string { return \"hi\"; }\n\
               }\n\
               class Dog : Greet { bark : bool }\n\
               fn main() : void {\n  \
                 let d = new Dog();\n  \
                 let mut q = d.bark;\n\
               }\n";
    let doc = doc_with(src);
    let items = completion::items(&doc, pos_after(src, "d."), false);
    let got = sorted_triples(&items);
    assert_eq!(
        got,
        vec![
            (
                "bark".to_string(),
                Some(CompletionItemKind::FIELD),
                Some("bool".to_string())
            ),
            (
                "hello".to_string(),
                Some(CompletionItemKind::METHOD),
                Some("() : string".to_string())
            ),
        ],
        "Dog must propose the mixed-in trait method `hello` exactly once, got {got:?}"
    );
}
