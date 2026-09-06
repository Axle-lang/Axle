//! A tuning knob read wherever it is first needed — the shape the gate exists to reject.
pub(crate) fn verbose_tail() -> bool { crate::os_env::is_set("AXLE_TAIL") }
