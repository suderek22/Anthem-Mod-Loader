use crate::core::{PACKAGE_DOWNLOAD_LIMIT, atomic_write};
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
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::Url;

pub const RELEASE_CACHE_SECONDS: u64 = 60 * 60;
const CATALOG_DOWNLOAD_HOSTS: &[&str] = &[
    "fh2mods.com",
    "www.fh2mods.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "drive.google.com",
    "drive.usercontent.google.com",
];
const RESPONSE_LIMIT: u64 = 5 * 1024 * 1024;
pub const EXTRA_OPTIONS_REPOSITORY: &str = "RokkuDayo/ForzaXboxOne_ExtraOptions";
const LEGACY_EXTRA_OPTIONS_REPOSITORY: &str = "RokkuDayo/ForzaHorizon2_ExtraOptions";

pub fn canonical_repository(repository: &str) -> &str {
    if repository.eq_ignore_ascii_case(LEGACY_EXTRA_OPTIONS_REPOSITORY) {
        EXTRA_OPTIONS_REPOSITORY
    } else {
        repository
    }
}

pub fn same_repository(left: &str, right: &str) -> bool {
    canonical_repository(left).eq_ignore_ascii_case(canonical_repository(right))
}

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
    #[serde(default)]
    includes_dll_assets: bool,
}

