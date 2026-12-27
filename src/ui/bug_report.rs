use crate::core::{Game, InstalledMod};
use crate::logs;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use url::Url;

const LOG_LIMIT: u64 = 12 * 1024;
const BYTES_PER_MB: u64 = 1024 * 1024;

pub(super) struct BugReport {
    pub repository: String,
    pub fh2mods_issue_url: Option<String>,
    pub body: String,
}

#[derive(Deserialize)]
struct HardwareProbe {
    cpu: String,
    ram_bytes: u64,
    graphics: Vec<GraphicsProbe>,
}

#[derive(Deserialize)]
struct GraphicsProbe {
    name: String,
    adapter_ram: Option<u64>,
}

fn bytes_to_mb(bytes: u64) -> u64 {
    bytes / BYTES_PER_MB
}

fn format_hardware(probe: HardwareProbe) -> String {
    let graphics = probe
        .graphics
        .into_iter()
        .map(|controller| match controller.adapter_ram {
            Some(bytes) => format!(
                "{} (reported VRAM: {} MB; WMI may cap values)",
                controller.name,
                bytes_to_mb(bytes)
            ),
            None => format!("{} (VRAM unavailable)", controller.name),
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "CPU: {}\nRAM: {} MB\nGraphics: {}",
        probe.cpu,
        bytes_to_mb(probe.ram_bytes),
        graphics
    )
}

fn fh2mods_issue_url(slug: &str) -> Result<String> {
    ensure!(
        regex::Regex::new(r"^[a-z0-9]+(?:-[a-z0-9]+)*$")
            .unwrap()
            .is_match(slug),
        "The FH2Mods catalog returned an invalid mod slug."
    );
    let mut url = Url::parse("https://fh2mods.com/mods")?;
    url.path_segments_mut()
        .expect("HTTPS URL supports path segments")
        .push(slug)
        .push("issue");
    Ok(url.into())
}

fn read_bounded(path: &Path) -> Result<String> {
    let mut file =
        fs::File::open(path).with_context(|| format!("Could not open {}", path.display()))?;
    let size = file.metadata()?.len();
    let truncated = size > LOG_LIMIT;
    if truncated {
        file.seek(SeekFrom::Start(size - LOG_LIMIT))?;
    }
    let mut bytes = Vec::new();
    file.take(LOG_LIMIT).read_to_end(&mut bytes)?;
    let prefix = if truncated {
        "[Showing the last 12 KiB; review the original file.]\n"
    } else {
        ""
    };
    let result = format!("{prefix}{}", String::from_utf8_lossy(&bytes));
    Ok(result)
}

fn latest_crash(directory: &Path) -> Result<Option<PathBuf>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error).with_context(|| format!("Could not read {}", directory.display()));
        }
    };
    let mut latest = None;
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
        {
            continue;
        }
        let metadata = entry.metadata()?;
        if !metadata.is_file() {
            continue;
        }
        let modified = metadata.modified()?;
        if latest.as_ref().is_none_or(|(time, _)| modified > *time) {
            latest = Some((modified, path));
        }
    }
    Ok(latest.map(|(_, path)| path))
}

fn mod_lines(text: &str, item: &InstalledMod) -> String {
    let stem = Path::new(&item.dll_name)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    let name = item.name.to_lowercase();
    let dll = item.dll_name.to_lowercase();
    let lines: Vec<_> = text
        .lines()
        .filter(|line| {
            let lower = line.to_lowercase();
            (!stem.is_empty() && lower.contains(&stem))
                || (!name.is_empty() && lower.contains(&name))
                || (!dll.is_empty() && lower.contains(&dll))
        })
        .collect();
    if lines.is_empty() {
        "No matching mod lines found.".to_owned()
    } else {
        lines.join("\n")
    }
}

