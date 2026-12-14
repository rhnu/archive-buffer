//! Windows x64 7-Zip COM ABI. The layouts follow 7zip/{IDecl,IStream,IProgress,IPassword}.h
//! and 7zip/Archive/IArchive.h in the upstream C++ source.

use std::char::DecodeUtf16Error;
use std::collections::TryReserveError;
use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{self, NonNull};

use windows_sys::Win32::Foundation::{
    ERROR_NEGATIVE_SEEK, FreeLibrary, SysAllocStringLen, SysStringLen,
};
use windows_sys::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0, PropVariantClear,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::Win32::System::Variant::{VARENUM, VT_BOOL, VT_BSTR, VT_EMPTY, VT_UI4, VT_UI8};

use crate::i18n::tr;

pub(super) use windows_sys::Win32::Foundation::{
    E_ABORT as ABORT, E_FAIL as FAIL, E_INVALIDARG as INVALID_ARGUMENT,
    E_NOINTERFACE as NO_INTERFACE, E_NOTIMPL as NOT_IMPLEMENTED, E_OUTOFMEMORY as OUT_OF_MEMORY,
    S_FALSE as FALSE, S_OK as OK,
};
pub(super) use windows_sys::core::{
    BSTR as BStr, GUID as Guid, HRESULT as HResult, IID_IUnknown as UNKNOWN,
    IUnknown_Vtbl as UnknownVTable,
};

pub(super) type Raw = *mut c_void;

// HRESULT_FROM_WIN32(ERROR_NEGATIVE_SEEK), as returned to 7-Zip by the seek callback.
pub(super) const NEGATIVE_SEEK: HResult = (0x8007_0000 | ERROR_NEGATIVE_SEEK) as HResult;

pub(super) const INVALID_DATA: HResult =
    windows_sys::Win32::Foundation::ERROR_INVALID_DATA as HResult;
pub(super) const HANDLE_EOF: HResult = windows_sys::Win32::Foundation::ERROR_HANDLE_EOF as HResult;

const fn seven_zip_guid(data4: [u8; 8]) -> Guid {
    Guid {
        data1: 0x2317_0F69,
        data2: 0x40C1,
        data3: 0x278A,
        data4,
    }
}

pub(super) const fn format_guid(id: u8) -> Guid {
    seven_zip_guid([0x10, 0, 0, 1, 0x10, id, 0, 0])
}

const fn interface_guid(group: u8, id: u8) -> Guid {
    seven_zip_guid([0, 0, 0, group, 0, id, 0, 0])
}

pub(super) const IN_ARCHIVE: Guid = interface_guid(6, 0x60);
pub(super) const SEQUENTIAL_IN: Guid = interface_guid(3, 1);
pub(super) const SEQUENTIAL_OUT: Guid = interface_guid(3, 2);
pub(super) const IN_STREAM: Guid = interface_guid(3, 3);
pub(super) const OPEN_CALLBACK: Guid = interface_guid(6, 0x10);
pub(super) const VOLUME_CALLBACK: Guid = interface_guid(6, 0x30);
pub(super) const EXTRACT_CALLBACK: Guid = interface_guid(6, 0x20);
pub(super) const EXTRACT_MESSAGE: Guid = interface_guid(6, 0x22);
pub(super) const PASSWORD: Guid = interface_guid(5, 0x10);
pub(super) const PROGRESS: Guid = interface_guid(0, 5);

#[repr(C)]
pub(super) struct ArchiveVTable {
    pub unknown: UnknownVTable,
    pub open: unsafe extern "system" fn(Raw, Raw, *const u64, Raw) -> HResult,
    pub close: unsafe extern "system" fn(Raw) -> HResult,
    pub num_items: unsafe extern "system" fn(Raw, *mut u32) -> HResult,
    pub item_property: unsafe extern "system" fn(Raw, u32, u32, *mut Property) -> HResult,
    pub extract: unsafe extern "system" fn(Raw, *const u32, u32, i32, Raw) -> HResult,
    pub archive_property: unsafe extern "system" fn(Raw, u32, *mut Property) -> HResult,
}

pub(super) struct ComPtr(NonNull<c_void>);

impl ComPtr {
    // The caller transfers a live COM reference with the IUnknown vtable prefix.
    pub(super) unsafe fn from_raw(raw: Raw) -> Option<Self> {
        NonNull::new(raw).map(Self)
    }

    pub(super) fn as_raw(&self) -> Raw {
        self.0.as_ptr()
    }

    pub(super) fn into_raw(self) -> Raw {
        let raw = self.as_raw();
        std::mem::forget(self);
        raw
    }

    // V must be the ABI vtable (or its prefix) of the object's actual interface.
    pub(super) unsafe fn vtable<V>(&self) -> &V {
        unsafe { &**self.0.cast::<*const V>().as_ptr() }
    }
}

impl Drop for ComPtr {
    fn drop(&mut self) {
        unsafe { (self.vtable::<UnknownVTable>().Release)(self.as_raw()) };
    }
}

