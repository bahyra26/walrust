//! Starting Walrust again brings the running one to the front.
use std::io::Write;
use tokio::net::windows::named_pipe::ServerOptions;

/// Pipes are shared by everyone signed in to this PC, so the name includes the user.
fn pipe() -> String {
    let user = std::env::var("USERNAME").unwrap_or_default();
    let name = crate::media::safe_name(&user);
    // The tests leave a running Walrust alone.
    let test = if cfg!(test) { "-test" } else { "" };
    format!(r"\\.\pipe\Walrust-{name}{test}")
}

/// Returns whether Walrust was already running, and has been asked to show itself.
pub fn show_running() -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    // Whoever owns the pipe may learn who we are, but not act in our name.
    const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
    std::fs::OpenOptions::new()
        .write(true)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(pipe())
        .is_ok_and(|mut p| ours(&p) && p.write_all(b"show").is_ok())
}

/// Whether the other end of the pipe runs as this user. Someone else on the PC could have
/// taken the name first, and Walrust would then never start.
fn ours(pipe: &std::fs::File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;
    use windows::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    /// Room for a `TOKEN_USER` and the id it points to, aligned for both.
    fn user(process: HANDLE) -> Option<[u64; 32]> {
        let mut token = HANDLE::default();
        let mut found = [0u64; 32];
        let mut length = 0;
        // SAFETY: the buffer is as large as said, and the token is closed again.
        unsafe {
            OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
            let read = GetTokenInformation(
                token,
                TokenUser,
                Some(found.as_mut_ptr().cast()),
                size_of_val(&found) as u32,
                &mut length,
            );
            let _ = CloseHandle(token);
            read.ok()?;
        }
        Some(found)
    }

    let mut id = 0;
    // SAFETY: the pipe is open, and both handles are only used while they are.
    unsafe {
        if GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut id).is_err() {
            return false;
        }
        let Ok(server) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) else {
            return false;
        };
        let theirs = user(server);
        let _ = CloseHandle(server);
        let (Some(theirs), Some(own)) = (theirs, user(GetCurrentProcess())) else {
            return false;
        };
        let sid = |found: &[u64; 32]| (*found.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        EqualSid(sid(&theirs), sid(&own)).is_ok()
    }
}

/// Calls `show` whenever Walrust is started again.
pub fn listen(show: impl Fn() + Send + 'static) {
    let serve = async move {
        // Fails if another program took the name; starting twice then only shows an error.
        let mut first = true;
        while let Ok(server) = ServerOptions::new()
            .access_outbound(false)
            .first_pipe_instance(first)
            .create(pipe())
        {
            if server.connect().await.is_ok() {
                show();
            }
            drop(server);
            first = false;
        }
    };
    let _ = std::thread::Builder::new()
        .name("single".into())
        .stack_size(256 << 10)
        .spawn(move || {
            if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .build()
            {
                runtime.block_on(serve);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn a_second_start_reaches_the_first_every_time() {
        let (tx, rx) = mpsc::channel();
        listen(move || tx.send(()).unwrap());
        for _ in 0..3 {
            let reached = (0..100).any(|_| {
                std::thread::sleep(Duration::from_millis(20));
                show_running()
            });
            assert!(reached);
            rx.recv_timeout(Duration::from_secs(2)).unwrap();
        }
    }
}
