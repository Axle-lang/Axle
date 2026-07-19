//! Formatter configuration — the knobs a project tunes via `[fmt]` in
//! `axle.toml`.
//!
//! Entry invariant: a [`FmtConfig`] is fully populated (every field has a
//! concrete value); the renderer never consults an `Option`. Exit
//! invariant: none — this module is pure data. Project-level overrides
//! arrive as an [`FmtOverrides`] (all optional) and are folded onto the
//! defaults by [`FmtConfig::from_overrides`], so an absent key falls back
//! to its documented default rather than drifting per call site.

/// Default maximum line width before a `Group` is broken onto multiple
/// lines.
pub const DEFAULT_MAX_LINE_WIDTH: usize = 100;
/// Default number of spaces (or the visual width of one tab) per indent
/// level.
pub const DEFAULT_INDENT_WIDTH: usize = 4;
/// Default indent character choice — spaces, not tabs.
pub const DEFAULT_USE_TABS: bool = false;
/// Default brace placement — the opening `{` stays on the same line as
/// the construct that introduces it (`if (cond) {`).
pub const DEFAULT_BRACE_ON_SAME_LINE: bool = true;
/// Default trailing-comma policy — emit a trailing comma on the last
/// element of a broken comma-separated list.
pub const DEFAULT_TRAILING_COMMA: bool = true;
/// Default cap on consecutive blank lines preserved between items.
pub const DEFAULT_MAX_BLANK_LINES: usize = 1;
/// Default ceiling, in printable columns, under which a single-statement
/// `if` with no `else` is kept on one line (`if (cond) { stmt; }`). A
/// guard clause or short side-effect stays compact; anything wider, or
/// with an `else` tail, a nested block, or an interior comment, expands.
/// `0` disables the rule (every `if` body breaks onto its own lines).
pub const DEFAULT_SINGLE_LINE_IF_MAX_WIDTH: usize = 50;

/// Fully-resolved formatter configuration consumed by the renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FmtConfig {
    /// Maximum printable width of a line before a breakable group wraps.
    pub max_line_width: usize,
    /// Columns of indentation added per nesting level.
    pub indent_width: usize,
    /// Indent with hard tabs instead of spaces.
    pub use_tabs: bool,
    /// Keep a construct's opening `{` on the same line (`true`) or move
    /// it to its own line (`false`, Allman style).
    pub brace_on_same_line: bool,
    /// Emit a trailing comma after the final element of a list that has
    /// been broken across lines.
    pub trailing_comma: bool,
    /// Upper bound on the number of consecutive blank lines preserved
    /// between two items.
    pub max_blank_lines: usize,
    /// Ceiling, in printable columns, under which a single-statement `if`
    /// with no `else` stays on one line. `0` disables the rule.
    pub single_line_if_max_width: usize,
}

impl Default for FmtConfig {
    fn default() -> Self {
        Self {
            max_line_width: DEFAULT_MAX_LINE_WIDTH,
            indent_width: DEFAULT_INDENT_WIDTH,
            use_tabs: DEFAULT_USE_TABS,
            brace_on_same_line: DEFAULT_BRACE_ON_SAME_LINE,
            trailing_comma: DEFAULT_TRAILING_COMMA,
            max_blank_lines: DEFAULT_MAX_BLANK_LINES,
            single_line_if_max_width: DEFAULT_SINGLE_LINE_IF_MAX_WIDTH,
        }
    }
}

/// Project-supplied overrides, each absent unless the `[fmt]` table set
/// it. Kept as plain optional data so `axle_project` (which parses the
/// manifest) can hand the values across the layer boundary without taking
/// a dependency on this crate.
#[derive(Debug, Default, Clone)]
pub struct FmtOverrides {
    /// Override for [`FmtConfig::max_line_width`].
    pub max_line_width: Option<usize>,
    /// Override for [`FmtConfig::indent_width`].
    pub indent_width: Option<usize>,
    /// Override for [`FmtConfig::use_tabs`].
    pub use_tabs: Option<bool>,
    /// Override for [`FmtConfig::brace_on_same_line`].
    pub brace_on_same_line: Option<bool>,
    /// Override for [`FmtConfig::trailing_comma`].
    pub trailing_comma: Option<bool>,
    /// Override for [`FmtConfig::max_blank_lines`].
    pub max_blank_lines: Option<usize>,
    /// Override for [`FmtConfig::single_line_if_max_width`].
    pub single_line_if_max_width: Option<usize>,
}

impl FmtConfig {
    /// Fold project overrides onto the documented defaults: every absent
    /// override keeps its default value.
    pub fn from_overrides(o: &FmtOverrides) -> Self {
        let d = FmtConfig::default();
        FmtConfig {
            max_line_width: o.max_line_width.unwrap_or(d.max_line_width),
            indent_width: o.indent_width.unwrap_or(d.indent_width),
            use_tabs: o.use_tabs.unwrap_or(d.use_tabs),
            brace_on_same_line: o.brace_on_same_line.unwrap_or(d.brace_on_same_line),
            trailing_comma: o.trailing_comma.unwrap_or(d.trailing_comma),
            max_blank_lines: o.max_blank_lines.unwrap_or(d.max_blank_lines),
            single_line_if_max_width: o
                .single_line_if_max_width
                .unwrap_or(d.single_line_if_max_width),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config_matches_documented_defaults() {
        let c = FmtConfig::default();
        assert_eq!(c.max_line_width, 100);
        assert_eq!(c.indent_width, 4);
        assert!(!c.use_tabs);
        assert!(c.brace_on_same_line);
        assert!(c.trailing_comma);
        assert_eq!(c.max_blank_lines, 1);
        assert_eq!(c.single_line_if_max_width, 50);
    }

    #[test]
    fn test_from_overrides_absent_keeps_default() {
        let o = FmtOverrides {
            max_line_width: Some(80),
            ..Default::default()
        };
        let c = FmtConfig::from_overrides(&o);
        assert_eq!(c.max_line_width, 80);
        assert_eq!(c.indent_width, 4);
    }
}
