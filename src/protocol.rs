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
        scheme.set_value("", &"URL:Anthem Mod Manager")?;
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

#[cfg(windows)]
fn create_link_pipe(name: &[u16]) -> Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::Pipes::{
        CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };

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
        return Err(std::io::Error::last_os_error())
            .context("Could not create FH2Mods link receiver security descriptor");
    }
    let security = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let pipe = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            4096,
            4096,
            5000,
            &security,
        )
    };
    let error = std::io::Error::last_os_error();
    unsafe { LocalFree(descriptor) };
    ensure!(
        pipe != INVALID_HANDLE_VALUE,
        "Could not create FH2Mods link receiver: {error}"
    );
    Ok(unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(pipe) })
}

#[cfg(windows)]
fn open_link_pipe(name: &[u16]) -> Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, OPEN_EXISTING, SECURITY_IDENTIFICATION,
        SECURITY_SQOS_PRESENT,
    };
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            0x80000000 | 0x40000000,
            0,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error()).context("Could not contact the running app");
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

impl LinkReceiver {
    pub fn start() -> Result<Option<Self>> {
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            use std::sync::Arc;
            use std::sync::atomic::AtomicBool;
            use windows_sys::Win32::Foundation::{
                CloseHandle, ERROR_ALREADY_EXISTS, ERROR_PIPE_CONNECTED, GetLastError,
            };
            use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile};
            use windows_sys::Win32::System::Pipes::{ConnectNamedPipe, DisconnectNamedPipe};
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
            let pipe = match create_link_pipe(&wide_pipe) {
                Ok(pipe) => pipe,
                Err(error) => {
                    unsafe { CloseHandle(mutex) };
                    return Err(error);
                }
            };
            let running = Arc::new(AtomicBool::new(true));
            let (sender, receiver) = mpsc::channel();
            let thread_running = Arc::clone(&running);
            let thread = std::thread::Builder::new()
                .name("anthem-link-receiver".into())
                .spawn(move || {
                    let pipe_owner = pipe;
                    let pipe = pipe_owner.as_raw_handle();
                    while thread_running.load(std::sync::atomic::Ordering::Acquire) {
                        let connected = unsafe { ConnectNamedPipe(pipe, std::ptr::null_mut()) };
                        let connect_error = unsafe { GetLastError() };
                        if connected == 0 && connect_error != ERROR_PIPE_CONNECTED {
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
                        }
                    }
                });
            if let Err(error) = thread {
                unsafe { CloseHandle(mutex) };
                return Err(error).context("Could not start FH2Mods link receiver thread");
            }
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
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile};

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
            let handle = open_link_pipe(&wide_pipe)?;
            let raw = handle.as_raw_handle();
            let request = format!("{link}\n");
            let mut written = 0;
            let sent = unsafe {
                WriteFile(
                    raw,
                    request.as_ptr(),
                    request.len() as u32,
                    &mut written,
                    std::ptr::null_mut(),
                )
            };
            if sent == 0 || written as usize != request.len() {
                bail!("Could not send the FH2Mods link to the running app.");
            }
            let mut response = [0u8; 4];
            let mut read = 0;
            let received = unsafe {
                ReadFile(
                    raw,
                    response.as_mut_ptr(),
                    response.len() as u32,
                    &mut read,
                    std::ptr::null_mut(),
                )
            };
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
        use std::os::windows::io::AsRawHandle;
        use std::sync::atomic::Ordering;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::Storage::FileSystem::WriteFile;
        use windows_sys::Win32::System::Threading::ReleaseMutex;
        self.running.store(false, Ordering::Release);
        let pipe: Vec<u16> = self.pipe_name.encode_utf16().chain(Some(0)).collect();
        if let Ok(client) = open_link_pipe(&pipe) {
            let mut written = 0;
            unsafe {
                WriteFile(
                    client.as_raw_handle(),
                    b"\n".as_ptr(),
                    1,
                    &mut written,
                    std::ptr::null_mut(),
                );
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

    #[cfg(windows)]
    #[test]
    fn link_receiver_rejects_an_existing_pipe_instance() {
        let name: Vec<u16> = format!(r"\\.\pipe\AnthemModLoader-test-{}", std::process::id())
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let pipe = create_link_pipe(&name).unwrap();
        assert!(create_link_pipe(&name).is_err());
        drop(pipe);
        assert!(create_link_pipe(&name).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn link_client_limits_the_server_to_identification() {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::Foundation::{ERROR_PIPE_CONNECTED, GetLastError};
        use windows_sys::Win32::Security::{
            GetTokenInformation, RevertToSelf, SecurityIdentification, TOKEN_QUERY,
            TokenImpersonationLevel,
        };
        use windows_sys::Win32::Storage::FileSystem::{ReadFile, WriteFile};
        use windows_sys::Win32::System::Pipes::{ConnectNamedPipe, ImpersonateNamedPipeClient};
        use windows_sys::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};

        let name: Vec<u16> = format!(r"\\.\pipe\AnthemModLoader-sqos-{}", std::process::id())
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let server = create_link_pipe(&name).unwrap();
        let (done, wait) = mpsc::channel::<()>();
        let client = std::thread::spawn(move || {
            let handle = open_link_pipe(&name).unwrap();
            let mut written = 0;
            let sent = unsafe {
                WriteFile(
                    handle.as_raw_handle(),
                    b"x".as_ptr(),
                    1,
                    &mut written,
                    std::ptr::null_mut(),
                )
            };
            assert_ne!(sent, 0);
            wait.recv().unwrap();
        });
        let pipe = server.as_raw_handle();
        let connected = unsafe { ConnectNamedPipe(pipe, std::ptr::null_mut()) };
        assert!(connected != 0 || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED);
        let mut byte = 0u8;
        let mut read = 0;
        assert_ne!(
            unsafe { ReadFile(pipe, &mut byte, 1, &mut read, std::ptr::null_mut()) },
            0
        );
        assert_ne!(unsafe { ImpersonateNamedPipeClient(pipe) }, 0);
        let mut token = std::ptr::null_mut();
        let opened = unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token) };
        let mut level = -1i32;
        let mut length = 0;
        let queried = if opened != 0 {
            let token = unsafe { OwnedHandle::from_raw_handle(token) };
            unsafe {
                GetTokenInformation(
                    token.as_raw_handle(),
                    TokenImpersonationLevel,
                    (&mut level as *mut i32).cast(),
                    std::mem::size_of::<i32>() as u32,
                    &mut length,
                )
            }
        } else {
            0
        };
        let reverted = unsafe { RevertToSelf() };
        done.send(()).unwrap();
        client.join().unwrap();
        assert_ne!(reverted, 0);
        assert_ne!(queried, 0);
        assert_eq!(level, SecurityIdentification);
    }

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
