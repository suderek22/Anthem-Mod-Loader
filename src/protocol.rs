use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::sync::mpsc::{self, Receiver};

pub const MAX_LINK_BYTES: usize = 2048;

pub fn parse_mod_link(link: &str) -> Result<String> {
    ensure!(
        link.len() <= MAX_LINK_BYTES,
        "The FH2Mods link is too long."
    );
    ensure!(
        !link
            .chars()
            .any(|character| character.is_whitespace() || character.is_control()),
        "FH2Mods links cannot contain whitespace or control characters."
    );
    let prefix = "fh2mods://fh2mods.com/mods/";
    ensure!(
        link.get(..prefix.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix)),
        "Use a link like fh2mods://fh2mods.com/mods/tire-smoke-color."
    );
    let slug = &link[prefix.len()..];
    ensure!(
        !slug.is_empty()
            && slug.split('-').all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
            }),
        "Use a link like fh2mods://fh2mods.com/mods/tire-smoke-color."
    );
    Ok(slug.to_owned())
}

pub fn protocol_command() -> Result<String> {
    let executable =
        std::env::current_exe().context("Could not locate the application executable")?;
    Ok(format!("\"{}\" \"%1\"", executable.display()))
}

pub fn register_protocol() -> Result<()> {
    #[cfg(windows)]
    {
        use winreg::RegKey;
        use winreg::enums::HKEY_CURRENT_USER;
        let base = RegKey::predef(HKEY_CURRENT_USER);
        let (scheme, _) = base.create_subkey("Software\\Classes\\fh2mods")?;
        scheme.set_value("", &"URL:Anthem Mod Loader")?;
        scheme.set_value("URL Protocol", &"")?;
        let (command, _) =
            base.create_subkey("Software\\Classes\\fh2mods\\shell\\open\\command")?;
        command.set_value("", &protocol_command()?)?;
        return Ok(());
    }
    #[cfg(not(windows))]
    {
        bail!("FH2Mods link registration is supported only on Windows.")
    }
}

pub struct LinkReceiver {
    receiver: Receiver<String>,
    #[cfg(windows)]
    running: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(windows)]
    mutex: isize,
    #[cfg(windows)]
    pipe_name: String,
}

impl LinkReceiver {
    pub fn start() -> Result<Option<Self>> {
        #[cfg(windows)]
        {
            use std::sync::Arc;
            use std::sync::atomic::AtomicBool;
            use windows_sys::Win32::Foundation::LocalFree;
            use windows_sys::Win32::Foundation::{
                CloseHandle, ERROR_ALREADY_EXISTS, ERROR_PIPE_CONNECTED, GetLastError,
                INVALID_HANDLE_VALUE,
            };
            use windows_sys::Win32::Security::Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            };
            use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
            use windows_sys::Win32::Storage::FileSystem::{
                PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
            };
            use windows_sys::Win32::System::Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
                PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
            };
            use windows_sys::Win32::System::Threading::CreateMutexW;

