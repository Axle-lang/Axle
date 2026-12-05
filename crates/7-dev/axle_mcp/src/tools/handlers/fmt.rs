//! Layer: L4 — Handlers.
//!
//! `axle_fmt` — the formatter as a tool. An agent editing Axle through the
//! MCP gets the same canonical layout the CLI and the editor's
//! format-on-save produce, from the one conversion every driver shares:
//! the config comes from the file's owning project when there is one, and
//! the formatter's refusal contract carries over unchanged — source that
//! does not lex or parse comes back with its diagnostics and is never
//! rewritten.
//!
//! Entry: `format(args)`, dispatched by [`crate::tools::call`]. Input is `inline`
//! or `file` — a whole project directory is the CLI's job, not a tool
//! payload.

use std::fs;
use std::path::Path;

use serde_json::{json, Value};

use axle_fmt::{
    config_for_file, format_checked, line_diff, render_plain, DiffLineKind, FmtConfig,
    FormatBudget, Outcome, Refusal,
};

use crate::envelope::{Envelope, Verdict};
use crate::error_model::ErrorInfo;

/// `axle_fmt` — format Axle source. `mode`: `check` (verdict only, the
/// cheapest loop) | `diff` (what would change, as a line script) |
/// `full` (the formatted text).
pub fn format(args: &Value) -> Envelope {
    // The mode is validated before the source is: a malformed call must
    // fail as one, not answer "already formatted" and hide the typo.
    let mode = args.get("mode").and_then(Value::as_str).unwrap_or("check");
    if !matches!(mode, "check" | "diff" | "full") {
        return Envelope::new(
            Verdict::Fail,
            format!("unknown mode `{mode}` — use check | diff | full"),
        )
        .with_error(ErrorInfo::tool(
            "E_BAD_INPUT",
            format!("unknown mode `{mode}`"),
        ));
    }

    let (source, path) = if let Some(s) = args.get("inline").and_then(Value::as_str) {
        (s.to_string(), None)
    } else if let Some(f) = args.get("file").and_then(Value::as_str) {
        match fs::read_to_string(f) {
            Ok(c) => (c, Some(f.to_string())),
            Err(e) => {
                return Envelope::new(Verdict::Fail, format!("cannot read `{f}`: {e}"))
                    .with_error(ErrorInfo::tool("E_BAD_INPUT", format!("{e}")))
            }
        }
    } else if args.get("project").is_some() {
        return Envelope::new(
            Verdict::Fail,
            "axle_fmt: use inline|file — a project directory is `axle fmt`'s job".to_string(),
        )
        .with_error(ErrorInfo::tool(
            "E_BAD_INPUT",
            "fmt supports inline|file, not project",
        ));
    } else {
        return Envelope::new(Verdict::Fail, "input required (inline|file)".to_string())
            .with_error(ErrorInfo::tool("E_BAD_INPUT", "missing inline|file"));
    };

    let cfg = match path.as_deref() {
        // An inline snippet has no project to own it; the documented
        // defaults are the one answer every consumer agrees on.
        None => FmtConfig::default(),
        Some(p) => match config_for_file(Path::new(p)) {
            Ok(c) => c,
            Err(e) => {
                let message = e.to_string();
                return Envelope::new(Verdict::Fail, message.clone())
                    .with_error(ErrorInfo::tool("E_BAD_MANIFEST", message));
            }
        },
    };

    let formatted = match format_checked(&source, &cfg, &FormatBudget::default()) {
        Outcome::Unchanged => return Envelope::pass("already formatted"),
        Outcome::Changed(done) => done.text,
        Outcome::Refused(Refusal::Source(errs)) => {
            let diagnostics = errs
                .iter()
                .map(|e| json!({ "message": e.to_string() }))
                .collect();
            return Envelope::new(
                Verdict::Fail,
                format!(
                    "does not lex or parse — returned untouched ({} error(s))",
                    errs.len()
                ),
            )
            .with_diagnostics(diagnostics);
        }
        // The formatter could not prove it kept the program (or exceeded its
        // budget): the source comes back untouched rather than a guess.
        Outcome::Refused(refusal) => {
            return Envelope::new(
                Verdict::Fail,
                format!("not formatted, returned untouched: {refusal}"),
            )
            .with_error(ErrorInfo::tool("E_FMT_REFUSED", refusal.to_string()));
        }
    };
    match mode {
        "full" => Envelope::new(Verdict::Stale, "the formatted source").with_data(json!({
            "formatted": formatted,
        })),
        "diff" => {
            let script = line_diff(&source, &formatted);
            let (added, removed) = script
                .iter()
                .fold((0usize, 0usize), |(a, r), l| match l.kind {
                    DiffLineKind::Added => (a + 1, r),
                    DiffLineKind::Removed => (a, r + 1),
                    DiffLineKind::Keep => (a, r),
                });
            Envelope::new(
                Verdict::Stale,
                format!("not formatted — {added} line(s) added, {removed} removed"),
            )
            .with_data(json!({
                "diff": render_plain(&script),
            }))
        }
        _ => Envelope::new(
            Verdict::Stale,
            "not formatted — call again with mode `full` or `diff`",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fmt_check_reports_stale_without_a_payload() {
        let out = format(&json!({ "inline": "fn f( a:i32 ):i32{return a;}\n" }));
        assert!(out.verdict == Verdict::Stale);
        assert!(out.data.is_none(), "check mode carries no payload");
    }

    #[test]
    fn test_fmt_refuses_a_file_whose_project_has_a_malformed_fmt_table() {
        let dir =
            std::env::temp_dir().join(format!("axle_mcp_fmt_manifest_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).expect("scratch project");
        fs::write(
            dir.join("axle.toml"),
            "[package]
name = \"p\"
version = \"0.1.0\"

[fmt]
max_line_wdith = 80
",
        )
        .expect("manifest");
        let file = dir.join("src").join("main.axle");
        fs::write(
            &file,
            "fn   main( ) : i32 { return 0; }
",
        )
        .expect("source");

        let out = format(&json!({ "file": file.to_string_lossy(), "mode": "full" }));
        let _ = fs::remove_dir_all(&dir);

        assert!(out.verdict == Verdict::Fail);
        assert!(
            out.is_tool_error(),
            "a manifest the formatter cannot read is a tool error"
        );
        assert!(out.summary.contains("max_line_wdith"), "{}", out.summary);
    }

    #[test]
    fn test_fmt_pass_reports_formatted_source() {
        let out = format(&json!({ "inline": "fn f(a : i32) : i32 {\n    return a;\n}\n" }));
        assert!(out.verdict == Verdict::Pass);
        assert_eq!(out.summary, "already formatted");
    }

    #[test]
    fn test_fmt_full_returns_the_formatted_text() {
        let out = format(&json!({
            "inline": "fn f( a:i32 ):i32{return a;}\n",
            "mode": "full"
        }));
        assert!(out.verdict == Verdict::Stale);
        let data = out.data.expect("full mode carries the payload");
        assert_eq!(
            data["formatted"].as_str().expect("formatted is a string"),
            "fn f(a : i32) : i32 {\n    return a;\n}\n"
        );
    }

    #[test]
    fn test_fmt_diff_returns_a_line_script() {
        let out = format(&json!({
            "inline": "fn f( a:i32 ):i32{return a;}\n",
            "mode": "diff"
        }));
        let data = out.data.expect("diff mode carries the payload");
        let script = data["diff"].as_str().expect("diff is a string");
        assert!(script.contains("+    return a;"), "got: {script}");
        assert!(
            script.contains("-fn f( a:i32 ):i32{return a;}"),
            "got: {script}"
        );
    }

    #[test]
    fn test_fmt_refuses_to_rewrite_unparseable_source() {
        let out = format(&json!({ "inline": "fn f( {\n" }));
        assert!(out.verdict == Verdict::Fail);
        assert!(
            out.summary.contains("returned untouched"),
            "the refusal must say the source was left alone, got: {}",
            out.summary
        );
        assert!(!out.diagnostics.is_empty(), "the failures are named");
    }

    #[test]
    fn test_fmt_refuses_project_input_and_unknown_modes() {
        let out = format(&json!({ "project": "." }));
        assert!(out.verdict == Verdict::Fail);
        assert!(out.is_tool_error(), "a malformed call is a tool error");
        // A snippet that would reformat: an unknown mode must fail before
        // any payload is built, not fall through to a default.
        let out = format(&json!({ "inline": "fn f( a:i32 ):i32{return a;}\n", "mode": "bananas" }));
        assert!(out.verdict == Verdict::Fail);
        assert!(out.is_tool_error());
    }

    #[test]
    fn test_fmt_validates_the_mode_before_reporting_already_formatted() {
        // The already-formatted answer says nothing about the request being
        // well formed; a typo must not ride on it.
        let out = format(&json!({
            "inline": "fn f(a : i32) : i32 {\n    return a;\n}\n",
            "mode": "bananas"
        }));
        assert!(out.verdict == Verdict::Fail);
        assert!(out.is_tool_error());
    }
}
