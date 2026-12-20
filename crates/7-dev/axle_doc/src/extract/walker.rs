//! `Walker` declaration parsers — the top-level token-stream walk
//! plus the six per-decl entry points (`parse_fn_decl`,
//! `parse_class`, `parse_trait`, the two `_body` variants, and
//! `parse_constructor`).

use std::mem;

use axle_lexer::Token;

use super::{clean_doc_line, Class, Function, Module, Trait, Walker};

/// The word that names an exception's base, a word only after the name.
const EXTENDS: &str = "extends";
/// The header an exception with no written base is rendered with.
const IMPLICIT_EXCEPTION_HEADER: &str = "extends Exception";

impl<'a> Walker<'a> {
    pub(super) fn walk(&mut self, module: &mut Module) {
        // A file's first `/** … */` block is its module header (the stdlib
        // convention). Claim it before member attachment so a header
        // whitespace-adjacent to the first declaration is not bound to it.
        self.claim_module_header(module);
        while self.idx < self.tokens.len() {
            match &self.tokens[self.idx].token {
                Token::DocComment(s) => {
                    self.pending_doc.push(clean_doc_line(s));
                    self.idx += 1;
                }
                Token::At => {
                    // An annotation (`@link(…)` etc.) sits between a
                    // doc block and its `fn`, so the block is not
                    // whitespace-adjacent to the declaration. Bind it here
                    // and keep it pending for the declaration that follows.
                    self.open_decl();
                    self.skip_annotation();
                }
                Token::Extern => {
                    self.open_decl();
                    self.skip_extern_marker();
                    if let Some(fun) = self.parse_fn_decl(true) {
                        module.free_functions.push(fun);
                    }
                    self.module_doc_consumed = true;
                }
                Token::Fn => {
                    self.open_decl();
                    if let Some(fun) = self.parse_fn_decl(false) {
                        module.free_functions.push(fun);
                    }
                    self.module_doc_consumed = true;
                }
                Token::Class => {
                    self.open_decl();
                    if let Some(class) = self.parse_class() {
                        module.classes.push(class);
                    }
                    self.module_doc_consumed = true;
                }
                Token::Trait => {
                    self.open_decl();
                    if let Some(iface) = self.parse_trait() {
                        module.traits.push(iface);
                    }
                    self.module_doc_consumed = true;
                }
                Token::Exception => {
                    self.open_decl();
                    if let Some(class) = self.parse_exception() {
                        module.classes.push(class);
                    }
                    self.module_doc_consumed = true;
                }
                _ => {
                    // Any other top-level token: consume the
                    // pending doc as module-level (first time) or
                    // discard it (it didn't attach to anything we
                    // recognise).
                    if !self.module_doc_consumed && !self.pending_doc.is_empty() {
                        module.doc = mem::take(&mut self.pending_doc);
                        self.module_doc_consumed = true;
                    } else {
                        self.pending_doc.clear();
                    }
                    self.idx += 1;
                }
            }
        }
        // Trailing pending_doc with no attachment — only used at
        // module top level (a `///` run that never reached a decl).
        if !self.module_doc_consumed && !self.pending_doc.is_empty() {
            module.doc = mem::take(&mut self.pending_doc);
        }
    }

    /// Mark the start of a declaration and seed `pending_doc` from the
    /// `/** … */` block immediately preceding it, when no `///` lines
    /// are already pending.
    fn open_decl(&mut self) {
        self.seed_block_doc(self.cur_start());
    }

    /// Claim the file's first unconsumed `/** … */` block as the
    /// module header. No-op when a `///` module doc was already set or
    /// the file opens with no block.
    fn claim_module_header(&mut self, module: &mut Module) {
        if !module.doc.is_empty() {
            return;
        }
        if let Some(first) = self.block_docs.iter_mut().find(|b| !b.consumed) {
            first.consumed = true;
            module.doc = first.lines.clone();
            self.module_doc_consumed = true;
        }
    }

    /// Byte offset where the current token starts, or `usize::MAX` at
    /// end of input.
    pub(super) fn cur_start(&self) -> usize {
        self.tokens
            .get(self.idx)
            .map(|t| t.span.start() as usize)
            .unwrap_or(usize::MAX)
    }

    /// Bind the unconsumed `/** … */` block that sits immediately
    /// before `decl_start` (only whitespace in the gap) onto
    /// `pending_doc`. A no-op when `///` lines are already pending —
    /// those win — or when no adjacent block exists.
    pub(super) fn seed_block_doc(&mut self, decl_start: usize) {
        if !self.pending_doc.is_empty() {
            return;
        }
        // At most one block can be whitespace-adjacent to `decl_start`
        // (any nearer block would itself break the whitespace run); the
        // last match in source order is that block.
        let mut found: Option<usize> = None;
        for (i, block) in self.block_docs.iter().enumerate() {
            if block.consumed || block.end > decl_start {
                continue;
            }
            let gap_is_blank = self
                .source
                .get(block.end..decl_start)
                .is_some_and(|gap| gap.trim().is_empty());
            if gap_is_blank {
                found = Some(i);
            }
        }
        if let Some(i) = found {
            self.block_docs[i].consumed = true;
            self.pending_doc = self.block_docs[i].lines.clone();
        }
    }

