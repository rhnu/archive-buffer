use super::{CacheLimit, Delivery, ExtractOutput, GroupSurvey, ItemResult, Survey, SurveyOutput};
use crate::engine::Entry;
use crate::format::Format;

const EMPTY_ZIP: &[u8] = b"PK\x05\x06\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";

fn entry(index: u32, size: usize) -> Entry {
    Entry {
        index,
        size: Some(size as u64),
        path: index.to_string(),
        is_dir: false,
        encrypted: false,
        is_link: false,
    }
}

fn deliver(output: &mut impl ExtractOutput, index: u32, bytes: &[u8]) {
    output.start(index).unwrap();
    assert_eq!(output.write(bytes).unwrap(), bytes.len());
    output.finish(index, ItemResult::Ok).unwrap();
}

#[test]
fn bounds_ordinary_cache_more_tightly_than_standard_volumes() {
    let mib = 1024 * 1024;
    let entries = [entry(2, 16 * mib), entry(5, 16 * mib)];
    let indices = [2, 5];
    let room = 100 * mib as u64;

    assert_eq!(
        CacheLimit::Ordinary
            .byte_allowance(&entries, &indices, room)
            .unwrap(),
        None
    );
    assert!(
        CacheLimit::StandardVolumes
            .byte_allowance(&entries, &indices, room)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        CacheLimit::StandardVolumes
            .byte_allowance(&entries, &indices, 24 * mib as u64)
            .unwrap(),
        None
    );

    let large = [entry(2, 70 * mib)];
    assert_eq!(
        CacheLimit::Ordinary
            .byte_allowance(&large, &[2], 1024 * mib as u64)
            .unwrap(),
        None
    );
}

#[test]
fn empty_items_still_require_cache_metadata_space() {
    let entries = [entry(2, 0)];
    assert_eq!(
        CacheLimit::StandardVolumes
            .byte_allowance(&entries, &[2], 1)
            .unwrap(),
        None
    );
}

#[test]
fn unknown_size_is_measured_and_incomplete_streams_fail() {
    let mut entries = [entry(0, 0)];
    entries[0].size = None;
    let mut output = SurveyOutput {
        entries: &entries,
        delivery: Delivery::new(&[0]).unwrap(),
        observations: vec![(0, None)],
        active: None,
        cache: None,
    };
    output.start(0).unwrap();
    output.write(b"part").unwrap();
    assert!(output.finish(0, ItemResult::UnexpectedEnd).is_err());
    output.reset();
    deliver(&mut output, 0, b"whole");
    let (observations, _) = output.into_result().unwrap();
    assert_eq!(observations, [(5, None)]);
}

#[test]
fn reports_observations_in_requested_order_after_out_of_order_delivery() {
    let entries = [entry(3, 0), entry(9, EMPTY_ZIP.len())];
    let mut output = SurveyOutput {
        entries: &entries,
        delivery: Delivery::new(&[3, 9]).unwrap(),
        observations: vec![(0, None); 2],
        active: None,
        cache: None,
    };
    deliver(&mut output, 9, EMPTY_ZIP);
    assert!(output.start(9).is_err());
    assert!(output.delivery.check_complete().is_err());
    deliver(&mut output, 3, &[]);

    let (observations, _) = output.into_result().unwrap();
    assert_eq!(observations[0], (0, None));
    let (length, candidate) = observations[1];
    assert_eq!(length, EMPTY_ZIP.len() as u64);
    assert_eq!(candidate.unwrap().format, Format::Zip);
}

#[test]
fn postpones_out_of_order_slices_until_their_bytes_can_be_consumed_in_order() {
    let (first, second) = EMPTY_ZIP.split_at(2);
    let entries = [entry(3, first.len()), entry(9, second.len())];
    let mut survey = Survey::new();
    let mut total = 0;
    {
        let mut output = GroupSurvey {
            entries: &entries,
            delivery: Delivery::new(&[3, 9]).unwrap(),
            survey: &mut survey,
            total: &mut total,
            next: 0,
            active: None,
        };
        deliver(&mut output, 9, second);
        deliver(&mut output, 3, first);
        output.delivery.check_complete().unwrap();
        assert_eq!(output.next, 1);
    }
    {
        let mut output = GroupSurvey {
            entries: &entries,
            delivery: Delivery::new(&[9]).unwrap(),
            survey: &mut survey,
            total: &mut total,
            next: 0,
            active: None,
        };
        deliver(&mut output, 9, second);
    }

    assert_eq!(total, EMPTY_ZIP.len() as u64);
    assert_eq!(survey.finish().unwrap().format, Format::Zip);
}
