//! Rust implementations of the stream and callback interfaces called by 7-Zip.

use std::io::{self, ErrorKind, SeekFrom};
use std::panic::{self, AssertUnwindSafe};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::abi::*;
use super::{ExtractOutput, Input, ItemResult, ResolveVolume};

use crate::display::{Phase, Progress};
use crate::i18n::tr;

#[derive(Default)]
pub(super) struct Fault {
    io: Mutex<Option<io::Error>>,
    panicked: AtomicBool,
}

impl Fault {
    fn invoke(&self, callback: impl FnOnce() -> io::Result<HResult>) -> HResult {
        match panic::catch_unwind(AssertUnwindSafe(callback)) {
            Ok(Ok(status)) => status,
            Ok(Err(error)) => {
                lock(&self.io).get_or_insert(error);
                FAIL
            }
            Err(_) => {
                self.panicked.store(true, Ordering::Relaxed);
                FAIL
            }
        }
    }

    pub(super) fn take(&self) -> io::Result<()> {
        if let Some(error) = lock(&self.io).take() {
            return Err(error);
        }
        if self.panicked.swap(false, Ordering::Relaxed) {
            return Err(io::Error::other(tr!("engine-callback-panicked")));
        }
        Ok(())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Interface {
    vtable: *const UnknownVTable,
    owner: *mut Header,
    id: Guid,
    base: Option<Guid>,
}

impl Interface {
    fn new<V>(table: &'static V, id: Guid, base: Option<Guid>) -> Self {
        Self {
            vtable: ptr::from_ref(table).cast(),
            owner: ptr::null_mut(),
            id,
            base,
        }
    }
}

#[repr(C)]
struct Header {
    references: AtomicU32,
    interfaces: *mut Interface,
    count: usize,
    destroy: unsafe fn(*mut Header),
}

#[repr(C)]
struct Owner<T, const N: usize> {
    header: Header,
    interfaces: [Interface; N],
    state: T,
}

impl<T, const N: usize> Owner<T, N> {
    fn allocate(state: T, interfaces: [Interface; N]) -> ComPtr {
        let owner = Box::new(Self {
            header: Header {
                references: AtomicU32::new(1),
                interfaces: ptr::null_mut(),
                count: N,
                destroy: Self::destroy,
            },
            interfaces,
            state,
        });
        // The interfaces and their back-pointers are established after the allocation moves
        // onto the heap. A COM reference keeps that allocation alive until the last release.
        unsafe {
            let raw = Box::into_raw(owner);
            let header = &raw mut (*raw).header;
            let first = (&raw mut (*raw).interfaces).cast::<Interface>();
            (*header).interfaces = first;
            for index in 0..N {
                (*first.add(index)).owner = header;
            }
            ComPtr::from_raw(first.cast()).expect("a boxed COM object has an address")
        }
    }

    unsafe fn destroy(header: *mut Header) {
        // The first repr(C) field is at offset zero.
        drop(unsafe { Box::from_raw(header.cast::<Self>()) });
    }

    unsafe fn state<'a>(interface: Raw) -> &'a T {
        let owner = unsafe { (*interface.cast::<Interface>()).owner.cast::<Self>() };
        unsafe { &(*owner).state }
    }
}

const UNKNOWN_VTABLE: UnknownVTable = UnknownVTable {
    QueryInterface: query,
    AddRef: add_ref,
    Release: release,
};

unsafe extern "system" fn query(interface: Raw, id: *const Guid, out: *mut Raw) -> HResult {
    let owner = unsafe { &*(*interface.cast::<Interface>()).owner };
    let id = unsafe { *id };
    let matches = |candidate: &Guid| {
        id.data1 == candidate.data1
            && id.data2 == candidate.data2
            && id.data3 == candidate.data3
            && id.data4 == candidate.data4
    };
    unsafe { *out = ptr::null_mut() };
    for index in 0..owner.count {
        let candidate = unsafe { owner.interfaces.add(index) };
        let descriptor = unsafe { &*candidate };
        if (index == 0 && matches(&UNKNOWN))
            || matches(&descriptor.id)
            || descriptor.base.as_ref().is_some_and(matches)
        {
            unsafe {
                *out = candidate.cast();
                add_ref(interface);
            }
            return OK;
        }
    }
    NO_INTERFACE
}

unsafe extern "system" fn add_ref(interface: Raw) -> u32 {
    let owner = unsafe { &*(*interface.cast::<Interface>()).owner };
    owner.references.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn release(interface: Raw) -> u32 {
    let owner = unsafe { (*interface.cast::<Interface>()).owner };
    let count = unsafe { (*owner).references.fetch_sub(1, Ordering::AcqRel) } - 1;
    if count == 0 {
        // A caller-supplied reader can have a Rust destructor. Do not unwind into COM.
        let _ = panic::catch_unwind(AssertUnwindSafe(|| unsafe { ((*owner).destroy)(owner) }));
    }
    count
}

#[repr(C)]
struct InStreamVTable {
    unknown: UnknownVTable,
    read: unsafe extern "system" fn(Raw, *mut u8, u32, *mut u32) -> HResult,
    seek: unsafe extern "system" fn(Raw, i64, u32, *mut u64) -> HResult,
}

static IN_STREAM_VTABLE: InStreamVTable = InStreamVTable {
    unknown: UNKNOWN_VTABLE,
    read,
    seek,
};

struct Reader {
    input: Mutex<Input>,
    fault: Arc<Fault>,
}

pub(super) fn input_stream(input: Input, fault: Arc<Fault>) -> ComPtr {
    Owner::allocate(
        Reader {
            input: Mutex::new(input),
            fault,
        },
        [Interface::new(
            &IN_STREAM_VTABLE,
            IN_STREAM,
            Some(SEQUENTIAL_IN),
        )],
    )
}

unsafe extern "system" fn read(
    interface: Raw,
    data: *mut u8,
    size: u32,
    done: *mut u32,
) -> HResult {
    if !done.is_null() {
        unsafe { *done = 0 };
    }
    if size == 0 {
        return OK;
    }
    let reader = unsafe { Owner::<Reader, 1>::state(interface) };
    reader.fault.invoke(|| {
        // Read implementations may inspect this buffer. The C++ allocation can be uninitialized.
        let buffer = unsafe {
            data.write_bytes(0, size as usize);
            std::slice::from_raw_parts_mut(data, size as usize)
        };
        let mut input = lock(&reader.input);
        let count = loop {
            match input.read(buffer) {
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                result => break result?,
            }
        };
        if count > buffer.len() {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                tr!("engine-callback-invalid-read-count"),
            ));
        }
        if !done.is_null() {
            unsafe { *done = count as u32 };
        }
        Ok(OK)
    })
}

unsafe extern "system" fn seek(
    interface: Raw,
    offset: i64,
    origin: u32,
    new_pos: *mut u64,
) -> HResult {
    let seek_from = match origin {
        0 if offset >= 0 => SeekFrom::Start(offset as u64),
        0 => return NEGATIVE_SEEK,
        1 => SeekFrom::Current(offset),
        2 => SeekFrom::End(offset),
        _ => return INVALID_ARGUMENT,
    };
    let reader = unsafe { Owner::<Reader, 1>::state(interface) };
    reader.fault.invoke(|| {
        let position = lock(&reader.input).seek(seek_from)?;
        if !new_pos.is_null() {
            unsafe { *new_pos = position };
        }
        Ok(OK)
    })
}

#[repr(C)]
struct OpenVTable {
    unknown: UnknownVTable,
    set_total: unsafe extern "system" fn(Raw, *const u64, *const u64) -> HResult,
    set_completed: unsafe extern "system" fn(Raw, *const u64, *const u64) -> HResult,
}

#[repr(C)]
struct VolumeVTable {
    unknown: UnknownVTable,
    get_property: unsafe extern "system" fn(Raw, u32, *mut Property) -> HResult,
    get_stream: unsafe extern "system" fn(Raw, *const u16, *mut Raw) -> HResult,
}

#[repr(C)]
struct PasswordVTable {
    unknown: UnknownVTable,
    get_password: unsafe extern "system" fn(Raw, *mut BStr) -> HResult,
}

static OPEN_VTABLE: OpenVTable = OpenVTable {
    unknown: UNKNOWN_VTABLE,
    set_total: open_total,
    set_completed: open_completed,
};

static VOLUME_VTABLE: VolumeVTable = VolumeVTable {
    unknown: UNKNOWN_VTABLE,
    get_property: volume_property,
    get_stream: volume_stream,
};

static OPEN_PASSWORD_VTABLE: PasswordVTable = PasswordVTable {
    unknown: UNKNOWN_VTABLE,
    get_password: open_password,
};

struct Password<'a> {
    value: Option<&'a [u16]>,
    requested: bool,
}

