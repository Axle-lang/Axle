//! Token-walker that turns a `.axle` source file into a
//! [`Module`] containing one entry per top-level class /
//! interface / free function, plus the doc-comment block that
//! preceded each entry.
//!
//! Deliberately permissive: we accept anything the lexer can
//! tokenise. Malformed source survives the walk and just yields
//! less detailed entries (the bench tests for the lexer cover
//! every keyword we look for).

use axle_lexer::Token;
use axle_lexer::{tokenize, SpannedToken};

/// One Axle source file, post-extraction.
#[derive(Debug, Default)]
pub struct Module {
    pub label: String,
    pub doc: Vec<String>,
    pub free_functions: Vec<Function>,
    pub classes: Vec<Class>,
    pub interfaces: Vec<Interface>,
}

impl Module {
    pub fn is_empty(&self) -> bool {
        self.free_functions.is_empty()
            && self.classes.is_empty()
            && self.interfaces.is_empty()
            && self.doc.is_empty()
    }
}

#[derive(Debug)]
pub struct Function {
    pub doc: Vec<String>,
    pub native: bool,
    pub signature: String,
}

/// Per-field declared visibility. Matches the parser default
/// (`axle_parser::declarations::structs::parse_field_modifiers`):
/// no modifier ⇒ **Private**. Only `Public` reaches the rendered
/// reference — private / protected fields are implementation
/// detail (stdlib FFI `handle : i64` etc.) and would only pollute
/// the public surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Public,
    Protected,
    Private,
}

#[derive(Debug)]
pub struct Field {
    pub doc: Vec<String>,
    pub visibility: Visibility,
    pub name: String,
    pub ty: String,
}

#[derive(Debug, Default)]
pub struct Class {
    pub doc: Vec<String>,
    pub name: String,
    pub generics: String,
    /// Raw header text between the class name + generics and the
    /// opening `{` — usually `extends Foo` or `implements Bar, Baz`
    /// or both. Empty when the class has no parent / no interfaces.
    pub header: String,
    pub fields: Vec<Field>,
    pub constructors: Vec<Function>,
    pub destructors: Vec<Function>,
    pub methods: Vec<Function>,
}

#[derive(Debug, Default)]
pub struct Interface {
    pub doc: Vec<String>,
    pub name: String,
    pub generics: String,
    /// `extends Foo, Bar` text or empty.
    pub header: String,
    pub methods: Vec<Function>,
}

pub fn extract_module(label: &str, source: &str) -> Result<Module, String> {
    let tokens = tokenize(source).map_err(|errs| {
        errs.iter()
            .map(|e| format!("{}: {}", e.span.start(), e.message))
            .collect::<Vec<_>>()
            .join("; ")
    })?;
    let mut module = Module {
        label: label.to_string(),
        ..Module::default()
    };
    let mut walker = Walker {
        tokens: &tokens,
        idx: 0,
        source,
        pending_doc: Vec::new(),
        module_doc_consumed: false,
    };
    walker.walk(&mut module);
    Ok(module)
}

// ─────────────────────────────────────────────────────────────────
// Walker
// ─────────────────────────────────────────────────────────────────

struct Walker<'a> {
    tokens: &'a [SpannedToken],
    idx: usize,
    source: &'a str,
    pending_doc: Vec<String>,
    /// True after we've absorbed the first run of `///` lines as
    /// the module-level doc (or decided there isn't one). Stops
    /// us reattaching the module preamble to the first declaration.
    module_doc_consumed: bool,
}

