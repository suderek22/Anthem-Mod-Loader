use crate::core::atomic_write;
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Local, Utc};
use percent_encoding::percent_decode_str;
use regex::Regex;
use reqwest::blocking::{Client, Response};
use reqwest::header::{ACCEPT, RETRY_AFTER, USER_AGENT};
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::Url;

pub const RELEASE_CACHE_SECONDS: u64 = 60 * 60;
const RESPONSE_LIMIT: u64 = 5 * 1024 * 1024;
const ARCHIVE_LIMIT: u64 = 200 * 1024 * 1024;
const EXTRA_OPTIONS_REPOSITORY: &str = "RokkuDayo/ForzaHorizon2_ExtraOptions";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ReleaseUpdate {
    pub repository: String,
    pub tag: String,
    pub version: String,
    pub download_url: String,
    pub asset_name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ReleaseMetadata {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CachedRelease {
    fetched_at: u64,
    release: ReleaseMetadata,
}

pub fn version_key(value: &str) -> Vec<u64> {
    let value = value.trim().trim_start_matches(['v', 'V']);
    let numbers = Regex::new(r"\d+").unwrap();
    let parts: Vec<_> = numbers
        .find_iter(value)
        .map(|part| part.as_str().parse::<u64>().unwrap_or(0))
        .collect();
    if parts.is_empty() { vec![0] } else { parts }
}

pub fn has_newer_version(latest: &str, installed: &str) -> bool {
    let mut new = version_key(latest);
    let mut old = version_key(installed);
    let width = new.len().max(old.len());
    new.resize(width, 0);
    old.resize(width, 0);
    new > old
}

fn cache_dir() -> Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(dirs::data_local_dir)
        .context("Could not locate the current user's local application data folder")?;
    Ok(base.join("AnthemModLoader").join("github-cache"))
}

fn cache_path(repository: &str) -> Result<PathBuf> {
    let digest = Sha256::digest(repository.to_lowercase().as_bytes());
    Ok(cache_dir()?.join(format!("release-{digest:x}.json")))
}

fn write_cache(path: &Path, data: &[u8]) -> Result<()> {
    atomic_write(path, data)
        .with_context(|| format!("Could not save GitHub cache {}", path.display()))
}

pub fn clear_release_cache() -> Result<()> {
    let directory = cache_dir()?;
    if !directory.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name.starts_with("release-") || name == "rate-limit-public.json" {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

fn redirect_client(allowed_hosts: &'static [&'static str], timeout: Duration) -> Result<Client> {
    Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 10 {
                return attempt.error("too many redirects");
            }
            let url = attempt.url();
            if url.scheme() != "https"
                || !url
                    .host_str()
                    .is_some_and(|host| allowed_hosts.contains(&host))
            {
                return attempt.error("redirect outside trusted HTTPS hosts");
            }
            attempt.follow()
        }))
        .build()
        .context("Could not create HTTPS client")
}

fn public_client() -> Result<Client> {
    redirect_client(&["github.com"], Duration::from_secs(20))
}

fn rate_limit_path() -> Result<PathBuf> {
    Ok(cache_dir()?.join("rate-limit-public.json"))
}

fn check_status(response: Response) -> Result<Response> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let retry = response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let reset_header = response
        .headers()
        .get("x-ratelimit-reset")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or_default();
    let limited = status.as_u16() == 429
        || ((status.as_u16() == 403 || status.as_u16() == 503) && !retry.is_empty());
    if limited {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let retry_at = retry
            .parse::<u64>()
            .ok()
            .map(|seconds| now.saturating_add(seconds))
            .or_else(|| {
                DateTime::parse_from_rfc2822(&retry)
                    .ok()
                    .map(|date| date.timestamp() as u64)
            })
            .unwrap_or_default();
        let reset = reset_header.max(retry_at).max(now + 60);
        let path = rate_limit_path()?;
        write_cache(
            &path,
            &serde_json::to_vec(&serde_json::json!({ "reset": reset }))?,
        )?;
        let when = DateTime::<Utc>::from_timestamp(reset as i64, 0)
            .map(|date| date.with_timezone(&Local).format("%H:%M:%S %Z").to_string())
            .unwrap_or_else(|| "later".into());
        bail!(
            "GitHub temporarily limited public release requests. Retry after {when}. Cached checks remain available."
        );
    }
    match status.as_u16() {
        404 => bail!("No GitHub release was found for this repository."),
        401 | 403 => bail!(
            "GitHub denied access to this public release (HTTP {}).",
            status.as_u16()
        ),
        _ => bail!("GitHub public releases returned HTTP {}.", status.as_u16()),
    }
}

