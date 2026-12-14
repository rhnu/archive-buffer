use super::*;

#[test]
fn native_commit_failure_retains_its_hresult_and_resource_classification() {
    let error = check(0x8007_05AF_u32 as HResult, OPEN_ARCHIVE).unwrap_err();
    assert!(error.to_string().contains("HRESULT 0x800705AF"));
    assert!(resource_error(&anyhow::Error::new(error)));

    let error = check(abi::NO_INTERFACE, OPEN_ARCHIVE).unwrap_err();
    assert!(!resource_error(&anyhow::Error::new(error)));
}

#[test]
fn decoder_failures_retain_their_reason_across_io_callbacks() {
    for (result, expected) in [
        (ItemResult::UnexpectedEnd, EngineErrorKind::Corrupt),
        (ItemResult::UnsupportedMethod, EngineErrorKind::Unsupported),
        (ItemResult::WrongPassword, EngineErrorKind::WrongPassword),
    ] {
        let failure = ItemFailure {
            index: 4,
            result,
            encrypted: false,
        };
        let error = EngineError::io(EXTRACT_ITEMS, io::Error::other(failure));
        assert_eq!(error.kind(), expected);
        assert!(error.source().is_some());
    }
}
