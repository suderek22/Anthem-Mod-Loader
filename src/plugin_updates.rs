use crate::plugins::{self, Metadata};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek};
use std::path::{Component, Path, PathBuf};
use zip::ZipArchive;

const MANAGED_FILE: &str = ".anthem-plugin-files.json";
pub(crate) const ENTRY_LIMIT: usize = 4096;
pub(crate) const EXPANDED_LIMIT: u64 = 512 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
struct Pending {
    folder: String,
    metadata: Metadata,
    version: String,
    original_dll: String,
    files: BTreeMap<String, String>,
}

fn updates_dir(plugins_dir: &Path) -> Result<PathBuf> {
    Ok(plugins_dir
        .parent()
        .context("Plugins folder has no parent")?
        .join("plugin-updates"))
}

pub(crate) fn regular_metadata(path: &Path) -> Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("Could not inspect {}", path.display()))?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            metadata.file_attributes() & 0x400 == 0,
            "Plugin update paths cannot contain links or junctions: {}",
            path.display()
        );
    }
    ensure!(
        !metadata.file_type().is_symlink(),
        "Plugin update paths cannot contain symbolic links: {}",
        path.display()
    );
    Ok(metadata)
}

pub(crate) fn safe_name(value: &str) -> Result<String> {
    let value = value.replace('\\', "/");
    ensure!(
        !value.is_empty()
            && value.len() <= 1024
            && !value.starts_with('/')
            && !value.ends_with('/'),
        "Invalid plugin package path: {value}"
    );
    let mut parts = Vec::new();
    for part in value.split('/') {
        let upper = part
            .split('.')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (upper.len() == 4
                && (upper.starts_with("COM") || upper.starts_with("LPT"))
                && matches!(upper.as_bytes()[3], b'1'..=b'9'));
        ensure!(
            !part.is_empty()
                && part.len() <= 255
                && part != "."
                && part != ".."
                && !part.ends_with(['.', ' '])
                && !part
                    .chars()
                    .any(|c| c.is_control() || "<>:\"|?*".contains(c))
                && !reserved,
            "Unsafe plugin package path: {value}"
        );
        parts.push(part);
        ensure!(parts.len() <= 64, "Plugin package path is too deep");
    }
    Ok(parts.join("/"))
}

pub(crate) fn folder_name(value: &str) -> Result<()> {
    ensure!(
        Path::new(value).components().count() == 1
            && matches!(
                Path::new(value).components().next(),
                Some(Component::Normal(_))
            )
            && safe_name(value)? == value
            && !value.contains('/'),
        "Invalid plugin folder name"
    );
    Ok(())
}