    /// Skip an `@Name` / `@Name(args, …)` annotation, leaving
    /// `pending_doc` untouched so it flows to the declaration the
    /// annotation decorates.
    /// Step over an `extern "<abi>"` marker: the keyword and the ABI
    /// string that is part of it. The string is skipped by shape rather
    /// than validated — this walker extracts documentation, and the
    /// parser is what refuses an ABI nobody implements.
    fn skip_extern_marker(&mut self) {
        self.idx += 1; // consume `extern`
        if matches!(self.peek_token(), Some(Token::StringLiteral(_))) {
            self.idx += 1;
        }
    }

    fn skip_annotation(&mut self) {
        self.idx += 1; // consume `@`
        if matches!(self.peek_token(), Some(Token::Identifier(_))) {
            self.idx += 1;
        }
        if matches!(self.peek_token(), Some(Token::LParen)) {
            let mut depth = 0usize;
            while self.idx < self.tokens.len() {
                match &self.tokens[self.idx].token {
                    Token::LParen => {
                        depth += 1;
                        self.idx += 1;
                    }
                    Token::RParen => {
                        self.idx += 1;
                        // `saturating_sub` keeps a malformed annotation with
                        // an unbalanced `)` from underflowing `usize`; the
                        // `depth == 0` guard then ends the skip.
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => self.idx += 1,
                }
            }
        }
    }

    /// Caller has already consumed (or is sitting on) the `fn` /
    /// `extern "C" fn` token. Reads the signature up to `:` returntype
    /// then to the `{ body }` or terminating `;`.
    pub(super) fn parse_fn_decl(&mut self, native: bool) -> Option<Function> {
        // Skip the `fn` keyword.
        if matches!(self.peek_token(), Some(Token::Fn)) {
            self.idx += 1;
        }
        let signature = self.signature_until_body_or_semi()?;
        let doc = mem::take(&mut self.pending_doc);
        // Skip body (`{ ... }`) or terminator (`;`).
        self.skip_body_or_semi();
        Some(Function {
            doc,
            native,
            signature: format!("fn {signature}"),
        })
    }

    fn parse_class(&mut self) -> Option<Class> {
        self.idx += 1; // consume `class`
        let name = self.consume_identifier()?;
        let generics = self.consume_generics();
        // Optional `: Base, TraitA, TraitB` supertype clause — kept
        // verbatim so the rendered header can surface it.
        let header = self.consume_until_lbrace();
        let mut class = Class {
            doc: mem::take(&mut self.pending_doc),
            name,
            generics,
            header,
            ..Class::default()
        };
        self.parse_class_body(&mut class);
        Some(class)
    }

    /// Parse an `exception Name [extends Base] [: Trait…] { body }` declaration.
    /// An `exception` uses the same grammar as a `class` — fields,
    /// methods, and a constructor live in the body — with an implicit
    /// `Exception` base when no explicit one is given. Rendered as a
    /// class so the reference shows the throwable type, its base, its
    /// fields and its constructor.
    ///
    /// **Coupled grammar**: this is a deliberately decoupled
    /// re-implementation of
    /// `axle_parser::declarations::structs::exception` — the doc
    /// extractor scans tokens without building an AST. Any evolution of
    /// the `exception` grammar in the parser must be mirrored here, or
    /// the reference silently drops the new shape. The coincidence test
    /// at the bottom of this module pins the current shared surface.
    fn parse_exception(&mut self) -> Option<Class> {
        self.idx += 1; // consume `exception`
        let name = self.consume_identifier()?;
        let generics = self.consume_generics();
        let doc = mem::take(&mut self.pending_doc);

        // `extends Base [: Trait…]` or `: Trait…` (explicit), or the implicit
        // `Exception` base alone. `consume_until_lbrace` also consumes the
        // opening `{`, entering the body directly, so that branch skips the
        // `{`-consume below.
        let written = match self.peek_token() {
            Some(Token::Colon) => true,
            Some(Token::Identifier(word)) => word == EXTENDS,
            _ => false,
        };
        let (header, entered_body) = match written {
            true => (self.consume_until_lbrace(), true),
            false => (IMPLICIT_EXCEPTION_HEADER.to_string(), false),
        };

        let mut class = Class {
            doc,
            name,
            generics,
            header,
            ..Class::default()
        };
        // `{ body }` — fields, methods, and a constructor, parsed
        // exactly like a class body.
        if entered_body {
            self.parse_class_body(&mut class);
        } else if matches!(self.peek_token(), Some(Token::LBrace)) {
            self.idx += 1; // enter the body; parse_class_body runs at depth 1
            self.parse_class_body(&mut class);
        }
        Some(class)
    }

    fn parse_trait(&mut self) -> Option<Trait> {
        self.idx += 1; // consume `trait`
        let name = self.consume_identifier()?;
        let generics = self.consume_generics();
        let header = self.consume_until_lbrace();
        let mut iface = Trait {
            doc: mem::take(&mut self.pending_doc),
            name,
            generics,
            header,
            ..Trait::default()
        };
        self.parse_trait_body(&mut iface);
        Some(iface)
    }

    fn parse_class_body(&mut self, class: &mut Class) {
        let mut depth = 1usize;
        while self.idx < self.tokens.len() && depth > 0 {
            match &self.tokens[self.idx].token {
                Token::DocComment(s) => {
                    self.pending_doc.push(clean_doc_line(s));
                    self.idx += 1;
                }
                Token::At => {
                    self.seed_block_doc(self.cur_start());
                    self.skip_annotation();
                }
                Token::Extern => {
                    self.seed_block_doc(self.cur_start());
                    self.skip_extern_marker();
                    if let Some(fun) = self.parse_fn_decl(true) {
                        class.methods.push(fun);
                    }
                }
                Token::Fn => {
                    self.seed_block_doc(self.cur_start());
                    if let Some(fun) = self.parse_fn_decl(false) {
                        class.methods.push(fun);
                    }
                }
                Token::Identifier(name)
                    if *name == class.name
                        && matches!(
                            self.tokens.get(self.idx + 1).map(|t| &t.token),
                            Some(Token::LParen)
                        ) =>
                {
                    self.seed_block_doc(self.cur_start());
                    if let Some(fun) = self.parse_constructor() {
                        class.constructors.push(fun);
                    }
                }
                Token::LBrace => {
                    depth += 1;
                    self.idx += 1;
                }
                Token::RBrace => {
                    depth -= 1;
                    self.idx += 1;
                }
                Token::Pub | Token::Identifier(_) => {
                    // Field declaration: `[pub] name : type ,?`
                    // `try_parse_field` seeds its own block doc once the
                    // shape is confirmed, so a non-field token here can't
                    // strand a `/** … */` block.
                    if let Some(field) = self.try_parse_field() {
                        class.fields.push(field);
                    } else {
                        // A visibility modifier opens a method: the block doc
                        // sits before `pub`, not before the `fn` that follows.
                        if matches!(self.tokens[self.idx].token, Token::Pub) {
                            self.seed_block_doc(self.cur_start());
                        }
                        self.idx += 1;
                    }
                }
                _ => {
                    self.idx += 1;
                }
            }
        }
    }

    fn parse_trait_body(&mut self, iface: &mut Trait) {
        let mut depth = 1usize;
        while self.idx < self.tokens.len() && depth > 0 {
            match &self.tokens[self.idx].token {
                Token::DocComment(s) => {
                    self.pending_doc.push(clean_doc_line(s));
                    self.idx += 1;
                }
                Token::Fn => {
                    self.seed_block_doc(self.cur_start());
                    if let Some(fun) = self.parse_fn_decl(false) {
                        iface.methods.push(fun);
                    }
                }
                Token::Identifier(_) => {
                    // Trait method shorthand: `name(args) : ret;`
                    // `try_parse_iface_method` seeds its own block doc on
                    // a confirmed match, so a stray identifier can't
                    // strand a `/** … */` block.
                    if let Some(sig) = self.try_parse_iface_method() {
                        iface.methods.push(Function {
                            doc: mem::take(&mut self.pending_doc),
                            native: false,
                            signature: sig,
                        });
                    } else {
                        self.idx += 1;
                    }
                }
                Token::LBrace => {
                    depth += 1;
                    self.idx += 1;
                }
                Token::RBrace => {
                    depth -= 1;
                    self.idx += 1;
                }
                _ => {
                    self.idx += 1;
                }
            }
        }
    }

    fn parse_constructor(&mut self) -> Option<Function> {
        let name = match &self.tokens[self.idx].token {
            Token::Identifier(name) => name.clone(),
            _ => return None,
        };
        let start = self.tokens[self.idx].span.start() as usize;
        self.idx += 1;
        // Read the parameter list and an optional `! E` error set.
        let mut end = start;
        while self.idx < self.tokens.len() {
            match &self.tokens[self.idx].token {
                Token::LBrace | Token::Semicolon => break,
                _ => {
                    end = self.tokens[self.idx].span.end() as usize;
                    self.idx += 1;
                }
            }
        }
        let sig_src = self.source.get(start..end).unwrap_or("").trim();
        let mut signature = format!("{name}{}", sig_src.trim_start_matches(name.as_str()));
        signature = signature.trim().to_string();
        let doc = mem::take(&mut self.pending_doc);
        self.skip_body_or_semi();
        Some(Function {
            doc,
            native: false,
            signature,
        })
    }
}
