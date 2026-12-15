//! Public API contracts for optimistic concurrency and validation.

use proptest::prelude::*;
use proptest::test_runner::FileFailurePersistence;
use ticket_domain::{CloseError, InvalidTicketVersion, Status, TicketState, TicketVersion};

#[test]
fn version_is_a_positive_postgres_bigint() -> Result<(), InvalidTicketVersion> {
    for invalid in [i64::MIN, -1, 0] {
        assert_eq!(TicketVersion::try_from(invalid), Err(InvalidTicketVersion));
    }
    for valid in [1, 2, i64::MAX] {
        assert_eq!(TicketVersion::try_from(valid)?.get(), valid);
    }
    Ok(())
}

#[test]
fn only_the_first_close_commits() -> Result<(), InvalidTicketVersion> {
    let mut ticket = TicketState::open();
    let initial = TicketVersion::try_from(1)?;
    let next = TicketVersion::try_from(2)?;
    assert_eq!(ticket.close(initial), Ok(()));
    assert_eq!(ticket.version(), next);
    assert_eq!(ticket.status(), Status::Closed);

    let committed = ticket.clone();
    assert_eq!(ticket.close(initial), Err(CloseError::StaleVersion));
    assert_eq!(ticket.close(next), Err(CloseError::AlreadyClosed));
    assert_eq!(ticket, committed);
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: Some(Box::new(FileFailurePersistence::Direct(
            "tests/close_ticket.proptest-regressions",
        ))),
        ..ProptestConfig::default()
    })]

    #[test]
    fn arbitrary_retries_cannot_close_twice(
        versions in prop::collection::vec(prop_oneof![Just(1_i64), Just(2), any::<i64>()], 0..64)
    ) {
        let mut ticket = TicketState::open();
        let mut successes = 0;
        for &raw in &versions {
            let parsed = TicketVersion::try_from(raw);
            prop_assert_eq!(parsed.is_ok(), raw > 0);
            let Ok(version) = parsed else { continue };
            let before = ticket.clone();
            if ticket.close(version).is_ok() {
                prop_assert_eq!(raw, 1);
                successes += 1;
            } else {
                prop_assert_eq!(&ticket, &before);
            }
        }
        let expected = i64::from(versions.contains(&1));
        prop_assert_eq!(successes, expected);
        prop_assert_eq!(ticket.version().get(), 1 + expected);
        prop_assert_eq!(ticket.status() == Status::Closed, expected == 1);
    }
}
