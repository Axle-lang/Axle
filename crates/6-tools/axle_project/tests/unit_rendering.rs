//! What the per-file rendering must hold.
//!
//! `sema_source` is the text the compiler consumes and `original` is the
//! text its author wrote. They have the **same byte length**: that is the
//! whole reason a span computed on one addresses the other, and so the
//! reason a diagnostic can name a file and a line inside it. Nothing else
//! in the tree states it, and a drift has no other symptom — every span
//! in the file shifts and the compiler reports the wrong line with
//! confidence.
//!
//! The two builders are held against each other for the same reason they
//! exist separately: the build walks from an entry with the build's
//! ports, the editor enumerates a model with the host's. They answer
//! different questions and must still render a file identically.

use std::fs;
use std::path::PathBuf;
use std::process;

use axle_project::ports::ActivePorts;
use axle_project::{compilation_unit, disk_read, model, UnitFile};

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("axle_unit_{}_{}", process::id(), tag));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).expect("create scratch src");
    fs::write(
        dir.join("axle.toml"),
        "[package]
name = \"unitfx\"
version = \"0.1.0\"
",
    )
    .expect("write manifest");
    dir
}

/// Write `files` under `src/`, render the unit both ways, and hold every
/// property the rendering owes. `expect` is asserted over the unit's
/// concatenated `sema_source` — what a suppressed import must leave
/// behind, and what it must not.
fn assert_unit_renders(tag: &str, files: &[(&str, &str)], expect: &[(&str, usize)]) {
    let root = scratch(tag);
    for (name, body) in files {
        let path = root.join("src").join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create module dir");
        }
        fs::write(&path, body).expect("write module");
    }
    let entry = root.join("src/main.axle");

    let built = axle_project::unit(&entry, &ActivePorts::default()).expect("build unit");
    let lsp = compilation_unit(&model::discover(&entry), &[], &disk_read).expect("editor unit");

    for f in &built.files {
        assert_eq!(
            f.original.len(),
            f.sema_source.len(),
            "`{tag}`: {} was rewritten to a different length",
            f.path.display()
        );
    }

    assert_eq!(
        built.files.iter().map(render_of).collect::<Vec<_>>(),
        lsp.iter().map(render_of).collect::<Vec<_>>(),
        "`{tag}`: the two builders disagree on the unit"
    );

    let whole: String = built
        .files
        .iter()
        .map(|f| f.sema_source.as_str())
        .collect::<Vec<_>>()
        .join(
            "
",
        );
    for (needle, times) in expect {
        assert_eq!(
            whole.matches(needle).count(),
            *times,
            "`{tag}`: `{needle}` should appear {times} time(s) in the rendered unit"
        );
    }

    let _ = fs::remove_dir_all(&root);
}

/// A file's identity for the builder comparison: where it came from and
/// what the compiler will read from it.
fn render_of(f: &UnitFile) -> (&PathBuf, &String) {
    (&f.path, &f.sema_source)
}

#[test]
fn test_local_use_renders() {
    assert_unit_renders(
        "local_use",
        &[
            ("helper.axle", "fn aide() : i32 { return 1; }\n"),
            (
                "main.axle",
                "use crate::helper::aide;\nfn main() : i32 { return aide(); }\n",
            ),
        ],
        &[("use crate::", 0), ("fn aide", 1)],
    );
}

#[test]
fn test_multi_line_use_group_renders() {
    assert_unit_renders(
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
        &[("use crate::", 0), ("fn a()", 1), ("fn b()", 1)],
    );
}

#[test]
fn test_module_alias_qualifier_renders() {
    assert_unit_renders(
        "alias",
        &[
            ("config.axle", "const WIDTH : i32 = 800;\n"),
            (
                "main.axle",
                "use crate::config;\nfn main() : i32 { return config::WIDTH; }\n",
            ),
        ],
        &[("use crate::", 0), ("config::", 0), ("WIDTH", 2)],
    );
}

/// A qualifier inside a string or a comment is text, not a reference.
/// Both rewrites copy literals verbatim before reaching the identifier
/// branch; if one ever stops, this is where it shows.
#[test]
fn test_qualifier_inside_literal_and_comment_renders() {
    assert_unit_renders(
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
        &[("use crate::", 0), ("config::WIDTH", 2)],
    );
}

/// A qualifier opening a line becomes leading blanks in one rendering and
/// disappears in the other.
#[test]
fn test_qualifier_at_line_start_renders() {
    assert_unit_renders(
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
        &[("use crate::", 0), ("config::", 0)],
    );
}