#[cfg(windows)]
fn hardware() -> Result<String> {
    use std::os::windows::process::CommandExt;
    let script = "$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[System.Text.Encoding]::UTF8; $p=(Get-CimInstance Win32_Processor | ForEach-Object Name) -join ', '; $ram=(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory; $gpu=@(Get-CimInstance Win32_VideoController | ForEach-Object { [pscustomobject]@{ name=$_.Name; adapter_ram=$_.AdapterRAM } }); if (-not $p -or -not $ram -or -not $gpu) { throw 'Incomplete hardware information' }; [pscustomobject]@{ cpu=$p; ram_bytes=$ram; graphics=$gpu } | ConvertTo-Json -Compress -Depth 3";
    let output = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .creation_flags(0x08000000)
        .output()
        .context("Could not run hardware query")?;
    ensure!(
        output.status.success(),
        "Hardware query failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let probe: HardwareProbe =
        serde_json::from_slice(&output.stdout).context("Could not parse hardware query output")?;
    ensure!(
        !probe.cpu.is_empty() && !probe.graphics.is_empty(),
        "Hardware query returned incomplete information."
    );
    Ok(format_hardware(probe))
}

#[cfg(not(windows))]
fn hardware() -> Result<String> {
    anyhow::bail!("Hardware detection is supported only on Windows")
}

pub(super) fn prepare(
    root: &Path,
    game: Game,
    item: &InstalledMod,
    fh2mods_slug: Option<&str>,
) -> Result<BugReport> {
    let details =
        hardware().unwrap_or_else(|error| format!("Hardware information unavailable: {error:#}"));
    prepare_with_hardware(root, game, item, &details, fh2mods_slug)
}

fn prepare_with_hardware(
    root: &Path,
    game: Game,
    item: &InstalledMod,
    details: &str,
    fh2mods_slug: Option<&str>,
) -> Result<BugReport> {
    crate::github::validate_repository(&item.repository)?;
    let mods = root.join(game.mods_folder());
    let platform = logs::latest_platform_log(&mods).context("No platform log is available")?;
    let platform_text = read_bounded(&platform)?;
    let mut body = format!(
        "## Description\n\n[Describe the problem here.]\n\n## System\n- Mod: {} ({})\n- Game: {}\n{}\n\n## Relevant platform log lines\n\n```text\n{}\n```\n\n## Platform log\n\n```text\n{}\n```\n",
        item.name,
        item.version,
        game.name(),
        details,
        mod_lines(&platform_text, item),
        platform_text
    );
    let azimuth = root.join("data").join("logs").join("azimuth.log");
    if azimuth.is_file() {
        body.push_str(&format!(
            "\n## Azimuth log\n\n```text\n{}\n```\n",
            read_bounded(&azimuth)?
        ));
    } else {
        body.push_str("\n## Azimuth log\n\nNo data/logs/azimuth.log found.\n");
    }

    if let Some(crash) = latest_crash(&mods.join("crashes"))? {
        body.push_str(&format!(
            "\n## Latest crash report (may be unrelated)\n\n```text\n{}\n```\n",
            read_bounded(&crash)?
        ));
    } else {
        body.push_str("\n## Latest crash report\n\nNo crash text file found.\n");
    }

    Ok(BugReport {
        repository: item.repository.clone(),
        fh2mods_issue_url: fh2mods_slug.map(fh2mods_issue_url).transpose()?,
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_mod_lines_and_truncates_long_logs() {
        let item = InstalledMod {
            name: "TheLapBoard".into(),
            dll_name: "TheLapBoard.dll".into(),
            ..Default::default()
        };
        assert_eq!(
            mod_lines(
                "other mod\n[TheLapBoard] ready\nloaded TheLapBoard.dll",
                &item
            ),
            "[TheLapBoard] ready\nloaded TheLapBoard.dll"
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("platform.log");
        fs::write(&path, vec![b'x'; LOG_LIMIT as usize + 1]).unwrap();
        assert!(
            read_bounded(&path)
                .unwrap()
                .contains("[Showing the last 12 KiB")
        );
    }

    #[test]
    fn formats_hardware_memory_in_megabytes() {
        let probe = HardwareProbe {
            cpu: "test CPU".into(),
            ram_bytes: 3 * BYTES_PER_MB + 42,
            graphics: vec![GraphicsProbe {
                name: "test GPU".into(),
                adapter_ram: Some(4 * BYTES_PER_MB + 42),
            }],
        };
        assert_eq!(
            format_hardware(probe),
            "CPU: test CPU\nRAM: 3 MB\nGraphics: test GPU (reported VRAM: 4 MB; WMI may cap values)"
        );
    }

    #[test]
    fn builds_only_valid_fh2mods_issue_urls() {
        assert_eq!(
            fh2mods_issue_url("sample-mod").unwrap(),
            "https://fh2mods.com/mods/sample-mod/issue"
        );
        assert!(fh2mods_issue_url("../issue").is_err());
    }

    #[test]
    fn missing_crashes_are_handled_without_hiding_directory_errors() {
        let dir = tempfile::tempdir().unwrap();
        assert!(latest_crash(&dir.path().join("missing")).unwrap().is_none());
        fs::write(dir.path().join("crash.txt"), "test").unwrap();
        assert_eq!(
            latest_crash(dir.path()).unwrap(),
            Some(dir.path().join("crash.txt"))
        );
        assert!(latest_crash(&dir.path().join("crash.txt")).is_err());
    }

    #[test]
    fn prepares_local_draft_using_selected_game_and_logs() {
        let dir = tempfile::tempdir().unwrap();
        let mods = dir.path().join("fh2-mods");
        fs::create_dir_all(mods.join("crashes")).unwrap();
        fs::create_dir_all(dir.path().join("data").join("logs")).unwrap();
        fs::write(mods.join("platform.log"), "[Sample] failed\n").unwrap();
        fs::write(mods.join("crashes").join("crash.txt"), "crash data").unwrap();
        fs::write(
            dir.path().join("data").join("logs").join("azimuth.log"),
            "azimuth data",
        )
        .unwrap();
        let item = InstalledMod {
            name: "Sample".into(),
            dll_name: "Sample.dll".into(),
            repository: "owner/repository".into(),
            ..Default::default()
        };
        let report = prepare_with_hardware(
            dir.path(),
            Game::Fh2,
            &item,
            "CPU: test",
            Some("sample-mod"),
        )
        .unwrap();
        assert_eq!(report.repository, "owner/repository");
        assert_eq!(
            report.fh2mods_issue_url.as_deref(),
            Some("https://fh2mods.com/mods/sample-mod/issue")
        );
        for expected in ["CPU: test", "[Sample] failed", "crash data", "azimuth data"] {
            assert!(report.body.contains(expected));
        }
        assert!(prepare_with_hardware(dir.path(), Game::Fh3, &item, "CPU: test", None).is_err());
    }
}
