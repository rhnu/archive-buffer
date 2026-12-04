use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{self, Component, Path, PathBuf, Prefix};
use std::ptr;

use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN_IF,
    FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
};
use windows_sys::Win32::Foundation::{
    OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, RtlNtStatusToDosError, UNICODE_STRING,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE, FILE_WRITE_DATA,
    FileDispositionInfo, GetFinalPathNameByHandleW, SYNCHRONIZE, SetFileInformationByHandle,
    VOLUME_NAME_NONE,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

use crate::i18n::tr;

const DIRECTORY_ACCESS: u32 = FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
const DIRECTORY_SHARING: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE;

/// Keep every ancestor pinned so the destination cannot be moved indirectly during extraction.
pub(super) struct Destination {
    ancestors: Vec<File>,
}

impl Destination {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        let absolute = path::absolute(path)?;
        let mut components = absolute.components();
        let Some(Component::Prefix(prefix)) = components.next() else {
            return Err(invalid_path());
        };
        if !matches!(
            prefix.kind(),
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) | Prefix::UNC(..) | Prefix::VerbatimUNC(..)
        ) {
            return Err(invalid_path());
        }
        if components.next() != Some(Component::RootDir) {
            return Err(invalid_path());
        }
        let mut root = PathBuf::from(prefix.as_os_str());
        root.push(Component::RootDir.as_os_str());
        let root = File::options()
            .access_mode(DIRECTORY_ACCESS)
            .share_mode(DIRECTORY_SHARING)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(root)?;
        verify_directory(&root)?;
        let mut destination = Self {
            ancestors: vec![root],
        };
        for component in components {
            let Component::Normal(name) = component else {
                return Err(invalid_path());
            };
            let directory = open_directory(destination.handle(), name, false)?;
            destination.ancestors.push(directory);
        }
        Ok(destination)
    }

    pub(super) fn handle(&self) -> &File {
        self.ancestors
            .last()
            .unwrap_or_else(|| panic!("{}", tr!("output-destination-no-root")))
    }
}

/// Create/open one directory directly below the supplied handle.
pub(super) fn open_directory(parent: &File, name: &OsStr, exact_name: bool) -> io::Result<File> {
    let (directory, created) = open_at(parent, name, true)?;
    verify_directory(&directory)?;
    if exact_name && !created {
        verify_directory_name(&directory, name)?;
    }
    Ok(directory)
}

/// Own the newly created file until its decoded bytes have been verified.
pub(super) struct PendingFile {
    pub(super) file: File,
    finalized: bool,
}

impl PendingFile {
    pub(super) fn create(parent: &File, name: &str) -> io::Result<Self> {
        let (file, _) = open_at(parent, OsStr::new(name), false)?;
        Ok(Self {
            file,
            finalized: false,
        })
    }

    pub(super) fn keep(mut self) {
        self.finalized = true;
    }

    pub(super) fn discard(mut self) -> io::Result<()> {
        self.finalized = true;
        mark_for_deletion(&self.file)
    }
}

impl Drop for PendingFile {
    fn drop(&mut self) {
        if !self.finalized
            && let Err(error) = mark_for_deletion(&self.file)
        {
            tracing::error!(?error, "{}", tr!("output-delete-incomplete-file-failed"));
        }
    }
}

fn open_at(parent: &File, name: &OsStr, directory: bool) -> io::Result<(File, bool)> {
    let mut name_units = [0_u16; 255];
    let mut count = 0;
    for unit in name.encode_wide() {
        if count == name_units.len()
            || [0, u16::from(b'/'), u16::from(b':'), u16::from(b'\\')].contains(&unit)
        {
            return Err(invalid_path());
        }
        name_units[count] = unit;
        count += 1;
    }
    let dot = u16::from(b'.');
    if count == 0 || name_units[..count] == [dot] || name_units[..count] == [dot, dot] {
        return Err(invalid_path());
    }
    let length = (count * size_of::<u16>()) as u16;
    let name = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: name_units.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        ..OBJECT_ATTRIBUTES::default()
    };
    let (access, sharing, disposition, kind) = if directory {
        (
            DIRECTORY_ACCESS,
            DIRECTORY_SHARING,
            FILE_OPEN_IF,
            FILE_DIRECTORY_FILE,
        )
    } else {
        (
            FILE_WRITE_DATA | DELETE | SYNCHRONIZE,
            0,
            FILE_CREATE,
            FILE_NON_DIRECTORY_FILE,
        )
    };
    let mut status_block = IO_STATUS_BLOCK::default();
    let mut handle = ptr::null_mut();
    // The counted name contains exactly one component, and the parent handle stays open.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            access,
            &attributes,
            &mut status_block,
            ptr::null(),
            FILE_ATTRIBUTE_NORMAL,
            sharing,
            disposition,
            kind | FILE_SYNCHRONOUS_IO_NONALERT,
            ptr::null(),
            0,
        )
    };
    if status < 0 {
        return Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ));
    }
    if handle.is_null() {
        return Err(io::Error::other(tr!("output-handle-missing")));
    }
    // FILE_CREATED is the documented IO_STATUS_BLOCK result for a new name.
    Ok((
        unsafe { File::from_raw_handle(handle) },
        status_block.Information == 2,
    ))
}

fn verify_directory(directory: &File) -> io::Result<()> {
    let attributes = directory.metadata()?.file_attributes();
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            tr!("output-directory-reparse-point"),
        ));
    }
    if attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            tr!("output-path-not-directory"),
        ));
    }
    Ok(())
}

fn verify_directory_name(directory: &File, requested: &OsStr) -> io::Result<()> {
    let normalized_name = |buffer: &mut [u16]| {
        // The buffer is writable and Windows receives its size in UTF-16 units.
        let length = unsafe {
            GetFinalPathNameByHandleW(
                directory.as_raw_handle(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                VOLUME_NAME_NONE,
            )
        };
        if length == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(length as usize)
        }
    };
    let mut short = [0_u16; 512];
    let length = normalized_name(&mut short)?;
    let mut long = Vec::new();
    let path = if length < short.len() {
        &short[..length]
    } else {
        long.try_reserve_exact(length)
            .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
        long.resize(length, 0);
        let written = normalized_name(&mut long)?;
        if written >= long.len() {
            return Err(io::Error::other(tr!("output-directory-name-changed")));
        }
        &long[..written]
    };
    let actual = path
        .rsplit(|unit| *unit == u16::from(b'\\'))
        .next()
        .unwrap_or_default();
    if !actual.iter().copied().eq(requested.encode_wide()) {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            tr!("output-directory-name-alias"),
        ));
    }
    Ok(())
}

fn mark_for_deletion(file: &File) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    // The file is owned by this extraction and was opened with DELETE access and no sharing.
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            ptr::from_ref(&info).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn invalid_path() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        tr!("output-invalid-windows-path"),
    )
}
