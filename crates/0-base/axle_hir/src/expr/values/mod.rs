//! What evaluating an expression yields and costs: whether it may run again
//! or elsewhere, its effect beyond its value, the leaves and children its value
//! is built from, the branches it picks between, whether its pointer may be
//! null, what a condition proves of the names it tests against `null`, and the width or round trip a numeric context forces.

pub mod branching;
mod carried;
pub mod effect;
pub mod evaluation;
pub mod float_width;
pub mod literal;
pub mod null_tests;
pub mod operand_nullability;
pub mod operand_run;
pub mod pure_leaf;
pub mod roundtrip;
pub mod shifted_width;
pub mod trivial_leaf;
pub mod value_children;
