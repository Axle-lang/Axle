//! Statement-side traversal helpers.
//!
//! Two complementary surfaces live here :
//!
//! * [`ast_walk`] — `walk_block` / `walk_statement` / `walk_pattern` :
//!   full AST recursion against [`super::AstVisitor`]. Every compound
//!   statement recurses into all child blocks/expressions/types.
//! * [`stmt_visitor`] — [`StatementVisitor`] trait + `walk_stmt_tree`
//!   (leaf-only dispatch) and `walk_stmt_tree_with_recursion`
//!   (dispatch + auto-traverse children). Focused statement-only
//!   analyses that do not need the full `AstVisitor` machinery.

pub mod ast_walk;
pub mod stmt_visitor;

pub use ast_walk::{walk_block, walk_pattern, walk_statement};
pub use stmt_visitor::{walk_stmt_tree, walk_stmt_tree_with_recursion, StatementVisitor};
