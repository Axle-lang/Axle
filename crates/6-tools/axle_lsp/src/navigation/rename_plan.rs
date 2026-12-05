//! The rename edit plan: every edit is verified against the text before any is
//! handed to the client, and one bad range refuses the whole rename.
//!
//! The HIR spans a rename consumes are recovered heuristically (declaration
//! names carry no span of their own), so a span can stand for a whole statement,
//! an enclosing class, or a different identifier. The plan therefore never
//! trusts a span: the text under it must spell the old name exactly. A rename
//! that cannot be proven edit-by-edit is refused, because a half-applied rename
//! leaves a program that no longer compiles and a wrongly-applied one rewrites
//! code the user never selected.
//!
//! Entry: use-site and declaration spans, the old and new spelling. Exit: a
//! [`WorkspaceEdit`] grouped per file, or a [`RenameRefusal`].

use std::collections::HashMap;

use tower_lsp::lsp_types::{TextEdit, Url, WorkspaceEdit};

use axle_diagnostics::{SourceMap, Span};

use super::identifier_at::CursorRefusal;
use crate::session::conversions::{to_tower_range, uri_for_source};

/// Why a rename was declined. Every variant carries what the user needs to act.
#[derive(Debug, Clone)]
pub enum RenameRefusal {
    /// The cursor is not on an identifier.
    Cursor(CursorRefusal),
    /// The cursor is on an identifier that names no renameable symbol.
    NotRenameable,
    /// The cursor identifier is not the symbol's own name (it sits inside an
    /// expression that merely encloses it, or names a trait-dispatched call).
    NotTheSymbolName {
        /// What the cursor spells.
        cursor: String,
        /// What the resolved symbol is called.
        symbol: String,
    },
    /// The symbol's declaration identifier could not be located in the source.
    DeclarationNotLocated {
        /// The symbol's spelling.
        name: String,
    },
    /// An edit range does not spell the old name.
    RangeTextMismatch {
        /// The offending span.
        span: Span,
        /// The spelling every edited range must carry.
        expected: String,
    },
    /// An edit range has no editor position (a source the map cannot place).
    UnmappableRange {
        /// The offending span.
        span: Span,
    },
    /// The new name is already held by another symbol of the same scope.
    NameCollision {
        /// The requested spelling.
        new_name: String,
    },
    /// The method overrides, or is overridden by, a method of the same name.
    OverrideFamily {
        /// The method's spelling.
        name: String,
    },
    /// The symbol has no occurrence to edit.
    NoOccurrences,
}

impl RenameRefusal {
    /// The sentence shown to the user.
    pub fn message(&self) -> String {
        match self {
            RenameRefusal::Cursor(CursorRefusal::NoToken) => {
                "Place the cursor on a name: a comment or blank space holds no symbol.".to_string()
            }
            RenameRefusal::Cursor(CursorRefusal::NotAnIdentifier) => {
                "Place the cursor on a name: a literal, keyword or operator holds no symbol."
                    .to_string()
            }
            RenameRefusal::NotRenameable => "This symbol can't be renamed — only locals, parameters, functions, methods, fields, and types are supported.".to_string(),
            RenameRefusal::NotTheSymbolName { cursor, symbol } => format!(
                "`{cursor}` is not the name of the symbol it sits in (`{symbol}`); \
                 place the cursor on `{symbol}` itself."
            ),
            RenameRefusal::DeclarationNotLocated { name } => format!(
                "The declaration of `{name}` could not be located in the source, \
                 so renaming it would leave the declaration behind."
            ),
            RenameRefusal::RangeTextMismatch { expected, .. } => format!(
                "Rename refused: an occurrence of `{expected}` could not be located \
                 exactly, and editing it would rewrite unrelated code."
            ),
            RenameRefusal::UnmappableRange { .. } => {
                "Rename refused: an occurrence has no position in an open source.".to_string()
            }
            RenameRefusal::NameCollision { new_name } => format!(
                "Rename refused: `{new_name}` is already declared in the same scope."
            ),
            RenameRefusal::OverrideFamily { name } => format!(
                "Rename refused: `{name}` overrides, or is overridden by, a method of the same \
                 name in the class hierarchy, and renaming one half would end the override."
            ),
            RenameRefusal::NoOccurrences => "Nothing to rename: no occurrence was found.".to_string(),
        }
    }
}

