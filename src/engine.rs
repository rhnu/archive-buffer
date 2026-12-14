//! Opens and reads archives through the bundled Windows x64 7-Zip ZS DLL.

mod abi;
mod callbacks;

use std::char::DecodeUtf16Error;
use std::collections::TryReserveError;
use std::error::Error;
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::ptr;
use std::sync::Arc;

use abi::{ArchiveVTable, ComPtr, HResult, Property, TextError};
use callbacks::Fault;

use crate::display::{Phase, Progress};
use crate::format::Format;
use crate::i18n::tr;

const CREATE_HANDLER: &str = "engine-operation-create-handler";
const OPEN_ARCHIVE: &str = "engine-operation-open-archive";
const EXTRACT_ITEMS: &str = "engine-operation-extract-items";
const READ_PROPERTY: &str = "engine-operation-read-property";

pub(crate) trait ReadSeek: Read + Seek {}

impl<T: Read + Seek + ?Sized> ReadSeek for T {}

pub(crate) type Input = Box<dyn ReadSeek + Send>;
pub(crate) type ResolveVolume<'a> = dyn FnMut(&str) -> io::Result<Option<Input>> + Send + 'a;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EngineErrorKind {
    Mismatch,
    PasswordRequired,
    WrongPassword,
    MissingVolume,
    Corrupt,
    Resource,
    Io,
    Unsupported,
    Engine,
}

#[derive(Debug)]
pub(crate) struct EngineError {
    kind: EngineErrorKind,
    operation_message: &'static str,
    status: Option<HResult>,
    detail: Option<String>,
    property: Option<(Option<u32>, u32)>,
    source: Option<EngineCause>,
}

#[derive(Debug)]
enum EngineCause {
    Io(io::Error),
    Allocation(TryReserveError),
    Utf16(DecodeUtf16Error),
}

/// Recognize allocation failures reported by Rust I/O or by the native handler.
pub(crate) fn resource_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<io::Error>()
            .is_some_and(|err| err.kind() == io::ErrorKind::OutOfMemory)
            || cause
                .downcast_ref::<EngineError>()
                .is_some_and(|err| err.kind() == EngineErrorKind::Resource)
    })
}

impl EngineError {
    pub(crate) fn kind(&self) -> EngineErrorKind {
        self.kind
    }

    fn new(kind: EngineErrorKind, operation_message: &'static str) -> Self {
        Self {
            kind,
            operation_message,
            status: None,
            detail: None,
            property: None,
            source: None,
        }
    }

    fn status(kind: EngineErrorKind, operation_message: &'static str, status: HResult) -> Self {
        Self {
            status: Some(status),
            ..Self::new(kind, operation_message)
        }
    }

    fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    fn with_property(mut self, index: Option<u32>, property: u32) -> Self {
        self.property = Some((index, property));
        self
    }

    fn allocation(operation_message: &'static str, source: TryReserveError) -> Self {
        Self {
            source: Some(EngineCause::Allocation(source)),
            ..Self::new(EngineErrorKind::Resource, operation_message)
        }
    }

