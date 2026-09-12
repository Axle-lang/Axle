//! What the formatter is not allowed to change.
//!
//! `axle fmt` rewrites the file in place, so a construct it forgets to print
//! is a construct deleted from the user's source — and every one of these was
//! found that way, on a real project, by comparing the token stream before and
//! against after. The AST carries the fact; the lowering simply did not ask
//! for it, and nothing went red because the result still parses and still
//! means *something*.
//!
//! Two properties are asserted here. Per construct: the spelling survives a
//! round trip. Over the repository's own corpus: the output re-parses and
//! formatting it again changes nothing — the fixed point `axle fmt --check`
//! rests on.

use std::path::{Path, PathBuf};

use axle_fmt::{format_source, FmtConfig};

fn fmt(src: &str) -> String {
    format_source(src, &FmtConfig::default()).expect("source should format")
}

/// Format `src` and require `needle` to survive.
fn assert_keeps(src: &str, needle: &str) {
    let out = fmt(src);
    assert!(
        out.contains(needle),
        "formatting dropped `{needle}`\n--- in ---\n{src}--- out ---\n{out}"
    );
}

#[test]
fn test_static_field_keeps_its_modifier() {
    // Without `static` the constant becomes a per-instance slot and every
    // `Atlas::TILE_PX` that named it stops resolving.
    assert_keeps(
        "class Atlas {\n    static TILE_PX : i32 = 128;\n}\n",
        "static TILE_PX",
    );
}

#[test]
fn test_static_field_keeps_its_modifier_behind_visibility() {
    assert_keeps(
        "class Atlas {\n    pub static TILE_PX : i32 = 128;\n}\n",
        "pub static TILE_PX",
    );
}

#[test]
fn test_dyn_type_keeps_its_marker() {
    assert_keeps(
        "fn look(world : dyn VoxelQuery) : void {\n    return;\n}\n",
        "dyn VoxelQuery",
    );
}

#[test]
fn test_dyn_element_type_keeps_its_marker() {
    assert_keeps(
        "class Farm {\n    spawner : dyn MobSpawner[];\n}\n",
        "dyn MobSpawner[]",
    );
}

#[test]
fn test_call_keeps_its_explicit_type_arguments() {
    // `narrowChecked` has nowhere else to learn its target type, so the
    // arguments are the call, not decoration on it.
    assert_keeps(
        "fn small(n : i64) : i8 {\n    return narrowChecked<i8>(n);\n}\n",
        "narrowChecked<i8>(n)",
    );
}

#[test]
fn test_field_shorthand_stays_shorthand() {
    let out = fmt("fn f(x : i32, y : i32) : void {\n    let v = Vec3 { x, y };\n}\n");
    assert!(
        out.contains("Vec3 { x, y }"),
        "the shorthand was expanded\n{out}"
    );
}

/// The other direction: contracting `x: x` rewrites the author's spelling
/// just as much as expanding `x` does.
#[test]
fn test_written_field_names_stay_written() {
    let out = fmt("fn f(x : i32) : void {\n    let v = Vec3 { x: x, y: 0 };\n}\n");
    assert!(out.contains("x: x"), "the long form was contracted\n{out}");
}

#[test]
fn test_omitted_return_clause_stays_omitted() {
    let out = fmt("fn f() {\n    return;\n}\n");
    assert!(
        !out.contains(" : void"),
        "a return clause was invented\n{out}"
    );
}

#[test]
fn test_written_void_return_clause_stays_written() {
    let out = fmt("fn f() : void {\n    return;\n}\n");
    assert!(
        out.contains("fn f() : void"),
        "the clause was dropped\n{out}"
    );
}

#[test]
fn test_the_grammar_has_no_method_call_turbofish() {
    // `MethodCall` carries a `generic_args` field the surface has no spelling
    // for, so the lowering must not print one — inventing a syntax is what made
    // a formatted function type unparseable once already.
    let out = format_source(
        "fn read(b : Buf) : i32 {\n    return b.take<i32>();\n}\n",
        &FmtConfig::default(),
    );
    assert!(
        out.is_err(),
        "a method-position turbofish now parses; the lowering must start printing it"
    );
}

#[test]
fn test_enum_keeps_its_methods() {
    let src = concat!(
        "enum Switch {\n",
        "    Off,\n",
        "    On,\n",
        "    fn toggled(self) : Switch {\n",
        "        return Switch::On;\n",
        "    }\n",
        "}\n"
    );
    assert_keeps(src, "fn toggled");
}

#[test]
fn test_class_keeps_its_when_block() {
    let src = concat!(
        "class Box<T> {\n",
        "    item : T;\n",
        "    when T : Printable {\n",
        "        fn show(self) : void {\n",
        "            return;\n",
        "        }\n",
        "    }\n",
        "}\n"
    );
    let out = fmt(src);
    assert!(out.contains("when T : Printable"), "lost the group\n{out}");
    assert!(out.contains("fn show"), "lost the gated method\n{out}");
}

