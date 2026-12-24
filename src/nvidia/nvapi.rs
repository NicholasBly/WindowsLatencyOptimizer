//! Talks to `nvapi64.dll`, the library that comes with the NVIDIA driver.
//!
//! The library has one exported function that hands out the others by number. The numbers come from
//! NVIDIA's public headers. Where NVIDIA Profile Inspector uses a newer number for the same job,
//! that one is tried first, because newer drivers hide some settings from the old one.

use super::{Drs, Setting, Value};
use crate::sys::Res;
use std::ffi::c_void;
use std::mem::{size_of, transmute, zeroed};
use std::ptr::null_mut;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows_sys::w;

type Handle = *mut c_void;
type Status = i32;

const OK: Status = 0;
const END_ENUMERATION: Status = -7;
const SETTING_NOT_FOUND: Status = -160;

const TEXT: u32 = 3;
const NUMBER: u32 = 0;

/// NVDRS_SETTING_V1 from nvapi.h. Its two unions are the size of their largest member.
#[repr(C)]
struct Raw {
    version: u32,
    name: [u16; 2048],
    id: u32,
    kind: u32,
    location: u32,
    is_predefined: u32,
    predefined_valid: u32,
    predefined: [u8; 4100],
    current: [u8; 4100],
}

const RAW_VERSION: u32 = size_of::<Raw>() as u32 | (1 << 16);
const _: () = assert!(size_of::<Raw>() == 0x3020);

impl Raw {
    fn blank() -> Box<Raw> {
        // SAFETY: every field is a plain number, so all zeros is a valid value.
        let mut raw: Box<Raw> = Box::new(unsafe { zeroed() });
        raw.version = RAW_VERSION;
        raw
    }

    fn value(&self) -> Option<Value> {
        let b = &self.current;
        match self.kind {
            NUMBER => Some(Value::Number(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))),
            TEXT => {
                let units: Vec<u16> =
                    b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|u| *u != 0).collect();
                Some(Value::Text(String::from_utf16_lossy(&units)))
            }
            _ => None,
        }
    }

    fn setting(&self) -> Option<Setting> {
        let len = self.name.iter().position(|c| *c == 0).unwrap_or(self.name.len());
        // Location 0 is "set in this profile". Anything else is inherited from the driver.
        let changed = self.location == 0 && self.is_predefined == 0;
        Some(Setting { id: self.id, name: String::from_utf16_lossy(&self.name[..len]), value: self.value()?, changed })
    }
}

type Query = unsafe extern "C" fn(u32) -> *const c_void;
type NoArgs = unsafe extern "C" fn() -> Status;
type OneHandle = unsafe extern "C" fn(Handle) -> Status;
type HandleOut = unsafe extern "C" fn(*mut Handle) -> Status;
type HandleInOut = unsafe extern "C" fn(Handle, *mut Handle) -> Status;
// The newer versions of get and set take extra arguments that are always 0. The older ones ignore them.
type Get = unsafe extern "C" fn(Handle, Handle, u32, *mut Raw, *mut u32) -> Status;
type Set = unsafe extern "C" fn(Handle, Handle, *mut Raw, u32, u32) -> Status;
type ById = unsafe extern "C" fn(Handle, Handle, u32) -> Status;
type Enum = unsafe extern "C" fn(Handle, Handle, u32, *mut u32, *mut Raw) -> Status;
type Message = unsafe extern "C" fn(Status, *mut u8) -> Status;

pub struct Session {
    session: Handle,
    profile: Handle,
    message: Message,
    destroy: OneHandle,
    save: OneHandle,
    get: Get,
    set: Set,
    delete: ById,
    restore: ById,
    list: Enum,
}