    fn io(operation_message: &'static str, source: io::Error) -> Self {
        let kind = if source.kind() == io::ErrorKind::OutOfMemory
            || matches!(source.raw_os_error(), Some(8 | 14 | 1455))
        {
            EngineErrorKind::Resource
        } else if let Some(item) = source
            .get_ref()
            .and_then(|cause| cause.downcast_ref::<ItemFailure>())
        {
            item.result.failure_kind()
        } else {
            EngineErrorKind::Io
        };
        Self {
            source: Some(EngineCause::Io(source)),
            ..Self::new(kind, operation_message)
        }
    }
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason_message = match self.kind {
            EngineErrorKind::Mismatch => "engine-reason-format-mismatch",
            EngineErrorKind::PasswordRequired => "engine-reason-password-required",
            EngineErrorKind::WrongPassword => "engine-reason-wrong-password",
            EngineErrorKind::MissingVolume => "engine-reason-missing-volume",
            EngineErrorKind::Corrupt => "engine-reason-corrupt",
            EngineErrorKind::Resource => "engine-reason-resource",
            EngineErrorKind::Io => "engine-reason-io",
            EngineErrorKind::Unsupported => "engine-reason-unsupported",
            EngineErrorKind::Engine => "engine-reason-engine",
        };
        f.write_str(&tr!(
            "engine-error",
            operation = tr!(self.operation_message),
            reason = tr!(reason_message)
        ))?;
        if let Some(status) = self.status {
            write!(f, " (HRESULT 0x{:08X})", status as u32)?;
        }
        if let Some(detail) = &self.detail {
            f.write_str(&tr!("engine-error-detail", detail = detail))?;
        }
        match self.property {
            Some((Some(index), property)) => write!(
                f,
                " {}",
                tr!("engine-item-property", index = index, property = property)
            )?,
            Some((None, property)) => write!(
                f,
                " {}",
                tr!("engine-archive-property", property = property)
            )?,
            None => (),
        }
        Ok(())
    }
}

impl Error for EngineError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self.source.as_ref()? {
            EngineCause::Io(error) => Some(error),
            EngineCause::Allocation(error) => Some(error),
            EngineCause::Utf16(error) => Some(error),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Entry {
    pub(crate) index: u32,
    pub(crate) path: String,
    pub(crate) is_dir: bool,
    pub(crate) size: Option<u64>,
    pub(crate) encrypted: bool,
    /// Includes links, reparse points, anti items, alternate streams and Unix special files.
    pub(crate) is_link: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ItemResult {
    Ok,
    UnsupportedMethod,
    DataError,
    CrcError,
    Unavailable,
    UnexpectedEnd,
    DataAfterEnd,
    NotArchive,
    HeadersError,
    WrongPassword,
    Unknown(i32),
}

/// Preserve the per-item decoder result across the C callback boundary.
#[derive(Debug)]
pub(crate) struct ItemFailure {
    pub(crate) index: u32,
    pub(crate) result: ItemResult,
    pub(crate) encrypted: bool,
}

impl fmt::Display for ItemFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&tr!(
            "capture-item-failed",
            index = self.index,
            result = self.result
        ))
    }
}

impl std::error::Error for ItemFailure {}

impl ItemResult {
    fn failure_kind(self) -> EngineErrorKind {
        match self {
            Self::WrongPassword => EngineErrorKind::WrongPassword,
            Self::UnsupportedMethod => EngineErrorKind::Unsupported,
            _ => EngineErrorKind::Corrupt,
        }
    }

    fn from_code(code: i32) -> Self {
        match code {
            0 => Self::Ok,
            1 => Self::UnsupportedMethod,
            2 => Self::DataError,
            3 => Self::CrcError,
            4 => Self::Unavailable,
            5 => Self::UnexpectedEnd,
            6 => Self::DataAfterEnd,
            7 => Self::NotArchive,
            8 => Self::HeadersError,
            9 => Self::WrongPassword,
            other => Self::Unknown(other),
        }
    }
}

impl fmt::Display for ItemResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::Ok => "engine-item-ok",
            Self::UnsupportedMethod => "engine-item-unsupported-method",
            Self::DataError => "engine-item-data-error",
            Self::CrcError => "engine-item-crc-error",
            Self::Unavailable => "engine-item-unavailable",
            Self::UnexpectedEnd => "engine-item-unexpected-end",
            Self::DataAfterEnd => "engine-item-data-after-end",
            Self::NotArchive => "engine-item-not-archive",
            Self::HeadersError => "engine-item-headers-error",
            Self::WrongPassword => "engine-item-wrong-password",
            Self::Unknown(code) => return f.write_str(&tr!("engine-item-unknown", code = code)),
        };
        f.write_str(&tr!(message))
    }
}

pub(crate) trait ExtractOutput: Send {
    /// Outputs that count their own writes can opt out of the per-call decoder meter.
    fn decoder_progress(&self) -> Option<Progress> {
        Some(Progress::new(Phase::Decode))
    }