impl Password<'_> {
    fn supply(&mut self, out: &mut BStr) -> HResult {
        *out = ptr::null();
        self.requested = true;
        match self.value {
            Some(value) => alloc_bstr(value, out),
            None => ABORT,
        }
    }
}

struct OpenSession<'a> {
    name: Vec<u16>,
    size: u64,
    password: Password<'a>,
    volumes: &'a mut ResolveVolume<'a>,
    last_missing: Option<String>,
    progress: Progress,
}

type OpenOwner<'a> = Owner<OpenCallback<'a>, 3>;

struct OpenCallback<'a> {
    session: Mutex<Option<OpenSession<'a>>>,
    fault: Arc<Fault>,
}

impl OpenCallback<'_> {
    fn update_progress(&self, update: impl FnOnce(&mut Progress)) -> HResult {
        self.fault.invoke(|| {
            let mut session = lock(&self.session);
            if let Some(session) = session.as_mut() {
                update(&mut session.progress);
            }
            Ok(OK)
        })
    }
}

pub(super) struct OpenReport {
    pub password_requested: bool,
    pub last_missing: Option<String>,
}

pub(super) fn with_open_callback<'a>(
    name: &str,
    size: u64,
    password: Option<&'a [u16]>,
    volumes: &'a mut ResolveVolume<'a>,
    fault: Arc<Fault>,
    invoke: impl FnOnce(Raw) -> HResult,
) -> (HResult, OpenReport) {
    let mut progress = Progress::new(Phase::Open);
    progress.set_name(name);
    let callback = OpenOwner::allocate(
        OpenCallback {
            session: Mutex::new(Some(OpenSession {
                name: name.encode_utf16().collect(),
                size,
                password: Password {
                    value: password,
                    requested: false,
                },
                volumes,
                last_missing: None,
                progress,
            })),
            fault,
        },
        [
            Interface::new(&OPEN_VTABLE, OPEN_CALLBACK, None),
            Interface::new(&VOLUME_VTABLE, VOLUME_CALLBACK, None),
            Interface::new(&OPEN_PASSWORD_VTABLE, PASSWORD, None),
        ],
    );
    let status = invoke(callback.as_raw());
    // Remove the borrowed Rust callback before permitting the caller to access it again.
    // A DLL reference that survives Open can only see a closed session.
    let callback_state = unsafe { OpenOwner::state(callback.as_raw()) };
    let session = lock(&callback_state.session)
        .take()
        .expect("open session is active");
    (
        status,
        OpenReport {
            password_requested: session.password.requested,
            last_missing: session.last_missing,
        },
    )
}

