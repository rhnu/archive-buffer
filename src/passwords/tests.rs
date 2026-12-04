use super::*;

#[test]
fn localized_item_errors_preserve_password_retry_decisions() {
    for (result, encrypted, retry) in [
        (ItemResult::WrongPassword, false, true),
        (ItemResult::CrcError, true, true),
        (ItemResult::CrcError, false, false),
        (ItemResult::UnsupportedMethod, true, false),
    ] {
        let failure = ItemFailure {
            index: 31,
            result,
            encrypted,
        };
        let cause = io::Error::new(io::ErrorKind::InvalidData, failure);
        let error = Error::new(cause).context("test.rar");
        assert!(format!("{error:#}").contains("31"));
        assert_eq!(needs_password(&error), retry);
    }
}