    /// Start a selected item and return its archive path for progress reporting.
    fn start(&mut self, index: u32) -> io::Result<&str>;
    fn write(&mut self, data: &[u8]) -> io::Result<usize>;
    fn finish(&mut self, index: u32, result: ItemResult) -> io::Result<()>;
}

pub(crate) struct Engine {
    _library: abi::Library,
    create_object: abi::CreateObject,
}

impl Engine {
    pub(crate) fn load(path: &Path) -> Result<Self, EngineError> {
        let (_library, create_object) = abi::Library::load(path).map_err(|error| {
            EngineError::io("engine-operation-load-library", error)
                .with_detail(path.display().to_string())
        })?;
        Ok(Self {
            _library,
            create_object,
        })
    }

    pub(crate) fn open(
        &self,
        format: Format,
        mut input: Input,
        volume_name: &str,
        password: Option<&str>,
        volumes: &mut ResolveVolume<'_>,
    ) -> Result<Archive<'_>, EngineError> {
        let mut raw = ptr::null_mut();
        let status = unsafe {
            (self.create_object)(
                &abi::format_guid(format.class_id()),
                &abi::IN_ARCHIVE,
                &mut raw,
            )
        };
        let object = unsafe { ComPtr::from_raw(raw) };
        check(status, CREATE_HANDLER)?;
        let object =
            object.ok_or_else(|| EngineError::new(EngineErrorKind::Engine, CREATE_HANDLER))?;

        let size = input
            .seek(SeekFrom::End(0))
            .map_err(|error| EngineError::io("engine-operation-measure-input", error))?;
        input
            .seek(SeekFrom::Start(0))
            .map_err(|error| EngineError::io("engine-operation-rewind-input", error))?;
        // A handler can reject a truncated start signature without filling its archive error flags.
        let mut signature = [0; crate::format::header::TAR_BLOCK];
        let signature_len = signature
            .len()
            .min(usize::try_from(size).unwrap_or(usize::MAX));
        input
            .read_exact(&mut signature[..signature_len])
            .map_err(|error| EngineError::io("engine-operation-read-signature", error))?;
        input
            .seek(SeekFrom::Start(0))
            .map_err(|error| EngineError::io("engine-operation-rewind-input", error))?;
        let has_signature = format.matches_start(&signature[..signature_len]);

        let fault = Arc::new(Fault::default());
        let stream = callbacks::input_stream(input, Arc::clone(&fault));
        let password = password.map(|text| text.encode_utf16().collect::<Vec<_>>());
        let mut archive = Archive {
            object,
            _stream: stream,
            _engine: self,
            format,
            item_count: 0,
            password,
            fault,
        };
        let (status, report) = callbacks::with_open_callback(
            volume_name,
            size,
            archive.password.as_deref(),
            volumes,
            Arc::clone(&archive.fault),
            |callback| {
                // The caller has already located the archive at offset zero.
                unsafe {
                    (archive.vtable().open)(
                        archive.object.as_raw(),
                        archive._stream.as_raw(),
                        &0,
                        callback,
                    )
                }
            },
        );
        archive
            .fault
            .take()
            .map_err(|error| EngineError::io(OPEN_ARCHIVE, error))?;
        archive.check_open(status, has_signature, report)?;
        let mut count = 0;
        check(
            unsafe { (archive.vtable().num_items)(archive.object.as_raw(), &mut count) },
            "engine-operation-count-items",
        )?;
        archive.item_count = count;
        Ok(archive)
    }
}

pub(crate) struct Archive<'engine> {
    object: ComPtr,
    _stream: ComPtr,
    _engine: &'engine Engine,
    format: Format,
    item_count: u32,
    password: Option<Vec<u16>>,
    fault: Arc<Fault>,
}

