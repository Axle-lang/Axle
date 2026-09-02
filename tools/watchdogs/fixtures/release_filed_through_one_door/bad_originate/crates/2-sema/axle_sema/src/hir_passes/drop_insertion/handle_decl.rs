//! A handler that vouches for storage on its own.

impl Walker<'_> {
    fn handle_variable_decl(&mut self, decl: HirVariableDecl) {
        self.releases
            .originate(Backed::Local(decl.local), Origin::Acquired);
    }
}
