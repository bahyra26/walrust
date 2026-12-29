//! What the C library keeps for us after we are done with it.

#[cfg(target_env = "gnu")]
unsafe extern "C" {
    fn malloc_trim(pad: usize) -> std::ffi::c_int;
}

/// Asks the heaps to return their unused memory to Linux, instead of keeping it for later.
pub fn give_back() {
    // SAFETY: it takes no pointers and may be called from any thread.
    #[cfg(target_env = "gnu")]
    unsafe {
        malloc_trim(0);
    }
}
