#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if let Err(error) = anthem_mod_loader::ui::run() {
        if matches!(
            std::env::args().nth(1).as_deref(),
            Some("--validate-plugin" | "--inspect-plugin")
        ) {
            eprintln!("{error:#}");
        } else {
            report_error(&format!("{error:#}"));
        }
        std::process::exit(1);
    }
}

#[cfg(all(windows, not(debug_assertions)))]
fn report_error(message: &str) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};

    let message: Vec<u16> = std::ffi::OsStr::new(message)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let title: Vec<u16> = std::ffi::OsStr::new(anthem_mod_loader::APP_NAME)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            MB_ICONERROR | MB_OK,
        );
    }
}

#[cfg(not(all(windows, not(debug_assertions))))]
fn report_error(message: &str) {
    eprintln!("{message}");
}