fn query() -> Res<Query> {
    // SAFETY: the name is a constant and only System32 is searched, so a file dropped next to the
    // program can't be loaded by mistake.
    unsafe {
        let dll = LoadLibraryExW(w!("nvapi64.dll"), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if dll.is_null() {
            return Err("The NVIDIA driver isn't installed.".into());
        }
        GetProcAddress(dll, c"nvapi_QueryInterface".as_ptr().cast())
            .map(|f| transmute::<unsafe extern "system" fn() -> isize, Query>(f))
            .ok_or_else(|| "The NVIDIA driver didn't answer.".into())
    }
}

/// Finds a driver function by the first number that exists.
fn find<F: Copy>(query: Query, ids: &[u32]) -> Res<F> {
    const { assert!(size_of::<F>() == size_of::<*const c_void>()) };
    for id in ids {
        // SAFETY: the driver returns either null or the address of the function with that number.
        let address = unsafe { query(*id) };
        if !address.is_null() {
            // SAFETY: F is a function pointer of the matching type, checked to be pointer-sized.
            return Ok(unsafe { std::mem::transmute_copy(&address) });
        }
    }
    Err("This NVIDIA driver is missing a function the app needs. Try a newer driver.".into())
}

impl Session {
    pub fn open() -> Res<Session> {
        let q = query()?;
        let start: NoArgs = find(q, &[0x0150_E828])?;
        let message: Message = find(q, &[0x6C2D_048C])?;
        // SAFETY: called with no arguments, as documented.
        check(message, unsafe { start() })?;

        let create: HandleOut = find(q, &[0x0694_D52E])?;
        let load: OneHandle = find(q, &[0x375D_BD6B])?;
        let base: HandleInOut = find(q, &[0xDA84_66A0])?;
        let mut me = Session {
            session: null_mut(),
            profile: null_mut(),
            message,
            destroy: find(q, &[0xDAD9_CFF8])?,
            save: find(q, &[0xFCBC_7E14])?,
            get: find(q, &[0xEA99_498D, 0x73BF_8338])?,
            set: find(q, &[0x8A2C_F5F5, 0x577D_D202])?,
            delete: find(q, &[0xD20D_29DF, 0xE4A2_6362])?,
            restore: find(q, &[0x7DD5_B261, 0x53F0_381E])?,
            list: find(q, &[0xCFD6_983E, 0xAE30_39DA])?,
        };
        // SAFETY: the handles are written by the driver and only ever handed back to it.
        unsafe {
            check(message, create(&mut me.session))?;
            check(message, load(me.session))?;
            check(message, base(me.session, &mut me.profile))?;
        }
        Ok(me)
    }

    fn check(&self, status: Status) -> Res<()> {
        check(self.message, status)
    }
}

fn check(message: Message, status: Status) -> Res<()> {
    if status == OK {
        return Ok(());
    }
    let mut text = [0u8; 64];
    // SAFETY: the driver writes at most 64 bytes (NvAPI_ShortString).
    unsafe { message(status, text.as_mut_ptr()) };
    let len = text.iter().position(|b| *b == 0).unwrap_or(0);
    let text = String::from_utf8_lossy(&text[..len]);
    Err(format!("NVIDIA driver said {} ({status})", if text.is_empty() { "no" } else { &text }))
}

impl Drop for Session {
    fn drop(&mut self) {
        if !self.session.is_null() {
            // SAFETY: the session was created by the driver and isn't used again.
            unsafe { (self.destroy)(self.session) };
        }
    }
}

impl Drs for Session {
    fn get(&self, id: u32) -> Res<Option<Setting>> {
        let mut raw = Raw::blank();
        let mut extra = 0;
        // SAFETY: `raw` is the struct the driver expects, with its version filled in.
        let status = unsafe { (self.get)(self.session, self.profile, id, &mut *raw, &mut extra) };
        if status == SETTING_NOT_FOUND {
            return Ok(None);
        }
        self.check(status)?;
        Ok(raw.setting())
    }

    fn set(&mut self, id: u32, value: &Value) -> Res<()> {
        let mut raw = Raw::blank();
        raw.id = id;
        match value {
            Value::Number(n) => {
                raw.kind = NUMBER;
                raw.current[..4].copy_from_slice(&n.to_le_bytes());
            }
            Value::Text(t) => {
                raw.kind = TEXT;
                let bytes: Vec<u8> = t.encode_utf16().take(2047).flat_map(u16::to_le_bytes).collect();
                raw.current[..bytes.len()].copy_from_slice(&bytes);
            }
        }
        // SAFETY: same struct as above, and the driver copies what it needs.
        self.check(unsafe { (self.set)(self.session, self.profile, &mut *raw, 0, 0) })
    }

    fn reset(&mut self, id: u32) -> Res<()> {
        match self.get(id)? {
            Some(s) if s.changed => {}
            _ => return Ok(()),
        }
        // SAFETY: plain handles and a number.
        if unsafe { (self.restore)(self.session, self.profile, id) } == OK && !self.get(id)?.is_some_and(|s| s.changed)
        {
            return Ok(());
        }
        // The driver has no value of its own for this one, so removing it is the default.
        match unsafe { (self.delete)(self.session, self.profile, id) } {
            SETTING_NOT_FOUND => Ok(()),
            status => self.check(status),
        }
    }

    fn all(&self) -> Res<Vec<Setting>> {
        const BATCH: usize = 32;
        let mut out = Vec::new();
        loop {
            // SAFETY: all zeros is valid for a struct of plain numbers.
            let mut batch: Vec<Raw> = (0..BATCH).map(|_| unsafe { zeroed() }).collect();
            for raw in &mut batch {
                raw.version = RAW_VERSION;
            }
            let mut count = BATCH as u32;
            // SAFETY: the driver is told how many structs there's room for.
            let status =
                unsafe { (self.list)(self.session, self.profile, out.len() as u32, &mut count, batch.as_mut_ptr()) };
            if status == END_ENUMERATION || (status == OK && count == 0) {
                break;
            }
            self.check(status)?;
            let got = (count as usize).min(BATCH);
            out.extend(batch[..got].iter().map(Raw::setting));
            if got < BATCH {
                break;
            }
        }
        // Counted before dropping unusual kinds, because the driver numbers those too.
        Ok(out.into_iter().flatten().collect())
    }

    fn save(&mut self) -> Res<()> {
        // SAFETY: valid session handle.
        self.check(unsafe { (self.save)(self.session) })
    }
}