fn ensure_not_rate_limited() -> Result<()> {
    let path = rate_limit_path()?;
    if !path.is_file() {
        return Ok(());
    }
    let value: serde_json::Value =
        serde_json::from_slice(&fs::read(&path)?).context("Invalid GitHub rate-limit cache")?;
    let reset = value["reset"]
        .as_u64()
        .context("Invalid GitHub rate-limit cache")?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    if reset > now {
        let when = DateTime::<Utc>::from_timestamp(reset as i64, 0)
            .map(|date| date.with_timezone(&Local).format("%H:%M:%S %Z").to_string())
            .unwrap_or_else(|| "later".into());
        bail!(
            "GitHub temporarily limited public release requests. Retry after {when}. Cached checks remain available."
        );
    }
    Ok(())
}

fn read_bounded(response: Response, limit: u64, purpose: &str) -> Result<Vec<u8>> {
    let response = check_status(response)?;
    if response.content_length().is_some_and(|size| size > limit) {
        bail!(
            "{purpose} exceeds the {} MiB response limit.",
            limit / (1024 * 1024)
        );
    }
    let mut bytes = Vec::new();
    response
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("Could not read {purpose}"))?;
    ensure!(
        bytes.len() as u64 <= limit,
        "{purpose} exceeds the {} MiB response limit.",
        limit / (1024 * 1024)
    );
    Ok(bytes)
}

pub(crate) fn validate_repository(repository: &str) -> Result<()> {
    let parts: Vec<_> = repository.split('/').collect();
    ensure!(
        parts.len() == 2
            && parts.iter().all(|part| {
                !part.is_empty()
                    && part.chars().all(|character| {
                        character.is_ascii_alphanumeric() || "_.-".contains(character)
                    })
            }),
        "The repository metadata is not a valid owner/repository pair."
    );
    Ok(())
}

