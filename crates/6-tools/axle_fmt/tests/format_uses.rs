//! `use`-ordering tests — the layer sort (`lower/decls/uses.rs` + `config/config.rs`).
//!
//! The layers read stdlib → external packages → this project's other
//! crates → this crate, lexicographically within a layer, one blank line
//! between layers. A run the author's comments touch is never reordered:
//! the sort would move remarks onto statements they were not written
//! about.

use axle_fmt::{format_source, FmtConfig, FmtOverrides, UseLayers, UseSort};

fn fmt(src: &str) -> String {
    format_source(src, &FmtConfig::default()).expect("source should format")
}

/// Assert the snippet formats to `expected` and that re-formatting is a
/// no-op.
fn assert_formats(src: &str, expected: &str) {
    let once = fmt(src);
    assert_eq!(once, expected, "first format");
    let twice = fmt(&once);
    assert_eq!(twice, once, "formatting must be idempotent");
}

#[test]
fn test_use_run_sorts_into_layers() {
    assert_formats(
        "use widget::draw::Painter;\nuse crate::draw::brush;\nuse std::io::file_bytes::readAll;\nuse win32::gdi::DeviceContext;\n\nfn f() : void {}\n",
        "use std::io::file_bytes::readAll;\n\nuse widget::draw::Painter;\nuse win32::gdi::DeviceContext;\n\nuse crate::draw::brush;\n\nfn f() : void {}\n",
    );
}

#[test]
fn test_use_sort_is_lexicographic_within_a_layer() {
    assert_formats(
        "use std::core::bytes::putStr;\nuse std::collections::ArrayList;\nuse std::core::ascii::hexVal;\n\nfn f() : void {}\n",
        "use std::collections::ArrayList;\nuse std::core::ascii::hexVal;\nuse std::core::bytes::putStr;\n\nfn f() : void {}\n",
    );
}

#[test]
fn test_use_group_and_alias_survive_the_sort() {
    assert_formats(
        "use std::core::bytes::putUtf8;\nuse std::core::ascii::{hexLower as hex, isHexDigit};\n\nfn f() : void {}\n",
        "use std::core::ascii::{hexLower as hex, isHexDigit};\nuse std::core::bytes::putUtf8;\n\nfn f() : void {}\n",
    );
}

#[test]
fn test_commented_use_run_stays_in_author_order() {
    assert_formats(
        "use std::core::bytes::putStr; // writer side\nuse std::collections::ArrayList;\n\nfn f() : void {}\n",
        "use std::core::bytes::putStr; // writer side\nuse std::collections::ArrayList;\n\nfn f() : void {}\n",
    );
}

#[test]
fn test_comment_above_the_run_keeps_the_author_order() {
    // A standing comment above the first `use` describes that import: the
    // sort would hand it to whichever declaration it moved to the top, so
    // the run is left exactly as written.
    assert_formats(
        "// drawing helpers\nuse widget::draw::Painter;\nuse std::io::file_bytes::readAll;\n\nfn f() : void {}\n",
        "// drawing helpers\nuse widget::draw::Painter;\nuse std::io::file_bytes::readAll;\n\nfn f() : void {}\n",
    );
}

#[test]
fn test_commented_run_keeps_the_author_spacing_between_layers() {
    // Order and spacing are one promise: a run the comments kept in author
    // order is not forced apart at a layer boundary either.
    assert_formats(
        "use widget::draw::Painter; // the painter\nuse std::io::file_bytes::readAll;\n\nfn f() : void {}\n",
        "use widget::draw::Painter; // the painter\nuse std::io::file_bytes::readAll;\n\nfn f() : void {}\n",
    );
}

#[test]
fn test_use_sort_none_keeps_the_author_order() {
    let cfg = FmtConfig::from_overrides(&FmtOverrides {
        use_sort: Some(UseSort::None),
        ..Default::default()
    });
    let src = "use widget::draw::Painter;\nuse std::io::file_bytes::readAll;\n\nfn f() : void {}\n";
    let once = format_source(src, &cfg).expect("format");
    let expected =
        "use widget::draw::Painter;\nuse std::io::file_bytes::readAll;\n\nfn f() : void {}\n";
    assert_eq!(once, expected, "first format");
    assert_eq!(format_source(&once, &cfg).expect("reformat"), once);
}

#[test]
fn test_workspace_deps_form_their_own_layer() {
    // The driver names this project's dependency crates; each sorts as its
    // own layer between the externals and `crate`.
    let cfg = FmtConfig::from_overrides(&FmtOverrides {
        use_layers: Some(UseLayers {
            workspace_deps: vec!["jpeg".to_string()],
            ..Default::default()
        }),
        ..Default::default()
    });
    let src = "use jpeg::encoder::JpegEncoder;\nuse win32::gdi::DeviceContext;\nuse crate::image::rgb_image::RgbImage;\n\nfn f() : void {}\n";
    let out = format_source(src, &cfg).expect("format");
    let expected = "use win32::gdi::DeviceContext;\n\nuse jpeg::encoder::JpegEncoder;\n\nuse crate::image::rgb_image::RgbImage;\n\nfn f() : void {}\n";
    assert_eq!(out, expected, "first format");
    assert_eq!(format_source(&out, &cfg).expect("reformat"), out);
}

/// A file header separated from the imports by a blank line is not the
/// run's comment: it must not stop the sort. Only the block standing
/// directly above the run is guarded.
#[test]
fn test_a_file_header_does_not_stop_the_sort() {
    assert_formats(
        "// File header describing the module.\n\nuse widget::draw::Painter;\nuse std::io::file_bytes::readAll;\n\nfn f() : void {}\n",
        "// File header describing the module.\n\nuse std::io::file_bytes::readAll;\n\nuse widget::draw::Painter;\n\nfn f() : void {}\n",
    );
}

/// A `use` list is the list a file outgrows the page with: it breaks, and
/// then *fills* each line instead of putting one import per line.
#[test]
fn test_a_use_group_fills_the_line_when_it_wraps() {
    let cfg = FmtConfig {
        max_line_width: 40,
        ..Default::default()
    };
    let src = "use smalt::{Platform, WindowDesc, Clock};\n";
    let once = format_source(src, &cfg).expect("format");
    let expected = "use smalt::{\n    Platform, WindowDesc, Clock\n};\n";
    assert_eq!(once, expected, "first format");
    assert_eq!(format_source(&once, &cfg).expect("reformat"), once);
}

/// The blank line the author left above a run of imports stays above the run
/// after the sort moves another import to its head.
#[test]
fn test_sorted_run_keeps_the_blank_line_above_it() {
    let once = fmt("const A : i32 = 1;\n\nuse zeta::a;\nuse alpha::b;\n");
    assert_eq!(once, "const A : i32 = 1;\n\nuse alpha::b;\nuse zeta::a;\n");
    assert_eq!(fmt(&once), once);
}

/// Two imports that differ only in the symbol they reach are ordered by it.
#[test]
fn test_imports_differing_only_in_the_symbol_are_sorted() {
    assert_eq!(
        fmt("use std::io::println;\nuse std::io::eprintln;\n"),
        "use std::io::eprintln;\nuse std::io::println;\n"
    );
}
