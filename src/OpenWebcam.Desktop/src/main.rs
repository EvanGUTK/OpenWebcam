#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> eframe::Result<()> {
    let result = openwebcam::launch();
    if let Err(error) = &result {
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        use windows::core::{HSTRING, w};

        let detail = HSTRING::from(format!("OpenWebcam could not start.\n\n{error}"));
        unsafe { MessageBoxW(None, &detail, w!("OpenWebcam"), MB_OK | MB_ICONERROR) };
    }
    result
}
