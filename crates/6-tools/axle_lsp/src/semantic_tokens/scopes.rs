//! Where in the program a token stands: the brackets open around it, what each of
//! them holds, and the bindings in sight.
//!
//! The text may be broken, so a closing bracket that matches nothing is ignored and
//! a brace closes the groups left open inside it. The file itself is the outermost
//! region and never closes.
//!
//! Entry: the brackets, one after the other, and what the words before them
//! announced. Exit: the region of a token and the role of a bound name.

use std::mem;

use super::role::Role;

/// What a pair of brackets holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Region {
    /// Outside every bracket.
    File,
    /// The members of a class, a struct, an exception or an `impl` block.
    TypeBody,
    /// The methods of a trait, which may have no body.
    TraitBody,
    EnumBody,
    /// Statements, or the arms of a `match`.
    Block,
    /// The `name: value` list of a struct literal, or of a pattern.
    Fields,
    /// The parameters of a function, a method or a constructor.
    Parameters,
    /// The parameters of a function written in place.
    LambdaParameters,
    /// What an enum variant carries.
    Payload,
    /// Names a pattern binds.
    Binders,
    /// The head of a `for`.
    LoopHead,
    /// The exception a `catch` names.
    CatchHead,
    /// The arguments of an annotation.
    Annotation,
    /// Any other group: arguments, a parenthesised expression, an index.
    Group,
}

/// The bracket that opened a region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opener {
    Brace,
    Group,
}

struct Frame<'t> {
    region: Region,
    opener: Opener,
    bindings: Vec<(&'t str, Role)>,
}

/// The open regions, innermost last.
pub(super) struct Scopes<'t> {
    file: Frame<'t>,
    open: Vec<Frame<'t>>,
    next_brace: Option<Region>,
    next_group: Option<Region>,
    /// Bindings written before the block they live in: parameters, the name of a
    /// caught exception.
    waiting: Vec<(&'t str, Role)>,
}

impl<'t> Scopes<'t> {
    pub(super) fn new() -> Self {
        Self {
            file: Frame {
                region: Region::File,
                opener: Opener::Brace,
                bindings: Vec::new(),
            },
            open: Vec::new(),
            next_brace: None,
            next_group: None,
            waiting: Vec::new(),
        }
    }

    /// The innermost region.
    pub(super) fn region(&self) -> Region {
        self.open.last().unwrap_or(&self.file).region
    }

    /// The next `{` opens `region`.
    pub(super) fn expect_brace(&mut self, region: Region) {
        self.next_brace = Some(region);
    }

    /// The next `(` opens `region`.
    pub(super) fn expect_group(&mut self, region: Region) {
        self.next_group = Some(region);
    }

    /// What the next `{` was announced to open.
    pub(super) fn expected_brace(&self) -> Option<Region> {
        self.next_brace
    }

    /// A `{`, which opens `otherwise` when nothing announced it.
    pub(super) fn open_brace(&mut self, otherwise: Region) {
        self.next_group = None;
        self.open.push(Frame {
            region: self.next_brace.take().unwrap_or(otherwise),
            opener: Opener::Brace,
            bindings: mem::take(&mut self.waiting),
        });
    }

    /// A `(`, which opens `otherwise` when nothing announced it.
    pub(super) fn open_group(&mut self, otherwise: Region) {
        self.open.push(Frame {
            region: self.next_group.take().unwrap_or(otherwise),
            opener: Opener::Group,
            bindings: Vec::new(),
        });
    }

    /// A `[`.
    pub(super) fn open_index(&mut self) {
        self.open.push(Frame {
            region: Region::Group,
            opener: Opener::Group,
            bindings: Vec::new(),
        });
    }

    /// A `}`.
    pub(super) fn close_brace(&mut self) {
        let brace = self.open.iter().rposition(|f| f.opener == Opener::Brace);
        if let Some(brace) = brace {
            self.open.truncate(brace);
        }
        self.forget_expectations();
    }

    /// A `)` or a `]`.
    pub(super) fn close_group(&mut self) {
        let closes = self.open.last().is_some_and(|f| f.opener == Opener::Group);
        if closes {
            self.open.pop();
        }
    }

    /// A `;`: whatever was announced does not come.
    pub(super) fn end_statement(&mut self) {
        self.forget_expectations();
    }

    fn forget_expectations(&mut self) {
        self.next_brace = None;
        self.next_group = None;
        self.waiting.clear();
    }

    /// `name` is bound from here to the end of the innermost block.
    pub(super) fn bind(&mut self, name: &'t str, role: Role) {
        let mut innermost_first = self.open.iter_mut().rev();
        let block = innermost_first.find(|f| f.opener == Opener::Brace);
        let frame = block.unwrap_or(&mut self.file);
        frame.bindings.push((name, role));
    }

    /// `name` is bound in the next block.
    pub(super) fn bind_in_next_block(&mut self, name: &'t str, role: Role) {
        self.waiting.push((name, role));
    }

    /// What `name` is bound to, the innermost binding first.
    pub(super) fn lookup(&self, name: &str) -> Option<Role> {
        let waiting = self.waiting.iter().rev();
        let bound = self.open.iter().rev().chain([&self.file]);
        waiting
            .chain(bound.flat_map(|frame| frame.bindings.iter().rev()))
            .find(|(bound, _)| *bound == name)
            .map(|(_, role)| *role)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic_tokens::legend::{Mod, Tok};

    const LOCAL: Role = Role::of(Tok::Variable);

    #[test]
    fn test_a_binding_ends_with_its_block() {
        let mut scopes = Scopes::new();
        scopes.open_brace(Region::Block);
        scopes.bind("outer", LOCAL);
        scopes.open_brace(Region::Block);
        scopes.bind("outer", LOCAL.with(Mod::Mutable));
        assert_eq!(scopes.lookup("outer"), Some(LOCAL.with(Mod::Mutable)));
        scopes.close_brace();
        assert_eq!(scopes.lookup("outer"), Some(LOCAL));
        scopes.close_brace();
        assert_eq!(scopes.lookup("outer"), None);
    }

    #[test]
    fn test_a_parameter_lives_in_the_next_block_only() {
        let mut scopes = Scopes::new();
        scopes.expect_brace(Region::Block);
        scopes.bind_in_next_block("p", LOCAL);
        scopes.open_brace(Region::Fields);
        assert_eq!(scopes.region(), Region::Block);
        assert_eq!(scopes.lookup("p"), Some(LOCAL));
        scopes.close_brace();
        assert_eq!(scopes.lookup("p"), None);

        scopes.bind_in_next_block("p", LOCAL);
        scopes.end_statement();
        scopes.open_brace(Region::Block);
        assert_eq!(scopes.lookup("p"), None, "a signature without a body");
    }

    #[test]
    fn test_brackets_that_match_nothing_leave_the_regions_coherent() {
        let mut scopes = Scopes::new();
        scopes.close_brace();
        scopes.close_group();
        assert_eq!(scopes.region(), Region::File);
        scopes.open_brace(Region::TypeBody);
        scopes.open_group(Region::Group);
        scopes.open_index();
        scopes.close_brace();
        assert_eq!(scopes.region(), Region::File);
    }
}
