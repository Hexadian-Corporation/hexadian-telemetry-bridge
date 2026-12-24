use std::ptr;

use windows_sys::Win32::{
    Globalization::GetUserDefaultUILanguage,
    UI::{
        Shell::ShellExecuteW,
        WindowsAndMessaging::{
            IDYES, MB_ICONINFORMATION, MB_SETFOREGROUND, MB_YESNO, MessageBoxW, SW_SHOWNORMAL,
        },
    },
};

use super::wide;
use crate::welcome;

/// Says what the program is and, if the player wants, opens the site in the browser.
pub fn show_welcome() {
    // SAFETY: it takes nothing and only answers a number.
    let language = unsafe { GetUserDefaultUILanguage() };
    let text = wide(welcome::text(language));
    let title = wide(welcome::TITLE);
    let style = MB_YESNO | MB_ICONINFORMATION | MB_SETFOREGROUND;
    // SAFETY: both texts end in 0 and live until the call returns; a null window means no owner.
    let answer = unsafe { MessageBoxW(ptr::null_mut(), text.as_ptr(), title.as_ptr(), style) };
    if answer == IDYES {
        let open = wide("open");
        let site = wide(welcome::SITE.as_str());
        // SAFETY: the texts end in 0 and live until the call returns; the address is one of the program.
        unsafe {
            ShellExecuteW(
                ptr::null_mut(),
                open.as_ptr(),
                site.as_ptr(),
                ptr::null(),
                ptr::null(),
                SW_SHOWNORMAL,
            )
        };
    }
}

#[cfg(test)]
mod tests {
    use std::{thread, time::Duration};

    use windows_sys::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{FindWindowW, IDNO, PostMessageW, WM_COMMAND},
    };

    use super::*;

    fn window() -> HWND {
        let title = wide(welcome::TITLE);
        // SAFETY: the title ends in 0 and lives until the call returns; any class of window is good.
        unsafe { FindWindowW(ptr::null(), title.as_ptr()) }
    }

    #[test]
    #[ignore = "opens a window, and the site in the browser"]
    fn it_waits_for_an_answer() {
        for answer in [IDNO, IDYES] {
            let shown = thread::spawn(show_welcome);
            for _ in 0..100 {
                if !window().is_null() {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
            assert!(!window().is_null());
            assert!(!shown.is_finished());
            let button = usize::try_from(answer).unwrap();
            // SAFETY: the message carries only the number of a button.
            unsafe { PostMessageW(window(), WM_COMMAND, button, 0) };
            shown.join().unwrap();
            assert!(window().is_null());
        }
    }
}
