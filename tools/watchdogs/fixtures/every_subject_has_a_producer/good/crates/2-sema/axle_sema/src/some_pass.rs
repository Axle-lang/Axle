//! Files every axis the enumeration offers.
fn run() {
    record(|| Decision {
        subject: Subject::BoundsCheck,
        ..Default::default()
    });
    record(|| Decision {
        subject: Subject::TailCall,
        ..Default::default()
    });
}
