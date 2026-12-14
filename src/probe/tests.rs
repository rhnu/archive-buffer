use crate::format::Format;
use crate::source::Source;

use super::{Survey, VolumeKind, head, visit};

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

    let candidate = visit(&source, head(&source).unwrap(), |candidate| {
        Ok(Some(candidate))
    })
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
        visit(&source, head(&source).unwrap(), |candidate| Ok(Some(
            candidate
        )))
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

#[test]
fn finds_compression_headers_only_at_the_start() {
    let headers = [
        (Format::Zstd, b"\x28\xB5\x2F\xFD\x20\0\x01\0\0".as_slice()),
        (Format::Lz4, b"\x04\x22\x4D\x18\x60\x40\x82"),
        (Format::Lz5, b"\x05\x22\x4D\x18\x60\x40\x82"),
        (Format::Lizard, b"\x06\x22\x4D\x18\x60\x40\x82"),
        (Format::Lzip, b"LZIP\x01\x17"),
        (Format::Gzip, b"\x1F\x8B\x08\0\0\0\0\0\0\x03"),
        (Format::Xz, b"\xFD7zXZ\0\0\x04\xE6\xD6\xB4\x46"),
        (Format::Bzip2, b"BZh91AY&SY"),
        (Format::Bzip2, b"BZh9\x17\x72\x45\x38\x50\x90"),
        (
            Format::Brotli,
            b"\x50\x2A\x4D\x18\x08\0\0\0\x01\0\0\0BR\0\0",
        ),
    ];
    for (format, bytes) in headers {
        assert_start(bytes, Some(format));
        assert!(format.matches_start(bytes));
        let prefixed = [b"media prefix: ".as_slice(), bytes].concat();
        assert_start(&prefixed, None);
    }
}

#[test]
fn uses_frame_lengths_to_find_the_codec_after_skippable_frames() {
    let mut prefix = b"\x5F\x2A\x4D\x18".to_vec();
    prefix.extend_from_slice(&777_u32.to_le_bytes());
    // A plausible frame signature inside the payload has no effect.
    prefix.extend_from_slice(b"\x06\x22\x4D\x18\x60\x40\x82");
    prefix.resize(8 + 777, 0);
    prefix.extend_from_slice(b"\x50\x2A\x4D\x18\0\0\0\0");
    assert_start(&prefix, None);

    let mut bytes = prefix.clone();
    bytes.extend_from_slice(b"\x28\xB5\x2F\xFD\x20\0\x01\0\0");
    assert_start(&bytes, Some(Format::Zstd));
    assert!(Format::Zstd.matches_start(&bytes));
    assert!(!Format::Lz4.matches_start(&bytes));

    let mut wrapped = prefix.clone();
    wrapped.extend_from_slice(b"\x50\x2A\x4D\x18\x04\0\0\0\x0B\0\0\0");
    wrapped.extend_from_slice(b"\x04\x22\x4D\x18\x60\x40\x82\0\0\0\0");
    assert_candidate(&wrapped, Some((Format::Lz4, prefix.len() as u64)));

    let frame_offset = prefix.len() as u64;
    prefix.extend_from_slice(b"\x04\x22\x4D\x18\x60\x40\x82");
    assert_candidate(&prefix, Some((Format::Lz4, frame_offset)));
}

#[test]
fn rejects_damaged_compression_headers() {
    for bytes in [
        b"\x28\xB5\x2F\xFD\x28\0\x01\0\0".as_slice(), // Reserved frame bit.
        b"\x04\x22\x4D\x18\x60\0\x82",                // Invalid block size.
        b"LZIP\x02\x17",                              // Unknown stream version.
        b"\x1F\x8B\x08\x20\0\0\0\0\0\x03",            // Reserved gzip flag.
        b"\xFD7zXZ\0\0\x04\xE6\xD6\xB4\x00",          // Damaged CRC.
        b"BZh0".as_slice(),
        b"\x50\x2A\x4D\x18\xFF\xFF\xFF\xFF", // Truncated skippable frame.
    ] {
        assert_start(bytes, None);
    }
}

#[test]
fn checks_the_tar_header_and_its_checksum_without_ustar_magic() {
    let mut tar = [0; 512];
    tar[..4].copy_from_slice(b"test");
    tar[100..108].copy_from_slice(b"0000644\0");
    tar[108..116].copy_from_slice(b"0000000\0");
    tar[116..124].copy_from_slice(b"0000000\0");
    tar[124..136].copy_from_slice(b"00000000000\0");
    tar[136..148].copy_from_slice(b"00000000000\0");
    tar[148..156].copy_from_slice(b"005416\0 ");
    tar[156] = b'0';
    assert_start(&tar, Some(Format::Tar));
    assert_start(&tar[..511], None);
    assert_start(&[0; 1024], None);

    let prefixed = [[0xF0; 7].as_slice(), &tar].concat();
    assert_start(&prefixed, None);
    tar[0] ^= 1;
    assert_start(&tar, None);

    for (name, checksum) in [
        (b"BZh91AY&SY.txt".as_slice(), b"006666\0 "),
        (b"LZIP.txt".as_slice(), b"006033\0 "),
    ] {
        tar[..100].fill(0);
        tar[..name.len()].copy_from_slice(name);
        tar[148..156].copy_from_slice(checksum);
        assert_start(&tar, Some(Format::Tar));
    }
}

fn assert_start(bytes: &[u8], expected: Option<Format>) {
    assert_candidate(bytes, expected.map(|format| (format, 0)));
}

fn assert_candidate(bytes: &[u8], expected: Option<(Format, u64)>) {
    let source = Source::from_bytes(bytes.to_vec());
    let candidate = head(&source).unwrap();
    assert_eq!(candidate.map(|c| (c.format, c.offset)), expected);
    assert_eq!(
        visit(&source, candidate, |candidate| Ok(Some(candidate))).unwrap(),
        candidate
    );
    for size in [1, 3, 64, 1000] {
        let mut survey = Survey::new();
        for chunk in bytes.chunks(size) {
            survey.feed(chunk);
        }
        assert_eq!(survey.finish(), candidate);
    }
}