impl<'a> Walker<'a> {
    fn walk(&mut self, module: &mut Module) {
        while self.idx < self.tokens.len() {
            match &self.tokens[self.idx].token {
                Token::DocComment(s) => {
                    self.pending_doc.push(clean_doc_line(s));
                    self.idx += 1;
                }
                Token::Native => {
                    self.idx += 1;
                    if let Some(fun) = self.parse_fn_decl(true) {
                        module.free_functions.push(fun);
                    }
                    self.module_doc_consumed = true;
                }
                Token::Fn => {
                    if let Some(fun) = self.parse_fn_decl(false) {
                        module.free_functions.push(fun);
                    }
                    self.module_doc_consumed = true;
                }
                Token::Class => {
                    if let Some(class) = self.parse_class() {
                        module.classes.push(class);
                    }
                    self.module_doc_consumed = true;
                }
                Token::Interface => {
                    if let Some(iface) = self.parse_interface() {
                        module.interfaces.push(iface);
                    }
                    self.module_doc_consumed = true;
                }
                _ => {
                    // Any other top-level token: consume the
                    // pending doc as module-level (first time) or
                    // discard it (it didn't attach to anything we
                    // recognise).
                    if !self.module_doc_consumed && !self.pending_doc.is_empty() {
                        module.doc = std::mem::take(&mut self.pending_doc);
                        self.module_doc_consumed = true;
                    } else {
                        self.pending_doc.clear();
                    }
                    self.idx += 1;
                }
            }
        }
        // Trailing pending_doc with no attachment — only used at
        // module top level.
        if !self.module_doc_consumed && !self.pending_doc.is_empty() {
            module.doc = std::mem::take(&mut self.pending_doc);
        }
    }

    /// Caller has already consumed (or is sitting on) the `fn` /
    /// `native fn` token. Reads the signature up to `:` returntype
    /// then to the `{ body }` or terminating `;`.
    fn parse_fn_decl(&mut self, native: bool) -> Option<Function> {
        // Skip the `fn` keyword.
        if matches!(self.peek_token(), Some(Token::Fn)) {
            self.idx += 1;
        }
        let signature = self.signature_until_body_or_semi()?;
        let doc = std::mem::take(&mut self.pending_doc);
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
        // Optional `extends Foo` / `implements Bar, Baz` — keep
        // verbatim so the rendered header can surface it.
        let header = self.consume_until_lbrace();
        let mut class = Class {
            doc: std::mem::take(&mut self.pending_doc),
            name,
            generics,
            header,
            ..Class::default()
        };
        self.parse_class_body(&mut class);
        Some(class)
    }

    fn parse_interface(&mut self) -> Option<Interface> {
        self.idx += 1; // consume `interface`
        let name = self.consume_identifier()?;
        let generics = self.consume_generics();
        let header = self.consume_until_lbrace();
        let mut iface = Interface {
            doc: std::mem::take(&mut self.pending_doc),
            name,
            generics,
            header,
            ..Interface::default()
        };
        self.parse_interface_body(&mut iface);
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
                Token::Native => {
                    self.idx += 1;
                    if let Some(fun) = self.parse_fn_decl(true) {
                        class.methods.push(fun);
                    }
                }
                Token::Fn => {
                    if let Some(fun) = self.parse_fn_decl(false) {
                        class.methods.push(fun);
                    }
                }
                Token::Constructor => {
                    if let Some(fun) = self.parse_ctor_or_dtor(false) {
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
                Token::Identifier(_) | Token::Public | Token::Private | Token::Protected => {
                    // Field declaration: `[pub|private|protected] name : type ,?`
                    if let Some(field) = self.try_parse_field() {
                        class.fields.push(field);
                    } else {
                        self.idx += 1;
                    }
                }
                _ => {
                    self.idx += 1;
                }
            }
        }
    }