#[test]
fn test_extern_class_keeps_its_abi_marker() {
    // The marker says the layout is the other side of the boundary's; without
    // it the class re-parses as one the compiler may rearrange.
    assert_keeps(
        "extern \"C\" class External {\n    pub a : i32;\n}\n",
        "extern \"C\" class External",
    );
}

#[test]
fn test_interpolation_hole_is_never_broken_across_lines() {
    // A break inside `${…}` lands between the quotes: it does not lay the
    // call out, it edits the string — and the lexer, which ends a literal at
    // the closing quote rather than at a line end, accepts the result.
    let src = concat!(
        "fn report(axis : string, manager : Manager, northX : i32, heightY : i32, northZ : i32) : void {\n",
        "    while (true) {\n",
        "        while (true) {\n",
        "            Console::println(\"  ${axis}: level-${manager.blockLevelAtColumn(makeIndexVector(northX, heightY, northZ))} layer\");\n",
        "        }\n",
        "    }\n",
        "}\n"
    );
    let out = fmt(src);
    for line in out.lines() {
        let quotes = line.matches('"').count();
        assert_eq!(
            quotes % 2,
            0,
            "a string literal was split across lines\n{out}"
        );
    }
}

#[test]
fn test_trailing_comment_alignment_is_a_fixed_point() {
    // The alignment column is measured before the node is rendered. A column
    // that pushes the comment past the page breaks the node it was measured
    // against, and the next run puts the comment back one space away.
    let src = concat!(
        "class Menu {\n",
        "    fn paint(self, f : Frame, ui : Scale, px : i32, py : i32, pw : i32, ph : i32) : void {\n",
        "        f.fillRect(Rect::make(px + ui.px(6), py + ui.px(8), pw, ph), Color::packBytes(0, 0, 0)); // drop shadow\n",
        "        f.fillRect(Rect::make(px, py, pw, ph), Color::packBytes(24, 26, 32));      // panel\n",
        "        f.fillRect(Rect::make(px, py, pw, ui.px(6)), Color::packBytes(86, 180, 90)); // accent top bar\n",
        "        border(f, px, py, pw, ph, ui.px(2), Color::packBytes(86, 180, 90));    // accent border\n",
        "    }\n",
        "}\n"
    );
    let once = fmt(src);
    assert_eq!(fmt(&once), once, "formatting must reach a fixed point");
}

/// Every `.axle` file under `dir`.
fn axle_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            axle_files(&p, out);
        } else if p.extension().and_then(|s| s.to_str()) == Some("axle") {
            out.push(p);
        }
    }
}

/// The repository root, from this crate's manifest directory.
fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("the crate sits three levels under the repository root")
        .to_path_buf()
}

/// How many times each load-bearing token appears in `src`.
///
/// Not the whole token stream: the formatter is entitled to change the surface
/// — where a line breaks, how a list is spaced, a paren-less `if`
/// parenthesised — and a comparison of everything would report those as loudly
/// as a deletion. These four are the ones that can only be
/// *lost*, and losing any of them changes what the program means: a `static`
/// field becomes a per-instance slot, a `dyn` parameter a class of that name,
/// an `extern` class a layout the compiler may reorder, and a missing `fn` is
/// a method that is simply gone.
fn load_bearing(src: &str) -> [usize; 4] {
    let mut counts = [0usize; 4];
    for t in axle_lexer::tokenize(src).expect("lex") {
        let i = match format!("{:?}", t.token).as_str() {
            "Static" => 0,
            "Dyn" => 1,
            "Extern" => 2,
            "Fn" => 3,
            _ => continue,
        };
        counts[i] += 1;
    }
    counts
}

#[test]
fn test_repo_corpus_keeps_every_declaration_and_reaches_a_fixed_point() {
    let root = repo_root();
    let mut files = Vec::new();
    axle_files(&root.join("tests/samples/compile_pass"), &mut files);
    axle_files(&root.join("tests/programs"), &mut files);
    axle_files(&root.join("crates/5-stdlib"), &mut files);
    assert!(
        files.len() > 100,
        "the corpus is the assertion: {} files found under {}",
        files.len(),
        root.display()
    );

    let cfg = FmtConfig::default();
    let mut broken: Vec<String> = Vec::new();
    for path in &files {
        let Ok(src) = std::fs::read_to_string(path) else {
            continue;
        };
        // A file the front end rejects is not this test's business: the
        // formatter declines it, and declining is the documented answer.
        let Ok(once) = format_source(&src, &cfg) else {
            continue;
        };
        let (before, after) = (load_bearing(&src), load_bearing(&once));
        if before != after {
            broken.push(format!(
                "{}: static/dyn/extern/fn went {before:?} → {after:?}",
                path.display()
            ));
        }
        match format_source(&once, &cfg) {
            Err(e) => broken.push(format!("{} does not re-parse: {e:?}", path.display())),
            Ok(twice) if twice != once => {
                broken.push(format!("{} is not a fixed point", path.display()));
            }
            Ok(_) => {}
        }
    }
    assert!(broken.is_empty(), "{}", broken.join("\n"));
}
