use super::{Counts, Unit, percent};

#[test]
fn progress_uses_matching_units_when_only_one_total_is_available() {
    let done = Counts {
        files: Some(4),
        bytes: Some(3072),
    };
    let by_file = done.meter(Counts {
        files: Some(10),
        bytes: None,
    });
    assert_eq!(by_file.unit, Unit::Entries);
    assert_eq!(by_file.done, 4);
    assert_eq!(by_file.total, Some(10));

    let by_byte = done.meter(Counts {
        files: Some(10),
        bytes: Some(4096),
    });
    assert_eq!(by_byte.unit, Unit::Bytes);
    assert_eq!(by_byte.done, 3072);
    assert_eq!(by_byte.total, Some(4096));
}

#[test]
fn missing_or_inconsistent_totals_keep_the_position_without_a_percentage() {
    let done = Counts {
        files: None,
        bytes: Some(32),
    };
    for bytes in [None, Some(0), Some(16)] {
        let meter = done.meter(Counts {
            files: Some(40),
            bytes,
        });
        assert_eq!(meter.done, 32);
        assert_eq!(meter.total, None);
    }
}

#[test]
fn a_large_unfinished_transfer_does_not_round_up_to_completion() {
    assert_eq!(percent(u64::MAX - 1, u64::MAX), 99);
    assert_eq!(percent(u64::MAX, u64::MAX), 100);
}
