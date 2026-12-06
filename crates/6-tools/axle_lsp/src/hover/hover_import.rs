//! Hover over a `use` path.
//!
//! `use` declarations are dropped while lowering, so no HIR node answers under
//! the cursor; the line is read from the rope instead. A module segment says
//! which file (or stdlib module) it names; the imported leaf shows its
//! declaration and doc, found in the target project file or in the embedded
//! stdlib metadata.
//!
//! Entry: the document and the cursor. Exit: Markdown, or `None` when the
//! cursor is not on a word of a `use` line or the path resolves to nothing.

use std::path::Path;

use tower_lsp::lsp_types::Position;

use crate::outline::document_link;
use crate::session::conversions::{position_to_offset, LspLines};
use crate::session::document::Document;
use crate::session::imports::{self, module_use_path};
use crate::session::stdlib::stdlib;

use super::doc_comments::{render_doc_text, DocComments};

/// Root segment of the stdlib, which has no file in a user project.
const STDLIB_ROOT: &str = "std";

/// Declaration keywords a leaf import may name, longest prefixes first.
const DECLARATION_KEYWORDS: [&str; 9] = [
    "async fn ",
    "static fn ",
    "fn ",
    "struct ",
    "class ",
    "enum ",
    "trait ",
    "const ",
    "type ",
];

/// How many exports of a stdlib module the hover lists.
const MODULE_EXPORTS_SHOWN: usize = 12;

/// The hover Markdown for the word of a `use` line under `position`.
pub(super) fn resolve(doc: &Document, position: Position) -> Option<String> {
    let offset = position_to_offset(&doc.rope, position)? as usize;
    let line = LspLines::range_of(&doc.rope, position.line as usize)?;
    let text = doc.rope.byte_slice(line.start..line.end).to_string();
    let column = offset.checked_sub(line.start)?;
    let use_path = UsePath::read(&text, column)?;
    let heading = format!("```axle\nuse {}\n```", use_path.written());
    let body = match doc.path.as_ref() {
        _ if use_path.names_stdlib() => use_path.describe_stdlib(),
        Some(file) => use_path.describe_project(file),
        None => None,
    }?;
    Some(format!("{heading}\n\n{body}"))
}

/// The path under the cursor: the module segments up to and including the
/// hovered word, and whether that word is an imported leaf.
struct UsePath {
    segments: Vec<String>,
    leaf: bool,
}

impl UsePath {
    fn read(line: &str, column: usize) -> Option<Self> {
        let indent = line.len() - line.trim_start().len();
        let rest = line.trim_start().strip_prefix(imports::USE_PREFIX)?;
        let path_start = indent + imports::USE_PREFIX.len();
        let (word_start, word_end) = word_around(line, column)?;
        if word_start < path_start {
            return None;
        }
        let word = &line[word_start..word_end];
        let brace = rest.find('{').map(|at| at + path_start);
        let head_end = brace
            .or_else(|| rest.find(';').map(|at| at + path_start))
            .unwrap_or(line.len());
        let head = line[path_start..head_end]
            .trim_end()
            .trim_end_matches(imports::PATH_SEP);
        let mut segments: Vec<String> = head
            .split(imports::PATH_SEP)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let in_group = brace.is_some_and(|at| word_start > at);
        match in_group {
            true => {
                segments.push(word.to_string());
                Some(Self {
                    segments,
                    leaf: true,
                })
            }
            false => {
                let index = segments.iter().position(|s| s == word)?;
                let leaf = index + 1 == segments.len() && brace.is_none();
                segments.truncate(index + 1);
                Some(Self { segments, leaf })
            }
        }
    }

    fn written(&self) -> String {
        self.segments.join(imports::PATH_SEP)
    }

    fn names_stdlib(&self) -> bool {
        self.segments.first().is_some_and(|s| s == STDLIB_ROOT)
    }

    /// The module path, with the leaf dropped when the word is an import.
    fn module_segments(&self) -> &[String] {
        match self.leaf {
            true => &self.segments[..self.segments.len() - 1],
            false => &self.segments,
        }
    }