pub(crate) fn digest_file(path: &Path) -> Result<String> {
    let metadata = regular_metadata(path)?;
    ensure!(metadata.is_file(), "{} is not a file", path.display());
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn copy_tree(source: &Path, destination: &Path, depth: usize) -> Result<()> {
    ensure!(depth <= 128, "Plugin folder nesting is too deep to update");
    ensure!(
        regular_metadata(source)?.is_dir(),
        "Plugin path is not a directory"
    );
    fs::create_dir(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let from = entry.path();
        let to = destination.join(entry.file_name());
        let metadata = regular_metadata(&from)?;
        if metadata.is_dir() {
            copy_tree(&from, &to, depth + 1)?;
        } else {
            ensure!(
                metadata.is_file(),
                "Unsupported plugin file {}",
                from.display()
            );
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

fn read_pending(path: &Path) -> Result<Pending> {
    let file = path.join("pending.json");
    let metadata = regular_metadata(&file)?;
    ensure!(
        metadata.is_file() && metadata.len() <= 1024 * 1024,
        "Invalid plugin update metadata"
    );
    let mut bytes = Vec::new();
    File::open(file)?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 1024 * 1024,
        "Plugin update metadata is too large"
    );
    let pending: Pending = serde_json::from_slice(&bytes)?;
    folder_name(&pending.folder)?;
    ensure!(
        !pending.metadata.id.is_empty()
            && pending.metadata.id.len() <= 64
            && pending
                .metadata
                .id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'),
        "Invalid staged plugin ID"
    );
    ensure!(
        !pending.files.is_empty() && pending.files.len() <= ENTRY_LIMIT,
        "Invalid staged plugin file list"
    );
    let mut names = HashSet::new();
    for name in pending.files.keys() {
        ensure!(safe_name(name)? == *name, "Invalid staged plugin path");
        ensure!(
            !name.eq_ignore_ascii_case(MANAGED_FILE) && names.insert(name.to_lowercase()),
            "Conflicting staged plugin paths"
        );
    }
    ensure!(
        pending.files.contains_key("plugin.dll"),
        "Staged plugin has no plugin.dll"
    );
    Ok(pending)
}

pub fn stage_archive(
    plugins_dir: &Path,
    folder: &str,
    metadata: &Metadata,
    version: &str,
    archive: impl Read + Seek,
) -> Result<()> {
    folder_name(folder)?;
    let source = plugins_dir.join(folder);
    ensure!(
        regular_metadata(&source)?.is_dir(),
        "Plugin folder is unavailable"
    );
    let original_dll = digest_file(&source.join("plugin.dll"))?;
    let root = updates_dir(plugins_dir)?;
    fs::create_dir_all(&root)?;
    ensure!(
        regular_metadata(&root)?.is_dir(),
        "Update folder is unavailable"
    );
    let destination = root.join(&metadata.id);
    ensure!(!destination.exists(), "A plugin update is already staged");
    let temp = tempfile::Builder::new()
        .prefix(".staging-")
        .tempdir_in(&root)?;
    let payload = temp.path().join("payload");
    fs::create_dir(&payload)?;
    let mut zip = ZipArchive::new(archive).context("Invalid plugin ZIP archive")?;
    ensure!(
        zip.len() <= ENTRY_LIMIT,
        "Plugin archive has too many entries"
    );
    let mut files = BTreeMap::new();
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        if entry.is_dir() {
            continue;
        }
        ensure!(
            !entry
                .unix_mode()
                .is_some_and(|mode| mode & 0o170000 == 0o120000),
            "Plugin archives cannot contain symbolic links"
        );
        let name = safe_name(entry.name())?;
        ensure!(
            !name.eq_ignore_ascii_case(MANAGED_FILE) && seen.insert(name.to_lowercase()),
            "Plugin archive contains duplicate or reserved paths: {name}"
        );
        total = total
            .checked_add(entry.size())
            .context("Plugin archive is too large")?;
        ensure!(
            total <= EXPANDED_LIMIT,
            "Plugin archive expands beyond 512 MiB"
        );
        let target = payload.join(&name);
        fs::create_dir_all(target.parent().context("Plugin file has no parent")?)?;
        let mut output = File::create(&target)?;
        let copied = std::io::copy(&mut entry.by_ref().take(EXPANDED_LIMIT + 1), &mut output)?;
        ensure!(
            copied == entry.size(),
            "Plugin archive entry has an invalid size"
        );
        output.sync_all()?;
        files.insert(name, digest_file(&target)?);
    }
    ensure!(
        files.contains_key("plugin.dll"),
        "Plugin release ZIP must contain plugin.dll at its root"
    );
    let pending = Pending {
        folder: folder.to_owned(),
        metadata: metadata.clone(),
        version: version.to_owned(),
        original_dll,
        files,
    };
    fs::write(
        temp.path().join("pending.json"),
        serde_json::to_vec(&pending)?,
    )?;
    read_pending(temp.path())?;
    fs::rename(temp.path(), &destination).context("Could not stage plugin update")?;
    Ok(())
}

pub fn stage_release(
    plugins_dir: &Path,
    folder: &str,
    metadata: &Metadata,
    update: &crate::github::ReleaseUpdate,
) -> Result<()> {
    ensure!(
        update.repository.eq_ignore_ascii_case(&metadata.repository),
        "Plugin update repository does not match the installed plugin"
    );
    crate::github::validate_release_repository(&update.download_url, &metadata.repository)?;
    let mut archive = tempfile::tempfile()?;
    crate::github::download_release(update, &mut archive)?;
    archive.rewind()?;
    stage_archive(plugins_dir, folder, metadata, &update.version, archive)
}

fn remove_generated(path: &Path) -> Result<()> {
    if path.exists() {
        ensure!(
            regular_metadata(path)?.is_dir(),
            "Invalid generated update folder"
        );
        fs::remove_dir_all(path)?;
    }
    Ok(())
}

fn archive_snapshot(root: &Path, path: &Path, id: &str, name: &str) -> Result<()> {
    let backups = root
        .parent()
        .context("Plugins folder has no parent")?
        .join("plugin-update-backups");
    fs::create_dir_all(&backups)?;
    ensure!(
        regular_metadata(&backups)?.is_dir(),
        "Invalid plugin backup folder"
    );
    let plugin_backups = backups.join(id);
    fs::create_dir_all(&plugin_backups)?;
    ensure!(
        regular_metadata(&plugin_backups)?.is_dir(),
        "Invalid plugin backup folder"
    );
    let destination = tempfile::Builder::new()
        .prefix("backup-")
        .tempdir_in(&plugin_backups)?
        .keep()
        .join(name);
    fs::rename(path.join(name), destination).context("Could not preserve plugin recovery files")?;
    Ok(())
}

fn verify_installed(root: &Path, pending: &Pending) -> Result<()> {
    let destination = root.join(&pending.folder);
    for (name, expected) in &pending.files {
        ensure!(
            digest_file(&destination.join(name))? == *expected,
            "An interrupted update needs manual recovery; its backup was preserved"
        );
    }
    Ok(())
}

fn restore_interrupted(root: &Path, path: &Path, pending: &Pending) -> Result<bool> {
    let destination = root.join(&pending.folder);
    let backup = path.join("backup");
    if !backup.exists() {
        return Ok(false);
    }
    ensure!(regular_metadata(&backup)?.is_dir(), "Invalid plugin backup");
    if !destination.exists() {
        fs::rename(&backup, &destination).context("Could not restore the plugin backup")?;
        bail!("An interrupted update was rolled back; restart to retry it");
    }
    if let Err(error) = verify_installed(root, pending) {
        let failed = path.join("failed");
        ensure!(
            !failed.exists(),
            "A previous failed plugin update needs manual recovery"
        );
        fs::rename(&destination, &failed).context("Could not preserve the failed plugin update")?;
        if let Err(restore_error) = fs::rename(&backup, &destination) {
            let rollback = fs::rename(&failed, &destination);
            bail!(
                "Could not restore the plugin backup: {restore_error}; failed update restoration: {rollback:?}"
            );
        }
        archive_snapshot(root, path, &pending.metadata.id, "failed")?;
        bail!("Damaged plugin update was rolled back: {error:#}");
    }
    crate::core::atomic_write(&path.join("committed"), b"installed")?;
    archive_snapshot(root, path, &pending.metadata.id, "backup")?;
    Ok(true)
}

pub(crate) fn validate_candidate_identity(
    directory: &Path,
    id: &str,
    repository: &str,
    version: &str,
) -> Result<()> {
    let candidate = plugins::load(directory).context("Could not validate updated plugin")?;
    ensure!(
        candidate.metadata.id == id
            && candidate
                .metadata
                .repository
                .eq_ignore_ascii_case(repository)
            && candidate.metadata.version.trim_start_matches(['v', 'V'])
                == version.trim_start_matches(['v', 'V']),
        "Updated plugin identity, repository or version does not match the release"
    );
    Ok(())
}

#[cfg(test)]
fn validate_candidate(directory: &Path, pending: &Pending) -> Result<()> {
    validate_candidate_identity(
        directory,
        &pending.metadata.id,
        &pending.metadata.repository,
        &pending.version,
    )
}

#[cfg(not(test))]
fn validate_candidate(directory: &Path, pending: &Pending) -> Result<()> {
    validate_candidate_subprocess(&std::env::current_exe()?, directory, pending)
}

#[cfg(any(not(test), windows))]
fn validate_candidate_subprocess(
    executable: &Path,
    directory: &Path,
    pending: &Pending,
) -> Result<()> {
    use std::time::{Duration, Instant};
    let mut diagnostics = tempfile::tempfile()?;
    let mut child = std::process::Command::new(executable)
        .arg("--validate-plugin")
        .arg(directory)
        .arg(&pending.metadata.id)
        .arg(&pending.metadata.repository)
        .arg(&pending.version)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::from(diagnostics.try_clone()?))
        .spawn()
        .context("Could not start plugin validation")?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                diagnostics.rewind()?;
                let mut error = String::new();
                diagnostics.take(4096).read_to_string(&mut error)?;
                if error.trim().is_empty() {
                    bail!("Updated plugin failed validation (exit status {status})");
                }
                bail!("Updated plugin failed validation: {}", error.trim());
            }
            return Ok(());
        }
        if Instant::now() >= deadline {
            child
                .kill()
                .context("Could not stop timed-out plugin validation")?;
            child
                .wait()
                .context("Could not reap plugin validation process")?;
            bail!("Plugin validation timed out");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn apply_one(root: &Path, path: &Path, pending: &Pending) -> Result<bool> {
    if restore_interrupted(root, path, pending)? {
        return Ok(true);
    }
    let original = root.join(&pending.folder);
    ensure!(
        regular_metadata(&original)?.is_dir(),
        "Plugin folder is unavailable"
    );
    ensure!(
        digest_file(&original.join("plugin.dll"))? == pending.original_dll,
        "The installed plugin changed after this update was staged"
    );
    let prepared = path.join("prepared");
    remove_generated(&prepared)?;
    copy_tree(&original, &prepared, 0)?;
    let managed_path = prepared.join(MANAGED_FILE);
    let mut managed: BTreeMap<String, String> = if managed_path.exists() {
        let metadata = regular_metadata(&managed_path)?;
        ensure!(
            metadata.is_file() && metadata.len() <= 1024 * 1024,
            "Plugin file manifest is too large"
        );
        let mut bytes = Vec::new();
        File::open(&managed_path)?
            .take(1024 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= 1024 * 1024,
            "Plugin file manifest is too large"
        );
        serde_json::from_slice(&bytes).context("Invalid plugin file manifest")?
    } else {
        BTreeMap::new()
    };
    for (name, expected) in &pending.files {
        let source = path.join("payload").join(name);
        ensure!(
            digest_file(&source)? == *expected,
            "Staged plugin file changed: {name}"
        );
        let target = prepared.join(name);
        if target.exists() && name != "plugin.dll" {
            let previous = managed
                .get(name)
                .context(format!("Update would overwrite an unmanaged file: {name}"))?;
            ensure!(
                digest_file(&target)? == *previous,
                "Update would overwrite a modified plugin file: {name}"
            );
        }
        fs::create_dir_all(target.parent().context("Plugin file has no parent")?)?;
        fs::copy(&source, &target)?;
        managed.insert(name.clone(), expected.clone());
    }
    crate::core::atomic_write(&managed_path, &serde_json::to_vec(&managed)?)?;
    validate_candidate(&prepared, pending)?;
    let backup = path.join("backup");
    fs::rename(&original, &backup).context("Could not back up installed plugin")?;
    if let Err(error) = fs::rename(&prepared, &original) {
        fs::rename(&backup, &original)
            .context("Could not restore plugin after installation failed")?;
        return Err(error).context("Could not install staged plugin update");
    }
    crate::core::atomic_write(&path.join("committed"), b"installed")?;
    archive_snapshot(root, path, &pending.metadata.id, "backup")?;
    Ok(true)
}

pub fn apply_staged(plugins_dir: &Path, disabled: &HashSet<String>) -> Vec<String> {
    let mut errors = Vec::new();
    let root = match updates_dir(plugins_dir) {
        Ok(root) => root,
        Err(error) => return vec![format!("Could not locate plugin updates: {error:#}")],
    };
    if !root.exists() {
        return errors;
    }
    let entries = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) => return vec![format!("Could not read plugin updates: {error}")],
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                errors.push(format!("Could not read plugin update: {error}"));
                continue;
            }
        };
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with(".staging-") {
            continue;
        }
        let result = (|| -> Result<()> {
            ensure!(regular_metadata(&path)?.is_dir(), "Invalid update folder");
            let pending = read_pending(&path)?;
            ensure!(
                entry.file_name().to_string_lossy() == pending.metadata.id,
                "Plugin update ID does not match its folder"
            );
            if path.join("failed").exists() {
                let destination = plugins_dir.join(&pending.folder);
                let backup = path.join("backup");
                if backup.exists() && !destination.exists() {
                    fs::rename(&backup, &destination)
                        .context("Could not restore the plugin backup")?;
                }
                ensure!(
                    destination.exists() && !backup.exists(),
                    "Interrupted plugin update needs manual recovery"
                );
                archive_snapshot(plugins_dir, &path, &pending.metadata.id, "failed")?;
                bail!("An interrupted update was rolled back; restart to retry it");
            }
            if path.join("backup").exists() {
                if restore_interrupted(plugins_dir, &path, &pending)? {
                    remove_generated(&path)?;
                }
            } else if path.join("committed").is_file() {
                verify_installed(plugins_dir, &pending)?;
                remove_generated(&path)?;
            } else if !disabled.contains(&pending.folder)
                && apply_one(plugins_dir, &path, &pending)?
            {
                remove_generated(&path)?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            errors.push(format!("Plugin update {}: {error:#}", path.display()));
        }
    }
    errors
}

