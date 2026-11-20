//! The field table's floor: one verdict per field, every owed field filed.

use super::*;

type Site = FieldSite<&'static str, &'static str, u32>;

const CTOR: &str = "Holder.new";

fn written(field: u32) -> Site {
    FieldSite {
        holder: "Holder",
        field,
        scope: FieldScope::Constructor(CTOR),
    }
}

#[test]
fn test_field_decisions_second_filing_held() {
    let mut table = FieldDecisions::new();
    assert_eq!(
        table.file(written(0), FieldOwner::Released),
        Filed::Accepted
    );
    let leak = FieldOwner::Leaked {
        reason: LeakReason::FieldWrittenOffSpine,
    };
    assert_eq!(table.file(written(0), leak), Filed::Held);
    assert_eq!(table.get(&written(0)), Some(FieldOwner::Released));
}

#[test]
fn test_field_decisions_close_lists_an_owed_field_never_filed() {
    let mut table = FieldDecisions::new();
    assert_eq!(
        table.file(written(0), FieldOwner::Released),
        Filed::Accepted
    );
    let closed = table.close([written(0), written(1)]);
    assert_eq!(closed.acquired(), &[written(1)]);
    assert!(closed.unproven().is_empty());
}

#[test]
fn test_field_decisions_unanswered_lists_only_declared_leaks() {
    let mut table = FieldDecisions::new();
    let teardown = FieldSite {
        holder: "Holder",
        field: 2,
        scope: FieldScope::Teardown,
    };
    let leak = FieldOwner::Leaked {
        reason: LeakReason::HolderWithoutDestructor,
    };
    assert_eq!(
        table.file(written(0), FieldOwner::Released),
        Filed::Accepted
    );
    assert_eq!(table.file(teardown, leak), Filed::Accepted);
    let unanswered: Vec<_> = table.unanswered().collect();
    assert_eq!(unanswered, vec![(&teardown, leak)]);
}
