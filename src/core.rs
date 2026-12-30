use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use zip::ZipArchive;

pub(crate) const PACKAGE_DOWNLOAD_LIMIT: u64 = 512 * 1024 * 1024;
const ARCHIVE_LIMIT: u64 = 1024 * 1024 * 1024;
const DLL_LIMIT: u64 = 200 * 1024 * 1024;
const ARCHIVE_ENTRY_LIMIT: usize = 4096;
const PLATFORM_FILES: &[&str] = &[
    "platform-disabled.txt",
    "platform-online.txt",
    "platform-mods.txt",
    "platform-seen.txt",
    "platform-session.json",
    "platform.log",
    "platform-tables.txt",
    "platform-db.txt",
    "platform-files.txt",
    "platform-language.ini",
];
const PROXY_DLLS: &[&str] = &[
    "dwrite.dll",
    "d3dcompiler_47.dll",
    "winmm.dll",
    "dinput8.dll",
];
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum Game {
    #[default]
    #[serde(rename = "Forza Horizon 2")]
    Fh2,
    #[serde(rename = "Forza Horizon 2 F&F")]
    Fh2FastFurious,
    #[serde(rename = "Forza Horizon 3")]
    Fh3,
    #[serde(rename = "plugin")]
    Plugin(std::sync::Arc<PluginGame>),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PluginGame {
    pub plugin_id: String,
    pub id: String,
    pub name: String,
    pub mods_folder: String,
    pub title_id: String,
    pub command_id: Option<String>,
}

impl PartialEq for PluginGame {
    fn eq(&self, other: &Self) -> bool {
        self.plugin_id == other.plugin_id && self.id == other.id
    }
}

impl Eq for PluginGame {}

impl Game {
    pub const ALL: [Self; 3] = [Self::Fh2, Self::Fh2FastFurious, Self::Fh3];

    pub fn name(&self) -> &str {
        match self {
            Self::Fh2 => "Forza Horizon 2",
            Self::Fh2FastFurious => "Forza Horizon 2 F&F",
            Self::Fh3 => "Forza Horizon 3",
            Self::Plugin(game) => &game.name,
        }
    }

    pub fn mods_folder(&self) -> &str {
        match self {
            Self::Fh2 => "fh2-mods",
            Self::Fh2FastFurious => "fh2ff-mods",
            Self::Fh3 => "fh3-mods",
            Self::Plugin(game) => &game.mods_folder,
        }
    }

    pub fn repository(&self) -> &'static str {
        if *self == Self::Fh3 {
            "Levilente/FH3_ModPlatform"
        } else if matches!(self, Self::Plugin(_)) {
            ""
        } else {
            "Trinculo54/fh2-mod-platform"
        }
    }

    pub fn title_id(&self) -> &str {
        match self {
            Self::Fh2 => "1A96545B",
            Self::Fh2FastFurious => "5A9771A4",
            Self::Fh3 => "4CE1DFAB",
            Self::Plugin(game) => &game.title_id,
        }
    }

    pub fn command_id(&self) -> Option<&str> {
        match self {
            Self::Fh2 => Some("fh2"),
            Self::Fh3 => Some("fh3"),
            Self::Fh2FastFurious => Some("fh2-ff"),
            Self::Plugin(game) => game.command_id.as_deref(),
        }
    }

    pub fn storage_key(&self) -> String {
        match self {
            Self::Plugin(game) => format!("plugin:{}:{}", game.plugin_id, game.id),
            _ => self.name().to_owned(),
        }
    }

    pub fn supports_shop(&self) -> bool {
        matches!(self, Self::Fh2 | Self::Fh2FastFurious | Self::Fh3)
    }
}

impl std::fmt::Display for Game {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.name())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct InstalledMod {
    pub dll_name: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub repository: String,
    pub enabled: bool,
    pub ini_path: Option<PathBuf>,
    pub offline_only: bool,
    pub root_loader: bool,
    pub author: String,
}

#[derive(Clone, Debug, Default)]
pub struct GameInfo {
    pub version: String,
    pub azimuth_version: String,
    pub cover_path: Option<PathBuf>,
    pub splash_path: Option<PathBuf>,
    pub title_id: String,
}

#[derive(Clone, Debug, Default)]
pub struct InstallResult {
    pub installed: Vec<String>,
    pub preserved_ini: Vec<String>,
    pub files: Vec<String>,
    pub removed_files: Vec<String>,
}

#[derive(Deserialize, Serialize)]
struct AssetManifest {
    dll: String,
    files: Vec<String>,
}

pub fn validate_azimuth(path: impl AsRef<Path>) -> Result<PathBuf> {
    let root = path
        .as_ref()
        .canonicalize()
        .with_context(|| format!("Azimuth folder does not exist: {}", path.as_ref().display()))?;
    ensure!(root.is_dir(), "Select a folder containing azimuth.exe.");
    ensure!(
        root.join("azimuth.exe").is_file(),
        "Select the folder containing azimuth.exe."
    );
    Ok(root)
}

pub fn validate_installation_directory(installation_root: &Path, target: &Path) -> Result<()> {
    let root = installation_root
        .canonicalize()
        .with_context(|| format!("Could not resolve {}", installation_root.display()))?;
    if target == installation_root {
        return Ok(());
    }
    let parent = target
        .parent()
        .context("Installation folder has no parent")?;
    ensure!(
        parent.canonicalize()? == root,
        "The mod folder must be directly inside the selected Azimuth installation."
    );
    match fs::symlink_metadata(target) {
        Ok(_) => ensure!(
            target.canonicalize()?.starts_with(&root),
            "The mod folder resolves outside the selected Azimuth installation."
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("Could not inspect the mod folder"),
    }
    Ok(())
}

#[cfg(windows)]
fn lock_directory(path: &Path) -> Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY,
        FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle,
        OPEN_EXISTING,
    };

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error())
            .with_context(|| format!("Could not lock installation folder {}", path.display()));
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error())
            .with_context(|| format!("Could not inspect installation folder {}", path.display()));
    }
    ensure!(
        info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "Installation folders cannot be junctions or symbolic links: {}",
        path.display()
    );
    Ok(handle)
}

#[cfg(windows)]
pub(crate) fn lock_installation_directory(
    installation_root: &Path,
    target: &Path,
    create: bool,
) -> Result<Vec<std::os::windows::io::OwnedHandle>> {
    let root = installation_root.canonicalize()?;
    let mut handles = vec![lock_directory(&root)?];
    validate_installation_directory(installation_root, target)?;
    if target != installation_root {
        if create {
            match fs::create_dir(target) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("Could not create {}", target.display()));
                }
            }
        }
        handles.push(lock_directory(target)?);
        validate_installation_directory(installation_root, target)?;
    }
    Ok(handles)
}

#[cfg(windows)]
type PackageLocks = BTreeMap<PathBuf, std::os::windows::io::OwnedHandle>;

#[cfg(not(windows))]
type PackageLocks = ();

#[cfg(windows)]
fn lock_package_parent(
    root: &Path,
    relative: &str,
    create: bool,
    handles: &mut PackageLocks,
) -> Result<()> {
    let parts = archive_parts(relative)?;
    ensure!(!parts.is_empty(), "An empty package path is not valid.");
    let mut current = root.to_path_buf();
    for part in &parts[..parts.len() - 1] {
        current.push(part);
        if handles.contains_key(&current) {
            continue;
        }
        if create {
            match fs::create_dir(&current) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("Could not create {}", current.display()));
                }
            }
        } else if !current.exists() {
            break;
        }
        handles.insert(current.clone(), lock_directory(&current)?);
    }
    Ok(())
}

#[cfg(not(windows))]
fn lock_package_parent(
    root: &Path,
    relative: &str,
    create: bool,
    _: &mut PackageLocks,
) -> Result<()> {
    let target = safe_target(root, relative)?;
    if create {
        fs::create_dir_all(target.parent().context("Package target has no parent")?)?;
    }
    safe_target(root, relative)?;
    Ok(())
}

#[cfg(not(windows))]
pub(crate) fn lock_installation_directory(
    installation_root: &Path,
    target: &Path,
    create: bool,
) -> Result<()> {
    validate_installation_directory(installation_root, target)?;
    if create {
        fs::create_dir_all(target)?;
    }
    validate_installation_directory(installation_root, target)
}

fn read_lines(path: &Path) -> Result<Vec<String>> {
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let data = fs::read(path).with_context(|| format!("Could not read {}", path.display()))?;
    let text = String::from_utf8_lossy(&data);
    Ok(text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::to_owned)
        .collect())
}

fn file_key(path: &str) -> String {
    path.to_lowercase()
}

fn mod_metadata(
    mods_dir: &Path,
) -> Result<HashMap<String, (String, String, String, String, bool)>> {
    let mut metadata = HashMap::new();
    for line in read_lines(&mods_dir.join("platform-mods.txt"))? {
        if line.is_empty() || line.starts_with('#') || line.starts_with('|') {
            continue;
        }
        let mut fields: Vec<_> = line.splitn(6, '\t').collect();
        if fields.len() < 2 || !fields[0].to_lowercase().ends_with(".dll") {
            continue;
        }
        fields.resize(6, "");
        let dll = fields[0].to_string();
        let name = if fields[1].is_empty() {
            Path::new(fields[0])
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(fields[0])
                .to_owned()
        } else {
            fields[1].to_owned()
        };
        metadata.insert(
            file_key(&dll),
            (
                name,
                fields[2].to_owned(),
                fields[3].to_owned(),
                fields[4].to_owned(),
                fields[5].trim() == "1",
            ),
        );
    }
    Ok(metadata)
}