impl CachedRelease {
    fn usable(&self, now: u64, require_dll_assets: bool) -> bool {
        now.saturating_sub(self.fetched_at) < RELEASE_CACHE_SECONDS
            && (!require_dll_assets || self.includes_dll_assets)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RepositoryDetails {
    pub repository: String,
    pub description: String,
    pub author: String,
    pub version: String,
    pub published_at: String,
}

#[derive(Serialize, Deserialize)]
struct CachedRepositoryDetails {
    fetched_at: u64,
    details: RepositoryDetails,
}

pub fn repository_details(repository: &str, force_refresh: bool) -> Result<RepositoryDetails> {
    validate_repository(repository)?;
    let digest = Sha256::digest(repository.to_lowercase().as_bytes());
    let cache = cache_dir()?.join(format!("release-details-web-{digest:x}.json"));
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    if cache.is_file() && !force_refresh {
        let cached: CachedRepositoryDetails = serde_json::from_slice(&fs::read(&cache)?)
            .with_context(|| format!("Invalid GitHub details cache at {}", cache.display()))?;
        if now.saturating_sub(cached.fetched_at) < RELEASE_CACHE_SECONDS {
            return Ok(cached.details);
        }
    }
    let client = public_client()?;
    let response = client
        .get(format!("https://github.com/{repository}"))
        .header(USER_AGENT, crate::USER_AGENT)
        .header(ACCEPT, "text/html")
        .send()
        .context("Could not read the public GitHub repository")?;
    let final_url = response.url().clone();
    let canonical = final_url.path().trim_matches('/');
    validate_repository(canonical)?;
    let body = read_bounded(response, RESPONSE_LIMIT, "GitHub repository response")?;
    let mut details = parse_repository_page(&String::from_utf8_lossy(&body), canonical)?;
    let response = client
        .head(format!("https://github.com/{canonical}/releases/latest"))
        .header(USER_AGENT, crate::USER_AGENT)
        .header(ACCEPT, "text/html")
        .send()
        .context("Could not read the public GitHub release")?;
    if response.status().as_u16() != 404 {
        let final_url = check_status(response)?.url().clone();
        let (release_repository, tag) = tag_from_release_url(&final_url)?;
        ensure!(
            release_repository.eq_ignore_ascii_case(canonical),
            "The latest release belongs to a different repository."
        );
        ensure!(!tag.is_empty(), "GitHub returned an empty release tag.");
        details.version = tag.trim_start_matches(['v', 'V']).to_owned();
    }
    write_cache(
        &cache,
        &serde_json::to_vec(&CachedRepositoryDetails {
            fetched_at: now,
            details: details.clone(),
        })?,
    )?;
    Ok(details)
}

fn parse_repository_page(body: &str, repository: &str) -> Result<RepositoryDetails> {
    let document = Html::parse_document(body);
    let selector = Selector::parse(r#"script[data-target="react-app.embeddedData"]"#).unwrap();
    for script in document.select(&selector) {
        let value: serde_json::Value = serde_json::from_str(&script.inner_html())
            .context("GitHub returned invalid repository metadata")?;
        let Some(repo) = value.pointer("/payload/codeViewLayoutRoute/repo") else {
            continue;
        };
        let author = repo["ownerLogin"]
            .as_str()
            .filter(|value| !value.is_empty())
            .context("GitHub repository has no owner")?;
        let name = repo["name"]
            .as_str()
            .filter(|value| !value.is_empty())
            .context("GitHub repository has no name")?;
        ensure!(
            format!("{author}/{name}").eq_ignore_ascii_case(repository),
            "GitHub returned metadata for a different repository."
        );
        return Ok(RepositoryDetails {
            repository: format!("{author}/{name}"),
            description: value
                .pointer("/payload/sidebarAbout/description")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            author: author.to_owned(),
            version: String::new(),
            published_at: repo["createdAt"]
                .as_str()
                .context("GitHub repository has no creation date")?
                .to_owned(),
        });
    }
    bail!("GitHub returned no public repository metadata.")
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

fn release_metadata(
    repository: &str,
    force_refresh: bool,
    require_dll_assets: bool,
) -> Result<ReleaseMetadata> {
    validate_repository(repository)?;
    let cache = cache_path(repository)?;
    if cache.is_file() && !force_refresh {
        let saved: CachedRelease = serde_json::from_slice(&fs::read(&cache)?)
            .with_context(|| format!("Invalid GitHub release cache at {}", cache.display()))?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        if saved.usable(now, require_dll_assets) {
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
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".zip") || lower.ends_with(".dll") {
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
        includes_dll_assets: true,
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
    let repository = canonical_repository(repository);
    let release = release_metadata(repository, force_refresh, false)?;
    select_release(repository, release, installed_version)
}

fn select_release(
    repository: &str,
    release: ReleaseMetadata,
    installed_version: Option<&str>,
) -> Result<Option<ReleaseUpdate>> {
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
    let extra_version = Regex::new(r"(?i)Extra[_ -]*Options[_ -]+(\d+(?:\.\d+)+)").unwrap();
    let mut selected: Option<(Asset, String)> = None;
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
        if selected
            .as_ref()
            .is_some_and(|(_, selected_version)| !has_newer_version(&version, selected_version))
        {
            continue;
        }
        selected = Some((asset, version));
        if !extra_options {
            break;
        }
    }
    if let Some((asset, version)) = selected {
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

pub fn latest_app_release(installed_version: &str) -> Result<Option<ReleaseUpdate>> {
    app_release_with(|repository| latest_release(repository, Some(installed_version), true))
}

fn app_release_with(
    mut lookup: impl FnMut(&str) -> Result<Option<ReleaseUpdate>>,
) -> Result<Option<ReleaseUpdate>> {
    const OLD: &str = "suderek22/Anthem-Mod-Loader";
    const NEW: &str = "suderek22/Anthem-Mod-Manager";
    match lookup(OLD) {
        Ok(update) => Ok(update),
        Err(first) => lookup(NEW)
            .with_context(|| format!("Both app repositories failed; {OLD}: {first:#}; {NEW}")),
    }
}

fn fh3_release_asset(release: &ReleaseMetadata) -> Result<&Asset> {
    let source =
        Regex::new(r"(?i)(?:^|[._ -])(?:src|source|sources|sourcecode)(?:[._ -]|$)").unwrap();
    let mut zips = Vec::new();
    let mut dlls = Vec::new();
    for asset in &release.assets {
        let name = asset.name.to_ascii_lowercase();
        if name.ends_with(".zip") {
            let stem = name.trim_end_matches(".zip");
            let source_suffix = (stem.ends_with("source") && !stem.ends_with("resource"))
                || stem.ends_with("sourcecode");
            if !source.is_match(&name) && !source_suffix {
                zips.push(asset);
            }
        } else if name.ends_with(".dll") {
            dlls.push(asset);
        }
    }
    let candidates = if zips.is_empty() { &dlls } else { &zips };
    match candidates.as_slice() {
        [asset] => Ok(asset),
        [] => bail!(
            "Release {} has no downloadable binary ZIP or DLL asset.",
            release.tag_name
        ),
        _ => bail!(
            "Release {} has multiple possible {} assets; install the correct package manually.",
            release.tag_name,
            if zips.is_empty() { "DLL" } else { "ZIP" }
        ),
    }
}

pub fn latest_fh3_release(
    repository: &str,
    installed_version: Option<&str>,
    force_refresh: bool,
) -> Result<Option<ReleaseUpdate>> {
    let release = release_metadata(repository, force_refresh, true)?;
    ensure!(
        !release.tag_name.trim().is_empty(),
        "The latest release has no version tag."
    );
    let version = release.tag_name.trim_start_matches(['v', 'V']);
    if installed_version.is_some_and(|installed| !has_newer_version(version, installed)) {
        return Ok(None);
    }
    let asset = fh3_release_asset(&release)?;
    validate_release_repository(&asset.browser_download_url, repository)?;
    Ok(Some(ReleaseUpdate {
        repository: repository.to_owned(),
        tag: release.tag_name.clone(),
        version: version.to_owned(),
        download_url: asset.browser_download_url.clone(),
        asset_name: asset.name.clone(),
    }))
}

fn copy_package(
    source: impl Read,
    output: &mut impl Write,
    content_length: Option<u64>,
    description: &str,
) -> Result<()> {
    ensure!(
        !content_length.is_some_and(|length| length > PACKAGE_DOWNLOAD_LIMIT),
        "{description} is larger than the 512 MiB per-package download limit."
    );
    let copied = std::io::copy(&mut source.take(PACKAGE_DOWNLOAD_LIMIT + 1), output)?;
    ensure!(
        copied <= PACKAGE_DOWNLOAD_LIMIT,
        "{description} is larger than the 512 MiB per-package download limit."
    );
    Ok(())
}

pub fn validate_release_repository(asset_url: &str, repository: &str) -> Result<()> {
    validate_repository(repository)?;
    let url = Url::parse(asset_url).context("Invalid GitHub release URL")?;
    let path = percent_decode_str(url.path()).decode_utf8()?;
    let parts: Vec<_> = path.trim_start_matches('/').split('/').collect();
    ensure!(
        url.scheme() == "https"
            && url.host_str() == Some("github.com")
            && parts.len() == 6
            && format!("{}/{}", parts[0], parts[1]).eq_ignore_ascii_case(repository)
            && parts[2] == "releases"
            && parts[3] == "download"
            && !parts[4].is_empty()
            && !parts[5].is_empty(),
        "The loader package is not a release asset from its official repository."
    );
    Ok(())
}

pub fn release_page(update: &ReleaseUpdate) -> Result<String> {
    let url = Url::parse(&update.download_url).context("Invalid GitHub release URL")?;
    let parts: Vec<_> = url
        .path_segments()
        .context("GitHub release URL has no path")?
        .collect();
    ensure!(
        url.scheme() == "https"
            && url.host_str() == Some("github.com")
            && parts.len() == 6
            && parts[2] == "releases"
            && parts[3] == "download"
            && !parts[4].is_empty(),
        "Invalid GitHub release asset URL."
    );
    let repository = format!("{}/{}", parts[0], parts[1]);
    validate_release_repository(&update.download_url, &repository)?;
    Ok(format!(
        "https://github.com/{repository}/releases/tag/{}",
        parts[4]
    ))
}

pub fn download_release(update: &ReleaseUpdate, output: &mut File) -> Result<()> {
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
        Duration::from_secs(600),
    )?;
    let response = client
        .get(url)
        .header(USER_AGENT, crate::USER_AGENT)
        .send()
        .context("Could not download the release asset")?;
    let response = check_status(response)?;
    let length = response.content_length();
    copy_package(response, &mut *output, length, "The release archive")?;
    output.sync_all()?;
    Ok(())
}

pub fn download_fh3_release(update: &ReleaseUpdate, output: &mut File) -> Result<()> {
    validate_release_repository(&update.download_url, &update.repository)?;
    let url = Url::parse(&update.download_url)?;
    let filename = percent_decode_str(
        url.path_segments()
            .context("Asset URL has no path")?
            .next_back()
            .context("Asset URL has no filename")?,
    )
    .decode_utf8()?;
    ensure!(
        filename == update.asset_name,
        "Release asset filename does not match its URL."
    );
    download_release(update, output)?;
    if update.asset_name.to_ascii_lowercase().ends_with(".dll") {
        ensure!(
            output.metadata()?.len() <= 200 * 1024 * 1024,
            "DLL exceeds the 200 MiB safety limit."
        );
        output.seek(SeekFrom::Start(0))?;
        let mut signature = [0; 2];
        output
            .read_exact(&mut signature)
            .context("Downloaded DLL is empty or incomplete")?;
        ensure!(
            &signature == b"MZ",
            "The release asset is not a Windows DLL."
        );
    }
    Ok(())
}

fn drive_download_url(url: &Url) -> Result<Option<Url>> {
    if url.host_str() != Some("drive.google.com") {
        return Ok(None);
    }
    let id = if let Some(path) = url.path().strip_prefix("/file/d/") {
        path.split('/').next().map(str::to_owned)
    } else if matches!(url.path(), "/uc" | "/open") {
        url.query_pairs()
            .find(|(key, _)| key == "id")
            .map(|(_, value)| value.into_owned())
    } else {
        None
    }
    .context("Unsupported Google Drive link; use a public file share link")?;
    ensure!(
        !id.is_empty()
            && id.len() <= 256
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
        "Invalid Google Drive file identifier."
    );
    let mut download = Url::parse_with_params(
        "https://drive.usercontent.google.com/download",
        &[("id", id.as_str()), ("export", "download")],
    )?;
    if let Some((_, key)) = url.query_pairs().find(|(name, _)| name == "resourcekey") {
        download.query_pairs_mut().append_pair("resourcekey", &key);
    }
    Ok(Some(download))
}

fn drive_confirmation_url(html: &str, source: &Url) -> Result<Url> {
    let document = Html::parse_document(html);
    let text = document
        .root_element()
        .text()
        .collect::<String>()
        .to_ascii_lowercase();
    ensure!(
        !text.contains("infected") && !text.contains("malware") && !text.contains("abusive"),
        "Google Drive has flagged this file as unsafe; download was refused."
    );
    let form_selector = Selector::parse("form#download-form").unwrap();
    let input_selector = Selector::parse("input[type=hidden]").unwrap();
    let form = document.select(&form_selector).next().context(
        "Google Drive did not provide a public download. The file may be private, quota-limited, or require sign-in.",
    )?;
    ensure!(
        form.value()
            .attr("method")
            .unwrap_or("get")
            .eq_ignore_ascii_case("get"),
        "Unsupported Google Drive download confirmation method."
    );
    let mut url = source.join(
        form.value()
            .attr("action")
            .context("Missing Google Drive download action")?,
    )?;
    ensure!(
        url.scheme() == "https"
            && url.host_str() == Some("drive.usercontent.google.com")
            && url.path() == "/download"
            && url.username().is_empty()
            && url.password().is_none()
            && url.port_or_known_default() == Some(443),
        "Unsupported Google Drive download confirmation destination."
    );
    let mut fields = Vec::new();
    for input in form.select(&input_selector) {
        let name = input
            .value()
            .attr("name")
            .context("Missing Google Drive confirmation field name")?;
        let value = input.value().attr("value").unwrap_or_default();
        ensure!(
            matches!(name, "id" | "export" | "confirm" | "uuid" | "resourcekey")
                && value.len() <= 1024
                && !fields.iter().any(|(key, _)| key == name),
            "Unsupported Google Drive confirmation field."
        );
        fields.push((name.to_owned(), value.to_owned()));
    }
    let requested = source
        .query_pairs()
        .find(|(key, _)| key == "id")
        .map(|(_, id)| id.into_owned())
        .context("Missing requested Google Drive file identifier")?;
    ensure!(
        fields
            .iter()
            .any(|(key, value)| key == "id" && value == &requested)
            && fields
                .iter()
                .any(|(key, value)| key == "confirm" && !value.is_empty()),
        "Google Drive confirmation does not match the requested file."
    );
    url.set_query(None);
    url.query_pairs_mut().extend_pairs(fields);
    Ok(url)
}

fn wrap_drive_dll(output: &mut File, disposition: &str) -> Result<()> {
    let name = Regex::new(r#"(?i)(?:^|;)\s*filename="([^"]+)""#)
        .unwrap()
        .captures(disposition)
        .map(|capture| capture[1].to_owned())
        .context("Google Drive DLL download has no supported filename")?;
    ensure!(
        Path::new(&name)
            .file_name()
            .is_some_and(|part| part == name.as_str())
            && !name.contains(['/', '\\', ':'])
            && !name.chars().any(char::is_control)
            && name.to_ascii_lowercase().ends_with(".dll")
            && output.metadata()?.len() <= 200 * 1024 * 1024,
        "Invalid Google Drive DLL filename or DLL exceeds 200 MiB."
    );
    let mut snapshot = tempfile::tempfile()?;
    output.seek(SeekFrom::Start(0))?;
    std::io::copy(output, &mut snapshot)?;
    snapshot.seek(SeekFrom::Start(0))?;
    output.set_len(0)?;
    output.seek(SeekFrom::Start(0))?;
    let mut zip = zip::ZipWriter::new(&mut *output);
    zip.start_file(
        name,
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
    )?;
    std::io::copy(&mut snapshot, &mut zip)?;
    zip.finish()?;
    Ok(())
}

pub fn download_catalog_asset(url: &str, output: &mut File) -> Result<()> {
    let url = Url::parse(url).context("Catalog package URL is invalid")?;
    ensure!(url.scheme() == "https", "Catalog packages must use HTTPS.");
    let host = url.host_str().context("Catalog package URL has no host")?;
    ensure!(
        CATALOG_DOWNLOAD_HOSTS.contains(&host),
        "Catalog package URL uses an unsupported host."
    );
    let client = redirect_client(CATALOG_DOWNLOAD_HOSTS, Duration::from_secs(600))?;
    let mut url = drive_download_url(&url)?.unwrap_or(url);
    for _ in 0..4 {
        let mut response = client
            .get(url.clone())
            .header(USER_AGENT, crate::USER_AGENT)
            .send()
            .context("Could not download the catalog package")?;
        let drive = matches!(
            response.url().host_str(),
            Some("drive.google.com" | "drive.usercontent.google.com")
        );
        if !drive {
            let response = check_status(response)?;
            let length = response.content_length();
            copy_package(response, &mut *output, length, "The catalog package")?;
            output.sync_all()?;
            return Ok(());
        }
        ensure!(
            response.status().is_success(),
            "Google Drive download returned HTTP {}. The public file may be unavailable or quota-limited.",
            response.status().as_u16()
        );
        if let Some(download) = drive_download_url(response.url())? {
            url = download;
            continue;
        }
        let disposition = response
            .headers()
            .get("Content-Disposition")
            .and_then(|header| header.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let length = response.content_length();
        let mut prefix = Vec::new();
        (&mut response).take(4).read_to_end(&mut prefix)?;
        let dll = prefix.starts_with(b"MZ");
        if dll || prefix.starts_with(b"PK\x03\x04") {
            copy_package(
                prefix.as_slice().chain(response),
                &mut *output,
                length,
                "The Google Drive package",
            )?;
            if dll {
                wrap_drive_dll(output, &disposition)?;
            }
            output.sync_all()?;
            return Ok(());
        }
        let source = response.url().clone();
        let mut html = prefix;
        response.take(RESPONSE_LIMIT + 1).read_to_end(&mut html)?;
        ensure!(
            html.len() as u64 <= RESPONSE_LIMIT,
            "Google Drive confirmation page exceeds the response limit."
        );
        let html = std::str::from_utf8(&html)
            .context("Google Drive did not return a ZIP, DLL, or download confirmation")?;
        url = drive_confirmation_url(html, &source)?;
    }
    bail!("Google Drive download confirmation did not complete; no package was installed.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extra_options_uses_latest_asset_version_not_azimuth_tag_or_asset_order() {
        let release = ReleaseMetadata {
            tag_name: "Azimuth_v1.0.4-2".into(),
            assets: ["0.7.0", "0.7.1"].iter().map(|version| Asset {
                name: format!("ForzaXB1_ExtraOptions_{version}-release.zip"),
                browser_download_url: format!("https://github.com/{EXTRA_OPTIONS_REPOSITORY}/releases/download/Azimuth_v1.0.4-2/ForzaXB1_ExtraOptions_{version}-release.zip"),
            }).collect(),
        };
        let update = select_release(EXTRA_OPTIONS_REPOSITORY, release.clone(), Some("0.7.0"))
            .unwrap()
            .unwrap();
        assert_eq!(update.version, "0.7.1");
        assert!(update.asset_name.contains("0.7.1"));
        assert!(
            select_release(EXTRA_OPTIONS_REPOSITORY, release, Some("0.7.1"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn app_update_falls_back_only_on_failure() {
        let mut calls = Vec::new();
        let result = app_release_with(|repository| {
            calls.push(repository.to_owned());
            if repository.ends_with("Loader") {
                anyhow::bail!("missing")
            }
            Ok(None)
        })
        .unwrap();
        assert!(result.is_none());
        assert_eq!(
            calls,
            [
                "suderek22/Anthem-Mod-Loader",
                "suderek22/Anthem-Mod-Manager"
            ]
        );
        let mut count = 0;
        app_release_with(|_| {
            count += 1;
            Ok(None)
        })
        .unwrap();
        assert_eq!(count, 1);
        assert!(app_release_with(|_| anyhow::bail!("offline")).is_err());
    }

    #[test]
    fn app_update_page_uses_the_actual_release_repository() {
        let update = ReleaseUpdate {
            download_url:
                "https://github.com/suderek22/Anthem-Mod-Manager/releases/download/v0.8.0/app.zip"
                    .into(),
            ..Default::default()
        };
        assert_eq!(
            release_page(&update).unwrap(),
            "https://github.com/suderek22/Anthem-Mod-Manager/releases/tag/v0.8.0"
        );
        let unsafe_update = ReleaseUpdate {
            download_url: "https://example.com/owner/repo/releases/download/v1/app.zip".into(),
            ..Default::default()
        };
        assert!(release_page(&unsafe_update).is_err());
    }

    #[test]
    fn fh3_release_selects_binary_assets_and_rejects_ambiguous_releases() {
        let release = |names: &[&str]| ReleaseMetadata {
            tag_name: "v1.0".into(),
            assets: names
                .iter()
                .map(|name| Asset {
                    name: (*name).into(),
                    browser_download_url: format!(
                        "https://github.com/owner/repo/releases/download/v1.0/{name}"
                    ),
                })
                .collect(),
        };
        for names in [
            vec!["Mod-1.0-Source.zip", "Mod-1.0.zip"],
            vec!["Mod-1.0.zip", "Mod-1.0-SOURCE.ZIP"],
            vec!["Mod-Source-1.0.zip", "Mod-1.0.zip"],
        ] {
            assert_eq!(
                fh3_release_asset(&release(&names)).unwrap().name,
                "Mod-1.0.zip"
            );
        }
        assert_eq!(
            fh3_release_asset(&release(&["Resource.zip", "source.zip"]))
                .unwrap()
                .name,
            "Resource.zip"
        );
        assert_eq!(
            fh3_release_asset(&release(&["Mod.dll", "source.zip"]))
                .unwrap()
                .name,
            "Mod.dll"
        );
        assert_eq!(
            fh3_release_asset(&release(&["Mod.dll", "Mod.zip"]))
                .unwrap()
                .name,
            "Mod.zip"
        );
        for names in [
            vec!["Mod-Source.zip"],
            vec!["one.zip", "two.zip"],
            vec!["one.dll", "two.dll"],
            vec![],
        ] {
            assert!(fh3_release_asset(&release(&names)).is_err(), "{names:?}");
        }
    }

    #[test]
    fn fh3_refreshes_legacy_zip_only_cache() {
        let legacy = r#"{"fetched_at":100,"release":{"tag_name":"v1","assets":[]}}"#;
        let mut cached: CachedRelease = serde_json::from_str(legacy).unwrap();
        assert!(cached.usable(101, false));
        assert!(!cached.usable(101, true));
        cached.includes_dll_assets = true;
        assert!(cached.usable(101, true));
        assert!(!cached.usable(100 + RELEASE_CACHE_SECONDS, true));
    }

    #[test]
    fn public_repository_page_parses_metadata_without_account_authentication() {
        let body = r#"<script data-target="react-app.embeddedData" type="application/json">
        {"payload":{"codeViewLayoutRoute":{"repo":{"ownerLogin":"Example","name":"Mod",
        "createdAt":"2025-01-02T00:00:00Z"}},"sidebarAbout":{"description":"A public mod"}}}
        </script>"#;
        let details = parse_repository_page(body, "example/mod").unwrap();
        assert_eq!(details.repository, "Example/Mod");
        assert_eq!(details.author, "Example");
        assert_eq!(details.description, "A public mod");
        assert_eq!(details.published_at, "2025-01-02T00:00:00Z");
        assert!(parse_repository_page(body, "attacker/mod").is_err());
        assert!(parse_repository_page("<html></html>", "example/mod").is_err());
    }

    #[test]
    fn extra_options_legacy_repository_resolves_without_weakening_asset_validation() {
        let legacy = "rokkudayo/ForzaHorizon2_ExtraOptions";
        assert!(same_repository(legacy, EXTRA_OPTIONS_REPOSITORY));
        assert_eq!(canonical_repository(legacy), EXTRA_OPTIONS_REPOSITORY);
        assert!(!same_repository(
            "attacker/ForzaXboxOne_ExtraOptions",
            EXTRA_OPTIONS_REPOSITORY
        ));
        let asset = "https://github.com/RokkuDayo/ForzaXboxOne_ExtraOptions/releases/download/Azimuth_v1.0.4/Forza_XB1_Extra_Options_0.6.1-Azimuth.zip";
        assert!(validate_release_repository(asset, EXTRA_OPTIONS_REPOSITORY).is_ok());
        assert!(validate_release_repository(asset, "attacker/ForzaXboxOne_ExtraOptions").is_err());
    }

    #[test]
    #[ignore = "downloads the official Extra Options release into an isolated temporary installation"]
    fn live_extra_options_installs_winmm_beside_azimuth() {
        let update = latest_release("RokkuDayo/ForzaHorizon2_ExtraOptions", None, true)
            .unwrap()
            .unwrap();
        validate_release_repository(&update.download_url, EXTRA_OPTIONS_REPOSITORY).unwrap();
        let mut archive = tempfile::tempfile().unwrap();
        download_release(&update, &mut archive).unwrap();
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("azimuth.exe"), b"test").unwrap();
        let source =
            crate::core::archive_source_folder(&mut archive, crate::core::Game::Fh2, false)
                .unwrap();
        crate::core::install_mod_archive_file(
            &mut archive,
            root.path(),
            root.path(),
            Some("winmm.dll"),
            false,
            None,
            true,
            &source,
        )
        .unwrap();
        assert!(root.path().join("winmm.dll").is_file());
    }

    #[test]
    fn loader_release_asset_must_belong_to_official_repository() {
        let repository = "Trinculo54/fh2-mod-platform";
        assert!(
            validate_release_repository(
                "https://github.com/Trinculo54/fh2-mod-platform/releases/download/v1/loader.zip",
                repository
            )
            .is_ok()
        );
        for url in [
            "https://github.com/attacker/package/releases/download/v1/loader.zip",
            "https://drive.google.com/loader.zip",
            "https://github.com/Trinculo54/fh2-mod-platform/releases/download/v1/../../attacker.zip",
        ] {
            assert!(
                validate_release_repository(url, repository).is_err(),
                "{url}"
            );
        }
    }

    #[test]
    fn drive_links_only_resolve_supported_public_files() {
        for link in [
            "https://drive.google.com/file/d/public_id/view?usp=sharing",
            "https://drive.google.com/open?id=public_id",
            "https://drive.google.com/uc?id=public_id&export=download",
        ] {
            let download = drive_download_url(&Url::parse(link).unwrap())
                .unwrap()
                .unwrap();
            assert_eq!(download.host_str(), Some("drive.usercontent.google.com"));
            assert!(
                download
                    .query_pairs()
                    .any(|(key, value)| key == "id" && value == "public_id")
            );
        }
        assert!(
            drive_download_url(&Url::parse("https://drive.google.com/drive/folders/id").unwrap())
                .is_err()
        );
        assert!(
            drive_download_url(&Url::parse("https://drive.google.com/open?id=../bad").unwrap())
                .is_err()
        );
        assert!(
            drive_download_url(&Url::parse("https://example.com/file/d/id/view").unwrap())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn drive_confirmation_is_bound_to_the_requested_file_and_host() {
        let source =
            Url::parse("https://drive.usercontent.google.com/download?id=public_id").unwrap();
        let html = r#"<form id="download-form" action="https://drive.usercontent.google.com/download" method="get">
            <input type="hidden" name="id" value="public_id">
            <input type="hidden" name="export" value="download">
            <input type="hidden" name="confirm" value="t">
            <input type="hidden" name="uuid" value="token">
        </form>"#;
        let download = drive_confirmation_url(html, &source).unwrap();
        assert!(
            download
                .query_pairs()
                .any(|(key, value)| key == "uuid" && value == "token")
        );
        assert!(
            drive_confirmation_url(
                &html.replace(
                    "https://drive.usercontent.google.com/download",
                    "https://example.com/download"
                ),
                &source
            )
            .is_err()
        );
        assert!(
            drive_confirmation_url(
                &html.replace("value=\"public_id\"", "value=\"different\""),
                &source
            )
            .is_err()
        );
        assert!(
            drive_confirmation_url("<html>Sign in to access this file</html>", &source).is_err()
        );
        assert!(drive_confirmation_url(&format!("This file is infected{html}"), &source).is_err());
    }

    #[test]
    fn drive_dll_uses_existing_zip_installation_and_rejects_unsafe_names() {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(b"MZtest").unwrap();
        assert!(wrap_drive_dll(&mut file, "attachment; filename=\"..\\outside.dll\"").is_err());
        wrap_drive_dll(&mut file, "attachment; filename=\"mod.dll\"").unwrap();
        file.seek(SeekFrom::Start(0)).unwrap();
        let mut zip = zip::ZipArchive::new(file).unwrap();
        let mut bytes = Vec::new();
        zip.by_name("mod.dll")
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, b"MZtest");
    }

    #[test]
    #[ignore = "downloads the public Drizzle DLL from Google Drive and installs it into a temporary folder"]
    fn live_drive_drizzle_installs() {
        let mut archive = tempfile::tempfile().unwrap();
        download_catalog_asset(
            "https://fh2mods.com/api/mods/drizzle/download",
            &mut archive,
        )
        .unwrap();
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("fh2-mods");
        crate::core::install_mod_archive_file(
            &mut archive,
            root.path(),
            &target,
            Some("Drizzle.dll"),
            false,
            None,
            false,
            "fh2-mods",
        )
        .unwrap();
        assert!(target.join("Drizzle.dll").is_file());
    }

    #[test]
    fn package_download_limit_is_per_package_and_checks_streams_without_length() {
        let large_mod = 275 * 1024 * 1024;
        copy_package(
            std::io::repeat(0).take(large_mod),
            &mut std::io::sink(),
            Some(large_mod),
            "The catalog package",
        )
        .unwrap();
        assert!(
            copy_package(
                std::io::empty(),
                &mut std::io::sink(),
                Some(PACKAGE_DOWNLOAD_LIMIT + 1),
                "The catalog package",
            )
            .is_err()
        );
        assert!(
            copy_package(
                std::io::repeat(0).take(PACKAGE_DOWNLOAD_LIMIT + 1),
                &mut std::io::sink(),
                None,
                "The catalog package",
            )
            .is_err()
        );
    }

    #[test]
    #[ignore = "downloads and installs the large live Custom Main Menu package in a temporary directory"]
    fn live_large_catalog_package_installs() {
        let mut archive = tempfile::tempfile().unwrap();
        download_catalog_asset(
            "https://fh2mods.com/api/mods/custommainmenu/download",
            &mut archive,
        )
        .unwrap();
        assert!(archive.metadata().unwrap().len() > 200 * 1024 * 1024);
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("fh2-mods");
        let result = crate::core::install_mod_archive_file(
            &mut archive,
            root.path(),
            &target,
            None,
            false,
            None,
            false,
            "fh2-mods",
        )
        .unwrap();
        assert!(!result.installed.is_empty());
    }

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