/// The `pub` of a `pub use` is part of the suppressed range. If the two
/// renderings disagree on where that range opens, one of them leaves a
/// stray `Pub` token bound to the next declaration.
#[test]
fn test_pub_use_renders() {
    assert_unit_renders(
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
        &[("use crate::", 0), ("pub", 0), ("fn secret", 1)],
    );
}

/// The same stdlib import in two files is kept once. The set is threaded
/// across files in walk order, so a rendering that reset it per file
/// would keep both.
#[test]
fn test_repeated_stdlib_use_renders() {
    assert_unit_renders(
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
        &[("use std::io::File;", 1), ("use crate::", 0)],
    );
}

/// A module in a subdirectory, reached through a `crate::`-rooted path —
/// the walk order the comparison depends on is the same one `visit`
/// produces for both renderings.
#[test]
fn test_subdirectory_module_renders() {
    assert_unit_renders(
        "subdir",
        &[
            ("world/thing.axle", "fn val() : i32 { return 5; }\n"),
            (
                "main.axle",
                "use crate::world::thing::val;\nfn main() : i32 { return val(); }\n",
            ),
        ],
        &[("use crate::", 0), ("fn val", 1)],
    );
}

/// A file in a subfolder importing a same-folder sibling by a bare
/// (relative) path resolves against its own directory, so both bodies
/// join the unit.
#[test]
fn test_relative_sibling_in_subfolder_renders() {
    assert_unit_renders(
        "relative",
        &[
            ("world/helper.axle", "fn helped() : i32 { return 9; }\n"),
            (
                "world/thing.axle",
                "use helper::helped;\nfn val() : i32 { return helped(); }\n",
            ),
            (
                "main.axle",
                "use crate::world::thing::val;\nfn main() : i32 { return val(); }\n",
            ),
        ],
        &[("fn helped()", 1), ("fn val()", 1), ("use ", 0)],
    );
}

/// A `crate::` path with no backing file is not a local import. It stays
/// where it was written and surfaces as an ordinary name error, rather
/// than being blanked into silence.
#[test]
fn test_missing_crate_module_is_left_in_place() {
    assert_unit_renders(
        "absent",
        &[(
            "main.axle",
            "use crate::world::absent::val;\nfn main() : i32 { return 0; }\n",
        )],
        &[("use crate::world::absent::val", 1)],
    );
}

/// A workspace crate keeps its `use <dep>::…` — sema resolves that across
/// the crate boundary — while its intra-crate import is blanked like any
/// other. Both halves, because a rendering that kept everything and one
/// that kept nothing each pass a single assertion.
#[test]
fn test_workspace_unit_keeps_cross_crate_use_and_blanks_local() {
    let ws = scratch("xcrate");
    let _ = fs::remove_dir_all(ws.join("src"));
    let _ = fs::remove_file(ws.join("axle.toml"));

    let lib = ws.join("mathx");
    fs::create_dir_all(lib.join("src")).unwrap();
    fs::write(
        lib.join("axle.toml"),
        "[package]\nname = \"mathx\"\nkind = \"lib\"\n",
    )
    .unwrap();
    fs::write(
        lib.join("src/lib.axle"),
        "pub fn add(a : i32, b : i32) : i32 { return a + b; }\n",
    )
    .unwrap();

    let app = ws.join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    fs::write(
        app.join("axle.toml"),
        "[package]\nname = \"app\"\n\n[dependencies]\nmathx = { path = \"../mathx\" }\n",
    )
    .unwrap();
    fs::write(
        app.join("src/helper.axle"),
        "fn local_helper() : i32 { return 1; }\n",
    )
    .unwrap();
    fs::write(
        app.join("src/main.axle"),
        "use crate::helper::local_helper;\n\
         use mathx::add;\n\
         fn main() : i32 { return add(local_helper(), 2); }\n",
    )
    .unwrap();

    let resolved = axle_project::load_workspace(&app).expect("workspace loads");
    let units = axle_project::workspace_units(&resolved, &axle_common::target::TargetFacts::host())
        .expect("units resolve");

    let app_unit = units.iter().find(|c| c.name == "app").expect("app crate");
    let rendered: String = app_unit
        .files
        .iter()
        .map(|f| f.sema_source.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        rendered.contains("use mathx::add;"),
        "a cross-crate import is sema's to resolve and must survive"
    );
    assert!(
        !rendered.contains("use crate::helper"),
        "an intra-crate import is folded in and must be blanked"
    );
    assert!(rendered.contains("fn local_helper()"), "the sibling joined");
    assert_eq!(app_unit.deps.len(), 1);
    assert_eq!(app_unit.deps[0].0, "mathx");

    for f in &app_unit.files {
        assert_eq!(f.original.len(), f.sema_source.len());
    }

    let _ = fs::remove_dir_all(&ws);
}
