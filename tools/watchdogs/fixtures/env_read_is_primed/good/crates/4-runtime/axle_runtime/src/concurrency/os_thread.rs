pub(crate) fn spawn() {
    crate::exception::verbose::prime();
    crate::host::llc::prime();
    crate::profile::prime();
}