            let identity = format!(
                "{}\\{}",
                std::env::var("USERDOMAIN").unwrap_or_default(),
                std::env::var("USERNAME").unwrap_or_default()
            );
            let hash = Sha256::digest(identity.to_lowercase().as_bytes());
            let suffix = hash[..12]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            let name = format!("AnthemModLoader-{suffix}");
            let mutex_name: Vec<u16> = format!("Local\\{name}")
                .encode_utf16()
                .chain(Some(0))
                .collect();
            let mutex = unsafe { CreateMutexW(std::ptr::null(), 1, mutex_name.as_ptr()) };
            ensure!(
                !mutex.is_null(),
                "Could not create the single-instance lock."
            );
            if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
                unsafe { CloseHandle(mutex) };
                return Ok(None);
            }

            let pipe_name = format!(r"\\.\pipe\{name}");
            let wide_pipe: Vec<u16> = pipe_name.encode_utf16().chain(Some(0)).collect();
            let running = Arc::new(AtomicBool::new(true));
            let (sender, receiver) = mpsc::channel();
            let thread_running = Arc::clone(&running);
            std::thread::Builder::new()
                .name("anthem-link-receiver".into())
                .spawn(move || {
                    while thread_running.load(std::sync::atomic::Ordering::Acquire) {
                        let descriptor_text: Vec<u16> = "D:P(A;;GA;;;SY)(A;;GA;;;OW)"
                            .encode_utf16()
                            .chain(Some(0))
                            .collect();
                        let mut descriptor = std::ptr::null_mut();
                        let converted = unsafe {
                            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                                descriptor_text.as_ptr(),
                                SDDL_REVISION_1,
                                &mut descriptor,
                                std::ptr::null_mut(),
                            )
                        };
                        if converted == 0 {
                            eprintln!(
                                "Could not create FH2Mods link receiver security descriptor."
                            );
                            break;
                        }
                        let mut security = SECURITY_ATTRIBUTES {
                            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                            lpSecurityDescriptor: descriptor,
                            bInheritHandle: 0,
                        };
                        let pipe = unsafe {
                            CreateNamedPipeW(
                                wide_pipe.as_ptr(),
                                PIPE_ACCESS_DUPLEX,
                                PIPE_TYPE_BYTE
                                    | PIPE_READMODE_BYTE
                                    | PIPE_WAIT
                                    | PIPE_REJECT_REMOTE_CLIENTS,
                                PIPE_UNLIMITED_INSTANCES,
                                4096,
                                4096,
                                5000,
                                &mut security,
                            )
                        };
                        unsafe { LocalFree(descriptor) };
                        if pipe == INVALID_HANDLE_VALUE {
                            eprintln!(
                                "Could not create FH2Mods link receiver: {}",
                                std::io::Error::last_os_error()
                            );
                            break;
                        }
                        let connected = unsafe { ConnectNamedPipe(pipe, std::ptr::null_mut()) };
                        let connect_error = unsafe { GetLastError() };
                        if connected == 0 && connect_error != ERROR_PIPE_CONNECTED {
                            unsafe { CloseHandle(pipe) };
                            continue;
                        }
                        let mut request = Vec::new();
                        let mut valid = true;
                        loop {
                            let mut buffer = [0u8; 256];
                            let mut read = 0u32;
                            let ok = unsafe {
                                ReadFile(
                                    pipe,
                                    buffer.as_mut_ptr(),
                                    buffer.len() as u32,
                                    &mut read,
                                    std::ptr::null_mut(),
                                )
                            };
                            if ok == 0 || read == 0 {
                                valid = false;
                                break;
                            }
                            request.extend_from_slice(&buffer[..read as usize]);
                            if request.len() > MAX_LINK_BYTES + 1 {
                                valid = false;
                                break;
                            }
                            if request.contains(&b'\n') {
                                break;
                            }
                        }
                        let link = if valid {
                            request
                                .strip_suffix(b"\n")
                                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                                .map(str::to_owned)
                        } else {
                            None
                        };
                        if let Some(link) = link.filter(|link| parse_mod_link(link).is_ok()) {
                            let mut written = 0;
                            unsafe {
                                WriteFile(
                                    pipe,
                                    b"OK\n".as_ptr(),
                                    3,
                                    &mut written,
                                    std::ptr::null_mut(),
                                );
                            }
                            let _ = sender.send(link);
                        } else {
                            let mut written = 0;
                            unsafe {
                                WriteFile(
                                    pipe,
                                    b"ERR\n".as_ptr(),
                                    4,
                                    &mut written,
                                    std::ptr::null_mut(),
                                );
                            }
                        }
                        unsafe {
                            DisconnectNamedPipe(pipe);
                            CloseHandle(pipe);
                        }
                    }
                })
                .context("Could not start FH2Mods link receiver thread")?;
            Ok(Some(Self {
                receiver,
                running,
                mutex: mutex as isize,
                pipe_name,
            }))
        }
        #[cfg(not(windows))]
        {
            let (_sender, receiver) = mpsc::channel();
            Ok(Some(Self { receiver }))
        }
    }

    pub fn take_pending(&self) -> Vec<String> {
        self.receiver.try_iter().collect()
    }

    pub fn forward(link: &str) -> Result<()> {
        parse_mod_link(link)?;
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
            use windows_sys::Win32::Storage::FileSystem::{
                CreateFileW, FILE_ATTRIBUTE_NORMAL, OPEN_EXISTING, ReadFile, WriteFile,
            };

            let identity = format!(
                "{}\\{}",
                std::env::var("USERDOMAIN").unwrap_or_default(),
                std::env::var("USERNAME").unwrap_or_default()
            );
            let hash = Sha256::digest(identity.to_lowercase().as_bytes());
            let suffix = hash[..12]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            let name = format!("AnthemModLoader-{suffix}");
            let pipe_name = format!(r"\\.\pipe\{name}");
            let wide_pipe: Vec<u16> = pipe_name.encode_utf16().chain(Some(0)).collect();
            let handle = unsafe {
                CreateFileW(
                    wide_pipe.as_ptr(),
                    0x80000000 | 0x40000000,
                    0,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    std::ptr::null_mut(),
                )
            };
            ensure!(
                handle != INVALID_HANDLE_VALUE,
                "Could not contact the running app: {}",
                std::io::Error::last_os_error()
            );
            let request = format!("{link}\n");
            let mut written = 0;
            let sent = unsafe {
                WriteFile(
                    handle,
                    request.as_ptr(),
                    request.len() as u32,
                    &mut written,
                    std::ptr::null_mut(),
                )
            };
            if sent == 0 || written as usize != request.len() {
                unsafe { CloseHandle(handle) };
                bail!("Could not send the FH2Mods link to the running app.");
            }
            let mut response = [0u8; 4];
            let mut read = 0;
            let received = unsafe {
                ReadFile(
                    handle,
                    response.as_mut_ptr(),
                    response.len() as u32,
                    &mut read,
                    std::ptr::null_mut(),
                )
            };
            unsafe { CloseHandle(handle) };
            ensure!(
                received != 0 && &response[..read as usize] == b"OK\n",
                "The running app rejected the FH2Mods link."
            );
            return Ok(());
        }
        #[cfg(not(windows))]
        {
            bail!("FH2Mods links can only be forwarded on Windows.")
        }
    }
}

