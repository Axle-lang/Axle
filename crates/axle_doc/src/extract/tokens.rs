//! `Walker` token-stream helpers — signature / body / brace / field
//! / generics / identifier scanning. None of these advance state
//! through `parse_*` methods; they only consume tokens directly to
//! return a string slice (or skip silently).

use axle_lexer::Token;

use super::{Field, Visibility, Walker};

impl<'a> Walker<'a> {
    /// Read tokens until we hit `{` (function body) or `;`
    /// (native / interface method). Returns the slice as the
    /// signature string (sans the leading `fn` keyword which the
    /// caller adds back).
    pub(super) fn signature_until_body_or_semi(&mut self) -> Option<String> {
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

    pub(super) fn skip_body_or_semi(&mut self) {
        match self.peek_token() {
            Some(Token::LBrace) => self.skip_balanced_braces(),
            Some(Token::Semicolon) => {
                self.idx += 1;
            }
            _ => {}
        }
    }

    pub(super) fn skip_balanced_braces(&mut self) {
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

    pub(super) fn try_parse_field(&mut self) -> Option<Field> {
        // Snapshot — if the shape doesn't match a field, restore.
        let saved = self.idx;
        let field_start = self.cur_start();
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
        // Confirmed a field: bind a `/** … */` block that precedes it
        // (no-op when `///` lines are already pending).
        self.seed_block_doc(field_start);
        Some(Field {
            doc: std::mem::take(&mut self.pending_doc),
            visibility,
            name,
            ty,
        })
    }

    pub(super) fn try_parse_iface_method(&mut self) -> Option<String> {
        let saved = self.idx;
        let start = self.tokens[self.idx].span.start() as usize;
        let _name = self.consume_identifier()?;
        if !matches!(self.peek_token(), Some(Token::LParen)) {
            self.idx = saved;
            return None;
        }
        // Confirmed a method shape: bind any preceding `/** … */` block.
        self.seed_block_doc(start);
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
    pub(super) fn consume_generics(&mut self) -> String {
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

    pub(super) fn consume_until_lbrace(&mut self) -> String {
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

    pub(super) fn consume_identifier(&mut self) -> Option<String> {
        match self.tokens.get(self.idx).map(|t| &t.token)? {
            Token::Identifier(s) => {
                let s = s.clone();
                self.idx += 1;
                Some(s)
            }
            _ => None,
        }
    }

    pub(super) fn peek_token(&self) -> Option<&Token> {
        self.tokens.get(self.idx).map(|t| &t.token)
    }
}
