//! Line-ending policy: the renderer writes `\n`, the file keeps its own.
//!
//! A CRLF file reformatted to LF is a diff the author did not ask for, and
//! `--check` would report every such file as unformatted. The ending is read
//! from the source once and applied to the finished text, so the layout
//! engine never has to know it.
//!
//! Entry: the source text, and the rendered text. Exit: the rendered text in
//! the source's ending; rendering the result again detects the same ending, so
//! the conversion is a fixed point.

/// How a file terminates its lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEnding {
    /// `\n`.
    Lf,
    /// `\r\n`.
    CrLf,
}

impl LineEnding {
    /// The ending most of `source`'s lines use; `Lf` when it has no line
    /// break, or when the two are evenly split.
    pub fn detect(source: &str) -> LineEnding {
        let breaks = source.matches('\n').count();
        let crlf = source.matches("\r\n").count();
        let bare_lf = breaks.saturating_sub(crlf);
        match crlf > bare_lf {
            true => LineEnding::CrLf,
            false => LineEnding::Lf,
        }
    }

    /// `rendered` (written with bare `\n`) in this ending.
    pub fn apply(self, rendered: String) -> String {
        match self {
            LineEnding::Lf => rendered,
            LineEnding::CrLf => rendered.replace('\n', "\r\n"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_reads_the_dominant_ending() {
        assert_eq!(LineEnding::detect("a\r\nb\r\n"), LineEnding::CrLf);
        assert_eq!(LineEnding::detect("a\nb\n"), LineEnding::Lf);
        assert_eq!(LineEnding::detect("a\r\nb\nc\n"), LineEnding::Lf);
        assert_eq!(LineEnding::detect("no break"), LineEnding::Lf);
    }

    #[test]
    fn test_apply_crlf_rewrites_every_break_once() {
        assert_eq!(LineEnding::CrLf.apply("a\nb\n".into()), "a\r\nb\r\n");
        assert_eq!(LineEnding::Lf.apply("a\nb\n".into()), "a\nb\n");
    }
}
