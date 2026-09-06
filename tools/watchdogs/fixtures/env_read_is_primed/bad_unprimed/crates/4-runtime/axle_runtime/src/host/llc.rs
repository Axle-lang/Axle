pub(crate) fn prime() { let _ = bytes(); }
fn bytes() -> i64 { let mut b = [0u8; 8]; crate::os_env::read_ascii("AXLE_LLC_BYTES", &mut b).is_some() as i64 }