unsafe extern "system" fn open_total(
    interface: Raw,
    files: *const u64,
    bytes: *const u64,
) -> HResult {
    let callback = unsafe { OpenOwner::state(interface) };
    callback.update_progress(|progress| {
        let (files, bytes) = unsafe { (files.as_ref().copied(), bytes.as_ref().copied()) };
        progress.total(files, bytes);
    })
}

unsafe extern "system" fn open_completed(
    interface: Raw,
    files: *const u64,
    bytes: *const u64,
) -> HResult {
    let callback = unsafe { OpenOwner::state(interface) };
    callback.update_progress(|progress| {
        let (files, bytes) = unsafe { (files.as_ref().copied(), bytes.as_ref().copied()) };
        progress.completed(files, bytes);
    })
}

unsafe extern "system" fn volume_property(
    interface: Raw,
    property: u32,
    out: *mut Property,
) -> HResult {
    let callback = unsafe { OpenOwner::state(interface) };
    let session = lock(&callback.session);
    let Some(session) = session.as_ref() else {
        return ABORT;
    };
    // The C++ caller only needs to initialize the tag to VT_EMPTY. Initialize the
    // whole property before forming a Rust reference to the remaining fields.
    let out = unsafe {
        out.write(Property::empty());
        &mut *out
    };
    match property {
        NAME | PATH => out.set_text(&session.name),
        SIZE => {
            out.set_number(session.size);
            OK
        }
        _ => OK,
    }
}

