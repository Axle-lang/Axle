//! The legitimate shape: a whole-program scan over the final HIR is the sole
//! writer, through the named door, so both doors a `hash_key` call can arrive
//! through report the same answer.

pub(crate) fn run(program: &mut HirProgram) {
    program.set_uses_hash_key(hashes_a_key(program));
}
