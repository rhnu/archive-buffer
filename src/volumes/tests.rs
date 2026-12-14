use super::{
    RenamedOrder, has_complete_subset, has_independent_rar_starts, independent_count, raw_subsets,
    renamed_order, standard_order,
};
use crate::format::Format;
use crate::probe::{Candidate, VolumeKind};

fn names(physical: &[&str]) -> Vec<String> {
    physical.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn orders_standard_members_in_physical_order() {
    for members in [
        [
            "volumes/media.003",
            "volumes/media.001",
            "volumes/media.002",
        ],
        ["volumes/a.7z.003", "volumes/a.7z.001", "volumes/a.7z.002"],
        [
            "volumes/a.part03.rar",
            "volumes/a.part01.rar",
            "volumes/a.part02.rar",
        ],
        ["volumes/a.r01", "volumes/a.rar", "volumes/a.r00"],
        ["volumes/A.ZIP", "volumes/a.z01", "volumes/a.z02"],
    ] {
        assert_eq!(
            standard_order(&names(&members)).unwrap(),
            Some(vec![1, 2, 0])
        );
    }
}

#[test]
fn rejects_gaps_and_a_missing_zip_terminal() {
    for (members, missing_name) in [
        (["media.001", "media.003"], "media.002"),
        (["a.part02.rar", "a.part03.rar"], "a.part01.rar"),
        (["a.RAR", "a.r01"], "a.r00"),
        (["a.z01", "a.z02"], "a.zip"),
        (["a.z02", "a.zip"], "a.z01"),
        (["a.part1.rar", "a.part01.rar"], "a.part1.rar"),
    ] {
        assert!(
            standard_order(&names(&members))
                .unwrap_err()
                .to_string()
                .contains(missing_name)
        );
    }
}

#[test]
fn does_not_group_unrelated_entries_or_lone_renamed_input() {
    for members in [
        &["a.001", "a.002", "README.txt"][..],
        &["a/a.001", "b/a.002"],
        &["a.001", "b.002"],
        &["a.part1.rar", "a.001"],
        &["a.017"],
    ] {
        assert_eq!(standard_order(&names(members)).unwrap(), None);
    }
}

fn candidate(format: Format, extent: Option<u64>, volume: VolumeKind) -> Candidate {
    Candidate {
        format,
        offset: 0,
        extent,
        volume,
        volume_index: None,
        volume_count: None,
    }
}

#[test]
fn tar_and_streams_do_not_imply_renamed_volumes() {
    for format in [Format::Tar, Format::Zstd, Format::Lz4] {
        let start = candidate(format, None, VolumeKind::Unknown);
        let mixed = [(400, Some(start)), (36, None)];
        assert_eq!(renamed_order(&mixed).unwrap(), RenamedOrder::None);
    }
}

#[test]
fn numbered_slices_recover_the_logical_stream_name() {
    use crate::source::Source;
    let parts = vec![
        ("logs.txt.zst.001".into(), Source::from_bytes(vec![1]), None),
        ("logs.txt.zst.002".into(), Source::from_bytes(vec![2]), None),
    ];
    let input = super::ordered_surveyed(parts).unwrap();
    assert_eq!(input.name, "logs.txt.zst");
    assert_eq!(input.source.length(), 2);
}

#[test]
fn does_not_offer_to_join_independent_archives() {
    let complete_zip = candidate(Format::Zip, Some(20), VolumeKind::Single);
    let complete_7z = candidate(Format::SevenZ, Some(100), VolumeKind::Unknown);
    let parts = [(110, Some(complete_7z)), (20, Some(complete_zip))];
    assert_eq!(independent_count(&parts), 2);
    assert_eq!(renamed_order(&parts).unwrap(), RenamedOrder::None);
}

#[test]
fn leaves_real_rar_and_other_files_at_the_current_layer() {
    let complete = candidate(Format::Rar5, Some(100), VolumeKind::Single);
    let header_only = candidate(Format::Rar5, None, VolumeKind::Single);
    let mixed = [(100, Some(complete)), (22, None)];
    let separate = [(100, Some(header_only)), (210, Some(header_only))];
    let raw = [(100, Some(header_only)), (210, None)];
    assert_eq!(renamed_order(&mixed).unwrap(), RenamedOrder::None);
    assert!(has_independent_rar_starts(&separate));
    assert_eq!(renamed_order(&separate).unwrap(), RenamedOrder::None);
    assert_eq!(renamed_order(&raw).unwrap(), RenamedOrder::NeedsOrder);
}

#[test]
fn accepts_renamed_raw_fragments_and_native_continuations() {
    let partial_7z = candidate(Format::SevenZ, Some(320), VolumeKind::Unknown);
    let first_rar = candidate(Format::Rar5, None, VolumeKind::First);
    let next_rar = candidate(Format::Rar5, None, VolumeKind::Continuation);
    let last_zip = candidate(Format::Zip, Some(33), VolumeKind::Continuation);
    for parts in [
        [(20, None), (100, Some(partial_7z)), (200, None)],
        [
            (20, Some(next_rar)),
            (100, Some(first_rar)),
            (200, Some(next_rar)),
        ],
        [(20, None), (100, Some(last_zip)), (200, None)],
    ] {
        assert_eq!(renamed_order(&parts).unwrap(), RenamedOrder::NeedsOrder);
    }
}

#[test]
fn leaves_a_directory_with_multiple_native_sets_at_its_current_layer() {
    let first_rar = candidate(Format::Rar5, None, VolumeKind::First);
    let next_rar = candidate(Format::Rar5, None, VolumeKind::Continuation);
    let parts = [
        (100, Some(first_rar)),
        (200, Some(next_rar)),
        (100, Some(first_rar)),
    ];
    assert_eq!(renamed_order(&parts).unwrap(), RenamedOrder::None);
}

#[test]
fn complete_standard_subset_preserves_an_unrelated_sibling() {
    let raw = candidate(Format::SevenZ, Some(290), VolumeKind::Unknown);
    let zip_first = candidate(Format::Zip, None, VolumeKind::First);
    let mut zip_last = candidate(Format::Zip, Some(90), VolumeKind::Continuation);
    zip_last.volume_count = Some(3);
    let rar_first = candidate(Format::Rar5, None, VolumeKind::First);
    let rar_next = candidate(Format::Rar5, None, VolumeKind::Continuation);
    let mut rar_last = rar_next;
    rar_last.extent = Some(90);
    for (set, profiles) in [
        (
            ["f.7z.001", "f.7z.002", "f.7z.003"],
            [(100, Some(raw)), (100, None), (90, None)],
        ),
        (
            ["f.z01", "f.z02", "f.zip"],
            [(100, Some(zip_first)), (100, None), (90, Some(zip_last))],
        ),
        (
            ["f.part1.rar", "f.part2.rar", "f.part3.rar"],
            [
                (100, Some(rar_first)),
                (100, Some(rar_next)),
                (90, Some(rar_last)),
            ],
        ),
    ] {
        let multiple = names(&[set[2], "readme.txt", set[0], set[1]]);
        assert!(has_complete_subset(
            &multiple,
            &[profiles[2], (24, None), profiles[0], profiles[1]]
        ));
        assert!(!has_complete_subset(&names(&set), &profiles));
        let incomplete = names(&[set[2], "unknown.bin", set[0]]);
        assert!(!has_complete_subset(
            &incomplete,
            &[profiles[2], (24, None), profiles[0]]
        ));
    }
}

#[test]
fn mixed_raw_zip_and_rar_subsets_are_returned_in_physical_order() {
    let zip = candidate(Format::Zip, None, VolumeKind::Unknown);
    let rar = candidate(Format::Rar5, None, VolumeKind::Single);
    let entries = names(&[
        "docs/a.zip.003",
        "docs/readme.txt",
        "docs/b.rar.002",
        "docs/a.zip.001",
        "docs/b.rar.001",
        "docs/a.zip.002",
        "elsewhere/a.zip.002",
    ]);
    let profiles = [
        (80, None),
        (16, None),
        (25, None),
        (100, Some(zip)),
        (50, Some(rar)),
        (100, None),
        (99, None),
    ];

    assert_eq!(
        raw_subsets(&entries, &profiles),
        vec![vec![3, 5, 0], vec![4, 2]]
    );
    assert!(!has_complete_subset(&entries, &profiles));
}

#[test]
fn only_unconfirmed_contiguous_raw_subsets_need_a_combined_read() {
    let prefix = candidate(Format::Zip, None, VolumeKind::Unknown);
    let terminal = candidate(Format::Zip, Some(100), VolumeKind::Single);
    let native = candidate(Format::Zip, None, VolumeKind::First);
    let seven_z = candidate(Format::SevenZ, Some(170), VolumeKind::Unknown);
    let complete_names = names(&["file.001", "file.002", "readme.txt"]);
    let profiles = [(100, Some(prefix)), (70, None), (42, None)];

    assert!(raw_subsets(&complete_names[..2], &profiles[..2]).is_empty());
    assert!(raw_subsets(&names(&["file.001", "file.003", "readme.txt"]), &profiles).is_empty());
    for first in [terminal, native, seven_z] {
        assert!(
            raw_subsets(
                &complete_names,
                &[(100, Some(first)), profiles[1], profiles[2]]
            )
            .is_empty()
        );
    }
}
