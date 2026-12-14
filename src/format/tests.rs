use super::Format;

#[test]
fn derives_stream_names_from_case_insensitive_suffixes() {
    for (format, input, expected) in [
        (Format::Zstd, "file.TZST", "file.tar"),
        (Format::Zstd, "file.TZSTD", "file.tar"),
        (Format::Zstd, "file.tar.ZSTD", "file.tar"),
        (Format::Lz4, "file.TLZ4", "file.tar"),
        (Format::Lz5, "file.TLZ5", "file.tar"),
        (Format::Lizard, "file.TLIZ", "file.tar"),
        (Format::Brotli, "file.BROTLI", "file"),
        (Format::Brotli, "file.TBR", "file.tar"),
        (Format::Lzip, "file.TLZ", "file.tar"),
        (Format::Gzip, "file.GZIP", "file"),
        (Format::Gzip, "folder/file.TGZ", "file.tar"),
        (Format::Xz, "folder\\file.TXZ", "file.tar"),
        (Format::Bzip2, "file.BZIP2", "file"),
        (Format::Bzip2, "file.TBZ", "file.tar"),
        (Format::Bzip2, "file.TBZ2", "file.tar"),
    ] {
        assert_eq!(Format::stream_hint(input), Some(format));
        assert_eq!(format.stream_name(input), expected);
    }
}

#[test]
fn uses_a_fallback_for_streams_with_no_derivable_filename() {
    assert_eq!(Format::Gzip.stream_name("renamed"), "data");
    assert_eq!(Format::Gzip.stream_name("file.xz"), "data");
    assert_eq!(Format::Gzip.stream_name(".gz"), "data");
    assert_eq!(Format::Gzip.stream_name("...gz"), "data");
    assert_eq!(Format::Gzip.stream_name(".tgz"), "data.tar");
    assert_eq!(Format::stream_hint("folder.br/file"), None);
}