unsafe extern "system" fn volume_stream(
    interface: Raw,
    name: *const u16,
    out: *mut Raw,
) -> HResult {
    unsafe { *out = ptr::null_mut() };
    let callback = unsafe { OpenOwner::state(interface) };
    callback.fault.invoke(|| {
        let mut session = lock(&callback.session);
        let Some(session) = session.as_mut() else {
            return Ok(ABORT);
        };
        // IArchiveOpenVolumeCallback passes a null-terminated wide string.
        let name = unsafe {
            let mut len = 0;
            while *name.add(len) != 0 {
                len += 1;
            }
            String::from_utf16(std::slice::from_raw_parts(name, len))
        }
        .map_err(|error| io::Error::new(ErrorKind::InvalidData, error))?;
        let Some(mut volume) = (session.volumes)(&name)? else {
            session.last_missing = Some(name);
            return Ok(FALSE);
        };
        volume.seek(SeekFrom::Start(0))?;
        let stream = input_stream(volume, Arc::clone(&callback.fault));
        unsafe { *out = stream.into_raw() };
        Ok(OK)
    })
}

unsafe extern "system" fn open_password(interface: Raw, out: *mut BStr) -> HResult {
    let callback = unsafe { OpenOwner::state(interface) };
    let mut session = lock(&callback.session);
    session.as_mut().map_or(ABORT, |session| {
        session.password.supply(unsafe { &mut *out })
    })
}

#[repr(C)]
struct ExtractVTable {
    unknown: UnknownVTable,
    set_total: unsafe extern "system" fn(Raw, u64) -> HResult,
    set_completed: unsafe extern "system" fn(Raw, *const u64) -> HResult,
    get_stream: unsafe extern "system" fn(Raw, u32, *mut Raw, i32) -> HResult,
    prepare: unsafe extern "system" fn(Raw, i32) -> HResult,
    finish: unsafe extern "system" fn(Raw, i32) -> HResult,
}

#[repr(C)]
struct OutStreamVTable {
    unknown: UnknownVTable,
    write: unsafe extern "system" fn(Raw, *const u8, u32, *mut u32) -> HResult,
}

#[repr(C)]
struct ExtractMessageVTable {
    unknown: UnknownVTable,
    report: unsafe extern "system" fn(Raw, u32, u32, i32) -> HResult,
}

static EXTRACT_VTABLE: ExtractVTable = ExtractVTable {
    unknown: UNKNOWN_VTABLE,
    set_total: extract_total,
    set_completed: extract_completed,
    get_stream: extract_stream,
    prepare: extract_prepare,
    finish: extract_finish,
};