impl Archive<'_> {
    /// The ZIP handler reports the base used by its directory offsets and the size from that base.
    pub(crate) fn zip_range(&self, length: u64) -> Result<Option<(u64, u64)>, EngineError> {
        if self
            .property(None, abi::IS_VOLUME)?
            .flag()
            .map_err(|()| invalid_property(None, abi::IS_VOLUME))?
        {
            return Ok(None);
        }
        let (Some(offset), Some(size)) = (
            self.number(None, abi::OFFSET)?,
            self.number(None, abi::PHYSICAL_SIZE)?,
        ) else {
            return Ok(None);
        };
        Ok((size > 0 && size < length && offset <= length - size).then_some((offset, size)))
    }

    /// An unencrypted header can be reused with the password for its encrypted items.
    pub(crate) fn prepare_extract_password(&mut self, password: Option<&str>) -> bool {
        if let Some(opened_with) = &self.password {
            return password
                .is_some_and(|value| value.encode_utf16().eq(opened_with.iter().copied()));
        }
        self.password = password.map(|value| value.encode_utf16().collect());
        true
    }

    fn vtable(&self) -> &ArchiveVTable {
        unsafe { self.object.vtable() }
    }

    fn check_open(
        &self,
        status: HResult,
        has_signature: bool,
        report: callbacks::OpenReport,
    ) -> Result<(), EngineError> {
        const NOT_ARCHIVE: u64 = 1;
        const ENCRYPTED_HEADERS_ERROR: u64 = 1 << 2;
        const UNAVAILABLE_START: u64 = 1 << 3;
        const DATA_AFTER_END: u64 = 1 << 6;
        const UNSUPPORTED: u64 = (1 << 7) | (1 << 8);
        let format = self.format;
        let error = |kind| EngineError::status(kind, OPEN_ARCHIVE, status);
        let format_error = |kind| error(kind).with_detail(format.to_string());
        if is_resource_failure(status) {
            return Err(error(EngineErrorKind::Resource));
        }
        if status == abi::NOT_IMPLEMENTED {
            return Err(format_error(EngineErrorKind::Unsupported));
        }
        if report.password_requested && self.password.is_none() {
            return Err(format_error(EngineErrorKind::PasswordRequired));
        }
        let flags = self.number(None, abi::ERROR_FLAGS)?.unwrap_or(0);
        if matches!(format, Format::Zip | Format::Rar | Format::Rar5)
            && let Some(message) = self
                .text(None, abi::ERROR)?
                .filter(|value| !value.is_empty())
        {
            // The ZIP and RAR handlers use kpidError for missing volumes.
            return Err(error(EngineErrorKind::MissingVolume).with_detail(message));
        }
        if flags & UNAVAILABLE_START != 0
            && let Some(volume) = report.last_missing
        {
            return Err(error(EngineErrorKind::MissingVolume).with_detail(volume));
        }
        if report.password_requested && (status != abi::OK || flags & ENCRYPTED_HEADERS_ERROR != 0)
        {
            // Some encrypted-header formats report a wrong password through a generic
            // header-decode failure. The engine cannot distinguish that from encrypted corruption.
            return Err(format_error(EngineErrorKind::WrongPassword));
        }
        if flags & UNSUPPORTED != 0 {
            return Err(format_error(EngineErrorKind::Unsupported));
        }
        if flags & !(NOT_ARCHIVE | DATA_AFTER_END) != 0 {
            return Err(error(EngineErrorKind::Corrupt).with_detail(tr!(
                "engine-format-flags",
                format = format,
                flags = format_args!("0x{flags:X}")
            )));
        }
        match status {
            abi::OK => Ok(()),
            abi::FALSE if !has_signature && flags & NOT_ARCHIVE != 0 => {
                Err(format_error(EngineErrorKind::Mismatch))
            }
            abi::FALSE | abi::FAIL | abi::NEGATIVE_SEEK
                if has_signature || flags & NOT_ARCHIVE == 0 =>
            {
                Err(format_error(EngineErrorKind::Corrupt))
            }
            abi::FALSE => Err(format_error(EngineErrorKind::Mismatch)),
            _ => Err(format_error(EngineErrorKind::Engine)),
        }
    }

    pub(crate) fn entries(&self) -> Result<Vec<Entry>, EngineError> {
        let mut progress = Progress::new(Phase::List);
        progress.total(Some(u64::from(self.item_count)), None);
        let mut entries = Vec::new();
        entries
            .try_reserve_exact(self.item_count as usize)
            .map_err(|error| EngineError::allocation("engine-operation-list-items", error))?;
        for index in 0..self.item_count {
            let path = self.text(Some(index), abi::PATH)?.unwrap_or_default();
            let index_arg = Some(index);
            let is_dir = self.flag(index, abi::IS_DIR)?;
            // Before decoding, gzip exposes only the last member's ISIZE modulo 2^32.
            // The decoder verifies each member. Count the actual output of the complete stream.
            let size = match self.format {
                Format::Gzip => None,
                _ => self.number(index_arg, abi::SIZE)?,
            };
            let encrypted = self.flag(index, abi::ENCRYPTED)?;
            let attributes = self.number(index_arg, abi::ATTRIB)?.unwrap_or(0);
            let unix_mode = self.number(index_arg, abi::POSIX_ATTRIB)?;
            let is_link = special_attributes(attributes, unix_mode)
                || self.flag(index, abi::IS_ANTI)?
                || self.flag(index, abi::IS_ALT_STREAM)?
                || self.property(index_arg, abi::NT_REPARSE)?.present()
                || self.property(index_arg, abi::SYM_LINK)?.present()
                || self.property(index_arg, abi::HARD_LINK)?.present()
                || self.property(index_arg, abi::COPY_LINK)?.present();
            entries.push(Entry {
                index,
                path,
                is_dir,
                size,
                encrypted,
                is_link,
            });
            progress.completed(Some(u64::from(index) + 1), None);
        }
        Ok(entries)
    }

    pub(crate) fn extract(
        &mut self,
        indices: &[u32],
        output: &mut dyn ExtractOutput,
    ) -> Result<(), EngineError> {
        if indices.is_empty() {
            return Ok(());
        }
        if indices.iter().any(|index| *index >= self.item_count) {
            return Err(EngineError::new(EngineErrorKind::Engine, EXTRACT_ITEMS)
                .with_detail(tr!("engine-item-index-outside-archive")));
        }
        let sorted;
        let indices = if indices.windows(2).all(|pair| pair[0] < pair[1]) {
            indices
        } else {
            let mut unique = Vec::new();
            unique.try_reserve_exact(indices.len()).map_err(|error| {
                EngineError::allocation("engine-operation-arrange-indices", error)
            })?;
            unique.extend_from_slice(indices);
            unique.sort_unstable();
            unique.dedup();
            sorted = unique;
            &sorted
        };
        let (status, report) = callbacks::with_extract_callback(
            output,
            indices,
            self.password.as_deref(),
            Arc::clone(&self.fault),
            |callback| unsafe {
                (self.vtable().extract)(
                    self.object.as_raw(),
                    indices.as_ptr(),
                    indices.len() as u32,
                    0,
                    callback,
                )
            },
        );
        self.fault
            .take()
            .map_err(|error| EngineError::io(EXTRACT_ITEMS, error))?;
        if report.password_requested && self.password.is_none() {
            return Err(EngineError::status(
                EngineErrorKind::PasswordRequired,
                EXTRACT_ITEMS,
                status,
            ));
        }
        // ZS codecs can propagate raw Win32 return values through ZIP and 7z.
        if matches!(status, abi::FALSE | abi::INVALID_DATA | abi::HANDLE_EOF) {
            return Err(EngineError::status(
                EngineErrorKind::Corrupt,
                EXTRACT_ITEMS,
                status,
            ));
        }
        check(status, EXTRACT_ITEMS)?;
        if let Some(index) = report.unfinished_item {
            return Err(EngineError::new(EngineErrorKind::Corrupt, EXTRACT_ITEMS)
                .with_detail(tr!("engine-item-unfinished", index = index)));
        }
        if report.seen_items != indices.len() {
            return Err(
                EngineError::new(EngineErrorKind::Corrupt, EXTRACT_ITEMS).with_detail(tr!(
                    "engine-items-incomplete",
                    seen = report.seen_items,
                    requested = indices.len()
                )),
            );
        }
        if let Some((index_type, index, result)) = report.archive_error {
            let kind = result.failure_kind();
            return Err(EngineError::new(kind, EXTRACT_ITEMS).with_detail(tr!(
                "engine-archive-item-result",
                result = result,
                index = index,
                index_type = index_type
            )));
        }
        Ok(())
    }

    fn property(&self, index: Option<u32>, property: u32) -> Result<Property, EngineError> {
        let mut value = Property::empty();
        let raw = self.object.as_raw();
        let status = unsafe {
            match index {
                Some(index) => (self.vtable().item_property)(raw, index, property, &mut value),
                None => (self.vtable().archive_property)(raw, property, &mut value),
            }
        };
        check(status, READ_PROPERTY).map_err(|error| error.with_property(index, property))?;
        Ok(value)
    }

    fn number(&self, index: Option<u32>, property: u32) -> Result<Option<u64>, EngineError> {
        self.property(index, property)?
            .number()
            .map_err(|()| invalid_property(index, property))
    }

    fn text(&self, index: Option<u32>, property: u32) -> Result<Option<String>, EngineError> {
        self.property(index, property)?.text().map_err(|error| {
            let error = match error {
                TextError::UnexpectedType => {
                    EngineError::new(EngineErrorKind::Corrupt, READ_PROPERTY)
                }
                TextError::Utf16(error) => EngineError {
                    source: Some(EngineCause::Utf16(error)),
                    ..EngineError::new(EngineErrorKind::Corrupt, READ_PROPERTY)
                },
                TextError::Allocation(error) => EngineError::allocation(READ_PROPERTY, error),
            };
            error.with_property(index, property)
        })
    }

    fn flag(&self, index: u32, property: u32) -> Result<bool, EngineError> {
        self.property(Some(index), property)?
            .flag()
            .map_err(|()| invalid_property(Some(index), property))
    }
}

