//! codeLens: a reference-count lens per function, a declarer-count
//! lens per class/trait, resolved lazily with a showReferences command.

use tower_lsp::lsp_types::{CodeLens, Url};

use axle_lsp::analysis::analyze_once;
use axle_lsp::code_lens;
use axle_lsp::document::Document;

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

fn uri() -> Url {
    Url::parse("file:///tmp/scratch.axle").unwrap()
}

#[test]
fn test_code_lens_counts_function_references() {
    // `foo` is called twice.
    let src = "fn foo() : i32 { return 1; }\nfn main() : i32 { return foo() + foo(); }\n";
    let doc = doc_with(src);
    let lenses = code_lens::code_lens(&doc, &uri());
    assert!(!lenses.is_empty(), "expected code lenses");

    // Resolve the lens sitting on `foo`'s line (line 0).
    let foo_lens = lenses
        .iter()
        .find(|l| l.range.start.line == 0)
        .cloned()
        .expect("a lens on foo");
    let resolved = code_lens::resolve(&doc, &uri(), foo_lens);
    let cmd = resolved.command.expect("resolved command");
    assert_eq!(cmd.title, "2 references", "got {:?}", cmd.title);
    assert_eq!(cmd.command, "editor.action.showReferences");
}

#[test]
fn test_code_lens_counts_declarers() {
    let src =
        "class Animal { n : i32 }\nclass Dog extends Animal { a : i32 }\nfn main() : i32 { return 0; }\n";
    let doc = doc_with(src);
    let lenses = code_lens::code_lens(&doc, &uri());
    // The lens on `Animal` (line 0) resolves to one declarer (Dog).
    let animal_lens = lenses
        .iter()
        .filter(|l| l.range.start.line == 0)
        .cloned()
        .find_map(|l| {
            let r = code_lens::resolve(&doc, &uri(), l);
            r.command.filter(|c| c.title.contains("declarer"))
        })
        .expect("a declarer lens on Animal");
    assert_eq!(
        animal_lens.title, "1 declarer",
        "got {:?}",
        animal_lens.title
    );
}

#[test]
fn test_code_lens_counts_instance_method_references() {
    // `at` is an instance method called once (`b.at(1)`). Instance-method
    // calls lower to `HirCallTarget::Method`, so a lens keyed on the bare
    // function id matches zero call sites and reads "no references".
    let src = "class Board {\n    w : i32\n    fn at(self, x : i32) : i32 { return self.w + x; }\n}\nfn helper(b : Board) : i32 { return b.at(1); }\n";
    let doc = doc_with(src);
    let lenses = code_lens::code_lens(&doc, &uri());
    // The `at` method header sits on line 2.
    let at_lens = lenses
        .iter()
        .find(|l| l.range.start.line == 2)
        .cloned()
        .expect("a lens on the `at` method");
    let resolved = code_lens::resolve(&doc, &uri(), at_lens);
    let cmd = resolved.command.expect("resolved command");
    assert_eq!(cmd.title, "1 reference", "instance-method refs must count");
}

#[test]
fn test_code_lens_far_method_anchors_on_its_own_line() {
    // A method whose declaration sits past the name-recovery window falls
    // back to the class span (every method shares it) and stacks on the
    // class line; it must anchor on its own line instead. The padding pushes
    // `far` well past 256 bytes from the class header.
    let pad = format!(
        "fn pad(self) : i32 {{ return {}; }}",
        vec!["1"; 120].join(" + ")
    );
    let src = format!(
        "class Big {{\n    w : i32\n    {}\n    fn far(self, x : i32) : i32 {{ return self.w + x; }}\n}}\n",
        pad
    );
    let far_line = src[..src.find("fn far").unwrap()].matches('\n').count() as u32;
    let doc = doc_with(&src);
    let lenses = code_lens::code_lens(&doc, &uri());
    let is_refs = |l: &CodeLens| {
        l.data
            .as_ref()
            .and_then(|d| d.get("k"))
            .and_then(|v| v.as_str())
            == Some("refs")
    };
    assert!(
        lenses
            .iter()
            .any(|l| l.range.start.line == far_line && is_refs(l)),
        "the far method's refs lens must anchor on its own line {far_line}"
    );
    // No method refs lens may pile onto the class line (line 0).
    let on_class = lenses
        .iter()
        .filter(|l| l.range.start.line == 0 && is_refs(l))
        .count();
    assert_eq!(
        on_class, 0,
        "method refs lenses must not stack on the class line"
    );
}

const GENERIC_BOX: &str = "class Box<T> {
    pub v : T;
    constructor(v : T) { self.v = v; }
    pub fn get(self) : T { return self.v; }
}
fn main() : i32 {
    let a : Box<i32> = new Box<i32>(7);
    let b : Box<i64> = new Box<i64>(8);
    return a.get() + 0;
}
";

/// A generic class instantiated twice holds its methods and itself once per
/// instance, all on the declaration's span: the editor must still show one lens
/// of each kind over each declaration, not one per instance.
#[test]
fn test_code_lens_generic_instances_share_one_lens_per_declaration() {
    let doc = doc_with(GENERIC_BOX);
    let lenses = code_lens::code_lens(&doc, &uri());
    let mut per_site = std::collections::HashMap::new();
    for lens in &lenses {
        let kind = lens
            .data
            .as_ref()
            .and_then(|d| d.get("k"))
            .and_then(|k| k.as_str())
            .unwrap_or("?")
            .to_string();
        *per_site
            .entry((kind, lens.range.start.line, lens.range.start.character))
            .or_insert(0u32) += 1;
    }
    assert!(!per_site.is_empty(), "expected lenses");
    let crowded: Vec<_> = per_site.iter().filter(|(_, n)| **n > 1).collect();
    assert!(
        crowded.is_empty(),
        "a declaration carries one lens per kind, found {crowded:?}"
    );
}

/// The lens over a generic's method counts the calls of every instance.
#[test]
fn test_code_lens_generic_method_counts_the_uses_of_every_instance() {
    let source = GENERIC_BOX.replace("return a.get() + 0;", "b.get(); return a.get();");
    let doc = doc_with(&source);
    let line = source
        .lines()
        .position(|line| line.contains("fn get"))
        .expect("the method") as u32;
    let lens = code_lens::code_lens(&doc, &uri())
        .into_iter()
        .find(|lens| lens.range.start.line == line)
        .expect("a lens over the method");
    let command = code_lens::resolve(&doc, &uri(), lens).command;
    assert_eq!(command.expect("a command").title, "2 references");
}
