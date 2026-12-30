//! Leaf-expression lowerings : literal / identifier / this /
//! scoped-path. They share the property of producing HirExpr
//! without recursing into sub-expressions.

pub mod identifier;
pub mod literals;
pub mod null_guard;
pub mod scoped_path;
pub mod self_expr;
