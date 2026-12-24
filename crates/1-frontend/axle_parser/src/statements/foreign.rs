//! Constructs of another language — statement keywords, a `for` head, a return
//! type — refused where they begin.
//!
//! None of these words is reserved here, so the lexer hands them over as plain
//! identifiers and the statement parser reads `loop { … }` as a name followed by
//! a struct literal. The error then lands on the first token that cannot belong
//! to one (`expected `}`, found `.``), which names the wrong place, and the
//! recovery that follows reads the rest of the function as class members.
//!
//! Entry: the cursor is on the first token of a statement. Exit: either no
//! refusal and the cursor untouched, or an error spanning the foreign word, with
//! the head and block it introduced already consumed so parsing resumes after
//! them instead of inside them.
//!
//! A word is refused only in the shape that cannot be anything else — `loop`
//! before `{`, `switch (…)` before a block — so a function called `switch`, or a
//! variable called `loop`, keeps working.

use axle_lexer::Token;

use crate::error::ParseError;
use crate::messages;
use crate::parser::Parser;

/// The construct of another language a statement begins with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ForeignStatement {
    /// `loop { … }`.
    Loop,
    /// `switch (x) { … }`.
    Switch,
    /// `foreach (x in xs) { … }`.
    Foreach,
    /// `elif (c) { … }`, `elsif`, `elseif`.
    ElseIf,
    /// `unless (c) { … }`.
    Unless,
    /// `function f() { … }`, `def`, `fun`, `func`.
    FunctionKeyword,
}

impl ForeignStatement {
    /// The construct `word` introduces when it is followed by a `(…) {` head
    /// (`has_head_block`), a bare `{` (`opens_block`) or a name and a `(`
    /// (`names_function`), or `None` when the word is an ordinary identifier.
    fn of(word: &str, shape: StatementShape) -> Option<Self> {
        match word {
            "loop" if shape.opens_block => Some(Self::Loop),
            "switch" if shape.has_head_block => Some(Self::Switch),
            "foreach" if shape.has_head_block => Some(Self::Foreach),
            "elif" | "elsif" | "elseif" if shape.has_head_block => Some(Self::ElseIf),
            "unless" if shape.has_head_block => Some(Self::Unless),
            "function" | "def" | "fun" | "func" if shape.names_function => {
                Some(Self::FunctionKeyword)
            }
            _ => None,
        }
    }

    /// Whether a trailing `else` can follow the block of this construct, and so
    /// belongs to what the refusal consumes.
    fn takes_else(self) -> bool {
        matches!(self, Self::ElseIf | Self::Unless)
    }

    fn message(self, word: &str) -> String {
        match self {
            Self::Loop => messages::ERR_LOOP_IS_NOT_A_STATEMENT.to_string(),
            Self::Switch => messages::ERR_SWITCH_IS_NOT_A_STATEMENT.to_string(),
            Self::Foreach => messages::ERR_FOREACH_IS_NOT_A_STATEMENT.to_string(),
            Self::ElseIf => messages::else_if_spelling(word),
            Self::Unless => messages::ERR_UNLESS_IS_NOT_A_STATEMENT.to_string(),
            Self::FunctionKeyword => messages::function_keyword_spelling(word),
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Loop => messages::HINT_LOOP_IS_NOT_A_STATEMENT,
            Self::Switch => messages::HINT_SWITCH_IS_NOT_A_STATEMENT,
            Self::Foreach => messages::HINT_FOREACH_IS_NOT_A_STATEMENT,
            Self::ElseIf => messages::HINT_ELSE_IF_SPELLING,
            Self::Unless => messages::HINT_UNLESS_IS_NOT_A_STATEMENT,
            Self::FunctionKeyword => messages::HINT_FUNCTION_KEYWORD_SPELLING,
        }
    }
}

/// What follows the word at the cursor, as far as it decides the reading.
#[derive(Debug, Clone, Copy)]
struct StatementShape {
    /// The next token is `{`.
    opens_block: bool,
    /// The next tokens are a balanced `( … )` and then `{`.
    has_head_block: bool,
    /// The next tokens are a name and a `(`.
    names_function: bool,
}