fn disabled_mods(mods_dir: &Path) -> Result<HashSet<String>> {
    Ok(read_lines(&mods_dir.join("platform-disabled.txt"))?
        .into_iter()
        .map(|line| line.trim().to_lowercase())
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect())
}

pub fn list_installed_mods(root: &Path, game: Game) -> Result<Vec<InstalledMod>> {
    let root = root
        .canonicalize()
        .context("Could not resolve Azimuth folder")?;
    let mods_dir = root.join(game.mods_folder());
    let _guard = match fs::symlink_metadata(&mods_dir) {
        Ok(_) => Some(lock_installation_directory(&root, &mods_dir, false)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).context("Could not inspect the mod folder"),
    };
    let metadata = mod_metadata(&mods_dir)?;
    let disabled = disabled_mods(&mods_dir)?;
    let mut files = Vec::new();
    if mods_dir.is_dir() {
        for entry in fs::read_dir(&mods_dir).context("Could not read the mod folder")? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file() {
                files.push(path);
            }
        }
    }
    let mut dlls = files
        .iter()
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
        })
        .cloned()
        .collect::<Vec<_>>();
    dlls.sort_by_key(|path| {
        path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase()
    });

    let mut result = Vec::new();
    for dll in dlls {
        let file_name = dll
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_owned();
        let stem = dll
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let (name, mut version, description, repository, offline_only) = metadata
            .get(&file_key(&file_name))
            .cloned()
            .unwrap_or_else(|| {
                (
                    stem.to_owned(),
                    String::new(),
                    String::new(),
                    String::new(),
                    false,
                )
            });
        if version.is_empty() {
            version = file_version(&dll)?;
            if version.ends_with(".0") && version.matches('.').count() == 3 {
                version.truncate(version.len() - 2);
            }
        }
        let ini_path = files
            .iter()
            .find(|path| {
                path.is_file()
                    && path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("ini"))
                    && path
                        .file_stem()
                        .is_some_and(|item| item.eq_ignore_ascii_case(stem))
            })
            .cloned();
        result.push(InstalledMod {
            dll_name: file_name.clone(),
            name,
            version,
            description,
            author: repository.split('/').next().unwrap_or_default().to_owned(),
            repository,
            enabled: !disabled.contains(&file_key(&file_name)),
            ini_path,
            offline_only,
            root_loader: false,
        });
    }

    let platform_dll = if game == Game::Fh3 {
        "DINPUT8.dll"
    } else {
        "DWrite.dll"
    };
    let platform_name = if game == Game::Fh3 {
        "FH3 Mod Platform"
    } else {
        "FH2 Mod Platform"
    };
    for (dll_name, name, repository) in [
        (platform_dll, platform_name, game.repository()),
        (
            "winmm.dll",
            "Extra Options",
            crate::github::EXTRA_OPTIONS_REPOSITORY,
        ),
    ] {
        if matches!(game, Game::Plugin(_)) {
            break;
        }
        let mut dll = root.join(dll_name);
        if !dll.is_file() && game == Game::Fh3 && dll_name == "DINPUT8.dll" {
            let legacy = root.join("DWrite.dll");
            let log = mods_dir.join("platform.log");
            let log_mentions_legacy = if log.is_file() {
                crate::logs::read_log_head(&log)
                    .with_context(|| format!("Could not read FH3 platform log {}", log.display()))?
                    .to_lowercase()
                    .contains("loaded as dwrite.dll")
            } else {
                false
            };
            if legacy.is_file() && log_mentions_legacy {
                dll = legacy;
            }
        }
        if dll.is_file() {
            let actual_name = dll.file_name().unwrap().to_string_lossy().into_owned();
            let mut version = String::new();
            if dll_name != "winmm.dll" {
                if let Ok(log) = crate::logs::read_log_head(&mods_dir.join("platform.log"))
                    && let Some(capture) = regex::Regex::new(r"FH[23] Mod Platform ([0-9.]+)")
                        .unwrap()
                        .captures(&log)
                {
                    version = capture[1].to_owned();
                }
            }
            if version.is_empty() {
                version = file_version(&dll)?;
                if version.ends_with(".0") && version.matches('.').count() == 3 {
                    version.truncate(version.len() - 2);
                }
            }
            let ini_name = if dll_name == "winmm.dll" {
                if game == Game::Fh3 {
                    "FH3_ExtraOptions.ini".to_owned()
                } else {
                    "FH2_ExtraOptions.ini".to_owned()
                }
            } else {
                format!("{}.ini", dll.file_stem().unwrap().to_string_lossy())
            };
            let ini = root.join(ini_name);
            result.push(InstalledMod {
                dll_name: actual_name,
                name: name.to_owned(),
                version,
                description: "Azimuth root loader".to_owned(),
                repository: repository.to_owned(),
                enabled: true,
                ini_path: ini.is_file().then_some(ini),
                offline_only: false,
                root_loader: true,
                author: repository.split('/').next().unwrap_or_default().to_owned(),
            });
        }
    }
    Ok(result)
}

pub fn set_mod_enabled(
    installation_root: &Path,
    mods_dir: &Path,
    dll_name: &str,
    enabled: bool,
) -> Result<()> {
    let _guard = lock_installation_directory(installation_root, mods_dir, false)?;
    set_mod_enabled_locked(mods_dir, dll_name, enabled)
}

fn set_mod_enabled_locked(mods_dir: &Path, dll_name: &str, enabled: bool) -> Result<()> {
    set_mod_states_locked(mods_dir, &[(dll_name.to_owned(), enabled)])
}

pub fn set_mod_states(
    installation_root: &Path,
    mods_dir: &Path,
    states: &[(String, bool)],
) -> Result<()> {
    let _guard = lock_installation_directory(installation_root, mods_dir, false)?;
    set_mod_states_locked(mods_dir, states)
}

fn set_mod_states_locked(mods_dir: &Path, states: &[(String, bool)]) -> Result<()> {
    let path = mods_dir.join("platform-disabled.txt");
    let lines = read_lines(&path)?;
    let comments: Vec<_> = lines
        .iter()
        .filter(|line| !line.trim().is_empty() && line.trim_start().starts_with('#'))
        .cloned()
        .collect();
    let mut entries = BTreeMap::<String, String>::new();
    for line in &lines {
        let item = line.trim();
        if !item.is_empty() && !item.starts_with('#') {
            entries
                .entry(file_key(item))
                .or_insert_with(|| item.to_owned());
        }
    }
    for (dll, enabled) in states {
        validate_local_dll_name(dll)?;
        ensure!(
            mods_dir.join(dll).is_file(),
            "The mod DLL no longer exists: {dll}"
        );
        if *enabled {
            entries.remove(&file_key(dll));
        } else {
            entries.insert(file_key(dll), dll.to_lowercase());
        }
    }
    let mut updated = comments;
    updated.extend(entries.into_values());
    if !path.exists() && updated.is_empty() {
        updated.push("# DLLs turned off on the MODS tab; the platform doesn't load them.".into());
    }
    atomic_write(&path, format!("{}\n", updated.join("\n")).as_bytes())
}

pub fn save_ini(path: &Path, text: &str) -> Result<()> {
    ensure!(
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ini"))
            && path.is_file(),
        "Only an existing mod INI file can be edited."
    );
    atomic_write(path, text.as_bytes())
}

pub fn uninstall_mod(
    installation_root: &Path,
    mods_dir: &Path,
    dll_name: &str,
    manifest_dir: Option<&Path>,
    ini_path: Option<&Path>,
) -> Result<Vec<PathBuf>> {
    let _guard = lock_installation_directory(installation_root, mods_dir, false)?;
    ensure!(
        Path::new(dll_name)
            .file_name()
            .is_some_and(|name| name == dll_name)
            && dll_name.to_lowercase().ends_with(".dll"),
        "A mod uninstall must use a DLL filename."
    );
    let dll = mods_dir.join(dll_name);
    ensure!(dll.is_file(), "The selected mod DLL no longer exists.");
    let disabled_path = mods_dir.join("platform-disabled.txt");
    if disabled_path.exists() {
        set_mod_enabled_locked(mods_dir, dll_name, true)?;
    }

    let mut candidates = BTreeSet::new();
    candidates.insert(dll_name.to_owned());
    let stem = Path::new(dll_name).file_stem().unwrap().to_string_lossy();
    if let Some(ini) = fs::read_dir(mods_dir)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("ini"))
                && path
                    .file_stem()
                    .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(&stem))
        })
    {
        candidates.insert(ini.file_name().unwrap().to_string_lossy().into_owned());
    }
    if let Some(ini) = ini_path {
        ensure!(
            ini.parent().is_some_and(|parent| parent == mods_dir)
                && ini
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("ini")),
            "The selected INI must be adjacent to the mod DLL."
        );
        candidates.insert(ini.file_name().unwrap().to_string_lossy().into_owned());
    }
    if let Some(manifest_dir) = manifest_dir {
        candidates.extend(read_manifest(manifest_dir, dll_name)?);
    }

    let mut removed = Vec::new();
    for relative in candidates {
        let mut parent_guard = PackageLocks::default();
        lock_package_parent(mods_dir, &relative, false, &mut parent_guard)?;
        let target = safe_target(mods_dir, &relative)?;
        if target.is_file() {
            fs::remove_file(&target)
                .with_context(|| format!("Could not remove {}", target.display()))?;
            removed.push(target.clone());
        }
        drop(parent_guard);
        remove_empty_parents(target.parent(), &mods_dir.canonicalize()?);
    }
    if let Some(manifest_dir) = manifest_dir {
        let manifest = manifest_path(manifest_dir, dll_name);
        if manifest.exists() {
            fs::remove_file(manifest)?;
        }
    }
    Ok(removed)
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("Target path has no parent folder")?;
    fs::create_dir_all(parent)?;
    let temp = parent.join(format!(
        ".{}.{}.{}.tmp",
        path.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id(),
        TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| -> Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        replace_file(&temp, path)
            .with_context(|| format!("Could not replace {}", path.display()))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(windows)]
fn replace_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, replacement: *const u16, flags: u32) -> i32;
    }
    let source: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let succeeded = unsafe { MoveFileExW(source.as_ptr(), destination.as_ptr(), 0x1 | 0x8) };
    if succeeded == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn replace_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    fs::rename(source, destination)
}

