use std::ptr;

use windows_sys::Win32::{
    Globalization::GetUserDefaultUILanguage,
    UI::{
        Shell::ShellExecuteW,
        WindowsAndMessaging::{
            IDYES, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_YESNO,
            MessageBoxW, SW_SHOWNORMAL,
        },
    },
};

use super::wide;
use crate::welcome;

/// Says what the program is and, if the player wants, opens the site in the browser.
pub fn show_welcome() {
    welcome(open_site);
}

/// Says that it could not start, and what to do.
pub fn show_failure(port_taken: bool) {
    show(
        welcome::failure(language(), port_taken),
        MB_OK | MB_ICONWARNING,
    );
}

fn welcome(open: impl FnOnce(&str)) {
    if show(welcome::text(language()), MB_YESNO | MB_ICONINFORMATION) == IDYES {
        open(welcome::SITE.as_str());
    }
}

fn language() -> u16 {
    // SAFETY: it takes nothing and only answers a number.
    unsafe { GetUserDefaultUILanguage() }
}

/// Waits for the answer: the number of the button.
fn show(text: &str, style: u32) -> i32 {
    let text = wide(text);
    let title = wide(welcome::TITLE);
    // SAFETY: both texts end in 0 and live until the call returns; a null window means no owner.
    unsafe {
        MessageBoxW(
            ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            style | MB_SETFOREGROUND,
        )
    }
}

fn open_site(site: &str) {
    let open = wide("open");
    let site = wide(site);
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

#[cfg(test)]
mod tests {
    use std::{sync::mpsc, thread, time::Duration};

    use windows_sys::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{FindWindowW, IDCANCEL, IDNO, PostMessageW, WM_COMMAND},
    };

    use super::*;

    fn window() -> HWND {
        let title = wide(welcome::TITLE);
        // SAFETY: the title ends in 0 and lives until the call returns; any class of window is good.
        unsafe { FindWindowW(ptr::null(), title.as_ptr()) }
    }

    /// Shows a window, checks that it waits, and presses one of its buttons.
    fn press(button: i32, show: impl FnOnce() + Send + 'static) {
        let shown = thread::spawn(show);
        for _ in 0..100 {
            if !window().is_null() {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        assert!(!window().is_null());
        assert!(!shown.is_finished());
        let button = usize::try_from(button).unwrap();
        // SAFETY: the message carries only the number of a button.
        unsafe { PostMessageW(window(), WM_COMMAND, button, 0) };
        shown.join().unwrap();
        assert!(window().is_null());
    }

    #[test]
    #[ignore = "opens a window"]
    fn it_opens_the_site_only_if_the_player_says_yes() {
        for (answer, opened) in [
            (IDNO, vec![]),
            (IDYES, vec!["https://hauling.hexadian.com"]),
        ] {
            let (tell, told) = mpsc::channel();
            press(answer, move || {
                welcome(|site| tell.send(site.to_owned()).unwrap());
            });
            assert_eq!(told.iter().collect::<Vec<_>>(), opened);
        }
    }

    #[test]
    #[ignore = "opens a window"]
    fn a_failure_waits_until_it_is_read() {
        // Windows gives this number to the only button of a window.
        press(IDCANCEL, || show_failure(true));
    }
}
