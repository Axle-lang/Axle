//! `Walker` declaration parsers — the top-level token-stream walk
//! plus the six per-decl entry points (`parse_fn_decl`,
//! `parse_class`, `parse_interface`, the two `_body` variants, and
//! `parse_ctor_or_dtor`).

use axle_lexer::Token;

use super::{clean_doc_line, Class, Function, Interface, Module, Walker};

impl<'a> Walker<'a> {
    pub(super) fn walk(&mut self, module: &mut Module) {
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
                Token::Exception => {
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
    pub(super) fn parse_fn_decl(&mut self, native: bool) -> Option<Function> {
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

    /// Parse an `exception Name [extends Base] { body }` declaration.
    /// An `exception` uses the same grammar as a `class` — fields,
    /// methods, and a `constructor` live in the body — with an implicit
    /// `extends Exception` when no explicit base is given. Rendered as a
    /// class so the reference shows the throwable type, its base, its
    /// fields and its constructor.
    fn parse_exception(&mut self) -> Option<Class> {
        self.idx += 1; // consume `exception`
        let name = self.consume_identifier()?;
        let generics = self.consume_generics();
        let doc = std::mem::take(&mut self.pending_doc);

        // `extends Base` (explicit) or the implicit `Exception` base.
        let header = if matches!(self.peek_token(), Some(Token::Extends)) {
            self.idx += 1; // consume `extends`
            let base = self.consume_identifier().unwrap_or_default();
            let base_generics = self.consume_generics();
            format!("extends {base}{base_generics}")
        } else {
            "extends Exception".to_string()
        };

        let mut class = Class {
            doc,
            name,
            generics,
            header,
            ..Class::default()
        };
        // `{ body }` — fields, methods, and a `constructor`, parsed
        // exactly like a class body.
        if matches!(self.peek_token(), Some(Token::LBrace)) {
            self.idx += 1; // enter the body; parse_class_body runs at depth 1
            self.parse_class_body(&mut class);
        }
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
}
