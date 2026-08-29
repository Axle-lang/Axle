//! The per-file rendering must hand the lexer exactly what the merged
//! text hands it.
//!
//! [`merge`](axle_project::merge) removes a suppressed `use` line and a
//! module-alias qualifier, which shifts every byte after them.
//! [`unit`](axle_project::unit) blanks the same ranges to spaces so the
//! offsets survive, which is what lets a span point into the file the
//! author wrote. The two rewrites are meant to be indistinguishable to
//! the lexer, and only the token stream can say so: comparing the text
//! would report the whitespace, and comparing nothing is what a green
//! build already does.

use std::fs;
use std::path::PathBuf;
use std::process;

use axle_diagnostics::SourceId;
use axle_lexer::Token;
use axle_project::ports::ActivePorts;
use axle_project::{compilation_unit, disk_read, merge, model};

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("axle_equiv_{}_{}", process::id(), tag));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).expect("create scratch src");
    fs::write(
        dir.join("axle.toml"),
        "[package]\nname = \"equiv\"\nversion = \"0.1.0\"\n",
    )
    .expect("write manifest");
    dir
}

/// `Eof` is dropped: the real pipeline parses each file and appends the
/// declarations, so one terminator per file is the shape, not a
/// divergence.
fn tokens(source: &str) -> Vec<Token> {
    let (spanned, _) = axle_lexer::tokenize_recovering(source, SourceId::ANONYMOUS);
    spanned
        .into_iter()
        .map(|t| t.token)
        .filter(|t| *t != Token::Eof)
        .collect()
}

