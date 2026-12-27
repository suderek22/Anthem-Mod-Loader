use crate::core::{self, Game, InstalledMod};
use crate::settings::install_state_key;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

const PROFILE_LIMIT: u64 = 8 * 1024 * 1024;
const INI_LIMIT: u64 = 1024 * 1024;
const MOD_LIMIT: usize = 2048;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProfileIni {
    pub name: String,
    pub contents: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProfileMod {
    pub dll: String,
    pub enabled: bool,
    #[serde(default)]
    pub root_loader: bool,
    #[serde(default)]
    pub slug: String,
    pub ini: Option<ProfileIni>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Profile {
    pub format: u32,
    pub name: String,
    pub game: Game,
    pub mods: Vec<ProfileMod>,
}

impl Profile {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.format == 1, "Unsupported profile format.");
        ensure!(
            !self.name.trim().is_empty() && self.name.len() <= 120,
            "Profile name must contain 1–120 bytes."
        );
        ensure!(
            self.mods.len() <= MOD_LIMIT,
            "Profile contains too many mods."
        );
        let mut names = HashSet::new();
        for item in &self.mods {
            validate_filename(&item.dll, "dll")?;
            ensure!(
                names.insert(item.dll.to_lowercase()),
                "Profile contains duplicate mod DLLs."
            );
            ensure!(
                item.slug.is_empty()
                    || item.slug.split('-').all(|part| !part.is_empty()
                        && part
                            .bytes()
                            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())),
                "Profile contains an invalid catalog slug."
            );
            if let Some(ini) = &item.ini {
                validate_filename(&ini.name, "ini")?;
                ensure!(
                    ini.contents.len() as u64 <= INI_LIMIT,
                    "Profile INI exceeds the 1 MiB limit."
                );
            }
        }
        Ok(())
    }
}

fn validate_filename(name: &str, extension: &str) -> Result<()> {
    let path = Path::new(name);
    ensure!(
        path.file_name().is_some_and(|part| part == name)
            && path
                .extension()
                .is_some_and(|part| part.eq_ignore_ascii_case(extension))
            && !name.contains(['/', '\\', ':'])
            && !name.chars().any(char::is_control),
        "Invalid profile filename: {name}"
    );
    Ok(())
}

fn read_ini(path: &Path) -> Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink() && metadata.len() <= INI_LIMIT,
        "INI is not a regular file or exceeds 1 MiB: {}",
        path.display()
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            metadata.file_attributes() & 0x400 == 0,
            "INI cannot be a reparse point: {}",
            path.display()
        );
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(INI_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= INI_LIMIT,
        "INI exceeds 1 MiB: {}",
        path.display()
    );
    Ok(bytes)
}

pub fn capture(
    name: &str,
    root: &Path,
    game: Game,
    mods: &[InstalledMod],
    slugs: &BTreeMap<String, String>,
) -> Result<Profile> {
    let root = root
        .canonicalize()
        .context("Could not resolve Azimuth folder")?;
    let mods_dir = root.join(game.mods_folder());
    let lock_target =
        if mods.iter().any(|item| !item.root_loader) || fs::symlink_metadata(&mods_dir).is_ok() {
            mods_dir.as_path()
        } else {
            root.as_path()
        };
    let _guard = core::lock_installation_directory(&root, lock_target, false)?;
    let mut captured = Vec::new();
    for item in mods {
        let ini = if let Some(path) = &item.ini_path {
            let expected_parent = if item.root_loader {
                root.as_path()
            } else {
                mods_dir.as_path()
            };
            ensure!(
                path.parent() == Some(expected_parent),
                "INI path is outside the expected installation folder."
            );
            Some(ProfileIni {
                name: path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .context("INI filename is not valid Unicode")?
                    .to_owned(),
                contents: String::from_utf8(read_ini(path)?)
                    .with_context(|| format!("INI is not valid UTF-8: {}", path.display()))?,
            })
        } else {
            None
        };
        captured.push(ProfileMod {
            dll: item.dll_name.clone(),
            enabled: item.enabled,
            root_loader: item.root_loader,
            slug: slugs
                .get(&item.dll_name.to_lowercase())
                .cloned()
                .unwrap_or_default(),
            ini,
        });
    }
    let profile = Profile {
        format: 1,
        name: name.trim().to_owned(),
        game,
        mods: captured,
    };
    serialize(&profile)?;
    Ok(profile)
}

pub fn parse(bytes: &[u8]) -> Result<Profile> {
    ensure!(
        bytes.len() as u64 <= PROFILE_LIMIT,
        "Profile exceeds the 8 MiB limit."
    );
    let profile: Profile = serde_json::from_slice(bytes).context("Invalid profile JSON")?;
    profile.validate()?;
    Ok(profile)
}

