//! Keeps the PC from going to sleep in the middle of a call.
use windows::Win32::System::Power::{
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};

/// `Some` while there is a call, and whether it has video: then the screen stays on, too.
/// Windows remembers this per thread, so it is always called from the one of the window.
pub fn during_call(video: Option<bool>) {
    let wanted = match video {
        Some(true) => ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED,
        Some(false) => ES_CONTINUOUS | ES_SYSTEM_REQUIRED,
        None => ES_CONTINUOUS,
    };
    // SAFETY: a plain call. Should it fail, the usual times apply.
    unsafe { SetThreadExecutionState(wanted) };
}
