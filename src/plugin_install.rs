use crate::plugin_updates::{self, ENTRY_LIMIT, EXPANDED_LIMIT};
use crate::plugins::Metadata;
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use zip::ZipArchive;

fn copy_file(mut input: impl Read, target: &Path, expected: u64, total: &mut u64) -> Result<()> {
    *total = total
        .checked_add(expected)
        .context("Plugin package is too large")?;
    ensure!(*total <= EXPANDED_LIMIT, "Plugin package exceeds 512 MiB");
    fs::create_dir_all(target.parent().context("Plugin file has no parent")?)?;
    let mut output = File::create(target)?;
    let copied = std::io::copy(&mut input.by_ref().take(expected + 1), &mut output)?;
    ensure!(copied == expected, "Plugin package file size changed");
    output.sync_all()?;
    Ok(())
}

fn package_path(name: &str, seen: &mut HashSet<String>) -> Result<String> {
    let name = plugin_updates::safe_name(name)?;
    ensure!(
        !name
            .split('/')
            .any(|part| part.eq_ignore_ascii_case(".anthem-plugin-files.json"))
            && seen.insert(name.to_lowercase()),
        "Plugin package contains duplicate or reserved paths: {name}"
    );
    Ok(name)
}

fn extract_zip(source: impl Read + Seek, payload: &Path) -> Result<()> {
    let mut zip = ZipArchive::new(source).context("Invalid plugin ZIP archive")?;
    ensure!(
        zip.len() <= ENTRY_LIMIT,
        "Plugin archive has too many entries"
    );
    let mut seen = HashSet::new();
    let mut total = 0;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        ensure!(
            !entry
                .unix_mode()
                .is_some_and(|mode| mode & 0o170000 == 0o120000),
            "Plugin archives cannot contain symbolic links"
        );
        if entry.is_dir() {
            let name = package_path(entry.name().trim_end_matches(['/', '\\']), &mut seen)?;
            fs::create_dir_all(payload.join(name))?;
            continue;
        }
        let name = package_path(entry.name(), &mut seen)?;
        let size = entry.size();
        copy_file(&mut entry, &payload.join(name), size, &mut total)?;
    }
    Ok(())
}

fn copy_folder(
    source: &Path,
    destination: &Path,
    relative: &Path,
    seen: &mut HashSet<String>,
    count: &mut usize,
    total: &mut u64,
) -> Result<()> {
    ensure!(
        relative.components().count() <= 64,
        "Plugin folder is too deep"
    );
    ensure!(
        plugin_updates::regular_metadata(source)?.is_dir(),
        "Plugin source is not a directory"
    );
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        *count += 1;
        ensure!(*count <= ENTRY_LIMIT, "Plugin folder has too many entries");
        let path = entry.path();
        let rel = relative.join(entry.file_name());
        let name = rel.to_str().context("Plugin path is not UTF-8")?;
        let metadata = plugin_updates::regular_metadata(&path)?;
        if metadata.is_dir() {
            let name = package_path(name, seen)?;
            fs::create_dir_all(destination.join(name))?;
            copy_folder(&path, destination, &rel, seen, count, total)?;
        } else {
            ensure!(metadata.is_file(), "Unsupported plugin file");
            let name = package_path(name, seen)?;
            copy_file(
                File::open(&path)?,
                &destination.join(name),
                metadata.len(),
                total,
            )?;
        }
    }
    Ok(())
}

fn package_root(payload: &Path) -> Result<PathBuf> {
    if payload.join("plugin.dll").is_file() {
        return Ok(payload.to_owned());
    }
    let entries = fs::read_dir(payload)?.collect::<std::io::Result<Vec<_>>>()?;
    ensure!(
        entries.len() == 1,
        "Plugin package must contain plugin.dll at its root"
    );
    let root = entries[0].path();
    ensure!(
        plugin_updates::regular_metadata(&root)?.is_dir() && root.join("plugin.dll").is_file(),
        "Plugin package must contain plugin.dll at its root or in one enclosing folder"
    );
    Ok(root)
}

fn inspect_in_subprocess(directory: &Path, scratch: &Path) -> Result<Metadata> {
    inspect_with_executable(&std::env::current_exe()?, directory, scratch)
}

fn inspect_with_executable(
    executable: &Path,
    directory: &Path,
    scratch: &Path,
) -> Result<Metadata> {
    let output = scratch.join("plugin-metadata.json");
    let mut diagnostics = tempfile::tempfile()?;
    let mut child = std::process::Command::new(executable)
        .arg("--inspect-plugin")
        .arg(directory)
        .arg(&output)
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
                bail!("Plugin validation failed ({status}): {}", error.trim());
            }
            let data = fs::read(&output).context("Plugin validation returned no metadata")?;
            ensure!(data.len() <= 1024 * 1024, "Plugin metadata is too large");
            return serde_json::from_slice(&data).context("Invalid plugin validation metadata");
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

