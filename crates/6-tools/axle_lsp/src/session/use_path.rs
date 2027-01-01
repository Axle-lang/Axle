//! The paths a `use` statement writes, read off its tokens.
//!
//! Lowering drops `use` declarations, so no HIR node answers for them: hover,
//! go-to-definition and colours all read this one form. It follows the grammar of
//! the parser (several lines, groups, groups in groups, `as`), and keeps what it
//! can of a statement being typed.
//!
//! Entry: the tokens of a file. Exit: one [`UsePath`] per name imported.

use axle_diagnostics::Span;

use axle_lexer::{SpannedToken, Token};

/// How deep groups may nest before the rest is ignored. The parser refuses far
/// less; the bound only keeps a file full of `{` from exhausting the stack.
const MAX_GROUP_DEPTH: usize = 16;

/// One word of a path, where it is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PathSegment {
    pub(crate) name: String,
    pub(crate) span: Span,
}

/// The path of one imported name, its group prefix included: `use a::{b, c as d}`
/// holds `a::b` and `a::c`, and the two share the segment `a`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UsePath {
    pub(crate) segments: Vec<PathSegment>,
    /// The name after `as`.
    pub(crate) alias: Option<PathSegment>,
}

impl UsePath {
    /// Every path of every `use` statement of `tokens`, in the order written.
    pub(crate) fn all(tokens: &[SpannedToken]) -> Vec<Self> {
        let mut reader = Reader {
            tokens,
            at: 0,
            paths: Vec::new(),
        };
        while let Some(token) = reader.next() {
            if token.token == Token::Use {
                reader.tree(&[], 0);
            }
        }
        reader.paths
    }

    /// The names of the first `count` segments.
    pub(crate) fn names(&self, count: usize) -> Vec<&str> {
        let segments = self.segments.iter().take(count);
        segments.map(|segment| segment.name.as_str()).collect()
    }

    /// Whether the statement brings `name` into scope: its alias, else its last word.
    pub(crate) fn binds(&self, name: &str) -> bool {
        let bound = self.alias.as_ref().or(self.segments.last());
        bound.is_some_and(|word| word.name == name)
    }
}

struct Reader<'t> {
    tokens: &'t [SpannedToken],
    at: usize,
    paths: Vec<UsePath>,
}

impl<'t> Reader<'t> {
    fn next(&mut self) -> Option<&'t SpannedToken> {
        let token = self.tokens.get(self.at)?;
        self.at += 1;
        Some(token)
    }

    fn eat(&mut self, wanted: &Token) -> bool {
        let found = self.tokens.get(self.at).is_some_and(|t| t.token == *wanted);
        if found {
            self.at += 1;
        }
        found
    }

    fn segment(&mut self) -> Option<PathSegment> {
        let token = self.tokens.get(self.at)?;
        let Token::Identifier(name) = &token.token else {
            return None;
        };
        self.at += 1;
        Some(PathSegment {
            name: name.clone(),
            span: token.span,
        })
    }

    /// One path after `prefix`, or the group it ends with.
    fn tree(&mut self, prefix: &[PathSegment], depth: usize) {
        let mut segments = prefix.to_vec();
        loop {
            if self.eat(&Token::LBrace) {
                return self.group(&segments, depth + 1);
            }
            let Some(segment) = self.segment() else {
                break;
            };
            segments.push(segment);
            if !self.eat(&Token::ColonColon) {
                break;
            }
        }
        if segments.len() == prefix.len() {
            return;
        }
        let alias = match self.eat(&Token::As) {
            true => self.segment(),
            false => None,
        };
        self.paths.push(UsePath { segments, alias });
    }

    fn group(&mut self, prefix: &[PathSegment], depth: usize) {
        if depth > MAX_GROUP_DEPTH {
            return;
        }
        loop {
            self.tree(prefix, depth);
            if !self.eat(&Token::Comma) {
                break;
            }
        }
        self.eat(&Token::RBrace);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::SourceId;

    use super::*;
    use crate::session::code_tokens::code_tokens;

    /// Each path of `source` as `a::b`, followed by ` as c` when it has an alias.
    fn paths(source: &str) -> Vec<String> {
        UsePath::all(&code_tokens(source, SourceId::new(0)))
            .iter()
            .map(|path| {
                let written = path.names(path.segments.len()).join("::");
                match &path.alias {
                    Some(alias) => format!("{written} as {}", alias.name),
                    None => written,
                }
            })
            .collect()
    }

    #[test]
    fn test_all_expands_groups_and_aliases_over_several_lines() {
        let source = "use a::b;\npub use crate::{\n  c::D,\n  e::{F, G as H},\n};\nfn f() {}";
        assert_eq!(
            paths(source),
            ["a::b", "crate::c::D", "crate::e::F", "crate::e::G as H"]
        );
    }

    #[test]
    fn test_all_keeps_what_is_written_of_an_unfinished_statement() {
        assert_eq!(paths("use a::b::\nfn f() {}"), ["a::b"]);
        assert_eq!(paths("use a::{b, \nfn f() {}"), ["a::b"]);
        assert!(paths("use ;").is_empty());
    }

    #[test]
    fn test_all_ignores_a_path_outside_a_use() {
        assert!(paths("fn f() { let x = a::b(); }").is_empty());
    }

    #[test]
    fn test_all_survives_a_text_of_open_groups() {
        assert!(paths(&format!("use a::{}", "{".repeat(100_000))).is_empty());
    }

    #[test]
    fn test_segments_address_the_file() {
        let source = "use a::{bc};";
        let all = UsePath::all(&code_tokens(source, SourceId::new(0)));
        let span = all[0].segments[1].span;
        assert_eq!(&source[span.start() as usize..span.end() as usize], "bc");
    }
}
