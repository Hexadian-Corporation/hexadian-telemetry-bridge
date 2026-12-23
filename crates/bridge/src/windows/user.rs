use std::{io, ptr, sync::LazyLock};

use windows_sys::Win32::{
    Foundation::{HANDLE, LocalFree},
    Security::{
        Authorization::ConvertSidToStringSidW, GetTokenInformation, PSID, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    },
    System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    },
};

use super::Handle;

static ME: LazyLock<Option<String>> = LazyLock::new(|| {
    // SAFETY: this pseudo handle needs no closing.
    sid_of_process(unsafe { GetCurrentProcess() }).ok()
});

/// The SID of the user of this process.
pub fn my_sid() -> io::Result<&'static str> {
    ME.as_deref()
        .ok_or_else(|| io::Error::other("Windows does not tell the user of this process"))
}

/// Whether the user of this process also runs that one. `false` if Windows does not say.
pub fn is_mine(process: u32) -> bool {
    // SAFETY: plain values; the result is checked.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process) };
    if handle.is_null() {
        return false;
    }
    let handle = Handle(handle);
    matches!((sid_of_process(handle.0), my_sid()), (Ok(theirs), Ok(mine)) if theirs == mine)
}

fn sid_of_process(process: HANDLE) -> io::Result<String> {
    let mut token = ptr::null_mut();
    // SAFETY: `token` is a valid place for the handle.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = Handle(token);
    // A TOKEN_USER and its SID take less than 100 bytes; `u64` gives the alignment.
    let mut buffer = [0_u64; 32];
    let mut size = 0;
    // SAFETY: the buffer is writable for the size given.
    let read = unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &raw mut size,
        )
    };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call wrote a TOKEN_USER at the start of the buffer, whose SID points inside it.
    unsafe { sid_text((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid) }
}

/// The text of a SID.
///
/// # Safety
///
/// `sid` must point to a valid SID.
pub unsafe fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = ptr::null_mut();
    // SAFETY: the caller gives a valid SID and `text` is a valid place for the pointer.
    if unsafe { ConvertSidToStringSidW(sid, &raw mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: Windows wrote a text ended in 0, which is freed once and not used afterwards.
    unsafe {
        let length = (0..).take_while(|&at| *text.add(at) != 0).count();
        let copy = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
        LocalFree(text.cast());
        Ok(copy)
    }
}
