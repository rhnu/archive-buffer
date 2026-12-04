use std::sync::Weak;

use super::*;

fn chunked(markers: &[u8]) -> (Source, Vec<Weak<Vec<u8>>>) {
    let chunks: Vec<_> = markers
        .iter()
        .map(|&marker| Arc::new(vec![marker; CHUNK_SIZE]))
        .collect();
    let observations = chunks.iter().map(Arc::downgrade).collect();
    let length = (chunks.len() * CHUNK_SIZE) as u64;
    (
        Source::new(Storage::Chunks(Arc::new(chunks)), length),
        observations,
    )
}

fn volume(bytes: &[u8]) -> (Source, Weak<Vec<u8>>) {
    let bytes = Arc::new(bytes.to_vec());
    let observation = Arc::downgrade(&bytes);
    let length = bytes.len() as u64;
    (Source::new(Storage::Bytes(bytes), length), observation)
}

#[test]
fn range_keeps_only_the_intersecting_chunks() {
    let (source, chunks) = chunked(b"ABCDE");
    let original_cursor = source.open_cursor();
    let start = (2 * CHUNK_SIZE - 2) as u64;
    let range = source.subrange(start, (CHUNK_SIZE + 5) as u64).unwrap();
    let mut cursor = range.open_cursor();
    drop((source, original_cursor, range));

    assert!(chunks[0].upgrade().is_none());
    assert!(chunks[4].upgrade().is_none());
    assert!(chunks[1..4].iter().all(|chunk| chunk.upgrade().is_some()));
    let mut first = [0; 3];
    cursor.read_exact(&mut first).unwrap();
    assert_eq!(&first, b"BBC");
    cursor.seek(SeekFrom::End(-4)).unwrap();
    let mut last = [0; 4];
    cursor.read_exact(&mut last).unwrap();
    assert_eq!(&last, b"CDDD");
    assert_eq!(cursor.read(&mut last).unwrap(), 0);
}

#[test]
fn range_ending_at_a_chunk_boundary_releases_the_next_chunk() {
    let (source, chunks) = chunked(b"ABC");
    let range = source
        .subrange(CHUNK_SIZE as u64, CHUNK_SIZE as u64)
        .unwrap();
    drop(source);

    assert!(chunks[0].upgrade().is_none());
    assert!(chunks[2].upgrade().is_none());
    let mut actual = [0];
    assert_eq!(
        range.read_at(CHUNK_SIZE as u64 - 1, &mut actual).unwrap(),
        1
    );
    assert_eq!(&actual, b"B");
}

#[test]
fn range_trims_outer_volumes_and_the_chunks_at_both_ends() {
    let (prefix, prefix_bytes) = volume(b"prefix");
    let (first, first_chunks) = chunked(b"AB");
    let (last, last_chunks) = chunked(b"DE");
    let (suffix, suffix_bytes) = volume(b"suffix");
    let start = prefix.length() + first.length() - 2;
    let source = Source::concat(vec![
        prefix,
        first,
        Source::from_bytes(b"XYZ".to_vec()),
        last,
        suffix,
    ])
    .unwrap();
    let range = source.subrange(start, 6).unwrap();
    drop(source);

    for excluded in [
        prefix_bytes,
        first_chunks[0].clone(),
        last_chunks[1].clone(),
        suffix_bytes,
    ] {
        assert!(excluded.upgrade().is_none());
    }
    let mut actual = [0; 6];
    range.open_cursor().read_exact(&mut actual).unwrap();
    assert_eq!(&actual, b"BBXYZD");

    let inner = range.subrange(3, 2).unwrap();
    drop(range);
    assert!(first_chunks[1].upgrade().is_none());
    assert!(last_chunks[0].upgrade().is_none());
    let mut actual = [0; 2];
    inner.open_cursor().read_exact(&mut actual).unwrap();
    assert_eq!(&actual, b"YZ");
}

#[test]
fn empty_range_does_not_keep_the_buffer() {
    let (source, bytes) = volume(b"content");
    let range = source.subrange(source.length(), 0).unwrap();
    drop(source);

    assert!(bytes.upgrade().is_none());
    assert_eq!(range.read_at(0, &mut [0]).unwrap(), 0);
    let error = range.subrange(1, 0).err().unwrap();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
}