fn archive_parts(name: &str) -> Result<Vec<String>> {
    let normalized = name.replace('\\', "/");
    ensure!(
        !normalized.starts_with('/') && !normalized.starts_with("//"),
        "Unsafe absolute path in archive: {name}"
    );
    ensure!(
        !normalized
            .as_bytes()
            .get(1)
            .is_some_and(|byte| *byte == b':'),
        "Unsafe absolute path in archive: {name}"
    );
    let mut result = Vec::new();
    for part in normalized.split('/') {
        if part.is_empty() {
            continue;
        }
        ensure!(
            part != "."
                && part != ".."
                && !part.contains(':')
                && !part.ends_with(' ')
                && !part.ends_with('.')
                && !part.chars().any(char::is_control),
            "Unsafe relative path in archive: {name}"
        );
        result.push(part.to_owned());
    }
    Ok(result)
}

#[derive(Clone)]
struct PackageEntry {
    index: usize,
    relative: String,
    primary: bool,
}

pub(crate) fn archive_source_folder(
    file: &mut File,
    game: Game,
    allow_fh2_fallback: bool,
) -> Result<String> {
    let target = game.mods_folder().to_owned();
    if game != Game::Fh2FastFurious || !allow_fh2_fallback {
        return Ok(target);
    }
    file.seek(SeekFrom::Start(0))?;
    let mut archive = ZipArchive::new(file)?;
    ensure!(
        archive.len() <= ARCHIVE_ENTRY_LIMIT,
        "Archive contains more than {ARCHIVE_ENTRY_LIMIT} entries."
    );
    let mut has_fh2 = false;
    for index in 0..archive.len() {
        let entry = archive.by_index(index)?;
        let parts = archive_parts(entry.name())?;
        let folders = if entry.is_dir() {
            parts.as_slice()
        } else {
            &parts[..parts.len().saturating_sub(1)]
        };
        if folders
            .iter()
            .any(|part| part.eq_ignore_ascii_case(&target))
        {
            return Ok(target);
        }
        has_fh2 |= folders
            .iter()
            .any(|part| part.eq_ignore_ascii_case("fh2-mods"));
    }
    Ok(if has_fh2 { "fh2-mods".into() } else { target })
}

fn package_payload(
    archive: &mut ZipArchive<impl Read + Seek>,
    required_dll: Option<&str>,
    root_loader: bool,
    mod_folder: &str,
) -> Result<(Vec<PackageEntry>, String)> {
    ensure!(
        archive.len() <= ARCHIVE_ENTRY_LIMIT,
        "Archive contains more than {ARCHIVE_ENTRY_LIMIT} entries."
    );
    let mut files = BTreeMap::<String, PackageEntry>::new();
    let mut root_dlls = BTreeMap::<String, PackageEntry>::new();
    let mut expanded_size = 0u64;
    for index in 0..archive.len() {
        let entry = archive.by_index(index)?;
        if entry.is_dir() {
            continue;
        }
        ensure!(
            !entry
                .unix_mode()
                .is_some_and(|mode| mode & 0o170000 == 0o120000),
            "Symbolic links are not allowed in mod archives: {}",
            entry.name()
        );
        expanded_size = expanded_size.saturating_add(entry.size());
        ensure!(
            entry.size() <= ARCHIVE_LIMIT && expanded_size <= ARCHIVE_LIMIT,
            "Archive expands beyond the 1 GiB per-package safety limit."
        );
        let original = entry.name().to_owned();
        let parts = archive_parts(&original)?;
        if parts.is_empty() {
            continue;
        }
        let folded: Vec<_> = parts.iter().map(|part| part.to_lowercase()).collect();
        let tail = parts.last().unwrap().to_lowercase();
        let required = required_dll.unwrap_or_default().to_lowercase();
        let companion = root_loader && tail == "d3dcompiler_47.dll";
        if PROXY_DLLS.contains(&tail.as_str()) && !(root_loader && tail == required) && !companion {
            continue;
        }

        let relative = if root_loader {
            if required == "winmm.dll"
                && let Some(position) = folded.iter().position(|part| part == "mods")
            {
                parts[position..].join("/")
            } else if let Some(position) = folded.iter().position(|part| part == mod_folder) {
                if PLATFORM_FILES.contains(&tail.as_str()) && !tail.ends_with(".ini") {
                    continue;
                }
                parts[position..].join("/")
            } else if tail == required || companion || (parts.len() <= 2 && tail.ends_with(".ini"))
            {
                parts.last().unwrap().clone()
            } else {
                continue;
            }
        } else if let Some(position) = folded.iter().position(|part| part == mod_folder) {
            let relative_parts = &parts[position + 1..];
            if relative_parts.is_empty()
                || (relative_parts.len() == 1 && PLATFORM_FILES.contains(&tail.as_str()))
            {
                continue;
            }
            relative_parts.join("/")
        } else if folded.iter().any(|part| {
            matches!(part.as_str(), "fh2-mods" | "fh2ff-mods" | "fh3-mods") && part != mod_folder
        }) {
            continue;
        } else if parts.len() <= 2 && (tail.ends_with(".dll") || tail.ends_with(".ini")) {
            parts.last().unwrap().clone()
        } else {
            continue;
        };
        let key = file_key(&relative);
        let is_primary = relative.split('/').count() == 1
            && tail.ends_with(".dll")
            && (!root_loader || tail == required);
        ensure!(
            !files.contains_key(&key),
            "Archive contains duplicate package path: {relative}"
        );
        let package_entry = PackageEntry {
            index,
            relative: relative.clone(),
            primary: is_primary,
        };
        files.insert(key.clone(), package_entry.clone());
        if is_primary {
            root_dlls.insert(file_key(parts.last().unwrap()), package_entry);
        }
    }

    let primary_key = if let Some(required) = required_dll {
        let key = file_key(required);
        ensure!(
            root_dlls.contains_key(&key),
            "Archive does not contain {required} at the package root."
        );
        key
    } else {
        ensure!(
            !root_dlls.is_empty(),
            "Archive does not contain an installable mod DLL."
        );
        ensure!(
            root_dlls.len() == 1,
            "Archive contains multiple mod DLLs; specify the target DLL."
        );
        root_dlls.keys().next().unwrap().clone()
    };
    let primary = root_dlls.get(&primary_key).unwrap().clone();
    let primary_stem = Path::new(&primary.relative)
        .file_stem()
        .unwrap()
        .to_string_lossy()
        .to_lowercase();
    let selected: Vec<_> = files
        .into_iter()
        .filter_map(|(key, entry)| {
            let parts = entry.relative.split('/').count();
            let related_ini = entry.relative.to_lowercase().ends_with(".ini")
                && Path::new(&entry.relative)
                    .file_stem()
                    .is_some_and(|stem| stem.eq_ignore_ascii_case(&primary_stem));
            let nested_asset = parts > 1 && !entry.primary;
            (root_loader || key == primary_key || related_ini || nested_asset).then_some(entry)
        })
        .collect();
    Ok((
        selected,
        Path::new(&primary.relative)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
    ))
}

fn safe_target(root: &Path, relative: &str) -> Result<PathBuf> {
    let parts = archive_parts(relative)?;
    ensure!(!parts.is_empty(), "An empty package path is not valid.");
    let root = if root.exists() {
        root.canonicalize()
            .with_context(|| format!("Could not resolve {}", root.display()))?
    } else {
        let parent = root.parent().context("Installation folder has no parent")?;
        parent.canonicalize()?.join(
            root.file_name()
                .context("Installation folder has no name")?,
        )
    };
    let mut target = root.clone();
    for part in parts {
        target.push(part);
    }
    if root.exists()
        && let Some(parent) = target.parent()
    {
        let mut existing = parent.to_path_buf();
        while !existing.exists() && existing != root {
            existing.pop();
        }
        let resolved = existing.canonicalize()?;
        ensure!(
            resolved.starts_with(&root),
            "Managed file path escapes the selected installation: {relative}"
        );
    }
    if target.exists() {
        ensure!(
            target.canonicalize()?.starts_with(root),
            "Managed file path escapes the selected installation: {relative}"
        );
    }
    Ok(target)
}