static EXTRACT_PASSWORD_VTABLE: PasswordVTable = PasswordVTable {
    unknown: UNKNOWN_VTABLE,
    get_password: extract_password,
};

static OUTPUT_VTABLE: OutStreamVTable = OutStreamVTable {
    unknown: UNKNOWN_VTABLE,
    write,
};

static EXTRACT_MESSAGE_VTABLE: ExtractMessageVTable = ExtractMessageVTable {
    unknown: UNKNOWN_VTABLE,
    report: extract_message,
};

struct ActiveItem {
    index: u32,
    writes: bool,
}

struct ExtractSession<'a> {
    output: &'a mut dyn ExtractOutput,
    password: Password<'a>,
    indices: &'a [u32],
    active: Option<ActiveItem>,
    seen_items: usize,
    archive_error: Option<(u32, u32, ItemResult)>,
    progress: Option<Progress>,
}

type ExtractOwner<'a> = Owner<ExtractCallback<'a>, 4>;

struct ExtractCallback<'a> {
    session: Mutex<Option<ExtractSession<'a>>>,
    fault: Arc<Fault>,
}

impl ExtractCallback<'_> {
    fn update_progress(&self, update: impl FnOnce(&mut Progress)) -> HResult {
        self.fault.invoke(|| {
            let mut session = lock(&self.session);
            if let Some(progress) = session
                .as_mut()
                .and_then(|session| session.progress.as_mut())
            {
                update(progress);
            }
            Ok(OK)
        })
    }
}

pub(super) struct ExtractReport {
    pub password_requested: bool,
    pub unfinished_item: Option<u32>,
    pub seen_items: usize,
    pub archive_error: Option<(u32, u32, ItemResult)>,
}

pub(super) fn with_extract_callback(
    output: &mut dyn ExtractOutput,
    indices: &[u32],
    password: Option<&[u16]>,
    fault: Arc<Fault>,
    invoke: impl FnOnce(Raw) -> HResult,
) -> (HResult, ExtractReport) {
    let progress = output.decoder_progress();
    let callback = ExtractOwner::allocate(
        ExtractCallback {
            session: Mutex::new(Some(ExtractSession {
                output,
                password: Password {
                    value: password,
                    requested: false,
                },
                indices,
                active: None,
                seen_items: 0,
                archive_error: None,
                progress,
            })),
            fault,
        },
        [
            Interface::new(&EXTRACT_VTABLE, EXTRACT_CALLBACK, Some(PROGRESS)),
            Interface::new(&EXTRACT_PASSWORD_VTABLE, PASSWORD, None),
            Interface::new(&OUTPUT_VTABLE, SEQUENTIAL_OUT, None),
            Interface::new(&EXTRACT_MESSAGE_VTABLE, EXTRACT_MESSAGE, None),
        ],
    );
    let status = invoke(callback.as_raw());
    let callback_state = unsafe { ExtractOwner::state(callback.as_raw()) };
    let session = lock(&callback_state.session)
        .take()
        .expect("extract session is active");
    (
        status,
        ExtractReport {
            password_requested: session.password.requested,
            unfinished_item: session.active.map(|item| item.index),
            seen_items: session.seen_items,
            archive_error: session.archive_error,
        },
    )
}

unsafe extern "system" fn extract_total(interface: Raw, total: u64) -> HResult {
    let callback = unsafe { ExtractOwner::state(interface) };
    callback.update_progress(|progress| progress.total(None, Some(total)))
}

unsafe extern "system" fn extract_completed(interface: Raw, completed: *const u64) -> HResult {
    let callback = unsafe { ExtractOwner::state(interface) };
    callback.update_progress(|progress| {
        let completed = unsafe { completed.as_ref().copied() };
        progress.completed(None, completed);
    })
}

unsafe extern "system" fn extract_prepare(_interface: Raw, _mode: i32) -> HResult {
    OK
}

