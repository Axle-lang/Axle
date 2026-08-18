//! Files one axis, and leaves the other unanswered.
fn run() {
    record(|| Decision {
        subject: Subject::BoundsCheck,
        ..Default::default()
    });
}