pub fn staged_ids(plugins_dir: &Path) -> Result<HashSet<String>> {
    let root = updates_dir(plugins_dir)?;
    if !root.exists() {
        return Ok(HashSet::new());
    }
    let mut ids = HashSet::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(".staging-") {
            continue;
        }
        let path = entry.path();
        ensure!(regular_metadata(&path)?.is_dir(), "Invalid update folder");
        let pending = read_pending(&path)?;
        ensure!(
            entry.file_name().to_string_lossy() == pending.metadata.id,
            "Plugin update ID does not match its folder"
        );
        ids.insert(pending.metadata.id);
    }
    Ok(ids)
}

pub fn discard_staged(plugins_dir: &Path, id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'),
        "Invalid plugin ID"
    );
    let path = updates_dir(plugins_dir)?.join(id);
    ensure!(
        regular_metadata(&path)?.is_dir(),
        "Plugin update is unavailable"
    );
    let pending = read_pending(&path)?;
    ensure!(pending.metadata.id == id, "Plugin update ID does not match");
    ensure!(
        !path.join("backup").exists()
            && !path.join("failed").exists()
            && !path.join("committed").exists(),
        "This update requires recovery and cannot be discarded"
    );
    remove_generated(&path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    use zip::write::SimpleFileOptions;

    fn metadata() -> Metadata {
        Metadata {
            id: "hello-plugin".into(),
            name: "Hello Plugin".into(),
            author: "Example".into(),
            version: "0.9.0".into(),
            repository: "example/hello-plugin".into(),
            description: "Example".into(),
        }
    }

    fn archive(files: &[(&str, &[u8])]) -> Cursor<Vec<u8>> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, contents) in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(contents).unwrap();
        }
        let mut result = zip.finish().unwrap();
        result.rewind().unwrap();
        result
    }

    fn setup() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("plugins");
        fs::create_dir_all(root.join("hello")).unwrap();
        fs::write(root.join("hello").join("plugin.dll"), b"old dll").unwrap();
        (temp, root)
    }

    #[test]
    fn rejects_unsafe_or_ambiguous_archives_without_staging() {
        let (_temp, root) = setup();
        for bad in [
            "../escape",
            "C:/escape",
            "resources/CON.txt",
            "resources/file:stream",
            ".anthem-plugin-files.json",
        ] {
            let zip = archive(&[("plugin.dll", b"new"), (bad, b"bad")]);
            assert!(stage_archive(&root, "hello", &metadata(), "1.0", zip).is_err());
            assert!(!updates_dir(&root).unwrap().join("hello-plugin").exists());
        }
        let zip = archive(&[("plugin.dll", b"new"), ("PLUGIN.DLL", b"duplicate")]);
        assert!(stage_archive(&root, "hello", &metadata(), "1.0", zip).is_err());
        assert_eq!(
            fs::read(root.join("hello").join("plugin.dll")).unwrap(),
            b"old dll"
        );
    }

    #[test]
    fn failed_validation_and_unmanaged_files_leave_original_untouched() {
        let (_temp, root) = setup();
        fs::write(root.join("hello").join("user.ini"), b"user settings").unwrap();
        let zip = archive(&[("plugin.dll", b"invalid"), ("user.ini", b"overwrite")]);
        stage_archive(&root, "hello", &metadata(), "1.0", zip).unwrap();
        let errors = apply_staged(&root, &HashSet::new());
        assert!(errors.iter().any(|error| error.contains("unmanaged")));
        assert_eq!(
            fs::read(root.join("hello").join("user.ini")).unwrap(),
            b"user settings"
        );
        assert_eq!(
            fs::read(root.join("hello").join("plugin.dll")).unwrap(),
            b"old dll"
        );
        assert!(staged_ids(&root).unwrap().contains("hello-plugin"));
        discard_staged(&root, "hello-plugin").unwrap();
        assert!(staged_ids(&root).unwrap().is_empty());
    }

    #[test]
    fn interrupted_swap_restores_original_and_disabled_update_is_deferred() {
        let (_temp, root) = setup();
        let zip = archive(&[("plugin.dll", b"new dll")]);
        stage_archive(&root, "hello", &metadata(), "1.0", zip).unwrap();
        assert!(apply_staged(&root, &HashSet::from(["hello".into()])).is_empty());
        let pending = updates_dir(&root).unwrap().join("hello-plugin");
        fs::rename(root.join("hello"), pending.join("backup")).unwrap();
        assert!(discard_staged(&root, "hello-plugin").is_err());
        let errors = apply_staged(&root, &HashSet::from(["hello".into()]));
        assert!(errors.iter().any(|error| error.contains("rolled back")));
        assert_eq!(
            fs::read(root.join("hello").join("plugin.dll")).unwrap(),
            b"old dll"
        );
    }

    #[test]
    fn interrupted_final_cleanup_finishes_without_reinstalling() {
        let (_temp, root) = setup();
        let zip = archive(&[("plugin.dll", b"new dll")]);
        stage_archive(&root, "hello", &metadata(), "1.0", zip).unwrap();
        let pending = updates_dir(&root).unwrap().join("hello-plugin");
        fs::write(root.join("hello").join("plugin.dll"), b"new dll").unwrap();
        fs::write(pending.join("committed"), b"installed").unwrap();
        assert!(apply_staged(&root, &HashSet::new()).is_empty());
        assert!(staged_ids(&root).unwrap().is_empty());
        assert_eq!(
            fs::read(root.join("hello").join("plugin.dll")).unwrap(),
            b"new dll"
        );
    }

    #[test]
    fn interrupted_swap_preserves_backup_if_new_files_are_damaged() {
        let (_temp, root) = setup();
        let zip = archive(&[("plugin.dll", b"new dll"), ("resource.txt", b"correct")]);
        stage_archive(&root, "hello", &metadata(), "1.0", zip).unwrap();
        let pending = updates_dir(&root).unwrap().join("hello-plugin");
        fs::rename(root.join("hello"), pending.join("backup")).unwrap();
        fs::create_dir(root.join("hello")).unwrap();
        fs::write(root.join("hello").join("plugin.dll"), b"new dll").unwrap();
        fs::write(root.join("hello").join("resource.txt"), b"damaged").unwrap();
        let errors = apply_staged(&root, &HashSet::new());
        assert!(errors.iter().any(|error| error.contains("rolled back")));
        assert_eq!(
            fs::read(root.join("hello").join("plugin.dll")).unwrap(),
            b"old dll"
        );
        let backups = root
            .parent()
            .unwrap()
            .join("plugin-update-backups")
            .join("hello-plugin");
        let failed = fs::read_dir(backups)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(
            fs::read(failed.join("failed").join("resource.txt")).unwrap(),
            b"damaged"
        );
        discard_staged(&root, "hello-plugin").unwrap();
    }

    #[test]
    #[cfg(windows)]
    #[ignore = "requires a separately built Hello Plugin DLL and launcher executable"]
    fn validates_plugin_in_separate_launcher_process() {
        let directory = PathBuf::from(std::env::var_os("ANTHEM_TEST_PLUGIN_DIR").unwrap());
        let executable = PathBuf::from(std::env::var_os("ANTHEM_TEST_HOST_EXE").unwrap());
        let mut pending = Pending {
            folder: "hello".into(),
            metadata: metadata(),
            version: "1.0.0".into(),
            original_dll: String::new(),
            files: BTreeMap::new(),
        };
        validate_candidate_subprocess(&executable, &directory, &pending).unwrap();
        pending.metadata.id = "wrong-id".into();
        let error = validate_candidate_subprocess(&executable, &directory, &pending)
            .unwrap_err()
            .to_string();
        assert!(error.contains("identity"), "{error}");
    }

    #[test]
    #[ignore = "requires a separately built Hello Plugin DLL"]
    fn rejects_release_version_mismatch_before_replacing_plugin() {
        let (_temp, root) = setup();
        let dll = fs::read(
            PathBuf::from(std::env::var_os("ANTHEM_TEST_PLUGIN_DIR").unwrap()).join("plugin.dll"),
        )
        .unwrap();
        stage_archive(
            &root,
            "hello",
            &metadata(),
            "2.0.0",
            archive(&[("plugin.dll", &dll)]),
        )
        .unwrap();
        let errors = apply_staged(&root, &HashSet::new());
        assert!(errors.iter().any(|error| error.contains("does not match")));
        assert_eq!(
            fs::read(root.join("hello").join("plugin.dll")).unwrap(),
            b"old dll"
        );
    }

    #[test]
    #[ignore = "requires a separately built Hello Plugin DLL"]
    fn installs_verified_update_and_preserves_user_files() {
        let (_temp, root) = setup();
        fs::write(root.join("hello").join("settings.ini"), b"user settings").unwrap();
        let dll = fs::read(
            PathBuf::from(std::env::var_os("ANTHEM_TEST_PLUGIN_DIR").unwrap()).join("plugin.dll"),
        )
        .unwrap();
        let zip = archive(&[
            ("plugin.dll", &dll),
            ("resources/data.txt", b"new resource"),
        ]);
        stage_archive(&root, "hello", &metadata(), "1.0.0", zip).unwrap();
        assert!(apply_staged(&root, &HashSet::new()).is_empty());
        assert_eq!(
            fs::read(root.join("hello").join("plugin.dll")).unwrap(),
            dll
        );
        assert_eq!(
            fs::read(root.join("hello").join("settings.ini")).unwrap(),
            b"user settings"
        );
        assert_eq!(
            fs::read(root.join("hello").join("resources/data.txt")).unwrap(),
            b"new resource"
        );
        assert!(staged_ids(&root).unwrap().is_empty());
        let backups = root
            .parent()
            .unwrap()
            .join("plugin-update-backups")
            .join("hello-plugin");
        let backup = fs::read_dir(backups)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(
            fs::read(backup.join("backup").join("settings.ini")).unwrap(),
            b"user settings"
        );

        fs::write(root.join("hello").join("resources/data.txt"), b"user edit").unwrap();
        let zip = archive(&[("plugin.dll", &dll), ("resources/data.txt", b"replacement")]);
        stage_archive(&root, "hello", &metadata(), "1.0.0", zip).unwrap();
        let errors = apply_staged(&root, &HashSet::new());
        assert!(
            errors
                .iter()
                .any(|error| error.contains("modified plugin file"))
        );
        assert_eq!(
            fs::read(root.join("hello").join("resources/data.txt")).unwrap(),
            b"user edit"
        );
    }
}