fn release_metadata(repository: &str, force_refresh: bool) -> Result<ReleaseMetadata> {
    validate_repository(repository)?;
    let cache = cache_path(repository)?;
    if cache.is_file() && !force_refresh {
        let saved: CachedRelease = serde_json::from_slice(&fs::read(&cache)?)
            .with_context(|| format!("Invalid GitHub release cache at {}", cache.display()))?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        if now.saturating_sub(saved.fetched_at) < RELEASE_CACHE_SECONDS {
            return Ok(saved.release);
        }
    }
    ensure_not_rate_limited()?;
    let client = public_client()?;
    let latest_url = format!("https://github.com/{repository}/releases/latest");
    let response = client
        .head(latest_url)
        .header(USER_AGENT, crate::USER_AGENT)
        .header(ACCEPT, "text/html")
        .send()
        .context("Could not read the public GitHub release")?;
    let final_url = check_status(response)?.url().clone();
    ensure!(
        final_url.scheme() == "https" && final_url.host_str() == Some("github.com"),
        "The release lookup redirected outside GitHub HTTPS."
    );
    let (canonical_repository, tag) = tag_from_release_url(&final_url)?;
    ensure!(
        !tag.is_empty()
            && tag
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || "_.-".contains(character)),
        "GitHub returned an invalid release tag."
    );

    let assets_url = format!(
        "https://github.com/{canonical_repository}/releases/expanded_assets/{}",
        url::form_urlencoded::byte_serialize(tag.as_bytes()).collect::<String>()
    );
    let body = read_bounded(
        client
            .get(assets_url)
            .header(USER_AGENT, crate::USER_AGENT)
            .header(ACCEPT, "text/html")
            .send()
            .context("Could not read the GitHub release assets")?,
        RESPONSE_LIMIT,
        "GitHub release response",
    )?;
    let document = Html::parse_document(&String::from_utf8_lossy(&body));
    let selector = Selector::parse("a[href]").unwrap();
    let asset_prefix = format!("/{canonical_repository}/releases/download/{tag}/").to_lowercase();
    let mut assets = Vec::new();
    for anchor in document.select(&selector) {
        let Some(href) = anchor.value().attr("href") else {
            continue;
        };
        let Ok(url) =
            Url::parse(href).or_else(|_| Url::parse(&format!("https://github.com{href}")))
        else {
            continue;
        };
        if url.scheme() != "https" || url.host_str() != Some("github.com") {
            continue;
        }
        let decoded_path = percent_decode_str(url.path()).decode_utf8_lossy();
        if decoded_path.to_lowercase().starts_with(&asset_prefix) {
            let name = decoded_path
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_owned();
            if name.to_lowercase().ends_with(".zip") {
                assets.push(Asset {
                    name,
                    browser_download_url: url.to_string(),
                });
            }
        }
    }
    let release = ReleaseMetadata {
        tag_name: tag,
        assets,
    };
    let cached = CachedRelease {
        fetched_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        release: release.clone(),
    };
    write_cache(&cache, &serde_json::to_vec(&cached)?)?;
    Ok(release)
}

fn tag_from_release_url(url: &Url) -> Result<(String, String)> {
    let parts: Vec<_> = url
        .path_segments()
        .context("GitHub release URL has no path")?
        .collect();
    ensure!(
        parts.len() == 5 && parts[2] == "releases" && parts[3] == "tag",
        "GitHub did not redirect to a recognized latest release."
    );
    let repository = format!("{}/{}", parts[0], parts[1]);
    validate_repository(&repository)?;
    let tag = percent_decode_str(parts[4])
        .decode_utf8_lossy()
        .into_owned();
    Ok((repository, tag))
}

pub fn latest_release(
    repository: &str,
    installed_version: Option<&str>,
    force_refresh: bool,
) -> Result<Option<ReleaseUpdate>> {
    let release = release_metadata(repository, force_refresh)?;
    ensure!(
        !release.tag_name.trim().is_empty(),
        "The latest release has no version tag."
    );
    let extra_options = repository.eq_ignore_ascii_case(EXTRA_OPTIONS_REPOSITORY);
    let tag_version = release.tag_name.trim_start_matches(['v', 'V']);
    if !extra_options
        && installed_version.is_some_and(|installed| !has_newer_version(tag_version, installed))
    {
        return Ok(None);
    }
    let extra_version = Regex::new(r"(?i)Extra[_ -]Options[_ -](\d+(?:\.\d+)+)").unwrap();
    for asset in release.assets {
        if !asset.name.to_lowercase().ends_with(".zip") {
            continue;
        }
        let version = if extra_options {
            let Some(found) = extra_version.captures(&asset.name) else {
                continue;
            };
            found[1].to_owned()
        } else {
            tag_version.to_owned()
        };
        if installed_version.is_some_and(|installed| !has_newer_version(&version, installed)) {
            return Ok(None);
        }
        let url =
            Url::parse(&asset.browser_download_url).context("Invalid GitHub release asset URL")?;
        ensure!(
            url.scheme() == "https" && url.host_str() == Some("github.com"),
            "The release asset uses an unsupported URL."
        );
        return Ok(Some(ReleaseUpdate {
            repository: repository.to_owned(),
            tag: release.tag_name,
            version,
            download_url: asset.browser_download_url,
            asset_name: asset.name,
        }));
    }
    bail!(
        "Release {} has no downloadable ZIP asset.",
        release.tag_name
    )
}