// Property IDs from PropID.h.
pub(super) const PATH: u32 = 3;
pub(super) const NAME: u32 = 4;
pub(super) const IS_DIR: u32 = 6;
pub(super) const SIZE: u32 = 7;
pub(super) const ATTRIB: u32 = 9;
pub(super) const ENCRYPTED: u32 = 15;
pub(super) const IS_ANTI: u32 = 21;
pub(super) const IS_VOLUME: u32 = 35;
pub(super) const OFFSET: u32 = 36;
pub(super) const PHYSICAL_SIZE: u32 = 44;
pub(super) const POSIX_ATTRIB: u32 = 53;
pub(super) const SYM_LINK: u32 = 54;
pub(super) const ERROR: u32 = 55;
pub(super) const IS_ALT_STREAM: u32 = 63;
pub(super) const ERROR_FLAGS: u32 = 71;
pub(super) const NT_REPARSE: u32 = 89;
pub(super) const HARD_LINK: u32 = 90;
pub(super) const COPY_LINK: u32 = 95;

// Owns the value written through a 7-Zip PROPVARIANT output pointer.
#[repr(transparent)]
pub(super) struct Property(PROPVARIANT);

pub(super) enum TextError {
    UnexpectedType,
    Utf16(DecodeUtf16Error),
    Allocation(TryReserveError),
}

impl Property {
    pub(super) fn empty() -> Self {
        Self(PROPVARIANT::default())
    }

    fn new(kind: VARENUM, data: PROPVARIANT_0_0_0) -> Self {
        Self(PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: PROPVARIANT_0_0 {
                    vt: kind,
                    Anonymous: data,
                    ..Default::default()
                },
            },
        })
    }

    fn fields(&self) -> &PROPVARIANT_0_0 {
        // The variant tag occupies these bytes even in the DECIMAL layout.
        unsafe { &self.0.Anonymous.Anonymous }
    }

    pub(super) fn text(&self) -> Result<Option<String>, TextError> {
        let value = self.fields();
        match value.vt {
            VT_EMPTY => Ok(None),
            VT_BSTR => {
                let text = unsafe { value.Anonymous.bstrVal };
                if text.is_null() {
                    return Ok(Some(String::new()));
                }
                let size = unsafe { SysStringLen(text) };
                let units = unsafe { std::slice::from_raw_parts(text, size as usize) };
                // Validate UTF-16 and reserve the exact UTF-8 length before writing any bytes.
                // A path allocation under the process commit limit must return an error.
                let decoded = || char::decode_utf16(units.iter().copied());
                let length = decoded()
                    .try_fold(0, |length, scalar| {
                        scalar.map(|scalar| length + scalar.len_utf8())
                    })
                    .map_err(TextError::Utf16)?;
                let mut path = String::new();
                path.try_reserve_exact(length)
                    .map_err(TextError::Allocation)?;
                for scalar in decoded() {
                    path.push(scalar.map_err(TextError::Utf16)?);
                }
                Ok(Some(path))
            }
            _ => Err(TextError::UnexpectedType),
        }
    }

    pub(super) fn set_text(&mut self, text: &[u16]) -> HResult {
        let mut value = ptr::null();
        let status = alloc_bstr(text, &mut value);
        if status == OK {
            *self = Self::new(VT_BSTR, PROPVARIANT_0_0_0 { bstrVal: value });
        }
        status
    }

    pub(super) fn number(&self) -> Result<Option<u64>, ()> {
        let value = self.fields();
        match value.vt {
            VT_EMPTY => Ok(None),
            VT_UI4 => Ok(Some(unsafe { value.Anonymous.ulVal }.into())),
            VT_UI8 => Ok(Some(unsafe { value.Anonymous.uhVal })),
            _ => Err(()),
        }
    }

    pub(super) fn set_number(&mut self, number: u64) {
        *self = Self::new(VT_UI8, PROPVARIANT_0_0_0 { uhVal: number });
    }

    pub(super) fn flag(&self) -> Result<bool, ()> {
        let value = self.fields();
        match value.vt {
            VT_EMPTY => Ok(false),
            VT_BOOL => Ok(unsafe { value.Anonymous.boolVal } != 0),
            _ => Err(()),
        }
    }

    pub(super) fn present(&self) -> bool {
        self.fields().vt != VT_EMPTY
    }
}

impl Drop for Property {
    fn drop(&mut self) {
        unsafe { PropVariantClear(&mut self.0) };
    }
}

pub(super) fn alloc_bstr(text: &[u16], out: &mut BStr) -> HResult {
    let Ok(size) = u32::try_from(text.len()) else {
        return OUT_OF_MEMORY;
    };
    *out = unsafe { SysAllocStringLen(text.as_ptr(), size) };
    if out.is_null() { OUT_OF_MEMORY } else { OK }
}

pub(super) type CreateObject =
    unsafe extern "system" fn(*const Guid, *const Guid, *mut Raw) -> HResult;

pub(super) struct Library(NonNull<c_void>);

impl Library {
    pub(super) fn load(path: &Path) -> io::Result<(Self, CreateObject)> {
        let path = std::path::absolute(path)?;
        let mut name: Vec<u16> = path.as_os_str().encode_wide().collect();
        if name.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                tr!("engine-dll-path-contains-nul"),
            ));
        }
        name.push(0);
        let module = unsafe {
            LoadLibraryExW(
                name.as_ptr(),
                ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        let library = NonNull::new(module)
            .map(Self)
            .ok_or_else(io::Error::last_os_error)?;
        let proc = unsafe { GetProcAddress(module, c"CreateObject".as_ptr().cast()) };
        let create_object = proc.ok_or_else(io::Error::last_os_error)?;
        // GetProcAddress returns the exported address, whose signature is known from 7-Zip.
        let create_object = unsafe {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, CreateObject>(create_object)
        };
        Ok((library, create_object))
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        unsafe { FreeLibrary(self.0.as_ptr()) };
    }
}
