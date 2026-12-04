use crate::engine::Format;
use crate::source::Source;

use super::{Survey, VolumeKind, visit};

#[test]
fn finds_a_7z_header_across_input_chunks() {
    // A 7z signature header with an empty next header and start CRC 0x0FD59B8D.
    let mut header = [0; 32];
    header[..12].copy_from_slice(b"7z\xBC\xAF\x27\x1C\x00\x04\x8D\x9B\xD5\x0F");
    let preamble = [0xF0; 61];
    let mut bytes = preamble.to_vec();
    bytes.extend_from_slice(&header);
    bytes.extend([0xF1; 37]);
    for size in [1, 7, 64, 1000] {
        let mut survey = Survey::new();
        for chunk in bytes.chunks(size) {
            survey.feed(chunk);
        }
        let candidate = survey.finish().unwrap();
        assert_eq!(candidate.format, Format::SevenZ);
        assert_eq!(candidate.offset, preamble.len() as u64);
        assert_eq!(candidate.extent, Some(header.len() as u64));
    }
    bytes[preamble.len() + 8] ^= 1;
    let mut survey = Survey::new();
    survey.feed(&bytes);
    assert!(survey.finish().is_none());
}

#[test]
fn searches_past_the_fast_zip_tail_window() {
    // End-of-central-directory record for an empty, single-volume ZIP.
    let mut archive = [0; 22];
    archive[..4].copy_from_slice(b"PK\x05\x06");
    let offset = 275_900;
    let mut bytes = vec![0xF0; offset];
    bytes.extend_from_slice(&archive);
    bytes.extend(vec![0xF1; 128 * 1024]);
    let source = Source::from_bytes(bytes);

    let candidate = visit(&source, |candidate| Ok(Some(candidate)))
        .unwrap()
        .unwrap();
    assert_eq!(candidate.format, Format::Zip);
    assert_eq!(candidate.offset, offset as u64);
    assert_eq!(candidate.extent, Some(archive.len() as u64));
    assert_eq!(candidate.volume, VolumeKind::Single);
}

#[test]
fn ignores_isolated_archive_signatures() {
    let bytes = b"PK\x03\x04wrong PK\x07\x08 Rar!\x1A\x07\x01\x00 fake 7z\xBC\xAF\x27\x1C archive";
    let mut survey = Survey::new();
    survey.feed(bytes);
    assert!(survey.finish().is_none());
    let source = Source::from_bytes(bytes.to_vec());
    assert!(
        visit(&source, |candidate| Ok(Some(candidate)))
            .unwrap()
            .is_none()
    );
}

#[test]
fn surveys_a_zip_directory_after_a_misleading_local_header() {
    let mut local = [0; 31];
    local[..4].copy_from_slice(b"PK\x03\x04");
    local[4] = 20;
    local[26] = 1;
    local[30] = b'a';
    let mut central = [0; 47];
    central[..4].copy_from_slice(b"PK\x01\x02");
    central[28] = 1;
    central[46] = b'a';
    let mut end = [0; 22];
    end[..4].copy_from_slice(b"PK\x05\x06");
    end[8] = 1;
    end[10] = 1;
    end[12] = central.len() as u8;
    end[16] = local.len() as u8;

    let prefix = [local.as_slice(), b"unrelated bytes"].concat();
    let archive = [local.as_slice(), &central, &end].concat();
    let bytes = [prefix.as_slice(), &archive].concat();
    let mut survey = Survey::new();
    for chunk in bytes.chunks(5) {
        survey.feed(chunk);
    }
    let candidate = survey.finish().unwrap();
    assert_eq!(candidate.offset, prefix.len() as u64);
    assert_eq!(candidate.extent, Some(archive.len() as u64));
    assert_eq!(candidate.volume, VolumeKind::Single);

    let mut survey = Survey::new();
    survey.feed(&archive[local.len()..]);
    let candidate = survey.finish().unwrap();
    assert_eq!(candidate.extent, Some(archive.len() as u64));
    assert_eq!(candidate.volume, VolumeKind::Unknown);
}

#[test]
fn rar_extent_requires_a_complete_last_volume_record() {
    let rar3_main = b"Rar!\x1A\x07\x00\xCF\x90\x73\0\0\x0D\0\0\0\0\0\0\0";
    let rar3_end = b"\x04\xB0\x7B\0\0\x07\0";
    let rar5_main =
        b"Rar!\x1A\x07\x01\0\xF3\xE1\x82\xEB\x0B\x01\x05\x07\0\x06\x01\x01\x80\x80\x80\0";
    let rar5_end = b"\x1D\x77\x56\x51\x03\x05\x04\0";
    let rar5_continues = b"\x8B\x47\x51\x26\x03\x05\x04\x01";

    for (main, end, format, completed) in [
        (rar3_main.as_slice(), rar3_end.as_slice(), Format::Rar, true),
        (
            rar5_main.as_slice(),
            rar5_end.as_slice(),
            Format::Rar5,
            true,
        ),
        (
            rar5_main.as_slice(),
            rar5_continues.as_slice(),
            Format::Rar5,
            false,
        ),
        (
            rar5_main.as_slice(),
            &rar5_end[..rar5_end.len() - 1],
            Format::Rar5,
            false,
        ),
    ] {
        let bytes = [main, end].concat();
        let mut survey = Survey::new();
        for chunk in bytes.chunks(3) {
            survey.feed(chunk);
        }
        let candidate = survey.finish().unwrap();
        assert_eq!(candidate.format, format);
        assert_eq!(candidate.extent, completed.then_some(bytes.len() as u64));
    }
}
