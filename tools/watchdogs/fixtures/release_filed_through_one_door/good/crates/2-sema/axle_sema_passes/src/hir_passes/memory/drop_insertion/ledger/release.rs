//! The one door: origin, then claim, then the cleanup the claim earns.

impl Walker<'_> {
    pub(super) fn file_release(&mut self, local: LocalId, init: Option<&HirExpr>) -> Claim {
        self.join_backing(local, init);
        if self.releases.origin(&Backed::Local(local)).is_none() {
            if let Some(acquired) = self.acquisition_of(local, init) {
                self.releases
                    .originate(Backed::Local(local), acquired.origin());
            }
        }
        let claim = self.releases.claim(Backed::Local(local), ReleasePlan::ByType);
        if claim.is_granted() {
            self.register_cleanup(local);
        }
        claim
    }
}