/// Which half of a shorthand initialiser `Name { x }` the renamed symbol is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShorthandRole {
    /// The symbol is the field: `x` becomes `new: x`, the binding keeps its name.
    Label,
    /// The symbol is the binding: `x` becomes `x: new`, the field keeps its name.
    Value,
}

/// The shorthand initialisers among a rename's spans. Their one token is both a
/// label and a value, so a plain replacement would rename the half the user did
/// not select.
#[derive(Debug, Clone)]
pub struct ShorthandInits {
    /// Spans of the initialisers written without a colon.
    pub spans: Vec<Span>,
    /// The half the renamed symbol is.
    pub role: ShorthandRole,
}

impl ShorthandInits {
    /// The replacement text for `span`: the plain new name, or the split
    /// `label: value` form when `span` is a shorthand initialiser.
    fn replacement_for(&self, span: Span, old_name: &str, new_name: &str) -> String {
        let key = (span.source().0, span.start(), span.end());
        let is_shorthand = self
            .spans
            .iter()
            .any(|s| (s.source().0, s.start(), s.end()) == key);
        match (is_shorthand, self.role) {
            (false, _) => new_name.to_string(),
            (true, ShorthandRole::Label) => format!("{new_name}: {old_name}"),
            (true, ShorthandRole::Value) => format!("{old_name}: {new_name}"),
        }
    }
}

/// The verified edits of one rename, grouped by file.
#[must_use = "a plan holds the edits; dropping it renames nothing"]
#[derive(Debug)]
pub struct EditPlan {
    changes: HashMap<Url, Vec<TextEdit>>,
}

impl EditPlan {
    /// Verify `spans` against the text and build one edit per distinct span.
    ///
    /// `active` is the file URI used for a span whose source has no path of its
    /// own (a buffer analysed alone).
    pub fn build(
        spans: &[Span],
        old_name: &str,
        new_name: &str,
        shorthand: &ShorthandInits,
        source_map: &SourceMap,
        active: &Url,
    ) -> Result<Self, RenameRefusal> {
        let mut unique: Vec<Span> = spans.to_vec();
        unique.sort_by_key(|s| (s.source().0, s.start(), s.end()));
        unique.dedup_by_key(|s| (s.source().0, s.start(), s.end()));

        let mut changes: HashMap<Url, Vec<TextEdit>> = HashMap::new();
        for span in unique {
            let covered = source_map
                .file(span.source())
                .and_then(|file| file.text.get(span.start() as usize..span.end() as usize));
            if covered != Some(old_name) {
                return Err(RenameRefusal::RangeTextMismatch {
                    span,
                    expected: old_name.to_string(),
                });
            }
            let range = source_map
                .span_to_lsp_range(span)
                .map(to_tower_range)
                .ok_or(RenameRefusal::UnmappableRange { span })?;
            let uri = uri_for_source(source_map, span.source()).unwrap_or_else(|| active.clone());
            changes.entry(uri).or_default().push(TextEdit {
                range,
                new_text: shorthand.replacement_for(span, old_name, new_name),
            });
        }
        if changes.is_empty() {
            return Err(RenameRefusal::NoOccurrences);
        }
        Ok(Self { changes })
    }

    /// The plan as the wire edit.
    pub fn into_workspace_edit(self) -> WorkspaceEdit {
        WorkspaceEdit {
            changes: Some(self.changes),
            document_changes: None,
            change_annotations: None,
        }
    }
}