pub fn archive_conflicts(
    archive_path: &Path,
    mods_dir: &Path,
    required_dll: Option<&str>,
    root_loader: bool,
    mod_folder: &str,
) -> Result<Vec<String>> {
    archive_conflicts_file(
        &mut File::open(archive_path)?,
        mods_dir,
        required_dll,
        root_loader,
        mod_folder,
    )
}

pub fn archive_conflicts_file(
    file: &mut File,
    mods_dir: &Path,
    required_dll: Option<&str>,
    root_loader: bool,
    mod_folder: &str,
) -> Result<Vec<String>> {
    file.seek(SeekFrom::Start(0))?;
    let mut archive = ZipArchive::new(file)?;
    let (selected, _) = package_payload(&mut archive, required_dll, root_loader, mod_folder)?;
    let mut conflicts = Vec::new();
    for entry in selected {
        let target = safe_target(mods_dir, &entry.relative)?;
        if target.exists()
            && !Path::new(&entry.relative)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("ini"))
        {
            conflicts.push(entry.relative);
        }
    }
    Ok(conflicts)
}

pub fn local_dll_conflicts(mods_dir: &Path, dll_name: &str) -> Result<Vec<String>> {
    validate_local_dll_name(dll_name)?;
    let target = safe_target(mods_dir, dll_name)?;
    Ok(if target.exists() {
        vec![dll_name.to_owned()]
    } else {
        Vec::new()
    })
}

fn validate_local_dll_name(dll_name: &str) -> Result<()> {
    let parts = archive_parts(dll_name)?;
    ensure!(
        parts.len() == 1
            && parts[0] == dll_name
            && Path::new(dll_name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("dll")),
        "A mod must use a DLL filename."
    );
    Ok(())
}

pub(crate) fn validate_downloaded_mod_dll_name(dll_name: &str) -> Result<()> {
    validate_local_dll_name(dll_name)?;
    ensure!(
        !PROXY_DLLS.contains(&dll_name.to_ascii_lowercase().as_str()),
        "A mod package cannot install a reserved platform DLL: {dll_name}"
    );
    Ok(())
}

pub fn install_local_dll(
    source: &Path,
    installation_root: &Path,
    mods_dir: &Path,
    dll_name: &str,
    overwrite: bool,
) -> Result<InstallResult> {
    let mut input =
        File::open(source).with_context(|| format!("Could not read {}", source.display()))?;
    install_local_dll_file(&mut input, installation_root, mods_dir, dll_name, overwrite)
}

pub fn install_local_dll_file(
    input: &mut File,
    installation_root: &Path,
    mods_dir: &Path,
    dll_name: &str,
    overwrite: bool,
) -> Result<InstallResult> {
    validate_local_dll_name(dll_name)?;
    let _guard = lock_installation_directory(installation_root, mods_dir, true)?;
    let target = safe_target(mods_dir, dll_name)?;
    input.seek(SeekFrom::Start(0))?;
    let mut staged = tempfile::NamedTempFile::new_in(mods_dir)?;
    let copied = std::io::copy(&mut input.take(DLL_LIMIT + 1), &mut staged)?;
    ensure!(copied <= DLL_LIMIT, "DLL exceeds the 200 MiB safety limit.");
    staged.as_file().sync_all()?;
    if overwrite {
        staged.persist(&target).map_err(|error| error.error)?;
    } else {
        staged
            .persist_noclobber(&target)
            .map_err(|error| error.error)?;
    }
    Ok(InstallResult {
        installed: vec![dll_name.to_owned()],
        files: vec![dll_name.to_owned()],
        ..Default::default()
    })
}

pub fn install_mod_archive(
    archive_path: &Path,
    installation_root: &Path,
    mods_dir: &Path,
    required_dll: Option<&str>,
    overwrite: bool,
    manifest_dir: Option<&Path>,
    root_loader: bool,
    mod_folder: &str,
) -> Result<InstallResult> {
    install_mod_archive_file(
        &mut File::open(archive_path)?,
        installation_root,
        mods_dir,
        required_dll,
        overwrite,
        manifest_dir,
        root_loader,
        mod_folder,
    )
}

fn copy_archive_entry(
    source: &mut impl Read,
    output: &mut impl Write,
    total: &mut u64,
    limit: u64,
) -> Result<()> {
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = source.read(&mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        *total = total
            .checked_add(count as u64)
            .context("Archive size overflow")?;
        ensure!(
            *total <= limit,
            "Archive expands beyond the {} MiB per-package safety limit.",
            limit / (1024 * 1024)
        );
        output.write_all(&buffer[..count])?;
    }
}

pub fn install_mod_archive_file(
    archive_file: &mut File,
    installation_root: &Path,
    mods_dir: &Path,
    required_dll: Option<&str>,
    overwrite: bool,
    manifest_dir: Option<&Path>,
    root_loader: bool,
    mod_folder: &str,
) -> Result<InstallResult> {
    if let Some(dll) = required_dll {
        ensure!(
            Path::new(dll).file_name().is_some_and(|name| name == dll)
                && dll.to_lowercase().ends_with(".dll"),
            "The requested mod must be a DLL filename."
        );
    }
    let _guard = lock_installation_directory(installation_root, mods_dir, true)?;
    let root = mods_dir.canonicalize()?;
    archive_file.seek(SeekFrom::Start(0))?;
    let mut archive = ZipArchive::new(archive_file)?;
    let (entries, primary_dll) =
        package_payload(&mut archive, required_dll, root_loader, mod_folder)?;
    let previous = manifest_dir
        .map(|dir| read_manifest(dir, &primary_dll))
        .transpose()?
        .unwrap_or_default();
    let mut conflicts = Vec::new();
    for entry in &entries {
        let target = safe_target(&root, &entry.relative)?;
        if target.exists()
            && !Path::new(&entry.relative)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("ini"))
        {
            conflicts.push(entry.relative.clone());
        }
    }
    ensure!(
        overwrite || conflicts.is_empty(),
        "{} is already present in the mod folder; confirm overwriting first.",
        conflicts.join(", ")
    );

    let mut staged = Vec::<(PathBuf, PathBuf)>::new();
    let mut parent_guards = PackageLocks::default();
    let mut preserved_ini = Vec::new();
    let mut owned = BTreeSet::new();
    for previous_path in &previous {
        if Path::new(previous_path)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ini"))
            && safe_target(&root, previous_path)?.is_file()
        {
            owned.insert(previous_path.clone());
        }
    }
    let staging_result = (|| -> Result<()> {
        let mut total_size = 0u64;
        for entry in &entries {
            lock_package_parent(&root, &entry.relative, true, &mut parent_guards)?;
            let target = safe_target(&root, &entry.relative)?;
            if target.exists()
                && Path::new(&entry.relative)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("ini"))
            {
                preserved_ini.push(entry.relative.clone());
                if previous.contains(&entry.relative) {
                    owned.insert(entry.relative.clone());
                }
                continue;
            }
            let parent = target.parent().unwrap();
            ensure!(
                parent.canonicalize()?.starts_with(&root),
                "Package destination escapes the selected installation: {}",
                entry.relative
            );
            let temp = parent.join(format!(
                ".{}.{}.tmp",
                target.file_name().unwrap().to_string_lossy(),
                std::process::id()
            ));
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)?;
            staged.push((temp, target));
            let mut source = archive.by_index(entry.index)?;
            copy_archive_entry(&mut source, &mut output, &mut total_size, ARCHIVE_LIMIT)?;
            output.sync_all()?;
            owned.insert(entry.relative.clone());
        }
        Ok(())
    })();
    if let Err(error) = staging_result {
        if let Err(cleanup_error) = cleanup_staged(&staged) {
            return Err(error.context(format!("{cleanup_error:#}")));
        }
        return Err(error);
    }

    for (temp, target) in &staged {
        if let Err(error) = replace_file(temp, target) {
            let error = anyhow::Error::from(error)
                .context(format!("Could not install {}", target.display()));
            if let Err(cleanup_error) = cleanup_staged(&staged) {
                return Err(error.context(format!("{cleanup_error:#}")));
            }
            return Err(error);
        }
    }
    let mut removed_files = Vec::new();
    let mut removed_parents = Vec::new();
    if let Some(manifest_dir) = manifest_dir {
        for stale in previous.difference(&owned) {
            let mut parent_guard = PackageLocks::default();
            lock_package_parent(&root, stale, false, &mut parent_guard)?;
            let target = safe_target(&root, stale)?;
            if target.is_file() {
                fs::remove_file(&target)?;
                removed_files.push(stale.clone());
            }
            if let Some(parent) = target.parent() {
                removed_parents.push(parent.to_path_buf());
            }
        }
        fs::create_dir_all(manifest_dir)?;
        let manifest = AssetManifest {
            dll: primary_dll.clone(),
            files: owned.iter().cloned().collect(),
        };
        atomic_write(
            &manifest_path(manifest_dir, &primary_dll),
            &serde_json::to_vec_pretty(&manifest)?,
        )?;
    }
    drop(parent_guards);
    for parent in &removed_parents {
        remove_empty_parents(Some(parent), &root);
    }
    Ok(InstallResult {
        installed: vec![primary_dll],
        preserved_ini,
        files: entries.into_iter().map(|entry| entry.relative).collect(),
        removed_files,
    })
}

