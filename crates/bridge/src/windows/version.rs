use std::ptr;

use windows_sys::Win32::{
    Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    },
    System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    },
};

use super::{Handle, wide};

/// The file version of the executable of a process, such as `5.0.205.33738`.
pub fn of_process(process: u32) -> Option<String> {
    // SAFETY: plain values; the result is checked.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process) };
    if handle.is_null() {
        return None;
    }
    let handle = Handle(handle);
    let mut path = vec![0_u16; 32 * 1024];
    let mut length = path.len() as u32;
    // SAFETY: the buffer is writable for `length` characters.
    let read = unsafe {
        QueryFullProcessImageNameW(
            handle.0,
            PROCESS_NAME_WIN32,
            path.as_mut_ptr(),
            &raw mut length,
        )
    };
    if read == 0 {
        return None;
    }
    path.truncate(length as usize);
    path.push(0);
    of_file(&path)
}

/// `path` ends in 0.
fn of_file(path: &[u16]) -> Option<String> {
    // SAFETY: `path` is a text ended in 0.
    let size = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), ptr::null_mut()) };
    if size == 0 {
        return None;
    }
    let mut block = vec![0_u32; (size as usize).div_ceil(4)];
    let mut value = ptr::null_mut();
    let mut length = 0;
    // SAFETY: the block is writable for `size` bytes, and the query points `value` inside it.
    unsafe {
        if GetFileVersionInfoW(path.as_ptr(), 0, size, block.as_mut_ptr().cast()) == 0
            || VerQueryValueW(
                block.as_ptr().cast(),
                wide("\\").as_ptr(),
                &raw mut value,
                &raw mut length,
            ) == 0
        {
            return None;
        }
    }
    if value.is_null() || (length as usize) < size_of::<VS_FIXEDFILEINFO>() {
        return None;
    }
    // SAFETY: Windows says that a VS_FIXEDFILEINFO is there; it is copied without asking alignment.
    let info = unsafe { value.cast::<VS_FIXEDFILEINFO>().read_unaligned() };
    Some(text(info.dwFileVersionMS, info.dwFileVersionLS))
}

/// Four numbers, two in each half.
fn text(high: u32, low: u32) -> String {
    format!(
        "{}.{}.{}.{}",
        high >> 16,
        high & 0xffff,
        low >> 16,
        low & 0xffff
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_four_numbers_are_in_order() {
        assert_eq!(text(0x0005_0001, 0x00cd_83ca), "5.1.205.33738");
    }

    #[test]
    fn the_version_of_a_program_of_windows_is_read() {
        let system = std::env::var("SystemRoot").unwrap();
        let file = format!("{system}\\System32\\curl.exe");
        // Not a file with the version of Windows, which it hides from programs without a manifest.
        let expected = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command"])
            .arg(format!(
                "$v = (Get-Item '{file}').VersionInfo; \
                 '{{0}}.{{1}}.{{2}}.{{3}}' -f $v.FileMajorPart, $v.FileMinorPart, \
                 $v.FileBuildPart, $v.FilePrivatePart"
            ))
            .output()
            .unwrap();
        let expected = String::from_utf8(expected.stdout).unwrap();
        assert_eq!(of_file(&wide(&file)).as_deref(), Some(expected.trim()));
    }

    #[test]
    fn a_file_without_a_version_has_none() {
        assert_eq!(of_file(&wide("C:\\does-not-exist.exe")), None);
        // The program of the tests has no version resource.
        assert_eq!(of_process(std::process::id()), None);
    }
}