    fn parse_interface_body(&mut self, iface: &mut Interface) {
        let mut depth = 1usize;
        while self.idx < self.tokens.len() && depth > 0 {
            match &self.tokens[self.idx].token {
                Token::DocComment(s) => {
                    self.pending_doc.push(clean_doc_line(s));
                    self.idx += 1;
                }
                Token::Fn => {
                    if let Some(fun) = self.parse_fn_decl(false) {
                        iface.methods.push(fun);
                    }
                }
                Token::Identifier(_) => {
                    // Interface method shorthand: `name(args) : ret;`
                    if let Some(sig) = self.try_parse_iface_method() {
                        iface.methods.push(Function {
                            doc: std::mem::take(&mut self.pending_doc),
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

    fn parse_ctor_or_dtor(&mut self, _is_dtor: bool) -> Option<Function> {
        let name = match &self.tokens[self.idx].token {
            Token::Constructor => "constructor".to_string(),
            _ => return None,
        };
        let start = self.tokens[self.idx].span.start() as usize;
        self.idx += 1;
        // Read the parameter list and an optional `throws T`.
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
        let mut signature = format!("{name}{}", sig_src.trim_start_matches("constructor"));
        signature = signature.trim().to_string();
        let doc = std::mem::take(&mut self.pending_doc);
        self.skip_body_or_semi();
        Some(Function {
            doc,
            native: false,
            signature,
        })
    }

    /// Read tokens until we hit `{` (function body) or `;`
    /// (native / interface method). Returns the slice as the
    /// signature string (sans the leading `fn` keyword which the
    /// caller adds back).
    fn signature_until_body_or_semi(&mut self) -> Option<String> {
        let start = self.tokens.get(self.idx)?.span.start() as usize;
        let mut end = start;
        let mut depth_paren = 0usize;
        let mut depth_angle = 0usize;
        while self.idx < self.tokens.len() {
            let tk = &self.tokens[self.idx];
            match &tk.token {
                Token::LBrace if depth_paren == 0 && depth_angle == 0 => break,
                Token::Semicolon if depth_paren == 0 && depth_angle == 0 => break,
                Token::LParen => {
                    depth_paren += 1;
                    end = tk.span.end() as usize;
                    self.idx += 1;
                }
                Token::RParen => {
                    depth_paren = depth_paren.saturating_sub(1);
                    end = tk.span.end() as usize;
                    self.idx += 1;
                }
                Token::Less => {
                    depth_angle += 1;
                    end = tk.span.end() as usize;
                    self.idx += 1;
                }
                Token::Greater => {
                    depth_angle = depth_angle.saturating_sub(1);
                    end = tk.span.end() as usize;
                    self.idx += 1;
                }
                _ => {
                    end = tk.span.end() as usize;
                    self.idx += 1;
                }
            }
        }
        let slice = self.source.get(start..end)?.trim();
        if slice.is_empty() {
            None
        } else {
            Some(slice.to_string())
        }
    }

    fn skip_body_or_semi(&mut self) {
        match self.peek_token() {
            Some(Token::LBrace) => self.skip_balanced_braces(),
            Some(Token::Semicolon) => {
                self.idx += 1;
            }
            _ => {}
        }
    }

    fn skip_balanced_braces(&mut self) {
        if !matches!(self.peek_token(), Some(Token::LBrace)) {
            return;
        }
        let mut depth = 0usize;
        while self.idx < self.tokens.len() {
            match &self.tokens[self.idx].token {
                Token::LBrace => {
                    depth += 1;
                    self.idx += 1;
                }
                Token::RBrace => {
                    self.idx += 1;
                    depth -= 1;
                    if depth == 0 {
                        return;
                    }
                }
                _ => self.idx += 1,
            }
        }
    }

    fn try_parse_field(&mut self) -> Option<Field> {
        // Snapshot — if the shape doesn't match a field, restore.
        let saved = self.idx;
        // Optional leading visibility modifier — matches the parser's
        // `parse_field_modifiers`. Absence ⇒ Private (parser default).
        let visibility = match self.peek_token() {
            Some(Token::Public) => {
                self.idx += 1;
                Visibility::Public
            }
            Some(Token::Protected) => {
                self.idx += 1;
                Visibility::Protected
            }
            Some(Token::Private) => {
                self.idx += 1;
                Visibility::Private
            }
            _ => Visibility::Private,
        };
        let name = match self.consume_identifier() {
            Some(n) => n,
            None => {
                self.idx = saved;
                return None;
            }
        };
        if !matches!(self.peek_token(), Some(Token::Colon)) {
            self.idx = saved;
            return None;
        }
        self.idx += 1; // consume `:`
        let ty_start = self.tokens[self.idx].span.start() as usize;
        let mut ty_end = ty_start;
        let mut depth_angle = 0usize;
        while self.idx < self.tokens.len() {
            let tk = &self.tokens[self.idx];
            match &tk.token {
                Token::Comma | Token::Semicolon | Token::RBrace if depth_angle == 0 => break,
                Token::Less => {
                    depth_angle += 1;
                    ty_end = tk.span.end() as usize;
                    self.idx += 1;
                }
                Token::Greater => {
                    depth_angle = depth_angle.saturating_sub(1);
                    ty_end = tk.span.end() as usize;
                    self.idx += 1;
                }
                _ => {
                    ty_end = tk.span.end() as usize;
                    self.idx += 1;
                }
            }
        }
        if matches!(self.peek_token(), Some(Token::Comma | Token::Semicolon)) {
            self.idx += 1;
        }
        let ty = self.source.get(ty_start..ty_end)?.trim().to_string();
        Some(Field {
            doc: std::mem::take(&mut self.pending_doc),
            visibility,
            name,
            ty,
        })
    }

    fn try_parse_iface_method(&mut self) -> Option<String> {
        let saved = self.idx;
        let start = self.tokens[self.idx].span.start() as usize;
        let _name = self.consume_identifier()?;
        if !matches!(self.peek_token(), Some(Token::LParen)) {
            self.idx = saved;
            return None;
        }
        let mut end = start;
        let mut depth_paren = 0usize;
        while self.idx < self.tokens.len() {
            let tk = &self.tokens[self.idx];
            match &tk.token {
                Token::Semicolon if depth_paren == 0 => {
                    self.idx += 1;
                    break;
                }
                Token::LBrace if depth_paren == 0 => break,
                Token::LParen => {
                    depth_paren += 1;
                    end = tk.span.end() as usize;
                    self.idx += 1;
                }
                Token::RParen => {
                    depth_paren = depth_paren.saturating_sub(1);
                    end = tk.span.end() as usize;
                    self.idx += 1;
                }
                _ => {
                    end = tk.span.end() as usize;
                    self.idx += 1;
                }
            }
        }
        let raw = self.source.get(start..end)?.trim();
        Some(raw.to_string())
    }

    /// `<T>` / `<K, V>` parsing. Returns the generic suffix
    /// including the angle brackets, or `""` when absent.
    fn consume_generics(&mut self) -> String {
        if !matches!(self.peek_token(), Some(Token::Less)) {
            return String::new();
        }
        let start = self.tokens[self.idx].span.start() as usize;
        let mut depth = 0usize;
        let mut end = start;
        while self.idx < self.tokens.len() {
            let tk = &self.tokens[self.idx];
            match &tk.token {
                Token::Less => {
                    depth += 1;
                    end = tk.span.end() as usize;
                    self.idx += 1;
                }
                Token::Greater => {
                    depth -= 1;
                    end = tk.span.end() as usize;
                    self.idx += 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {
                    end = tk.span.end() as usize;
                    self.idx += 1;
                }
            }
        }
        self.source.get(start..end).unwrap_or("").to_string()
    }

    fn consume_until_lbrace(&mut self) -> String {
        let start = self
            .tokens
            .get(self.idx)
            .map(|t| t.span.start() as usize)
            .unwrap_or(0);
        let mut end = start;
        while self.idx < self.tokens.len() {
            let tk = &self.tokens[self.idx];
            if matches!(tk.token, Token::LBrace) {
                self.idx += 1;
                break;
            }
            end = tk.span.end() as usize;
            self.idx += 1;
        }
        self.source.get(start..end).unwrap_or("").trim().to_string()
    }

    fn consume_identifier(&mut self) -> Option<String> {
        match self.tokens.get(self.idx).map(|t| &t.token)? {
            Token::Identifier(s) => {
                let s = s.clone();
                self.idx += 1;
                Some(s)
            }
            _ => None,
        }
    }

    fn peek_token(&self) -> Option<&Token> {
        self.tokens.get(self.idx).map(|t| &t.token)
    }
}

/// Strip the leading `///` and at most one space — `/// foo`
/// becomes `foo`, `///   foo` becomes `  foo` (we only eat one
/// space so intentional indentation in the comment survives).
fn clean_doc_line(raw: &str) -> String {
    let stripped = raw.trim_start_matches("///");
    if let Some(rest) = stripped.strip_prefix(' ') {
        rest.to_string()
    } else {
        stripped.to_string()
    }
}
