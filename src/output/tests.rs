use std::error::Error;
use std::io;

use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;

use super::{FileAction, archive_path, file_error};

#[test]
fn file_error_preserves_escaped_path_and_os_error() {
    let path = "目录\\file\n\".txt";
    let os_code = ERROR_ACCESS_DENIED as i32;
    let error = file_error(
        path,
        FileAction::Create,
        io::Error::from_raw_os_error(os_code),
        None,
    );

    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(error.to_string().contains(&format!("{path:?}")));
    let source = error.source().unwrap().downcast_ref::<io::Error>().unwrap();
    assert_eq!(source.raw_os_error(), Some(os_code));
}

#[test]
fn preserves_relative_names_and_accepts_directory_markers() {
    let file = archive_path("项目/.cache\\data.tar.gz", false)
        .unwrap()
        .collect::<Vec<_>>();
    assert_eq!(file, ["项目", ".cache", "data.tar.gz"]);
    let directory = archive_path("outer/empty/", true)
        .unwrap()
        .collect::<Vec<_>>();
    assert_eq!(directory, ["outer", "empty"]);
    assert!(archive_path("numbered/COM10.txt", false).is_ok());
}

#[test]
fn rejects_absolute_drive_unc_and_parent_paths() {
    for path in [
        "C:relative",
        "C:/absolute",
        "/absolute",
        "\\rooted",
        "\\\\host\\share\\file",
        "\\\\?\\C:\\file",
        "../file",
        "nested/../file",
        "nested\\..\\file",
    ] {
        assert!(archive_path(path, false).is_err(), "accepted {path:?}");
    }
}

#[test]
fn rejects_alternate_streams_and_ambiguous_normalization() {
    for path in [
        "file:alternate",
        "a//b",
        "a/./b",
        "sub./file",
        "sub /file",
        "a.txt ",
        "a.txt.",
        "a/",
        "",
        "bad\u{0}name",
        "bad?name",
    ] {
        assert!(archive_path(path, false).is_err(), "accepted {path:?}");
    }
    assert!(archive_path("a//", true).is_err());
    assert!(archive_path("/", true).is_err());
}

#[test]
fn rejects_dos_devices_even_with_extensions() {
    for path in [
        "aux",
        "nul.tar.gz",
        "cOn .txt",
        "dir/PrN",
        "conin$",
        "COM¹.txt",
        "LpT²",
        "COM³",
        "LPT9.data",
    ] {
        assert!(archive_path(path, false).is_err(), "accepted {path:?}");
    }
}
