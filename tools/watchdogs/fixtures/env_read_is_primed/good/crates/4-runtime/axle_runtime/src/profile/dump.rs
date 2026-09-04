pub(crate) fn prime() { let _ = destination(); }
fn destination() -> bool { let mut p = [0u8; 8]; crate::os_env::read_ascii("AXLE_PROFILE_OUT", &mut p).is_some() }
