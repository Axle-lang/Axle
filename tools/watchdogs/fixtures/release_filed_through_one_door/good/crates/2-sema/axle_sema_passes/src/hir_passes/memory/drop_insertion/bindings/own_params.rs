//! The transfer IS the acquisition, and it is known before the walk begins.

impl Walker<'_> {
    fn adopt(&mut self, p: &OwnedParam) {
        self.releases
            .originate(Backed::Param(p.id), Origin::Acquired);
    }
}