#[cfg(windows)]
impl Drop for LinkReceiver {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, OPEN_EXISTING, WriteFile,
        };
        use windows_sys::Win32::System::Threading::ReleaseMutex;
        self.running.store(false, Ordering::Release);
        let pipe: Vec<u16> = self.pipe_name.encode_utf16().chain(Some(0)).collect();
        let client = unsafe {
            CreateFileW(
                pipe.as_ptr(),
                0x80000000 | 0x40000000,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        if !client.is_null() {
            let mut written = 0;
            unsafe {
                WriteFile(
                    client,
                    b"\n".as_ptr(),
                    1,
                    &mut written,
                    std::ptr::null_mut(),
                );
                CloseHandle(client);
            }
        }
        unsafe {
            ReleaseMutex(self.mutex as *mut _);
            CloseHandle(self.mutex as *mut _);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_accept_only_official_catalog_slugs() {
        assert_eq!(
            parse_mod_link("FH2MODS://fh2mods.com/mods/tire-smoke-color").unwrap(),
            "tire-smoke-color"
        );
        for invalid in [
            "fh2mods://evil.com/mods/example",
            "fh2mods://fh2mods.com/mods/../evil",
            "fh2mods://fh2mods.com/mods/with%20space",
            "fh2mods://fh2mods.com/mods/a?command=run",
            "fh2mods://fh2mods.com/mods/a\n",
        ] {
            assert!(parse_mod_link(invalid).is_err(), "{invalid}");
        }
    }
}
