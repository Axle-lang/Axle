//! The regression the gate must catch through the setter: the flag is flipped
//! while lowering an AST call, so it answers only for a `hash_key` the user
//! source spells. A container's call arrives by template instantiation and
//! never reaches here.

impl LowerCtx {
    pub(crate) fn note_builtin_usage(&mut self, bid: BuiltinId) {
        if axle_hir::builtins::name_for(bid) == Some(fn_name::HASH_KEY) {
            self.program.set_uses_hash_key(true);
        }
    }
}
