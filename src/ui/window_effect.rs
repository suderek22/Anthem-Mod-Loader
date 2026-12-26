use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Effect {
    None,
    Acrylic,
    FrutigerAero,
}

impl Effect {
    pub(super) fn for_theme(theme: &str) -> Self {
        match theme {
            "acrylic" => Self::Acrylic,
            "frutiger_aero" => Self::FrutigerAero,
            _ => Self::None,
        }
    }

    pub(super) fn theme(self) -> &'static str {
        match self {
            Self::None => "fh2mods",
            Self::Acrylic => "acrylic",
            Self::FrutigerAero => "frutiger_aero",
        }
    }
}

#[cfg(windows)]
pub(super) fn set_effect(frame: &eframe::Frame, effect: Effect) -> Result<()> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

    #[repr(C)]
    struct AccentPolicy {
        state: i32,
        flags: u32,
        color: u32,
        animation: u32,
    }

    #[repr(C)]
    struct CompositionAttribute {
        attribute: i32,
        data: *mut std::ffi::c_void,
        size: usize,
    }

    let handle = frame
        .window_handle()
        .context("Could not access the window")?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        anyhow::bail!("Acrylic requires a Windows window.");
    };
    let user32: Vec<u16> = "user32.dll".encode_utf16().chain(Some(0)).collect();
    let module = unsafe { GetModuleHandleW(user32.as_ptr()) };
    ensure!(
        !module.is_null(),
        "Could not access Windows composition APIs."
    );
    let function =
        unsafe { GetProcAddress(module, c"SetWindowCompositionAttribute".as_ptr().cast()) }
            .context("Windows does not support acrylic composition")?;
    let set_attribute: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut CompositionAttribute,
    ) -> i32 = unsafe { std::mem::transmute(function) };
    let enabled = effect != Effect::None;
    let mut policy = AccentPolicy {
        state: if enabled { 4 } else { 0 },
        flags: if enabled { 2 } else { 0 },
        color: match effect {
            Effect::None => 0,
            Effect::Acrylic => 0x60201d19,
            Effect::FrutigerAero => 0x60efcf92,
        },
        animation: 0,
    };
    let mut attribute = CompositionAttribute {
        attribute: 19,
        data: (&mut policy as *mut AccentPolicy).cast(),
        size: std::mem::size_of::<AccentPolicy>(),
    };
    let result = unsafe { set_attribute(handle.hwnd.get() as *mut _, &mut attribute) };
    ensure!(
        result != 0,
        "Windows could not {} acrylic: {}",
        if enabled { "enable" } else { "disable" },
        std::io::Error::last_os_error()
    );
    Ok(())
}

#[cfg(not(windows))]
pub(super) fn set_effect(_frame: &eframe::Frame, effect: Effect) -> Result<()> {
    ensure!(
        effect == Effect::None,
        "Window blur is supported only on Windows."
    );
    Ok(())
}
