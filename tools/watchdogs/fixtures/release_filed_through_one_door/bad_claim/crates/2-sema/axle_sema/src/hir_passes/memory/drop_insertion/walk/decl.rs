//! A per-binding handler that files its own release.

impl Walker<'_> {
    fn handle_variable_decl(&mut self, decl: HirVariableDecl) {
        // Straight to the ledger: no origin stated, no cleanup registered.
        let claim = self.releases.claim(Backed::Local(decl.local), ReleasePlan::ByType);
        if claim.is_granted() {
            self.register_cleanup(decl.local);
        }
    }
}
