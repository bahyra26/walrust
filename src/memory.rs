//! What Windows keeps for us after we are done with it.
use windows::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};

/// `HEAP_OPTIMIZE_RESOURCES_INFORMATION`, which the windows crate does not have.
#[repr(C)]
struct Request {
    version: u32,
    flags: u32,
}

/// Asks the heaps to return their unused memory to Windows, instead of keeping it for later.
pub fn give_back() {
    let how = Request {
        version: 1,
        flags: 0,
    };
    // SAFETY: `how` is what this kind of request takes, with its size, and outlives the call.
    // Without a heap it is about all heaps of this process.
    let asked = unsafe {
        HeapSetInformation(
            None,
            HeapOptimizeResources,
            Some(std::ptr::from_ref(&how).cast()),
            size_of_val(&how),
        )
    };
    // Windows older than 8.1 does not know it, and then nothing changes.
    let _ = asked;
}