pub fn serialize(profile: &Profile) -> Result<Vec<u8>> {
    profile.validate()?;
    let bytes = serde_json::to_vec_pretty(profile)?;
    ensure!(
        bytes.len() as u64 <= PROFILE_LIMIT,
        "Profile exceeds the 8 MiB limit."
    );
    Ok(bytes)
}

pub fn read(path: &Path) -> Result<Profile> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(PROFILE_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    parse(&bytes)
}

pub fn store_path(root: &Path, game: Game) -> Result<PathBuf> {
    Ok(dirs::config_dir()
        .context("Could not locate application-data folder")?
        .join("AnthemModLoader")
        .join("profiles")
        .join(format!("{}.json", install_state_key(root, game))))
}

pub fn load_all(path: &Path) -> Result<Vec<Profile>> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("Could not open profile store {}", path.display()));
        }
    };
    let mut bytes = Vec::new();
    file.take(32 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= 32 * 1024 * 1024,
        "Profile store exceeds 32 MiB."
    );
    let profiles: Vec<Profile> = serde_json::from_slice(&bytes).context("Invalid profile store")?;
    for profile in &profiles {
        profile.validate()?;
    }
    Ok(profiles)
}

pub fn save_all(path: &Path, profiles: &[Profile]) -> Result<()> {
    for profile in profiles {
        profile.validate()?;
    }
    let bytes = serde_json::to_vec_pretty(profiles)?;
    ensure!(
        bytes.len() <= 32 * 1024 * 1024,
        "Profile store exceeds 32 MiB."
    );
    core::atomic_write(path, &bytes)
}

pub fn missing<'a>(profile: &'a Profile, installed: &[InstalledMod]) -> Vec<&'a ProfileMod> {
    profile
        .mods
        .iter()
        .filter(|item| {
            !installed.iter().any(|mod_info| {
                item.root_loader == mod_info.root_loader
                    && item.dll.eq_ignore_ascii_case(&mod_info.dll_name)
            })
        })
        .collect()
}