/// Write `files` under `src/`, render the unit both ways, and assert the
/// lexer cannot tell them apart.
fn assert_same_token_stream(tag: &str, files: &[(&str, &str)]) {
    let root = scratch(tag);
    for (name, body) in files {
        let path = root.join("src").join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create module dir");
        }
        fs::write(&path, body).expect("write module");
    }
    let entry = root.join("src/main.axle");

    let (merged, _) = merge::resolve(&entry, &ActivePorts::default()).expect("merge resolves");
    // Both consumers of the per-file model, against the one text the
    // build produces today: the editor's builder, and the build's own.
    let lsp = compilation_unit(&model::discover(&entry), &[], &disk_read).expect("lsp unit");
    let built = axle_project::unit(&entry, &ActivePorts::default()).expect("build unit");
    assert_eq!(
        built.files.iter().map(|f| &f.path).collect::<Vec<_>>(),
        lsp.iter().map(|f| &f.path).collect::<Vec<_>>(),
        "`{tag}`: the two builders disagree on the file set or its order"
    );
    let unit = built.files;

    // The blanking preserves every byte offset, which is the whole reason
    // a span can point into the file the author wrote. Nothing else in
    // the tree holds this, and a drift has no other symptom: every span
    // in the file shifts and the compiler names the wrong line.
    for f in &unit {
        assert_eq!(
            f.original.len(),
            f.sema_source.len(),
            "`{tag}`: {} was rewritten to a different length",
            f.path.display()
        );
    }

    let from_merge = tokens(&merged);
    let from_unit: Vec<Token> = unit.iter().flat_map(|f| tokens(&f.sema_source)).collect();

    if from_merge != from_unit {
        let at = from_merge
            .iter()
            .zip(&from_unit)
            .position(|(a, b)| a != b)
            .unwrap_or_else(|| from_merge.len().min(from_unit.len()));
        let lo = at.saturating_sub(4);
        panic!(
            "`{tag}`: the two renderings disagree on what the lexer sees\n\
             first difference at token {at} ({} from merge, {} from unit)\n\
             merge: {:?}\n\
             unit : {:?}",
            from_merge.len(),
            from_unit.len(),
            &from_merge[lo..(at + 4).min(from_merge.len())],
            &from_unit[lo..(at + 4).min(from_unit.len())],
        );
    }
    // A fixture that produced nothing would satisfy the comparison above
    // without comparing anything.
    assert!(
        from_merge.len() > 4,
        "`{tag}`: fixture produced no tokens to compare"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_local_use_renders_the_same_token_stream() {
    assert_same_token_stream(
        "local_use",
        &[
            ("helper.axle", "fn aide() : i32 { return 1; }\n"),
            (
                "main.axle",
                "use crate::helper::aide;\nfn main() : i32 { return aide(); }\n",
            ),
        ],
    );
}

#[test]
fn test_multi_line_use_group_renders_the_same_token_stream() {
    assert_same_token_stream(
        "use_group",
        &[
            (
                "helper.axle",
                "fn a() : i32 { return 1; }\nfn b() : i32 { return 2; }\n",
            ),
            (
                "main.axle",
                "use crate::helper::{\n    a,\n    b,\n};\nfn main() : i32 { return a() + b(); }\n",
            ),
        ],
    );
}

#[test]
fn test_module_alias_qualifier_renders_the_same_token_stream() {
    assert_same_token_stream(
        "alias",
        &[
            ("config.axle", "const WIDTH : i32 = 800;\n"),
            (
                "main.axle",
                "use crate::config;\nfn main() : i32 { return config::WIDTH; }\n",
            ),
        ],
    );
}

/// A qualifier inside a string or a comment is text, not a reference.
/// Both rewrites copy literals verbatim before reaching the identifier
/// branch; if one ever stops, this is where it shows.
#[test]
fn test_qualifier_inside_literal_and_comment_renders_the_same_token_stream() {
    assert_same_token_stream(
        "literal",
        &[
            ("config.axle", "const WIDTH : i32 = 800;\n"),
            (
                "main.axle",
                "use crate::config;\n\
                 // config::WIDTH in a comment\n\
                 fn main() : i32 {\n\
                 \x20   let s : string = \"config::WIDTH\";\n\
                 \x20   return config::WIDTH;\n\
                 }\n",
            ),
        ],
    );
}

/// A qualifier opening a line becomes leading blanks in one rendering and
/// disappears in the other.
#[test]
fn test_qualifier_at_line_start_renders_the_same_token_stream() {
    assert_same_token_stream(
        "line_start",
        &[
            ("config.axle", "const WIDTH : i32 = 800;\n"),
            (
                "main.axle",
                "use crate::config;\n\
                 fn main() : i32 {\n\
                 \x20   let w : i32 =\n\
                 config::WIDTH;\n\
                 \x20   return w;\n\
                 }\n",
            ),
        ],
    );
}

/// The `pub` of a `pub use` is part of the suppressed range. If the two
/// renderings disagree on where that range opens, one of them leaves a
/// stray `Pub` token bound to the next declaration.
#[test]
fn test_pub_use_renders_the_same_token_stream() {
    assert_same_token_stream(
        "pub_use",
        &[
            ("helper.axle", "fn aide() : i32 { return 1; }\n"),
            (
                "main.axle",
                "pub use crate::helper::aide;\n\
                 fn secret() : i32 { return 2; }\n\
                 fn main() : i32 { return aide() + secret(); }\n",
            ),
        ],
    );
}

/// The same stdlib import in two files is kept once. The set is threaded
/// across files in walk order, so a rendering that reset it per file
/// would keep both.
#[test]
fn test_repeated_stdlib_use_renders_the_same_token_stream() {
    assert_same_token_stream(
        "dup_std",
        &[
            (
                "helper.axle",
                "use std::io::File;\nfn aide() : i32 { return 1; }\n",
            ),
            (
                "main.axle",
                "use std::io::File;\n\
                 use crate::helper::aide;\n\
                 fn main() : i32 { return aide(); }\n",
            ),
        ],
    );
}

/// A module in a subdirectory, reached through a `crate::`-rooted path —
/// the walk order the comparison depends on is the same one `visit`
/// produces for both renderings.
#[test]
fn test_subdirectory_module_renders_the_same_token_stream() {
    assert_same_token_stream(
        "subdir",
        &[
            ("world/thing.axle", "fn val() : i32 { return 5; }\n"),
            (
                "main.axle",
                "use crate::world::thing::val;\nfn main() : i32 { return val(); }\n",
            ),
        ],
    );
}