unsafe extern "system" fn extract_stream(
    interface: Raw,
    index: u32,
    out: *mut Raw,
    mode: i32,
) -> HResult {
    unsafe { *out = ptr::null_mut() };
    const EXTRACT: i32 = 0;
    const TEST: i32 = 1;
    // 7-Zip changes selected 7z items to kTest when a block failed before they were decoded.
    if !matches!(mode, EXTRACT | TEST) {
        return OK;
    }
    let callback = unsafe { ExtractOwner::state(interface) };
    callback.fault.invoke(|| {
        let mut session = lock(&callback.session);
        let Some(session) = session.as_mut() else {
            return Ok(ABORT);
        };
        if session.active.is_some() {
            return Err(io::Error::other(tr!(
                "engine-callback-previous-item-unfinished"
            )));
        }
        if session.indices.binary_search(&index).is_ok() {
            session.seen_items += 1;
            let name = session.output.start(index)?;
            if let Some(progress) = &mut session.progress {
                progress.set_name(name);
            }
            let writes = mode == EXTRACT;
            session.active = Some(ActiveItem { index, writes });
            if writes {
                return Ok(unsafe { query(interface, &SEQUENTIAL_OUT, out) });
            }
        }
        Ok(OK)
    })
}

unsafe extern "system" fn extract_finish(interface: Raw, status: i32) -> HResult {
    // ZS stream handlers forward failing HRESULTs here in addition to the normal
    // nonnegative item results. Preserve the HRESULT for the extraction boundary.
    if status < 0 {
        return status;
    }
    let callback = unsafe { ExtractOwner::state(interface) };
    callback.fault.invoke(|| {
        let mut session = lock(&callback.session);
        let Some(session) = session.as_mut() else {
            return Ok(ABORT);
        };
        if let Some(item) = session.active.take() {
            session
                .output
                .finish(item.index, ItemResult::from_code(status))?;
        }
        Ok(OK)
    })
}

unsafe extern "system" fn extract_password(interface: Raw, out: *mut BStr) -> HResult {
    let callback = unsafe { ExtractOwner::state(interface) };
    let mut session = lock(&callback.session);
    session.as_mut().map_or(ABORT, |session| {
        session.password.supply(unsafe { &mut *out })
    })
}

unsafe extern "system" fn write(
    interface: Raw,
    data: *const u8,
    size: u32,
    done: *mut u32,
) -> HResult {
    if !done.is_null() {
        unsafe { *done = 0 };
    }
    if size == 0 {
        return OK;
    }
    let callback = unsafe { ExtractOwner::state(interface) };
    callback.fault.invoke(|| {
        let mut session = lock(&callback.session);
        let Some(session) = session.as_mut() else {
            return Ok(ABORT);
        };
        if !session.active.as_ref().is_some_and(|item| item.writes) {
            return Err(io::Error::other(tr!("engine-callback-inactive-item")));
        }
        let buffer = unsafe { std::slice::from_raw_parts(data, size as usize) };
        let count = loop {
            match session.output.write(buffer) {
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                result => break result?,
            }
        };
        if count == 0 {
            return Err(io::Error::new(
                ErrorKind::WriteZero,
                tr!("engine-callback-cannot-write-extracted-bytes"),
            ));
        }
        if count > buffer.len() {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                tr!("engine-callback-invalid-write-count"),
            ));
        }
        if !done.is_null() {
            unsafe { *done = count as u32 };
        }
        Ok(OK)
    })
}

unsafe extern "system" fn extract_message(
    interface: Raw,
    kind: u32,
    index: u32,
    status: i32,
) -> HResult {
    let callback = unsafe { ExtractOwner::state(interface) };
    let mut session = lock(&callback.session);
    let Some(session) = session.as_mut() else {
        return ABORT;
    };
    let result = ItemResult::from_code(status);
    if result != ItemResult::Ok {
        session.archive_error.get_or_insert((kind, index, result));
    }
    OK
}