fn cleanup_staged(staged: &[(PathBuf, PathBuf)]) -> Result<()> {
    let mut errors = Vec::new();
    for (temp, _) in staged {
        if let Err(error) = fs::remove_file(temp)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            errors.push(format!("{}: {error}", temp.display()));
        }
    }
    ensure!(
        errors.is_empty(),
        "Could not clean up staged files: {}",
        errors.join("; ")
    );
    Ok(())
}

fn manifest_path(manifest_dir: &Path, dll_name: &str) -> PathBuf {
    let digest = Sha256::digest(file_key(dll_name).as_bytes());
    manifest_dir.join(format!("{:x}.json", digest))
}

fn read_manifest(manifest_dir: &Path, dll_name: &str) -> Result<BTreeSet<String>> {
    let path = manifest_path(manifest_dir, dll_name);
    if !path.is_file() {
        return Ok(BTreeSet::new());
    }
    let manifest: AssetManifest = serde_json::from_slice(
        &fs::read(&path)
            .with_context(|| format!("Could not read managed-file manifest {}", path.display()))?,
    )
    .with_context(|| format!("Invalid managed-file manifest for {dll_name}"))?;
    ensure!(
        manifest.dll.eq_ignore_ascii_case(dll_name),
        "The managed-file manifest for {dll_name} is invalid."
    );
    manifest
        .files
        .into_iter()
        .map(|file| {
            archive_parts(&file)?;
            Ok(file)
        })
        .collect()
}

fn remove_empty_parents(start: Option<&Path>, root: &Path) {
    let Some(mut current) = start.map(Path::to_path_buf) else {
        return;
    };
    while current != root && current.starts_with(root) {
        #[cfg(windows)]
        let _parent_guard = {
            let Some(relative) = current.strip_prefix(root).ok().and_then(Path::to_str) else {
                break;
            };
            let mut guard = PackageLocks::default();
            if lock_package_parent(root, relative, false, &mut guard).is_err() {
                break;
            }
            guard
        };
        if fs::remove_dir(&current).is_err() {
            break;
        }
        if !current.pop() {
            break;
        }
    }
}

pub fn loader_definitions(game: Game) -> Vec<(&'static str, &'static str, &'static str)> {
    if matches!(game, Game::Plugin(_)) {
        return Vec::new();
    }
    vec![
        (
            if game == Game::Fh3 {
                "DINPUT8.dll"
            } else {
                "DWrite.dll"
            },
            if game == Game::Fh3 {
                "FH3 Mod Platform"
            } else {
                "FH2 Mod Platform"
            },
            game.repository(),
        ),
        (
            "winmm.dll",
            "Extra Options",
            crate::github::EXTRA_OPTIONS_REPOSITORY,
        ),
    ]
}

