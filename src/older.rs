//! Lets the program for older versions of Windows start there. Windows 7 lacks what newer
//! ones brought for media, the camera and notifications. The linker is told to look those
//! functions up at the first call (see `build.rs`), and here they are replaced by ones that
//! only say "not implemented", as if a device was missing. Every caller expects that.
use std::ffi::{CStr, c_char, c_void};
use windows::Win32::Foundation::E_NOTIMPL;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;

type Function = *const c_void;

/// `DelayLoadInfo` of the C++ tools, `delayimp.h`.
#[repr(C)]
pub struct Wanted {
    size: u32,
    descriptor: Function,
    place: *mut Function,
    library: *const c_char,
    by_name: i32,
    name: *const c_char,
    module: *mut c_void,
    found: Function,
    error: u32,
}

const NO_LIBRARY: u32 = 3;
const NO_FUNCTION: u32 = 4;

// As many arguments as the real ones take: on 32 bits the callee clears them away.
extern "system" fn none_of_one(_: usize) -> i32 {
    E_NOTIMPL.0
}
extern "system" fn none_of_two(_: usize, _: usize) -> i32 {
    E_NOTIMPL.0
}
extern "system" fn none_of_three(_: usize, _: usize, _: usize) -> i32 {
    E_NOTIMPL.0
}

fn stand_in(name: &[u8]) -> Function {
    match name {
        b"CoIncrementMTAUsage" | b"CoTaskMemFree" => none_of_one as Function,
        b"CoCreateFreeThreadedMarshaler" | b"CreateDirect3D11SurfaceFromDXGISurface" => {
            none_of_two as Function
        }
        b"RoGetActivationFactory" | b"RoOriginateErrorW" => none_of_three as Function,
        // Anything else is a mistake of ours, and ends the program as usual.
        _ => std::ptr::null(),
    }
}

/// Called by the C++ tools when something is not there.
unsafe extern "system" fn missing(what: u32, wanted: *const Wanted) -> Function {
    // SAFETY: the caller passes a live description, whose name is a string if it says so.
    unsafe {
        match what {
            // Any library does: the functions are not in it, which leads to the next case.
            NO_LIBRARY => GetModuleHandleW(None).map_or(std::ptr::null(), |m| m.0.cast_const()),
            NO_FUNCTION if (*wanted).by_name != 0 => {
                stand_in(CStr::from_ptr((*wanted).name).to_bytes())
            }
            _ => std::ptr::null(),
        }
    }
}

type Hook = unsafe extern "system" fn(u32, *const Wanted) -> Function;

/// The C++ tools look for this name.
#[unsafe(export_name = "__pfnDliFailureHook2")]
pub static MISSING: Hook = missing;

/// To try out on a new Windows what an old one does not have.
#[cfg(feature = "pretend-old")]
#[unsafe(export_name = "__pfnDliNotifyHook2")]
pub static PRETENDED: Hook = pretend;

#[cfg(feature = "pretend-old")]
unsafe extern "system" fn pretend(what: u32, wanted: *const Wanted) -> Function {
    const BEFORE_FUNCTION: u32 = 2;
    match what {
        BEFORE_FUNCTION => unsafe { missing(NO_FUNCTION, wanted) },
        _ => std::ptr::null(),
    }
}
