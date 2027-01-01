//! The tokens of a file, the code inside its strings included.
//!
//! The lexer hands a string over as one token, holes and all. An editor question
//! is as often about a name inside `"${…}"` as about one outside, so the tokens of
//! each hole are listed right after the string that holds them, at the offsets they
//! have in the file.
//!
//! Entry: a text. Exit: its tokens in the order they start, without the end
//! marker. A character the lexer rejects costs only itself.

use std::ops::Range;
use std::sync::OnceLock;

use axle_diagnostics::{SourceId, SourceMap, Span};

use axle_lexer::{tokenize_recovering, SpannedToken, TextPart, Token};

/// The tokens of `text`, every span addressing `source`.
pub(crate) fn code_tokens(text: &str, source: SourceId) -> Vec<SpannedToken> {
    let mut reader = Reader {
        source,
        tokens: Vec::new(),
    };
    reader.read(text, 0);
    reader.tokens
}

struct Reader {
    source: SourceId,
    tokens: Vec<SpannedToken>,
}

impl Reader {
    /// Add the tokens of `code`, which starts at byte `base` of the file.
    fn read(&mut self, code: &str, base: u32) {
        let (tokens, _) = tokenize_recovering(code, self.source);
        for token in tokens {
            if token.token == Token::Eof {
                continue;
            }
            let (start, end) = (token.span.start(), token.span.end());
            let holes = holes_of(&token.token);
            self.tokens.push(SpannedToken {
                token: token.token,
                span: Span::with_source(self.source, base + start, base + end),
            });
            for hole in holes {
                let written = start + hole.start..start + hole.end;
                let inner = code.get(written.start as usize..written.end as usize);
                self.read(inner.unwrap_or_default(), base + written.start);
            }
        }
    }
}

/// Where the code of each hole of `token` is written, counted from its opening
/// quote; nothing for a token that is no string.
pub(crate) fn holes_of(token: &Token) -> Vec<Range<u32>> {
    let Token::StringLiteral(text) = token else {
        return Vec::new();
    };
    text.parts()
        .iter()
        .filter_map(|part| match part {
            TextPart::Hole(hole) => Some(hole.written.clone()),
            TextPart::Plain(_) => None,
        })
        .collect()
}

/// The tokens of every file of one analysis, each file read at the first question
/// about it and kept: a project holds many files, and a request reads few.
#[derive(Debug, Default)]
pub(crate) struct LexedFiles {
    files: Vec<OnceLock<Vec<SpannedToken>>>,
}

impl LexedFiles {
    /// Nothing read yet of the files of `source_map`.
    pub(crate) fn of(source_map: &SourceMap) -> Self {
        Self {
            files: source_map.files().iter().map(|_| OnceLock::new()).collect(),
        }
    }

    /// The tokens of `source`; none for a file `source_map` does not hold.
    pub(crate) fn tokens_of(&self, source_map: &SourceMap, source: SourceId) -> &[SpannedToken] {
        let Some(file) = source_map.file(source) else {
            return &[];
        };
        self.files.get(source.0 as usize).map_or(&[], |tokens| {
            tokens.get_or_init(|| code_tokens(&file.text, source))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HERE: SourceId = SourceId::new(0);

    /// The text under each token, which is what its offsets are for.
    fn texts(text: &str) -> Vec<&str> {
        code_tokens(text, HERE)
            .iter()
            .map(|t| &text[t.span.start() as usize..t.span.end() as usize])
            .collect()
    }

    #[test]
    fn test_code_tokens_lists_the_code_of_a_hole_at_its_place_in_the_file() {
        assert_eq!(
            texts("let s = \"a ${user.name} é ${n}\";"),
            [
                "let",
                "s",
                "=",
                "\"a ${user.name} é ${n}\"",
                "user",
                ".",
                "name",
                "n",
                ";"
            ]
        );
    }

    #[test]
    fn test_code_tokens_reads_a_string_inside_a_hole() {
        let texts = texts("x = \"a ${f('b')} ${\\\"c ${d}\\\"}\";");
        assert!(texts.contains(&"'b'"), "{texts:?}");
    }

    #[test]
    fn test_code_tokens_keeps_the_rest_of_a_text_with_a_stray_character() {
        assert_eq!(texts("a § b"), ["a", "b"]);
    }

    #[test]
    fn test_tokens_of_an_unknown_file_are_none() {
        let map = SourceMap::new();
        let lexed = LexedFiles::of(&map);
        assert!(lexed.tokens_of(&map, HERE).is_empty());
        assert!(lexed.tokens_of(&map, SourceId::ANONYMOUS).is_empty());
    }
}