impl Drop for Archive<'_> {
    fn drop(&mut self) {
        unsafe {
            (self.vtable().close)(self.object.as_raw());
        }
    }
}

fn invalid_property(index: Option<u32>, property: u32) -> EngineError {
    EngineError::new(EngineErrorKind::Corrupt, READ_PROPERTY).with_property(index, property)
}

fn check(status: HResult, operation_message: &'static str) -> Result<(), EngineError> {
    match status {
        abi::OK => Ok(()),
        status if is_resource_failure(status) => Err(EngineError::status(
            EngineErrorKind::Resource,
            operation_message,
            status,
        )),
        abi::NO_INTERFACE | abi::NOT_IMPLEMENTED => Err(EngineError::status(
            EngineErrorKind::Unsupported,
            operation_message,
            status,
        )),
        _ => Err(EngineError::status(
            EngineErrorKind::Engine,
            operation_message,
            status,
        )),
    }
}

fn is_resource_failure(status: HResult) -> bool {
    // ERROR_NOT_ENOUGH_MEMORY, ERROR_OUTOFMEMORY, ERROR_COMMITMENT_LIMIT.
    matches!(status as u32, 0x8007_0008 | 0x8007_000E | 0x8007_05AF)
}

fn special_attributes(attributes: u64, unix_mode: Option<u64>) -> bool {
    const REPARSE_POINT: u64 = 0x0400;
    const UNIX_EXTENSION: u64 = 0x8000;
    const UNIX_TYPE: u64 = 0xF000;
    const UNIX_DIR: u64 = 0x4000;
    const UNIX_REGULAR: u64 = 0x8000;
    if attributes & REPARSE_POINT != 0 {
        return true;
    }
    let mode = unix_mode.or_else(|| (attributes & UNIX_EXTENSION != 0).then_some(attributes >> 16));
    mode.is_some_and(|mode| !matches!(mode & UNIX_TYPE, 0 | UNIX_DIR | UNIX_REGULAR))
}

#[cfg(test)]
mod tests;