impl Parser {
    /// The refusal owed to the statement at the cursor, when it begins with a
    /// construct of another language; the construct is consumed.
    pub(crate) fn refuse_foreign_statement(&mut self) -> Option<ParseError> {
        let Token::Identifier(word) = self.peek() else {
            return None;
        };
        let shape = StatementShape {
            opens_block: matches!(self.peek_ahead(1), Token::LBrace),
            has_head_block: self.parenthesised_head_then_block(1),
            names_function: matches!(self.peek_ahead(1), Token::Identifier(_))
                && matches!(self.peek_ahead(2), Token::LParen),
        };
        let foreign = ForeignStatement::of(word, shape)?;
        let message = foreign.message(word);
        let span = self.current_span();
        self.advance();
        self.skip_head_and_block();
        while foreign.takes_else() && self.match_token(&Token::Else) {
            self.match_token(&Token::If);
            self.skip_head_and_block();
        }
        Some(ParseError::with_hint(message, span, foreign.hint()).already_consumed())
    }

    /// The refusal owed to `for x in xs` and `for (x : xs)`, with the cursor just
    /// after the `for`: a loop iterates with `of`. The span is the separator, the
    /// word that is wrong; the rest of the head and the body are consumed.
    pub(crate) fn refuse_foreign_for_head(&mut self) -> Option<ParseError> {
        let open = usize::from(matches!(self.peek(), Token::LParen));
        if !matches!(self.peek_ahead(open), Token::Identifier(_)) {
            return None;
        }
        let separator = match self.peek_ahead(open + 1) {
            Token::Identifier(word) if word == "in" => "in",
            Token::Colon => ":",
            _ => return None,
        };
        for _ in 0..=open {
            self.advance();
        }
        let span = self.current_span();
        self.advance();
        self.skip_head_and_block();
        Some(
            ParseError::with_hint(
                messages::for_head_separator(separator),
                span,
                messages::HINT_FOR_HEAD_SEPARATOR,
            )
            .already_consumed(),
        )
    }

    /// The refusal owed to `fn f() -> T` and `fn f() T {`, with the cursor just
    /// after the parameter list: a return type follows `:`. The span is the arrow
    /// or the type; the rest of the signature and the body are consumed.
    pub(crate) fn refuse_foreign_return_clause(&mut self) -> Option<ParseError> {
        let message = if matches!(self.peek(), Token::Minus)
            && matches!(self.peek_ahead(1), Token::Greater)
        {
            messages::ERR_RETURN_TYPE_ARROW
        } else if (Self::is_type_token(self.peek()) || matches!(self.peek(), Token::Identifier(_)))
            && matches!(self.peek_ahead(1), Token::LBrace | Token::Semicolon)
        {
            messages::ERR_RETURN_TYPE_WITHOUT_COLON
        } else {
            return None;
        };
        let span = self.current_span();
        self.advance();
        self.skip_head_and_block();
        Some(ParseError::with_hint(message, span, messages::HINT_RETURN_TYPE).already_consumed())
    }

    /// `true` when the tokens from `offset` ahead are a balanced `( … )` and then
    /// `{`: the head-and-block shape of a statement, which a call
    /// (`switch(x);`) does not have.
    fn parenthesised_head_then_block(&self, offset: usize) -> bool {
        if !matches!(self.peek_ahead(offset), Token::LParen) {
            return false;
        }
        let mut depth = 0usize;
        let mut at = offset;
        loop {
            match self.peek_ahead(at) {
                Token::LParen => depth += 1,
                Token::RParen => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return matches!(self.peek_ahead(at + 1), Token::LBrace);
                    }
                }
                Token::Eof | Token::Semicolon => return false,
                _ => {}
            }
            at += 1;
        }
    }

    /// Consume everything up to the end of the next `{ … }` block: the head that
    /// introduces it (balanced parentheses, a signature, a type) and then the
    /// block itself. Stops without consuming at a `;` or a `}` outside any
    /// parenthesis, so a construct with no block of its own does not swallow the
    /// statement after it.
    pub(crate) fn skip_head_and_block(&mut self) {
        let mut parens = 0usize;
        while !self.is_at_end() {
            match self.peek() {
                Token::LParen => parens += 1,
                Token::RParen => parens = parens.saturating_sub(1),
                Token::LBrace if parens == 0 => break,
                Token::Semicolon | Token::RBrace if parens == 0 => return,
                _ => {}
            }
            self.advance();
        }
        let mut depth = 0usize;
        while !self.is_at_end() {
            match self.peek() {
                Token::LBrace => depth += 1,
                Token::RBrace => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        self.advance();
                        return;
                    }
                }
                _ => {}
            }
            self.advance();
        }
    }
}
