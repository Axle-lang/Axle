pub(crate) fn prime() { let _ = enabled(); }
fn enabled() -> bool { crate::os_env::is_set("AXLE_VERBOSE") }
