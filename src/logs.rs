use crate::core::InstalledMod;
use anyhow::{Context, Result};
use regex::Regex;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default)]
pub struct ModHealth {
    pub status: String,
    pub summary: String,
    pub excerpts: Vec<String>,
}

pub fn latest_platform_log(mods_dir: &Path) -> Option<PathBuf> {
    let mut candidates = vec![mods_dir.join("platform.log")];
    if let Ok(entries) = fs::read_dir(mods_dir.join("platform-logs")) {
        candidates.extend(
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| {
                    path.file_name().is_some_and(|name| {
                        name.to_string_lossy().starts_with("platform-")
                            && name.to_string_lossy().ends_with(".log")
                    })
                }),
        );
    }
    candidates
        .into_iter()
        .filter(|path| path.is_file())
        .max_by_key(|path| {
            fs::metadata(path)
                .and_then(|metadata| metadata.modified())
                .ok()
        })
}

pub fn inspect_mod_health(log_path: Option<&Path>, mod_info: &InstalledMod) -> Result<ModHealth> {
    if !mod_info.enabled {
        return Ok(ModHealth {
            status: "OFF".into(),
            summary: "Disabled in platform settings; takes effect on next game start.".into(),
            excerpts: Vec::new(),
        });
    }
    let Some(path) = log_path.filter(|path| path.is_file()) else {
        return Ok(ModHealth {
            status: "UNKNOWN".into(),
            summary: "No platform log is available.".into(),
            excerpts: Vec::new(),
        });
    };
    let raw = fs::read(path)
        .with_context(|| format!("Could not read platform log {}", path.display()))?;
    let text = String::from_utf8_lossy(&raw)
        .trim_start_matches('\u{feff}')
        .to_owned();
    let tag = Regex::new(r"^\s*\d{2}:\d{2}:\d{2}\.\d+\s+\[([^\]]+)]\s*(.*)$").unwrap();
    let bad = Regex::new(
        r"(?i)(?:\berror\s*:|\bfailure\b|\bcrashed\b|\bfailed to (?:load|register|start|initiali[sz]e)\b|\b(?:could not|couldn't|unable to|didn't) (?:load|register|start|initiali[sz]e)\b)",
    )
    .unwrap();
    let good =
        Regex::new(r"(?i)\b(registered|initiali[sz]ed|starts first|loaded\b|successfully)\b")
            .unwrap();
    let names = [
        mod_info.name.to_lowercase(),
        Path::new(&mod_info.dll_name)
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase(),
    ];
    let mut relevant = Vec::<(String, String)>::new();
    for line in text.lines() {
        if let Some(capture) = tag.captures(line)
            && names
                .iter()
                .any(|name| capture[1].eq_ignore_ascii_case(name))
        {
            relevant.push((capture[2].to_owned(), line.to_owned()));
        } else if line
            .to_lowercase()
            .contains(&mod_info.dll_name.to_lowercase())
        {
            relevant.push((line.to_owned(), line.to_owned()));
        }
    }
    let errors: Vec<_> = relevant
        .iter()
        .filter(|(body, _)| {
            bad.is_match(body)
                && !body.to_lowercase().contains("resource-failedd")
                && !Regex::new(r"(?i)\bdiag\b.*\bresource[- ]fail(?:ed|ure)\b")
                    .unwrap()
                    .is_match(body)
                && !Regex::new(r"(?i)\berror\s*=\s*0\b").unwrap().is_match(body)
                && !Regex::new(r"(?i)\bcould(?:n't| not) check github\b")
                    .unwrap()
                    .is_match(body)
        })
        .map(|(_, line)| line.clone())
        .collect();
    if !errors.is_empty() {
        return Ok(ModHealth {
            status: "WARNING".into(),
            summary: format!(
                "{} error/failure log line(s) found for this mod.",
                errors.len()
            ),
            excerpts: errors
                .into_iter()
                .rev()
                .take(5)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect(),
        });
    }
    let confirmations: Vec<_> = relevant
        .iter()
        .filter(|(body, _)| good.is_match(body))
        .map(|(_, line)| line.clone())
        .collect();
    if !confirmations.is_empty() {
        return Ok(ModHealth {
            status: "OK".into(),
            summary: "Initialization activity is present with no explicit error reported.".into(),
            excerpts: confirmations
                .into_iter()
                .rev()
                .take(3)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect(),
        });
    }
    if !relevant.is_empty() {
        return Ok(ModHealth {
            status: "CHECK".into(),
            summary: "The mod has log entries, but no clear initialization result was found."
                .into(),
            excerpts: relevant
                .into_iter()
                .rev()
                .take(3)
                .map(|(_, line)| line)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect(),
        });
    }
    Ok(ModHealth {
        status: "UNKNOWN".into(),
        summary: "No initialization entry for this mod was found in the latest log.".into(),
        excerpts: Vec::new(),
    })
}

pub fn read_log_excerpt(log_path: Option<&Path>, max_lines: usize) -> Result<String> {
    let Some(path) = log_path.filter(|path| path.is_file()) else {
        return Ok("No platform.log or session log is available.".into());
    };
    let raw = fs::read(path)
        .with_context(|| format!("Could not read platform log {}", path.display()))?;
    let text = String::from_utf8_lossy(&raw)
        .trim_start_matches('\u{feff}')
        .to_owned();
    let lines: Vec<_> = text.lines().collect();
    Ok(lines
        .iter()
        .rev()
        .take(max_lines)
        .copied()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn sample_mod() -> InstalledMod {
        InstalledMod {
            dll_name: "Sample.dll".into(),
            name: "Sample".into(),
            enabled: true,
            ..Default::default()
        }
    }

    #[test]
    fn log_health_distinguishes_success_failure_and_no_evidence() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("platform.log");

        fs::write(
            &path,
            "12:00:00.1 [Other] Failed to load unrelated.dll\n12:00:01.2 [Sample] Initialized successfully\n",
        )
        .unwrap();
        let health = inspect_mod_health(Some(&path), &sample_mod()).unwrap();
        assert_eq!(health.status, "OK");
        assert_eq!(health.excerpts.len(), 1);

        fs::write(&path, "12:00:02.3 [Sample] Failed to initialize\n").unwrap();
        let health = inspect_mod_health(Some(&path), &sample_mod()).unwrap();
        assert_eq!(health.status, "WARNING");
        assert_eq!(health.excerpts.len(), 1);

        fs::write(&path, "12:00:03.4 [Other] Initialized successfully\n").unwrap();
        let health = inspect_mod_health(Some(&path), &sample_mod()).unwrap();
        assert_eq!(health.status, "UNKNOWN");
        assert!(health.excerpts.is_empty());
    }

    #[test]
    fn disabled_mod_health_does_not_require_a_log() {
        let mut item = sample_mod();
        item.enabled = false;
        assert_eq!(inspect_mod_health(None, &item).unwrap().status, "OFF");
    }

    #[test]
    fn log_excerpt_returns_only_the_requested_trailing_lines() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("platform.log");
        fs::write(&path, "one\ntwo\nthree\n").unwrap();

        assert_eq!(read_log_excerpt(Some(&path), 2).unwrap(), "two\nthree");
    }
}
