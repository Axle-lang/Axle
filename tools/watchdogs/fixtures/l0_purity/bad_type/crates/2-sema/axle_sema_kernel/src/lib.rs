//! A kernel that named a domain type in code, not in prose.

/// The mechanism is generic; this signature is not.
pub fn widen(program: &HirProgram) -> u32 {
    program.len()
}