pub fn install(source: &Path, plugins: &Path, installed_ids: &HashSet<String>) -> Result<Metadata> {
    install_with(source, plugins, installed_ids, inspect_in_subprocess)
}

pub fn install_catalog(
    source: &Path,
    plugins: &Path,
    installed_ids: &HashSet<String>,
    repository: &str,
) -> Result<Metadata> {
    install_with_expected(
        source,
        plugins,
        installed_ids,
        Some(repository),
        inspect_in_subprocess,
    )
}

fn install_with(
    source: &Path,
    plugins: &Path,
    installed_ids: &HashSet<String>,
    inspect: impl FnOnce(&Path, &Path) -> Result<Metadata>,
) -> Result<Metadata> {
    install_with_expected(source, plugins, installed_ids, None, inspect)
}

fn install_with_expected(
    source: &Path,
    plugins: &Path,
    installed_ids: &HashSet<String>,
    repository: Option<&str>,
    inspect: impl FnOnce(&Path, &Path) -> Result<Metadata>,
) -> Result<Metadata> {
    let source_metadata = plugin_updates::regular_metadata(source)?;
    let parent = plugins.parent().context("Plugins folder has no parent")?;
    fs::create_dir_all(parent)?;
    ensure!(
        plugin_updates::regular_metadata(parent)?.is_dir(),
        "Invalid plugin data folder"
    );
    fs::create_dir_all(plugins)?;
    ensure!(
        plugin_updates::regular_metadata(plugins)?.is_dir(),
        "Invalid plugins folder"
    );
    let scratch = tempfile::Builder::new()
        .prefix(".plugin-install-")
        .tempdir_in(parent)?;
    let payload = scratch.path().join("payload");
    fs::create_dir(&payload)?;
    if source_metadata.is_dir() {
        copy_folder(
            source,
            &payload,
            Path::new(""),
            &mut HashSet::new(),
            &mut 0,
            &mut 0,
        )?;
    } else {
        ensure!(
            source_metadata.is_file()
                && source
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("zip")),
            "Drop a plugin folder or ZIP archive"
        );
        extract_zip(File::open(source)?, &payload)?;
    }
    let root = package_root(&payload)?;
    let metadata = inspect(&root, scratch.path())?;
    if let Some(repository) = repository {
        ensure!(
            crate::github::same_repository(&metadata.repository, repository),
            "Plugin package repository does not match the catalog."
        );
    }
    plugin_updates::folder_name(&metadata.id)?;
    ensure!(
        !installed_ids
            .iter()
            .any(|id| id.eq_ignore_ascii_case(&metadata.id)),
        "A plugin with this ID is already installed"
    );
    let target = plugins.join(&metadata.id);
    ensure!(
        fs::symlink_metadata(&target).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
        "Plugin destination already exists"
    );
    fs::rename(&root, &target).context("Could not install plugin folder")?;
    Ok(metadata)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn metadata() -> Metadata {
        Metadata {
            id: "example".into(),
            name: "Example".into(),
            author: "Author".into(),
            version: "1.0".into(),
            repository: String::new(),
            description: String::new(),
        }
    }

    fn zip(path: &Path, entries: &[(&str, &[u8])]) {
        let mut archive = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, data) in entries {
            archive
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            archive.write_all(data).unwrap();
        }
        archive.finish().unwrap();
    }

    #[test]
    fn catalog_install_rejects_mismatched_repository_before_installing() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("package.zip");
        zip(&source, &[("plugin.dll", b"dll")]);
        let plugins = root.path().join("plugins");
        let result = install_with_expected(
            &source,
            &plugins,
            &HashSet::new(),
            Some("owner/repo"),
            |_, _| {
                let mut item = metadata();
                item.repository = "other/repo".into();
                Ok(item)
            },
        );
        assert!(result.is_err());
        assert!(!plugins.join("example").exists());
    }

    #[test]
    #[ignore = "downloads and inspects a live catalog plugin in an isolated folder"]
    fn live_catalog_plugin_downloads_and_installs() {
        let launcher = std::env::var_os("ANTHEM_TEST_LAUNCHER").expect("Set ANTHEM_TEST_LAUNCHER");
        let catalog = crate::registry::fetch_plugin_catalog().unwrap();
        let plugin = catalog
            .iter()
            .find(|item| {
                item.repository
                    .eq_ignore_ascii_case("suderek22/AML-Changelog")
            })
            .expect("Changelog is missing from the catalog");
        let release = crate::github::latest_release(&plugin.repository, None, true)
            .unwrap()
            .unwrap();
        crate::github::validate_release_repository(&release.download_url, &plugin.repository)
            .unwrap();
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("package.zip");
        let mut file = File::create(&source).unwrap();
        crate::github::download_release(&release, &mut file).unwrap();
        drop(file);
        let plugins = root.path().join("plugins");
        let metadata = install_with_expected(
            &source,
            &plugins,
            &HashSet::new(),
            Some(&plugin.repository),
            |directory, scratch| inspect_with_executable(Path::new(&launcher), directory, scratch),
        )
        .unwrap();
        assert!(plugins.join(metadata.id).join("plugin.dll").is_file());
    }

    #[test]
    fn installs_folder_and_wrapped_zip_without_overwriting() {
        let root = tempfile::tempdir().unwrap();
        let plugins = root.path().join("plugins");
        let source = root.path().join("source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("plugin.dll"), b"dll").unwrap();
        fs::create_dir(source.join("empty")).unwrap();
        let installed =
            install_with(&source, &plugins, &HashSet::new(), |_, _| Ok(metadata())).unwrap();
        assert_eq!(installed.id, "example");
        assert_eq!(
            fs::read(plugins.join("example").join("plugin.dll")).unwrap(),
            b"dll"
        );
        assert!(plugins.join("example").join("empty").is_dir());
        assert!(install_with(&source, &plugins, &HashSet::new(), |_, _| Ok(metadata())).is_err());
        let archive = root.path().join("package.zip");
        zip(
            &archive,
            &[
                ("wrapper/plugin.dll", b"new"),
                ("wrapper/data/a.txt", b"data"),
                ("wrapper/empty/", b""),
            ],
        );
        let other = root.path().join("other-plugins");
        install_with(&archive, &other, &HashSet::new(), |_, _| Ok(metadata())).unwrap();
        assert_eq!(fs::read(other.join("example/data/a.txt")).unwrap(), b"data");
        assert!(other.join("example/empty").is_dir());
        assert!(
            install_with(
                &archive,
                &root.path().join("third"),
                &HashSet::from(["example".into()]),
                |_, _| Ok(metadata())
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_unsafe_or_invalid_packages_without_installing() {
        let root = tempfile::tempdir().unwrap();
        let plugins = root.path().join("plugins");
        for (i, entries) in [
            vec![("plugin.dll", b"dll".as_slice()), ("../escape", b"bad")],
            vec![("plugin.dll", b"dll".as_slice()), ("PLUGIN.DLL", b"bad")],
            vec![("file.txt", b"bad".as_slice())],
            vec![
                ("wrapper/plugin.dll", b"dll".as_slice()),
                ("wrapper/.anthem-plugin-files.json", b"bad"),
            ],
        ]
        .into_iter()
        .enumerate()
        {
            let archive = root.path().join(format!("{i}.zip"));
            zip(&archive, &entries);
            assert!(
                install_with(&archive, &plugins, &HashSet::new(), |_, _| Ok(metadata())).is_err()
            );
        }
        assert!(!plugins.join("example").exists());
        assert!(!root.path().join("escape").exists());
        let valid = root.path().join("valid.zip");
        zip(&valid, &[("plugin.dll", b"invalid")]);
        assert!(
            install_with(&valid, &plugins, &HashSet::new(), |_, _| anyhow::bail!(
                "invalid plugin"
            ))
            .is_err()
        );
        assert!(!plugins.join("example").exists());
    }

    #[test]
    #[ignore = "requires a built launcher, Hello Plugin DLL and changelog ZIP"]
    fn installs_real_plugin_using_separate_validation_process() {
        let executable = PathBuf::from(std::env::var_os("ANTHEM_TEST_LAUNCHER_EXE").unwrap());
        let source = PathBuf::from(std::env::var_os("ANTHEM_TEST_PLUGIN_DIR").unwrap());
        let archive = PathBuf::from(std::env::var_os("ANTHEM_TEST_PLUGIN_ZIP").unwrap());
        let root = tempfile::tempdir().unwrap();
        for (index, (package, expected)) in [(source, "hello-plugin"), (archive, "changelog")]
            .into_iter()
            .enumerate()
        {
            let plugins = root.path().join(format!("plugins-{index}"));
            let metadata =
                install_with(&package, &plugins, &HashSet::new(), |directory, scratch| {
                    inspect_with_executable(&executable, directory, scratch)
                })
                .unwrap();
            assert_eq!(metadata.id, expected);
            let installed = plugins.join(&metadata.id).join("plugin.dll");
            fs::rename(&installed, plugins.join(&metadata.id).join("renamed.dll")).unwrap();
        }
    }
}
