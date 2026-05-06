//! Leaf-expression lowerings : literal / identifier / this /
//! scoped-path. Grouped under `leaves/` per the S-05 audit
//! recommendation ; they share the property of producing
//! HirExpr without recursing into sub-expressions.

pub mod identifier;
pub mod literals;
pub mod scoped_path;
pub mod this_expr;