    fn describe_stdlib(&self) -> Option<String> {
        let module_path = self.module_segments().join("/");
        let modules = &stdlib().modules;
        if !self.leaf {
            return describe_stdlib_module(&module_path);
        }
        let name = self.segments.last()?;
        // A leaf can name a whole module (`use std::io::console`) as well as a symbol.
        let full = self.segments.join("/");
        if modules.iter().any(|m| m.path == full) {
            return describe_stdlib_module(&full);
        }
        for module in modules
            .iter()
            .filter(|m| m.path == module_path || m.path.starts_with(&format!("{module_path}/")))
        {
            let from = format!("`{}`", module_use_path(&module.path));
            if let Some(c) = module.hir.classes.iter().find(|c| &c.name == name) {
                return Some(symbol_block("class", name, &from, c.doc.as_deref()));
            }
            if let Some(t) = module.hir.types.iter().find(|t| &t.name == name) {
                return Some(symbol_block("type", name, &from, t.doc.as_deref()));
            }
            if let Some(f) = module.hir.functions.iter().find(|f| &f.name == name) {
                return Some(symbol_block("function", name, &from, f.doc.as_deref()));
            }
        }
        None
    }

    fn describe_project(&self, file: &Path) -> Option<String> {
        let target = document_link::module_file_of(file, self.module_segments())?;
        let shown = target.display().to_string();
        if !self.leaf {
            return Some(format!(
                "module `{}`\n\n`{shown}`",
                self.module_segments().join(imports::PATH_SEP)
            ));
        }
        let name = self.segments.last()?;
        let source = std::fs::read_to_string(&target).ok()?;
        match declaration_in(&source, name) {
            Some((header, doc)) => {
                let mut out = format!("```axle\n{header}\n```");
                if let Some(doc) = doc {
                    out.push_str(&format!("\n\n---\n\n{doc}"));
                }
                out.push_str(&format!("\n\n*from `{shown}`*"));
                Some(out)
            }
            None => Some(format!("`{name}` from `{shown}`")),
        }
    }
}

/// The stdlib module at `module_path` and a sample of what it exports.
fn describe_stdlib_module(module_path: &str) -> Option<String> {
    let module = stdlib().modules.iter().find(|m| m.path == module_path);
    let mut names: Vec<&str> = match module {
        Some(m) => m
            .hir
            .classes
            .iter()
            .map(|c| c.name.as_str())
            .chain(m.hir.types.iter().map(|t| t.name.as_str()))
            .collect(),
        None => stdlib()
            .modules
            .iter()
            .filter(|m| m.path.starts_with(&format!("{module_path}/")))
            .filter_map(|m| m.path[module_path.len() + 1..].split('/').next())
            .collect(),
    };
    names.sort_unstable();
    names.dedup();
    if module.is_none() && names.is_empty() {
        return None;
    }
    let shown: Vec<String> = names
        .iter()
        .take(MODULE_EXPORTS_SHOWN)
        .map(|n| format!("`{n}`"))
        .collect();
    let more = names.len().saturating_sub(MODULE_EXPORTS_SHOWN);
    let tail = match more {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    Some(format!(
        "stdlib module `{}`\n\n{}{tail}",
        module_use_path(module_path),
        shown.join(", ")
    ))
}

fn symbol_block(kind: &str, name: &str, from: &str, doc: Option<&str>) -> String {
    let mut out = format!("{kind} `{name}` — from {from}");
    if let Some(doc) = doc.map(render_doc_text).filter(|d| !d.is_empty()) {
        out.push_str(&format!("\n\n---\n\n{doc}"));
    }
    out
}

/// The declaration header of `name` in `source` and the doc comment right above it.
fn declaration_in(source: &str, name: &str) -> Option<(String, Option<String>)> {
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        let start = offset + (line.len() - line.trim_start().len());
        offset += line.len();
        let mut rest = line.trim_start();
        if let Some(after) = rest.strip_prefix("pub") {
            let after = after.trim_start();
            rest = match after.strip_prefix('(') {
                Some(inner) => inner.split_once(')').map_or(after, |(_, r)| r.trim_start()),
                None => after,
            };
        }
        let Some(after_keyword) = DECLARATION_KEYWORDS
            .iter()
            .find_map(|keyword| rest.strip_prefix(keyword))
        else {
            continue;
        };
        let declared = after_keyword
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .next()
            .unwrap_or_default();
        if declared != name {
            continue;
        }
        let header = line.trim().trim_end_matches('{').trim_end().to_string();
        let doc = DocComments::scan(source).markdown_for(source, start as u32);
        return Some((header, doc));
    }
    None
}

/// The byte range of the identifier the cursor `column` touches in `line`.
pub(super) fn word_around(line: &str, column: usize) -> Option<(usize, usize)> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let column = column.min(line.len());
    let start = line[..column]
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_word(*c))
        .last()
        .map_or(column, |(i, _)| i);
    let end = line[column..]
        .char_indices()
        .take_while(|(_, c)| is_word(*c))
        .last()
        .map_or(column, |(i, c)| column + i + c.len_utf8());
    (start < end).then_some((start, end))
}
