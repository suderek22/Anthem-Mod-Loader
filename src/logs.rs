use crate::core::InstalledMod;
use anyhow::{Context, Result};
use regex::Regex;
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const LOG_READ_LIMIT: u64 = 2 * 1024 * 1024;
const TRUNCATED_LOG_MESSAGE: &str =
    "Earlier log content was omitted; only the last 2 MiB was read.";

pub(crate) fn read_log_head(path: &Path) -> Result<String> {
    let file = File::open(path)
        .with_context(|| format!("Could not read platform log {}", path.display()))?;
    let mut raw = Vec::new();
    file.take(LOG_READ_LIMIT).read_to_end(&mut raw)?;
    Ok(String::from_utf8_lossy(&raw).into_owned())
}

#[derive(Clone, Debug, Default)]
pub struct ModHealth {
    pub status: String,
    pub summary: String,
    pub excerpts: Vec<String>,
}

fn read_log_tail(path: &Path) -> Result<(String, bool)> {
    let mut file = File::open(path)
        .with_context(|| format!("Could not read platform log {}", path.display()))?;
    let size = file.seek(SeekFrom::End(0))?;
    let truncated = size > LOG_READ_LIMIT;
    file.seek(SeekFrom::Start(size.saturating_sub(LOG_READ_LIMIT)))?;
    let mut raw = Vec::new();
    file.take(LOG_READ_LIMIT).read_to_end(&mut raw)?;
    let text = if truncated {
        raw.iter()
            .position(|byte| *byte == b'\n')
            .map_or(raw.as_slice(), |end| &raw[end + 1..])
    } else {
        &raw
    };
    Ok((
        String::from_utf8_lossy(text)
            .trim_start_matches('\u{feff}')
            .to_owned(),
        truncated,
    ))
}

fn log_health(status: &str, summary: String, excerpts: Vec<String>, truncated: bool) -> ModHealth {
    ModHealth {
        status: status.into(),
        summary: if truncated {
            format!("{summary} {TRUNCATED_LOG_MESSAGE}")
        } else {
            summary
        },
        excerpts,
    }
}

fn push_recent<'a>(lines: &mut VecDeque<&'a str>, line: &'a str, limit: usize) {
    if lines.len() == limit {
        lines.pop_front();
    }
    lines.push_back(line);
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
    let (text, truncated) = read_log_tail(path)?;
    let tag = Regex::new(r"^\s*\d{2}:\d{2}:\d{2}\.\d+\s+\[([^\]]+)]\s*(.*)$").unwrap();
    let bad = Regex::new(
        r"(?i)(?:\berror\s*:|\bfailure\b|\bcrashed\b|\bfailed to (?:load|register|start|initiali[sz]e)\b|\b(?:could not|couldn't|unable to|didn't) (?:load|register|start|initiali[sz]e)\b)",
    )
    .unwrap();
    let good =
        Regex::new(r"(?i)\b(registered|initiali[sz]ed|starts first|loaded\b|successfully)\b")
            .unwrap();
    let resource_failure = Regex::new(r"(?i)\bdiag\b.*\bresource[- ]fail(?:ed|ure)\b").unwrap();
    let zero_error = Regex::new(r"(?i)\berror\s*=\s*0\b").unwrap();
    let github_check = Regex::new(r"(?i)\bcould(?:n't| not) check github\b").unwrap();
    let names = [
        mod_info.name.to_lowercase(),
        Path::new(&mod_info.dll_name)
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase(),
    ];
    let dll_name = mod_info.dll_name.to_lowercase();
    let mut relevant = VecDeque::new();
    let mut errors = VecDeque::new();
    let mut confirmations = VecDeque::new();
    let mut error_count = 0usize;
    for line in text.lines() {
        let body = if let Some(capture) = tag.captures(line)
            && names
                .iter()
                .any(|name| capture[1].eq_ignore_ascii_case(name))
        {
            capture.get(2).unwrap().as_str()
        } else if line.to_lowercase().contains(&dll_name) {
            line
        } else {
            continue;
        };
        push_recent(&mut relevant, line, 3);
        if bad.is_match(body)
            && !body.to_lowercase().contains("resource-failedd")
            && !resource_failure.is_match(body)
            && !zero_error.is_match(body)
            && !github_check.is_match(body)
        {
            error_count += 1;
            push_recent(&mut errors, line, 5);
        }
        if good.is_match(body) {
            push_recent(&mut confirmations, line, 3);
        }
    }
    if error_count > 0 {
        return Ok(log_health(
            "WARNING",
            format!(
                "{} error/failure log line(s) found for this mod.",
                error_count
            ),
            errors.into_iter().map(str::to_owned).collect(),
            truncated,
        ));
    }
    if !confirmations.is_empty() {
        return Ok(log_health(
            "OK",
            "Initialization activity is present with no explicit error reported.".into(),
            confirmations.into_iter().map(str::to_owned).collect(),
            truncated,
        ));
    }
    if !relevant.is_empty() {
        return Ok(log_health(
            "CHECK",
            "The mod has log entries, but no clear initialization result was found.".into(),
            relevant.into_iter().map(str::to_owned).collect(),
            truncated,
        ));
    }
    Ok(log_health(
        "UNKNOWN",
        "No initialization entry for this mod was found in the latest log.".into(),
        Vec::new(),
        truncated,
    ))
}

pub fn read_log_excerpt(log_path: Option<&Path>, max_lines: usize) -> Result<String> {
    let Some(path) = log_path.filter(|path| path.is_file()) else {
        return Ok("No platform.log or session log is available.".into());
    };
    let (text, truncated) = read_log_tail(path)?;
    let excerpt = text
        .lines()
        .rev()
        .take(max_lines)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n");
    Ok(mark_truncated(excerpt, truncated))
}

pub(crate) fn read_log_for_copy(path: &Path) -> Result<String> {
    let (text, truncated) = read_log_tail(path)?;
    Ok(mark_truncated(text, truncated))
}

fn mark_truncated(text: String, truncated: bool) -> String {
    if truncated {
        format!("{TRUNCATED_LOG_MESSAGE}\n{text}")
    } else {
        text
    }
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

    #[test]
    fn large_log_is_read_from_bounded_tail_and_reports_truncation() {
        use std::io::Write;
        let directory = tempdir().unwrap();
        let path = directory.path().join("platform.log");
        let mut file = File::create(&path).unwrap();
        file.write_all(b"12:00:00.1 [Sample] Failed to initialize\n")
            .unwrap();
        file.write_all(&vec![b'x'; LOG_READ_LIMIT as usize])
            .unwrap();
        file.write_all(b"\n12:00:01.2 [Sample] Initialized successfully\n")
            .unwrap();
        drop(file);

        let excerpt = read_log_excerpt(Some(&path), 2).unwrap();
        assert!(excerpt.starts_with(TRUNCATED_LOG_MESSAGE));
        assert!(excerpt.contains("Initialized successfully"));
        assert!(!excerpt.contains("Failed to initialize"));
        let health = inspect_mod_health(Some(&path), &sample_mod()).unwrap();
        assert_eq!(health.status, "OK");
        assert!(health.summary.contains(TRUNCATED_LOG_MESSAGE));
        assert!(
            read_log_for_copy(&path)
                .unwrap()
                .starts_with(TRUNCATED_LOG_MESSAGE)
        );
        fs::remove_file(&path).unwrap();
        assert!(read_log_for_copy(&path).is_err());
    }
}