pub fn read_game_info(root: &Path, game: Game) -> Result<GameInfo> {
    let mut info = GameInfo {
        azimuth_version: file_version(&root.join("azimuth.exe"))?,
        title_id: game.title_id().to_owned(),
        ..Default::default()
    };
    let folder = root.join("data").join("titles").join(&info.title_id);
    let mut arts = fs::read_dir(folder.join("art"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect::<Vec<_>>();
    arts.sort_by_key(|path| {
        fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .ok()
    });
    arts.reverse();
    for art in arts {
        let manifest = art.join("AppxManifest.xml");
        let tile = art.join("tile.png");
        let splash = [art.join("splash.png"), art.join("splash.jpg")]
            .into_iter()
            .find(|path| path.is_file());
        if !manifest.is_file() && !tile.is_file() && splash.is_none() {
            continue;
        }
        let mut version = String::new();
        if manifest.is_file() {
            let content = fs::read_to_string(&manifest)
                .with_context(|| format!("Could not read game metadata {}", manifest.display()))?;
            let document = roxmltree::Document::parse(&content)
                .with_context(|| format!("Could not parse game metadata {}", manifest.display()))?;
            for node in document.descendants() {
                if node.tag_name().name() == "Identity" {
                    version = node.attribute("Version").unwrap_or_default().to_owned();
                }
            }
        }
        info.version = version;
        if tile.is_file() {
            info.cover_path = Some(tile);
        } else if game == Game::Fh2FastFurious {
            info.cover_path.clone_from(&splash);
        }
        info.splash_path = splash;
        return Ok(info);
    }
    Ok(info)
}

#[cfg(windows)]
fn version_from_resource(buffer: &[u8], value: *const u8, length: u32) -> Result<String> {
    const FIXED_FILE_INFO_SIZE: usize = 13 * std::mem::size_of::<u32>();

    ensure!(
        !value.is_null() && length as usize >= FIXED_FILE_INFO_SIZE,
        "Incomplete version resource"
    );
    let offset = (value as usize)
        .checked_sub(buffer.as_ptr() as usize)
        .context("Version resource pointer is outside its buffer")?;
    let info = buffer
        .get(offset..)
        .and_then(|remaining| remaining.get(..FIXED_FILE_INFO_SIZE))
        .context("Version resource pointer is outside its buffer")?;
    let signature = u32::from_le_bytes(info[0..4].try_into()?);
    ensure!(signature == 0xFEEF04BD, "Invalid version resource");
    let version_ms = u32::from_le_bytes(info[8..12].try_into()?);
    let version_ls = u32::from_le_bytes(info[12..16].try_into()?);
    Ok(format!(
        "{}.{}.{}.{}",
        version_ms >> 16,
        version_ms & 0xffff,
        version_ls >> 16,
        version_ls & 0xffff
    ))
}

pub fn file_version(path: &Path) -> Result<String> {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Foundation::GetLastError;
        #[link(name = "version")]
        unsafe extern "system" {
            fn GetFileVersionInfoSizeW(file_name: *const u16, handle: *mut u32) -> u32;
            fn GetFileVersionInfoW(
                file_name: *const u16,
                handle: u32,
                length: u32,
                data: *mut c_void,
            ) -> i32;
            fn VerQueryValueW(
                block: *const c_void,
                sub_block: *const u16,
                buffer: *mut *mut c_void,
                length: *mut u32,
            ) -> i32;
        }
        if !path.is_file() {
            return Ok(String::new());
        }
        let wide_path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let size = unsafe { GetFileVersionInfoSizeW(wide_path.as_ptr(), std::ptr::null_mut()) };
        if size == 0 {
            let error = unsafe { GetLastError() };
            if matches!(error, 0 | 193 | 1812 | 1813 | 1814 | 1815) {
                return Ok(String::new());
            }
            bail!(
                "Could not read version information for {} (Windows error {error}).",
                path.display()
            );
        }
        let mut buffer = vec![0u8; size as usize];
        let ok = unsafe {
            GetFileVersionInfoW(
                wide_path.as_ptr(),
                0,
                size,
                buffer.as_mut_ptr().cast::<c_void>(),
            )
        };
        ensure!(
            ok != 0,
            "Could not read the version resource for {}",
            path.display()
        );
        let query: Vec<u16> = "\\".encode_utf16().chain(Some(0)).collect();
        let mut value = std::ptr::null_mut();
        let mut length = 0u32;
        let ok = unsafe {
            VerQueryValueW(
                buffer.as_ptr().cast::<c_void>(),
                query.as_ptr(),
                &mut value,
                &mut length,
            )
        };
        ensure!(ok != 0, "Incomplete version resource in {}", path.display());
        version_from_resource(&buffer, value.cast::<u8>(), length)
            .with_context(|| format!("Could not parse version resource in {}", path.display()))
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(String::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    #[cfg(windows)]
    #[test]
    fn version_resource_checks_pointer_length_and_signature() {
        let mut buffer = [0u8; 53];
        buffer[1..5].copy_from_slice(&0xFEEF04BDu32.to_le_bytes());
        buffer[9..13].copy_from_slice(&0x0001_0002u32.to_le_bytes());
        buffer[13..17].copy_from_slice(&0x0003_0004u32.to_le_bytes());
        let value = buffer.as_ptr().wrapping_add(1);

        assert_eq!(
            version_from_resource(&buffer, value, 52).unwrap(),
            "1.2.3.4"
        );
        assert!(version_from_resource(&buffer, std::ptr::null(), 52).is_err());
        assert!(version_from_resource(&buffer, value, 51).is_err());
        assert!(version_from_resource(&buffer, buffer.as_ptr().wrapping_sub(1), 52).is_err());
        assert!(version_from_resource(&buffer, value.wrapping_add(1), 52).is_err());
        assert!(version_from_resource(&buffer, buffer.as_ptr().wrapping_add(53), 52).is_err());

        buffer[1] = 0;
        assert!(version_from_resource(&buffer, buffer.as_ptr().wrapping_add(1), 52).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn file_version_reads_a_windows_version_resource() {
        let system_root = std::env::var_os("SystemRoot").expect("SystemRoot is missing");
        let version =
            file_version(&PathBuf::from(system_root).join("System32\\kernel32.dll")).unwrap();
        let components: Vec<_> = version.split('.').collect();
        assert_eq!(components.len(), 4);
        assert!(components.iter().all(|part| part.parse::<u16>().is_ok()));
    }

    fn make_archive(path: &Path, files: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut archive = zip::ZipWriter::new(file);
        for (name, contents) in files {
            archive
                .start_file(*name, SimpleFileOptions::default())
                .unwrap();
            archive.write_all(contents).unwrap();
        }
        archive.finish().unwrap();
    }

    #[test]
    fn toggling_a_mod_preserves_platform_comments_and_unrelated_entries() {
        let temp = tempfile::tempdir().unwrap();
        let mods = temp.path().join("fh2-mods");
        fs::create_dir_all(&mods).unwrap();
        fs::write(mods.join("one.dll"), b"mod").unwrap();
        fs::write(
            mods.join("platform-disabled.txt"),
            "# keep this\nOther.dll\n",
        )
        .unwrap();
        set_mod_enabled(temp.path(), &mods, "one.dll", false).unwrap();
        let disabled = fs::read_to_string(mods.join("platform-disabled.txt")).unwrap();
        assert!(disabled.contains("# keep this"));
        assert!(disabled.contains("Other.dll"));
        assert!(disabled.contains("one.dll"));
        set_mod_enabled(temp.path(), &mods, "one.dll", true).unwrap();
        assert!(
            !fs::read_to_string(mods.join("platform-disabled.txt"))
                .unwrap()
                .contains("one.dll")
        );
    }

    #[test]
    fn archive_install_preserves_ini_and_removes_stale_tracked_files() {
        let temp = tempfile::tempdir().unwrap();
        let mods = temp.path().join("fh2-mods");
        let manifests = temp.path().join("state");
        fs::create_dir_all(&mods).unwrap();
        fs::write(mods.join("sample.ini"), b"custom").unwrap();
        let old = temp.path().join("old.zip");
        make_archive(
            &old,
            &[
                ("package/fh2-mods/sample.dll", b"old"),
                ("package/fh2-mods/sample.ini", b"bundled"),
                ("package/fh2-mods/sounds/old.bank", b"stale"),
            ],
        );
        install_mod_archive(
            &old,
            temp.path(),
            &mods,
            None,
            true,
            Some(&manifests),
            false,
            "fh2-mods",
        )
        .unwrap();
        let fresh = temp.path().join("fresh.zip");
        make_archive(
            &fresh,
            &[
                ("package/fh2-mods/sample.dll", b"new"),
                ("package/fh2-mods/sample.ini", b"bundled"),
                ("package/fh2-mods/sounds/new.bank", b"fresh"),
            ],
        );
        let result = install_mod_archive(
            &fresh,
            temp.path(),
            &mods,
            Some("sample.dll"),
            true,
            Some(&manifests),
            false,
            "fh2-mods",
        )
        .unwrap();
        assert_eq!(fs::read(mods.join("sample.ini")).unwrap(), b"custom");
        assert_eq!(fs::read(mods.join("sample.dll")).unwrap(), b"new");
        assert!(!mods.join("sounds/old.bank").exists());
        assert!(mods.join("sounds/new.bank").exists());
        assert!(result.preserved_ini.contains(&"sample.ini".to_owned()));
    }

    #[test]
    fn uninstall_removes_empty_tracked_resource_directories() {
        let temp = tempfile::tempdir().unwrap();
        let mods = temp.path().join("fh2-mods");
        let manifests = temp.path().join("state");
        let archive = temp.path().join("package.zip");
        make_archive(
            &archive,
            &[
                ("fh2-mods/sample.dll", b"mod"),
                ("fh2-mods/sounds/nested/asset.bank", b"asset"),
            ],
        );
        install_mod_archive(
            &archive,
            temp.path(),
            &mods,
            None,
            true,
            Some(&manifests),
            false,
            "fh2-mods",
        )
        .unwrap();
        uninstall_mod(temp.path(), &mods, "sample.dll", Some(&manifests), None).unwrap();
        assert!(!mods.join("sounds").exists());
    }

    #[test]
    fn archive_extraction_failure_cleans_all_staged_files_and_allows_retry() {
        let temp = tempfile::tempdir().unwrap();
        let mods = temp.path().join("fh2-mods");
        fs::create_dir_all(&mods).unwrap();
        fs::write(mods.join("sample.dll"), b"existing").unwrap();
        let archive = temp.path().join("package.zip");
        let payload = b"unique asset payload to corrupt";
        let mut writer = zip::ZipWriter::new(File::create(&archive).unwrap());
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        writer.start_file("fh2-mods/sample.dll", options).unwrap();
        writer.write_all(b"new").unwrap();
        writer
            .start_file("fh2-mods/sounds/asset.bank", options)
            .unwrap();
        writer.write_all(payload).unwrap();
        writer.finish().unwrap();
        let mut bytes = fs::read(&archive).unwrap();
        let position = bytes
            .windows(payload.len())
            .position(|window| window == payload)
            .expect("fixture payload must be stored uncompressed");
        bytes[position] ^= 1;
        fs::write(&archive, bytes).unwrap();

        assert!(
            install_mod_archive(
                &archive,
                temp.path(),
                &mods,
                None,
                true,
                None,
                false,
                "fh2-mods"
            )
            .is_err()
        );
        assert_eq!(fs::read(mods.join("sample.dll")).unwrap(), b"existing");
        assert_eq!(fs::read_dir(&mods).unwrap().count(), 2);
        assert_eq!(fs::read_dir(mods.join("sounds")).unwrap().count(), 0);

        make_archive(
            &archive,
            &[
                ("fh2-mods/sample.dll", b"new"),
                ("fh2-mods/sounds/asset.bank", payload),
            ],
        );
        install_mod_archive(
            &archive,
            temp.path(),
            &mods,
            None,
            true,
            None,
            false,
            "fh2-mods",
        )
        .unwrap();
        assert_eq!(fs::read(mods.join("sample.dll")).unwrap(), b"new");
        assert_eq!(fs::read(mods.join("sounds/asset.bank")).unwrap(), payload);
    }

    #[test]
    fn archive_install_does_not_remove_a_preexisting_temporary_file() {
        let temp = tempfile::tempdir().unwrap();
        let mods = temp.path().join("fh2-mods");
        fs::create_dir_all(&mods).unwrap();
        let existing = mods.join(format!(".sample.dll.{}.tmp", std::process::id()));
        fs::write(&existing, b"not ours").unwrap();
        let archive = temp.path().join("package.zip");
        make_archive(&archive, &[("fh2-mods/sample.dll", b"new")]);

        assert!(
            install_mod_archive(
                &archive,
                temp.path(),
                &mods,
                None,
                true,
                None,
                false,
                "fh2-mods"
            )
            .is_err()
        );
        assert_eq!(fs::read(&existing).unwrap(), b"not ours");
    }

    #[test]
    fn staged_cleanup_reports_errors_and_continues_removing_files() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("not-a-file");
        let file = temp.path().join("staged.tmp");
        fs::create_dir(&directory).unwrap();
        fs::write(&file, b"staged").unwrap();
        let staged = vec![
            (directory.clone(), PathBuf::new()),
            (file.clone(), PathBuf::new()),
        ];

        let error = cleanup_staged(&staged).unwrap_err().to_string();
        assert!(error.contains(&directory.display().to_string()));
        assert!(!file.exists());
    }

    #[test]
    fn unsafe_or_ambiguous_archives_are_rejected_before_writing() {
        let temp = tempfile::tempdir().unwrap();
        let mods = temp.path().join("mods");
        fs::create_dir_all(&mods).unwrap();
        let traversal = temp.path().join("traversal.zip");
        make_archive(&traversal, &[("package/fh2-mods/../../escape.dll", b"bad")]);
        assert!(archive_conflicts(&traversal, &mods, None, false, "fh2-mods").is_err());
        assert!(!temp.path().join("escape.dll").exists());

        let ambiguous = temp.path().join("ambiguous.zip");
        make_archive(
            &ambiguous,
            &[
                ("a/fh2-mods/one.dll", b"one"),
                ("b/fh2-mods/two.dll", b"two"),
            ],
        );
        assert!(
            install_mod_archive(
                &ambiguous,
                temp.path(),
                &mods,
                None,
                true,
                None,
                false,
                "fh2-mods"
            )
            .is_err()
        );
        assert!(!mods.join("one.dll").exists());
    }

    #[test]
    fn archive_conflicts_lists_non_ini_targets_without_writing() {
        let temp = tempfile::tempdir().unwrap();
        let mods = temp.path().join("mods");
        fs::create_dir_all(&mods).unwrap();
        fs::write(mods.join("one.dll"), b"old").unwrap();
        let archive = temp.path().join("mods.zip");
        make_archive(
            &archive,
            &[
                ("pkg/fh2-mods/one.dll", b"new"),
                ("pkg/fh2-mods/one.ini", b"ini"),
            ],
        );
        assert_eq!(
            archive_conflicts(&archive, &mods, None, false, "fh2-mods").unwrap(),
            vec!["one.dll"]
        );
        assert_eq!(fs::read(mods.join("one.dll")).unwrap(), b"old");
    }

    #[test]
    fn fh3_platform_archive_installs_at_azimuth_root() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("azimuth");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("winmm.dll"), b"existing loader").unwrap();
        let archive = temp.path().join("platform.zip");
        make_archive(
            &archive,
            &[
                ("DINPUT8.dll", b"platform"),
                ("examples/HelloMod.dll", b"example"),
                ("README.txt", b"documentation"),
            ],
        );
        install_mod_archive(
            &archive,
            &root,
            &root,
            Some("DINPUT8.dll"),
            false,
            None,
            true,
            "fh3-mods",
        )
        .unwrap();
        assert_eq!(fs::read(root.join("DINPUT8.dll")).unwrap(), b"platform");
        assert_eq!(
            fs::read(root.join("winmm.dll")).unwrap(),
            b"existing loader"
        );
        assert!(!root.join("fh3-mods").exists());
        assert_eq!(
            archive_conflicts(&archive, &root, Some("DINPUT8.dll"), true, "fh3-mods").unwrap(),
            vec!["DINPUT8.dll"]
        );
    }

    #[test]
    fn archive_entry_limit_rejects_excessive_empty_files() {
        let temp = tempfile::tempdir().unwrap();
        let mods = temp.path().join("fh2-mods");
        let archive = temp.path().join("many.zip");
        let mut writer = zip::ZipWriter::new(File::create(&archive).unwrap());
        let options = SimpleFileOptions::default();
        writer.start_file("fh2-mods/sample.dll", options).unwrap();
        writer.write_all(b"mod").unwrap();
        for index in 0..ARCHIVE_ENTRY_LIMIT - 1 {
            writer
                .start_file(format!("fh2-mods/assets/{index}"), options)
                .unwrap();
        }
        writer.finish().unwrap();
        assert!(archive_conflicts(&archive, &mods, None, false, "fh2-mods").is_ok());
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&archive)
            .unwrap();
        let mut writer = zip::ZipWriter::new_append(file).unwrap();
        writer.start_file("fh2-mods/assets/extra", options).unwrap();
        writer.finish().unwrap();
        let error = install_mod_archive(
            &archive,
            temp.path(),
            &mods,
            None,
            false,
            None,
            false,
            "fh2-mods",
        )
        .unwrap_err();
        assert!(error.to_string().contains("entries"));
        assert!(!mods.join("sample.dll").exists());
    }

    #[test]
    fn archive_limit_counts_actual_bytes_across_entries() {
        let mut total = 0;
        let mut output = std::io::sink();
        copy_archive_entry(
            &mut std::io::repeat(0).take(ARCHIVE_LIMIT / 2),
            &mut output,
            &mut total,
            ARCHIVE_LIMIT,
        )
        .unwrap();
        copy_archive_entry(
            &mut std::io::repeat(0).take(ARCHIVE_LIMIT / 2),
            &mut output,
            &mut total,
            ARCHIVE_LIMIT,
        )
        .unwrap();
        assert_eq!(total, ARCHIVE_LIMIT);
        assert!(
            copy_archive_entry(&mut &b"x"[..], &mut output, &mut total, ARCHIVE_LIMIT).is_err()
        );
    }

    #[cfg(windows)]
    #[test]
    fn mod_directory_junction_cannot_redirect_install_or_uninstall() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("game");
        let outside = temp.path().join("outside");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("sample.dll"), b"existing").unwrap();
        let mods = root.join("fh2-mods");
        let status = std::process::Command::new("cmd.exe")
            .args(["/C", "mklink", "/J"])
            .arg(&mods)
            .arg(&outside)
            .status()
            .unwrap();
        assert!(status.success());
        let archive = temp.path().join("mod.zip");
        make_archive(&archive, &[("fh2-mods/sample.dll", b"new")]);
        assert!(
            install_mod_archive(&archive, &root, &mods, None, true, None, false, "fh2-mods")
                .is_err()
        );
        assert!(uninstall_mod(&root, &mods, "sample.dll", None, None).is_err());
        assert!(set_mod_enabled(&root, &mods, "sample.dll", false).is_err());
        assert!(list_installed_mods(&root, Game::Fh2).is_err());
        assert_eq!(fs::read(outside.join("sample.dll")).unwrap(), b"existing");
        assert!(!outside.join("platform-disabled.txt").exists());
    }

    #[cfg(windows)]
    #[test]
    fn nested_package_directories_are_locked_and_junctions_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("game");
        let mods = root.join("fh2-mods");
        let resources = mods.join("resources");
        let real = mods.join("real");
        fs::create_dir_all(&resources).unwrap();
        fs::create_dir_all(&real).unwrap();
        let root_guard = lock_installation_directory(&root, &mods, false).unwrap();
        let mut guard = PackageLocks::default();
        lock_package_parent(&mods, "resources/asset.bin", false, &mut guard).unwrap();
        assert!(fs::rename(&resources, mods.join("renamed")).is_err());
        drop(guard);
        fs::remove_dir(&resources).unwrap();
        let status = std::process::Command::new("cmd.exe")
            .args(["/C", "mklink", "/J"])
            .arg(&resources)
            .arg(&real)
            .status()
            .unwrap();
        assert!(status.success());
        assert!(
            lock_package_parent(
                &mods,
                "resources/asset.bin",
                true,
                &mut PackageLocks::default()
            )
            .is_err()
        );
        let archive = temp.path().join("mod.zip");
        make_archive(
            &archive,
            &[
                ("fh2-mods/sample.dll", b"mod"),
                ("fh2-mods/resources/asset.bin", b"asset"),
            ],
        );
        assert!(
            install_mod_archive(&archive, &root, &mods, None, true, None, false, "fh2-mods")
                .is_err()
        );
        assert!(!real.join("asset.bin").exists());
        drop(root_guard);
    }

    #[cfg(windows)]
    #[test]
    fn installation_lock_prevents_directory_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("game");
        let mods = root.join("fh2-mods");
        fs::create_dir_all(&mods).unwrap();
        let guard = lock_installation_directory(&root, &mods, false).unwrap();
        assert!(fs::rename(&mods, root.join("renamed")).is_err());
        drop(guard);
        fs::rename(&mods, root.join("renamed")).unwrap();
    }

    #[test]
    fn archive_selects_only_the_requested_game_folder() {
        let temp = tempfile::tempdir().unwrap();
        let mods = temp.path().join("fh2-mods");
        fs::create_dir_all(&mods).unwrap();
        let archive = temp.path().join("multi-game.zip");
        make_archive(
            &archive,
            &[
                ("fh2ff-mods/FH2ANNA.dll", b"ff-version"),
                ("fh2-mods/FH2ANNA.dll", b"fh2-version"),
            ],
        );
        install_mod_archive(
            &archive,
            temp.path(),
            &mods,
            Some("FH2ANNA.dll"),
            true,
            None,
            false,
            "fh2-mods",
        )
        .unwrap();
        assert_eq!(fs::read(mods.join("FH2ANNA.dll")).unwrap(), b"fh2-version");
        let ff = temp.path().join("fh2ff-mods");
        install_mod_archive(
            &archive,
            temp.path(),
            &ff,
            Some("FH2ANNA.dll"),
            false,
            None,
            false,
            "fh2ff-mods",
        )
        .unwrap();
        assert_eq!(fs::read(ff.join("FH2ANNA.dll")).unwrap(), b"ff-version");
    }

    #[test]
    fn supported_fast_furious_mod_uses_fh2_folder_only_as_fallback() {
        let temp = tempfile::tempdir().unwrap();
        let archive = temp.path().join("package.zip");
        make_archive(
            &archive,
            &[
                ("release/fh2-mods/sample.dll", b"mod"),
                ("release/fh2-mods/sample.ini", b"default"),
                ("release/fh2-mods/assets/nested/data.bin", b"asset"),
                ("release/fh2-mods/platform-disabled.txt", b"platform state"),
            ],
        );
        let mut file = File::open(&archive).unwrap();
        assert_eq!(
            archive_source_folder(&mut file, Game::Fh2FastFurious, false).unwrap(),
            "fh2ff-mods"
        );
        assert!(
            archive_conflicts_file(
                &mut file,
                &temp.path().join("fh2ff-mods"),
                None,
                false,
                "fh2ff-mods"
            )
            .is_err()
        );
        assert_eq!(
            archive_source_folder(&mut file, Game::Fh3, true).unwrap(),
            "fh3-mods"
        );
        let source = archive_source_folder(&mut file, Game::Fh2FastFurious, true).unwrap();
        assert_eq!(source, "fh2-mods");
        let target = temp.path().join("fh2ff-mods");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("sample.dll"), b"old").unwrap();
        fs::write(target.join("sample.ini"), b"custom").unwrap();
        assert_eq!(
            archive_conflicts_file(&mut file, &target, None, false, &source).unwrap(),
            vec!["sample.dll"]
        );
        let manifests = temp.path().join("manifests");
        install_mod_archive_file(
            &mut file,
            temp.path(),
            &target,
            None,
            true,
            Some(&manifests),
            false,
            &source,
        )
        .unwrap();
        assert_eq!(fs::read(target.join("sample.dll")).unwrap(), b"mod");
        assert_eq!(fs::read(target.join("sample.ini")).unwrap(), b"custom");
        assert_eq!(
            fs::read(target.join("assets").join("nested").join("data.bin")).unwrap(),
            b"asset"
        );
        assert!(!target.join("platform-disabled.txt").exists());
        assert!(!temp.path().join("fh2-mods").exists());
    }

    #[test]
    fn native_fast_furious_folder_takes_precedence_over_fallback() {
        let temp = tempfile::tempdir().unwrap();
        let archive = temp.path().join("package.zip");
        make_archive(
            &archive,
            &[
                ("fh2-mods/sample.dll", b"fh2"),
                ("fh2-mods/assets/fh2.bin", b"fh2 asset"),
                ("fh2ff-mods/sample.dll", b"ff"),
                ("fh2ff-mods/assets/ff.bin", b"ff asset"),
            ],
        );
        let mut file = File::open(&archive).unwrap();
        let source = archive_source_folder(&mut file, Game::Fh2FastFurious, true).unwrap();
        assert_eq!(source, "fh2ff-mods");
        let target = temp.path().join("fh2ff-mods");
        install_mod_archive_file(
            &mut file,
            temp.path(),
            &target,
            None,
            false,
            None,
            false,
            &source,
        )
        .unwrap();
        assert_eq!(fs::read(target.join("sample.dll")).unwrap(), b"ff");
        assert!(target.join("assets").join("ff.bin").is_file());
        assert!(!target.join("assets").join("fh2.bin").exists());
    }

    #[test]
    #[ignore = "downloads the public FPS Counter package into a temporary installation"]
    fn live_fps_counter_installs_into_fast_furious_folder() {
        let temp = tempfile::tempdir().unwrap();
        let mut archive = tempfile::tempfile().unwrap();
        crate::github::download_catalog_asset(
            "https://fh2mods.com/api/mods/fps-counter/download",
            &mut archive,
        )
        .unwrap();
        let source = archive_source_folder(&mut archive, Game::Fh2FastFurious, true).unwrap();
        assert_eq!(source, "fh2-mods");
        let target = temp.path().join("fh2ff-mods");
        assert!(
            archive_conflicts_file(&mut archive, &target, None, false, &source)
                .unwrap()
                .is_empty()
        );
        install_mod_archive_file(
            &mut archive,
            temp.path(),
            &target,
            None,
            false,
            None,
            false,
            &source,
        )
        .unwrap();
        assert!(target.join("ShowFPS.dll").is_file());
        assert!(target.join("ShowFPS.ini").is_file());
        assert!(!temp.path().join("fh2-mods").exists());
    }

    #[test]
    fn fast_furious_lists_only_its_own_mods() {
        let temp = tempfile::tempdir().unwrap();
        for (folder, dll) in [
            ("fh2-mods", "horizon.dll"),
            ("fh2ff-mods", "fast.dll"),
            ("fh3-mods", "third.dll"),
        ] {
            let dir = temp.path().join(folder);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(dll), b"dll").unwrap();
            fs::write(
                dir.join("platform-mods.txt"),
                format!("{dll}\t{dll}\t1.0\t\t\t0\n"),
            )
            .unwrap();
        }
        for (game, expected) in [
            (Game::Fh2, "horizon.dll"),
            (Game::Fh2FastFurious, "fast.dll"),
            (Game::Fh3, "third.dll"),
        ] {
            let mods = list_installed_mods(temp.path(), game).unwrap();
            assert_eq!(mods.len(), 1);
            assert_eq!(mods[0].dll_name, expected);
        }
    }

    #[test]
    fn local_dll_overwrite_requires_confirmation_and_preserves_resources() {
        let temp = tempfile::tempdir().unwrap();
        let mods = temp.path().join("fh2ff-mods");
        fs::create_dir_all(&mods).unwrap();
        let source = temp.path().join("sample.dll");
        fs::write(&source, b"new").unwrap();
        fs::write(mods.join("sample.dll"), b"old").unwrap();
        fs::write(mods.join("sample.ini"), b"settings").unwrap();
        fs::write(mods.join("resource.bank"), b"resource").unwrap();
        assert_eq!(
            local_dll_conflicts(&mods, "sample.dll").unwrap(),
            vec!["sample.dll"]
        );
        assert!(install_local_dll(&source, temp.path(), &mods, "sample.dll", false).is_err());
        assert_eq!(fs::read(mods.join("sample.dll")).unwrap(), b"old");
        install_local_dll(&source, temp.path(), &mods, "sample.dll", true).unwrap();
        assert_eq!(fs::read(mods.join("sample.dll")).unwrap(), b"new");
        assert_eq!(fs::read(&source).unwrap(), b"new");
        assert_eq!(fs::read(mods.join("sample.ini")).unwrap(), b"settings");
        assert_eq!(fs::read(mods.join("resource.bank")).unwrap(), b"resource");
        assert!(install_local_dll(&source, temp.path(), &mods, "../evil.dll", true).is_err());
    }

    #[test]
    fn standalone_dll_update_preserves_previously_tracked_resources() {
        let temp = tempfile::tempdir().unwrap();
        let mods = temp.path().join("fh3-mods");
        let manifests = temp.path().join("manifests");
        let archive = temp.path().join("old.zip");
        make_archive(
            &archive,
            &[
                ("fh3-mods/sample.dll", b"old"),
                ("fh3-mods/sample.ini", b"settings"),
                ("fh3-mods/resources/data.bin", b"resource"),
            ],
        );
        install_mod_archive(
            &archive,
            temp.path(),
            &mods,
            None,
            false,
            Some(&manifests),
            false,
            "fh3-mods",
        )
        .unwrap();
        let previous = read_manifest(&manifests, "sample.dll").unwrap();
        let source = temp.path().join("sample.dll");
        fs::write(&source, b"new").unwrap();
        install_local_dll(&source, temp.path(), &mods, "sample.dll", true).unwrap();
        assert_eq!(fs::read(mods.join("sample.dll")).unwrap(), b"new");
        assert_eq!(fs::read(mods.join("sample.ini")).unwrap(), b"settings");
        assert_eq!(
            fs::read(mods.join("resources/data.bin")).unwrap(),
            b"resource"
        );
        assert_eq!(read_manifest(&manifests, "sample.dll").unwrap(), previous);
    }

    #[test]
    fn missing_game_metadata_does_not_use_another_games_cover() {
        let temp = tempfile::tempdir().unwrap();
        let art = temp
            .path()
            .join("data")
            .join("titles")
            .join("1A96545B")
            .join("art")
            .join("v1");
        fs::create_dir_all(&art).unwrap();
        fs::write(art.join("tile.png"), b"fh2-cover").unwrap();
        fs::write(art.join("AppxManifest.xml"), r#"<Package><Identity Version="1.0"/><DisplayName>Forza Horizon 2</DisplayName></Package>"#).unwrap();
        let fh3 = read_game_info(temp.path(), Game::Fh3).unwrap();
        assert_eq!(fh3.title_id, "4CE1DFAB");
        assert!(fh3.cover_path.is_none());
        assert!(fh3.version.is_empty());
        let ff = read_game_info(temp.path(), Game::Fh2FastFurious).unwrap();
        assert!(ff.cover_path.is_none());
        assert_eq!(ff.title_id, "5A9771A4");
    }

    #[test]
    fn fast_furious_uses_its_own_art_and_version() {
        let temp = tempfile::tempdir().unwrap();
        let art = temp
            .path()
            .join("data")
            .join("titles")
            .join("5A9771A4")
            .join("art")
            .join("v1");
        fs::create_dir_all(&art).unwrap();
        fs::write(art.join("tile.png"), b"ff-tile").unwrap();
        fs::write(art.join("splash.jpg"), b"ff-splash").unwrap();
        fs::write(art.join("AppxManifest.xml"), r#"<Package><Identity Version="1.0.0.6"/><DisplayName>Localized title</DisplayName></Package>"#).unwrap();

        let info = read_game_info(temp.path(), Game::Fh2FastFurious).unwrap();
        assert_eq!(info.title_id, "5A9771A4");
        assert_eq!(info.version, "1.0.0.6");
        assert_eq!(info.cover_path, Some(art.join("tile.png")));
        assert_eq!(info.splash_path, Some(art.join("splash.jpg")));

        fs::remove_file(art.join("tile.png")).unwrap();
        assert_eq!(
            read_game_info(temp.path(), Game::Fh2FastFurious)
                .unwrap()
                .cover_path,
            Some(art.join("splash.jpg"))
        );
        fs::remove_file(art.join("AppxManifest.xml")).unwrap();
        assert_eq!(
            read_game_info(temp.path(), Game::Fh2FastFurious)
                .unwrap()
                .cover_path,
            Some(art.join("splash.jpg"))
        );
    }

    #[test]
    fn game_splash_is_selected_from_same_art_directory_and_prefers_png() {
        let temp = tempfile::tempdir().unwrap();
        let art = temp
            .path()
            .join("data")
            .join("titles")
            .join(Game::Fh2.title_id())
            .join("art")
            .join("v1");
        fs::create_dir_all(&art).unwrap();
        fs::write(art.join("tile.png"), b"tile").unwrap();
        fs::write(art.join("splash.jpg"), b"jpg").unwrap();
        fs::write(art.join("splash.png"), b"png").unwrap();
        let info = read_game_info(temp.path(), Game::Fh2).unwrap();
        assert_eq!(info.cover_path, Some(art.join("tile.png")));
        assert_eq!(info.splash_path, Some(art.join("splash.png")));
        fs::remove_file(art.join("splash.png")).unwrap();
        assert_eq!(
            read_game_info(temp.path(), Game::Fh2).unwrap().splash_path,
            Some(art.join("splash.jpg"))
        );
    }

    #[test]
    fn game_definitions_keep_titles_separate() {
        assert_eq!(Game::Fh3.mods_folder(), "fh3-mods");
        assert_eq!(Game::Fh2FastFurious.mods_folder(), "fh2ff-mods");
        assert_eq!(Game::Fh3.command_id(), Some("fh3"));
        assert_eq!(Game::Fh2.command_id(), Some("fh2"));
        assert_eq!(Game::Fh2FastFurious.command_id(), Some("fh2-ff"));
        assert_eq!(loader_definitions(Game::Fh3)[0].0, "DINPUT8.dll");
    }
}