pub fn download_release(update: &ReleaseUpdate, destination: &Path) -> Result<()> {
    let url = Url::parse(&update.download_url).context("Invalid GitHub release URL")?;
    ensure!(
        url.scheme() == "https" && url.host_str() == Some("github.com"),
        "The release download URL must use GitHub HTTPS."
    );
    let client = redirect_client(
        &[
            "github.com",
            "objects.githubusercontent.com",
            "release-assets.githubusercontent.com",
        ],
        Duration::from_secs(45),
    )?;
    let response = client
        .get(url)
        .header(USER_AGENT, crate::USER_AGENT)
        .send()
        .context("Could not download the release asset")?;
    let response = check_status(response)?;
    if response
        .content_length()
        .is_some_and(|length| length > ARCHIVE_LIMIT)
    {
        bail!("The release archive is larger than the 200 MiB safety limit.");
    }
    let mut output = File::create(destination)?;
    let mut limited = response.take(ARCHIVE_LIMIT + 1);
    let copied = std::io::copy(&mut limited, &mut output)?;
    ensure!(
        copied <= ARCHIVE_LIMIT,
        "The release archive is larger than the 200 MiB safety limit."
    );
    output.sync_all()?;
    Ok(())
}

pub fn download_catalog_asset(url: &str, destination: &Path) -> Result<()> {
    let url = Url::parse(url).context("Catalog package URL is invalid")?;
    ensure!(url.scheme() == "https", "Catalog packages must use HTTPS.");
    let host = url.host_str().context("Catalog package URL has no host")?;
    let allowed = [
        "fh2mods.com",
        "www.fh2mods.com",
        "github.com",
        "objects.githubusercontent.com",
        "release-assets.githubusercontent.com",
    ];
    ensure!(
        allowed.contains(&host),
        "Catalog package URL uses an unsupported host."
    );
    let client = redirect_client(
        &[
            "fh2mods.com",
            "www.fh2mods.com",
            "github.com",
            "objects.githubusercontent.com",
            "release-assets.githubusercontent.com",
        ],
        Duration::from_secs(45),
    )?;
    let response = client
        .get(url)
        .header(USER_AGENT, crate::USER_AGENT)
        .send()
        .context("Could not download the catalog package")?;
    let response = check_status(response)?;
    if response
        .content_length()
        .is_some_and(|length| length > ARCHIVE_LIMIT)
    {
        bail!("The catalog package is larger than the 200 MiB safety limit.");
    }
    let mut output = File::create(destination)?;
    let mut limited = response.take(ARCHIVE_LIMIT + 1);
    let copied = std::io::copy(&mut limited, &mut output)?;
    ensure!(
        copied <= ARCHIVE_LIMIT,
        "The catalog package is larger than the 200 MiB safety limit."
    );
    output.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_ignore_prefix_and_zero_padding() {
        assert!(has_newer_version("v1.2.1", "1.2"));
        assert!(!has_newer_version("1.2.0", "1.2"));
        assert_eq!(version_key("release-2.4-beta"), vec![2, 4]);
    }

    #[test]
    fn latest_redirect_accepts_renamed_repository() {
        let url = Url::parse("https://github.com/qiangqiang101/FH2-NitroSystem/releases/tag/2.1.0")
            .unwrap();
        assert_eq!(
            tag_from_release_url(&url).unwrap(),
            ("qiangqiang101/FH2-NitroSystem".into(), "2.1.0".into())
        );
        assert!(
            tag_from_release_url(
                &Url::parse("https://github.com/owner/repo/releases/latest").unwrap()
            )
            .is_err()
        );
    }

    #[test]
    fn release_lookup_rejects_invalid_repository_names() {
        assert!(validate_repository("owner/repo").is_ok());
        assert!(validate_repository("owner/repo/extra").is_err());
        assert!(validate_repository("owner/repo?token=secret").is_err());
    }
}