pub fn apply(
    root: &Path,
    game: Game,
    profile: &Profile,
    installed: &[InstalledMod],
) -> Result<Vec<String>> {
    profile.validate()?;
    ensure!(profile.game == game, "Profile is for a different game.");
    let root = root
        .canonicalize()
        .context("Could not resolve Azimuth folder")?;
    let root = root.as_path();
    let mods_dir = root.join(game.mods_folder());
    let lock_target = if installed.iter().any(|item| !item.root_loader)
        || fs::symlink_metadata(&mods_dir).is_ok()
    {
        mods_dir.as_path()
    } else {
        root
    };
    let _guard = core::lock_installation_directory(root, lock_target, false)?;
    let mut states = Vec::new();
    let mut ini_changes = Vec::new();
    let mut warnings = Vec::new();
    for item in installed {
        let selected = profile.mods.iter().find(|saved| {
            saved.root_loader == item.root_loader && saved.dll.eq_ignore_ascii_case(&item.dll_name)
        });
        if !item.root_loader {
            states.push((
                item.dll_name.clone(),
                selected.is_some_and(|saved| saved.enabled),
            ));
        }
        if let Some(ini) = selected.and_then(|saved| saved.ini.as_ref()) {
            let expected_parent = if item.root_loader {
                root.to_path_buf()
            } else {
                root.join(game.mods_folder())
            };
            let expected_name =
                if item.root_loader && item.dll_name.eq_ignore_ascii_case("winmm.dll") {
                    if game == Game::Fh3 {
                        "FH3_ExtraOptions.ini".to_owned()
                    } else {
                        "FH2_ExtraOptions.ini".to_owned()
                    }
                } else {
                    format!(
                        "{}.ini",
                        Path::new(&item.dll_name)
                            .file_stem()
                            .context("DLL has no filename")?
                            .to_string_lossy()
                    )
                };
            if !expected_name.eq_ignore_ascii_case(&ini.name) {
                warnings.push(format!("INI name does not match {}", item.dll_name));
                continue;
            }
            let path = item
                .ini_path
                .clone()
                .unwrap_or_else(|| expected_parent.join(&ini.name));
            {
                ensure!(
                    path.parent() == Some(expected_parent.as_path()),
                    "INI path is outside the expected installation folder."
                );
                let original = match fs::symlink_metadata(&path) {
                    Ok(_) => Some(read_ini(&path)?),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                    Err(error) => {
                        return Err(error)
                            .with_context(|| format!("Could not inspect {}", path.display()));
                    }
                };
                ini_changes.push((path, original, ini.contents.as_bytes().to_vec()));
            }
        }
    }
    let mut written = 0usize;
    let result = (|| -> Result<()> {
        for (path, _, contents) in &ini_changes {
            core::atomic_write(path, contents)?;
            written += 1;
        }
        if !states.is_empty() {
            core::set_mod_states(root, &root.join(game.mods_folder()), &states)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        let mut rollback_errors = Vec::new();
        for (path, original, _) in ini_changes[..written].iter().rev() {
            let result = if let Some(original) = original {
                core::atomic_write(path, original)
            } else {
                fs::remove_file(path).map_err(anyhow::Error::from)
            };
            if let Err(rollback) = result {
                rollback_errors.push(format!("{}: {rollback:#}", path.display()));
            }
        }
        if !rollback_errors.is_empty() {
            return Err(error.context(format!(
                "Could not restore INIs: {}",
                rollback_errors.join("; ")
            )));
        }
        return Err(error);
    }
    Ok(warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_round_trip_restores_ini_and_disables_unlisted_mods() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mods_dir = root.join("fh2-mods");
        fs::create_dir(&mods_dir).unwrap();
        fs::write(mods_dir.join("one.dll"), b"dll").unwrap();
        fs::write(mods_dir.join("one.ini"), "[settings]\nvalue=original\n").unwrap();
        let initial = core::list_installed_mods(root, Game::Fh2).unwrap();
        let profile = capture("Driving", root, Game::Fh2, &initial, &BTreeMap::new()).unwrap();
        let imported = parse(&serialize(&profile).unwrap()).unwrap();
        fs::write(mods_dir.join("one.ini"), "[settings]\nvalue=changed\n").unwrap();
        fs::write(mods_dir.join("two.dll"), b"dll").unwrap();
        let current = core::list_installed_mods(root, Game::Fh2).unwrap();
        assert!(
            apply(root, Game::Fh2, &imported, &current)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            fs::read_to_string(mods_dir.join("one.ini")).unwrap(),
            "[settings]\nvalue=original\n"
        );
        let states = core::list_installed_mods(root, Game::Fh2).unwrap();
        assert!(
            states
                .iter()
                .find(|item| item.dll_name == "one.dll")
                .unwrap()
                .enabled
        );
        assert!(
            !states
                .iter()
                .find(|item| item.dll_name == "two.dll")
                .unwrap()
                .enabled
        );
    }

    #[test]
    fn profile_rejects_bad_names_duplicates_and_wrong_game() {
        let mut profile = Profile {
            format: 1,
            name: "Test".into(),
            game: Game::Fh2,
            mods: vec![ProfileMod {
                dll: "../bad.dll".into(),
                enabled: true,
                root_loader: false,
                slug: String::new(),
                ini: None,
            }],
        };
        assert!(serialize(&profile).is_err());
        profile.mods[0].dll = "mod.dll".into();
        profile.mods.push(profile.mods[0].clone());
        assert!(serialize(&profile).is_err());
        profile.mods.pop();
        let root = tempfile::tempdir().unwrap();
        assert!(apply(root.path(), Game::Fh3, &profile, &[]).is_err());
    }

    #[test]
    fn missing_profile_mods_are_reported_without_installing_them() {
        let profile = Profile {
            format: 1,
            name: "Shared".into(),
            game: Game::Fh2,
            mods: vec![ProfileMod {
                dll: "missing.dll".into(),
                enabled: true,
                root_loader: false,
                slug: "missing-mod".into(),
                ini: None,
            }],
        };
        assert_eq!(missing(&profile, &[])[0].dll, "missing.dll");
    }

    #[test]
    fn profile_restores_a_missing_ini_for_an_installed_mod() {
        let temp = tempfile::tempdir().unwrap();
        let mods = temp.path().join("fh2-mods");
        fs::create_dir(&mods).unwrap();
        fs::write(mods.join("sample.dll"), b"dll").unwrap();
        fs::write(mods.join("sample.ini"), "saved=1").unwrap();
        let initial = core::list_installed_mods(temp.path(), Game::Fh2).unwrap();
        let profile = capture("Saved", temp.path(), Game::Fh2, &initial, &BTreeMap::new()).unwrap();
        fs::remove_file(mods.join("sample.ini")).unwrap();
        let installed = core::list_installed_mods(temp.path(), Game::Fh2).unwrap();
        apply(temp.path(), Game::Fh2, &profile, &installed).unwrap();
        assert_eq!(
            fs::read_to_string(mods.join("sample.ini")).unwrap(),
            "saved=1"
        );
    }

    #[test]
    fn profile_storage_is_separate_for_games_and_installations() {
        let one = Path::new(r"C:\Games\One");
        let two = Path::new(r"C:\Games\Two");
        assert_ne!(
            store_path(one, Game::Fh2).unwrap(),
            store_path(two, Game::Fh2).unwrap()
        );
        assert_ne!(
            store_path(one, Game::Fh2).unwrap(),
            store_path(one, Game::Fh3).unwrap()
        );
    }
}
