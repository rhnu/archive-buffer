use super::*;

#[test]
fn native_commit_failure_retains_its_hresult_and_resource_classification() {
    let error = check(0x8007_05AF_u32 as HResult, OPEN_ARCHIVE).unwrap_err();
    assert!(error.to_string().contains("HRESULT 0x800705AF"));
    assert!(resource_error(&anyhow::Error::new(error)));

    let error = check(abi::NO_INTERFACE, OPEN_ARCHIVE).unwrap_err();
    assert!(!resource_error(&anyhow::Error::new(error)));
}
