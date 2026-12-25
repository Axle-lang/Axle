//! Per-module `/** … */` doc recovery for `StdlibMetadata`.
//!
//! Doc comments are dropped by the lexer, so the shipped metadata would
//! carry none. This pass re-reads each module's `.axle` source, recovers
//! every `/** … */` block (via [`axle_lexer::scan_doc_blocks`]), and
//! binds each block to the declaration it precedes — tracking class
//! bodies so a method's doc is keyed by `(class, method)`. The first
//! block in a file is the module header and is not bound to a
//! declaration.
//!
//! Output: raw doc text (description + `@tag` lines, framing already
//! stripped, joined by `\n`). The LSP renders it on hover / completion.

use std::collections::HashMap;

use axle_lexer::{scan_doc_blocks, tokenize, CommentForm, DocBlock, Token};

/// Method-table key under which a class's explicit constructor doc
/// is stored. A constructor has no identifier name of its own, so its doc
/// is bound to `(class, CTOR_KEY)`; the key is a reserved spelling no real
/// method can collide with (Axle methods are declared with `fn name`).
pub(crate) const CTOR_KEY: &str = "constructor";

/// Doc text recovered from one module's source, keyed for lookup
/// against the metadata exports.
#[derive(Default)]
pub(crate) struct ModuleDocs {
    /// Free function / class / trait name → raw doc text.
    pub(crate) by_name: HashMap<String, String>,
    /// `(class, method)` → raw doc text.
    pub(crate) by_method: HashMap<(String, String), String>,
}

impl ModuleDocs {
    /// Doc for a function export, whose name is bare (`println`) for a
    /// free function or `Class.method` for a method.
    pub(crate) fn for_function(&self, export_name: &str) -> Option<String> {
        match export_name.split_once('.') {
            Some((class, method)) => self.by_method.get(&(class.to_string(), method.to_string())),
            None => self.by_name.get(export_name),
        }
        .cloned()
    }

    /// Doc for a class / trait declaration by name.
    pub(crate) fn for_type(&self, name: &str) -> Option<String> {
        self.by_name.get(name).cloned()
    }

    /// Doc for `<class>::<method>` (the method name is the bare form held
    /// in `HirClassExport::methods`).
    pub(crate) fn for_method(&self, class: &str, method: &str) -> Option<String> {
        self.by_method
            .get(&(class.to_string(), method.to_string()))
            .cloned()
    }

    /// Doc for a class's explicit constructor, bound under the
    /// reserved [`CTOR_KEY`]. Backs the `new ClassName(` signature popup.
    pub(crate) fn for_ctor(&self, class: &str) -> Option<String> {
        self.by_method
            .get(&(class.to_string(), CTOR_KEY.to_string()))
            .cloned()
    }
}

/// Scan `source` for doc blocks and bind each to its declaration.
pub(crate) fn scan_module_docs(source: &str) -> ModuleDocs {
    let mut blocks = scan_doc_blocks(source);
    blocks.retain(|block| block.form == CommentForm::Block);
    let mut docs = ModuleDocs::default();
    let Ok(tokens) = tokenize(source) else {
        return docs;
    };

    let mut depth: i32 = 0;
    // Class bodies currently open, with the brace depth their body sits
    // at — the last entry is the enclosing class of any `fn` we meet.
    let mut class_stack: Vec<(String, i32)> = Vec::new();
    // A class/trait header parsed, awaiting its opening `{`.
    let mut pending_class: Option<String> = None;

    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i].token {
            Token::Class | Token::Trait | Token::Exception => {
                let kw_start = tokens[i].span.start() as usize;
                if let Some(name) = next_identifier(&tokens, i + 1) {
                    if let Some(doc) = doc_before(source, &blocks, kw_start) {
                        docs.by_name.insert(name.clone(), doc);
                    }
                    pending_class = Some(name);
                }
                i += 1;
            }
            Token::Fn => {
                let kw_start = tokens[i].span.start() as usize;
                if let Some(name) = next_identifier(&tokens, i + 1) {
                    if let Some(doc) = doc_before(source, &blocks, kw_start) {
                        match class_stack.last() {
                            Some((class, _)) => {
                                docs.by_method.insert((class.clone(), name), doc);
                            }
                            None => {
                                docs.by_name.insert(name, doc);
                            }
                        }
                    }
                }
                i += 1;
            }
            Token::Identifier(word)
                if class_stack
                    .last()
                    .is_some_and(|(class, body_depth)| class == word && *body_depth == depth)
                    && matches!(
                        tokens.get(i + 1).map(|next| &next.token),
                        Some(Token::LParen)
                    ) =>
            {
                // A constructor repeats its class's name; its doc binds to
                // the enclosing class under the reserved CTOR_KEY so the
                // LSP can surface it on the `new ClassName(` popup.
                let kw_start = tokens[i].span.start() as usize;
                if let (Some((class, _)), Some(doc)) =
                    (class_stack.last(), doc_before(source, &blocks, kw_start))
                {
                    docs.by_method
                        .insert((class.clone(), CTOR_KEY.to_string()), doc);
                }
                i += 1;
            }
            Token::LBrace => {
                depth += 1;
                if let Some(name) = pending_class.take() {
                    class_stack.push((name, depth));
                }
                i += 1;
            }
            Token::RBrace => {
                if class_stack.last().is_some_and(|(_, d)| *d == depth) {
                    class_stack.pop();
                }
                depth -= 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    docs
}

/// Raw doc text of the block immediately preceding `decl_start`. The
/// module-header block (index 0) is never bound to a declaration. The
/// gap between block and declaration may hold only whitespace,
/// annotations (`@link(…)`), and modifiers — a `{`, `}`, `;`, or
/// another `*/` means the block documents something else.
fn doc_before(source: &str, blocks: &[DocBlock], decl_start: usize) -> Option<String> {
    let mut best: Option<&DocBlock> = None;
    for block in blocks.iter().skip(1) {
        if block.end > decl_start {
            continue;
        }
        if source
            .get(block.end..decl_start)
            .is_some_and(|gap| !gap.contains(['{', '}', ';']) && !gap.contains("*/"))
        {
            best = Some(block);
        }
    }
    best.map(|b| b.lines.join("\n"))
}

/// The next `Identifier` at or after `from`, skipping nothing else —
/// used to read a declaration's name right after its keyword.
fn next_identifier(tokens: &[axle_lexer::SpannedToken], from: usize) -> Option<String> {
    match tokens.get(from)?.token {
        Token::Identifier(ref s) => Some(s.clone()),
        _ => None,
    }
}
