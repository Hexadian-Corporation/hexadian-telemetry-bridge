use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, ptr};

use windows_sys::Win32::{
    System::Com::CoTaskMemFree,
    UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
};

/// The folder for data of this user on this computer. An installed package gets its own.
pub fn local_data() -> Option<PathBuf> {
    let mut text = ptr::null_mut();
    // SAFETY: `text` is a valid place for the pointer; Windows wrote a text ended in 0 if it
    // succeeded, and it is freed once in any case.
    unsafe {
        let result =
            SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, ptr::null_mut(), &raw mut text);
        let path = (result == 0).then(|| {
            let length = (0..).take_while(|&at| *text.add(at) != 0).count();
            OsString::from_wide(std::slice::from_raw_parts(text, length)).into()
        });
        CoTaskMemFree(text.cast_const().cast());
        path
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_folder_exists() {
        assert!(super::local_data().unwrap().is_dir());
    }
}
