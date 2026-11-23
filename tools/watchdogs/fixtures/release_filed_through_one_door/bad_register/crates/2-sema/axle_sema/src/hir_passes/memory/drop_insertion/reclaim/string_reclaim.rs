//! A release registered where it is noticed, with no claim behind it: the
//! ledger never hears of it, so a second name on the storage files a second.

impl Walker<'_> {
    fn after_declaration(&mut self, local: LocalId) {
        if self.string_accumulators.contains(local) {
            self.register_cleanup(local);
        }
    }
}
