//! What evaluating an expression yields and costs: whether it may run again
//! or elsewhere, its effect beyond its value, the leaves and children its value
//! is built from, the branches it picks between, whether its pointer may be
//! null, and the width or round trip a numeric context forces.

pub mod branching;
pub mod effect;
pub mod evaluation;
pub mod float_width;
pub mod literal;
pub mod operand_nullability;
pub mod pure_leaf;
pub mod roundtrip;
pub mod runs_apart;
pub mod shifted_width;
pub mod trivial_leaf;
pub mod value_children;
