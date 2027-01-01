use crate::core::Game;
use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use reqwest::blocking::Client;
use reqwest::header::{ACCEPT, USER_AGENT};
use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;
use std::time::Duration;
use url::Url;

pub const DEFAULT_REGISTRY_URL: &str = "https://fh2mods.com/api/mods/v1?kind=all";
pub const FH3_REGISTRY_URL: &str = "https://thelapboard.com/api/collections/fh3_mods/records";
pub const PLUGIN_REGISTRY_URL: &str = "https://thelapboard.com/api/collections/aml_plugins/records";
const PAGE_LIMIT: usize = 100;
const MAX_PAGES: usize = 100;
const PAGE_SIZE_LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct CatalogPlugin {
    pub name: String,
    pub description: String,
    pub repository: String,
}

fn map_catalog_plugin(item: &Value) -> Result<CatalogPlugin> {
    let name = text(item, &["name"]);
    let source = text(item, &["github_url"]);
    ensure!(!name.is_empty(), "Plugin catalog record has no name.");
    let url = Url::parse(&source).context("Plugin catalog has an invalid GitHub URL")?;
    let segments = url
        .path_segments()
        .context("Plugin repository has no path")?
        .collect::<Vec<_>>();
    ensure!(
        url.scheme() == "https"
            && url.host_str() == Some("github.com")
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && segments.len() == 2,
        "Plugin catalog contains an unsupported GitHub repository URL."
    );
    let repository = repository_from_source(&source);
    crate::github::validate_repository(&repository)?;
    Ok(CatalogPlugin {
        name,
        description: text(item, &["description"]),
        repository,
    })
}

#[cfg(test)]
mod plugin_catalog_tests {
    use super::*;

    #[test]
    fn parses_public_plugin_records_and_rejects_untrusted_urls() {
        let mut record = serde_json::json!({
            "name": "Changelog",
            "description": "Release history",
            "github_url": "https://github.com/suderek22/AML-Changelog"
        });
        let plugin = map_catalog_plugin(&record).unwrap();
        assert_eq!(plugin.repository, "suderek22/AML-Changelog");
        assert_eq!(plugin.description, "Release history");
        for source in [
            "http://github.com/a/b",
            "https://github.com/a/b/extra",
            "https://github.com@evil.example/a/b",
            "https://github.com/a/b?x=1",
        ] {
            record["github_url"] = source.into();
            assert!(map_catalog_plugin(&record).is_err(), "{source}");
        }
    }
}

pub fn fetch_plugin_catalog() -> Result<Vec<CatalogPlugin>> {
    let client = client(&["thelapboard.com"])?;
    let mut catalog = Vec::new();
    let mut repositories = std::collections::HashSet::new();
    for page in 1..=MAX_PAGES {
        let mut url = Url::parse(PLUGIN_REGISTRY_URL)?;
        url.query_pairs_mut()
            .append_pair("perPage", &PAGE_LIMIT.to_string())
            .append_pair("page", &page.to_string());
        let response = client
            .get(url)
            .header(USER_AGENT, crate::USER_AGENT)
            .header(ACCEPT, "application/json")
            .send()
            .context("Could not read the plugin catalog")?;
        ensure!(
            response.status().is_success(),
            "Plugin catalog returned HTTP {}.",
            response.status()
        );
        ensure!(
            !response
                .content_length()
                .is_some_and(|size| size > PAGE_SIZE_LIMIT),
            "Plugin catalog response is too large."
        );
        let mut bytes = Vec::new();
        response
            .take(PAGE_SIZE_LIMIT + 1)
            .read_to_end(&mut bytes)
            .context("Could not read plugin catalog response")?;
        ensure!(
            bytes.len() as u64 <= PAGE_SIZE_LIMIT,
            "Plugin catalog response is too large."
        );
        let payload: Value =
            serde_json::from_slice(&bytes).context("Plugin catalog returned invalid JSON")?;
        let total_pages = payload["totalPages"]
            .as_u64()
            .context("Plugin catalog has invalid pagination")?;
        ensure!(
            total_pages <= MAX_PAGES as u64,
            "Plugin catalog exceeds the page limit."
        );
        let items = payload["items"]
            .as_array()
            .context("Plugin catalog has no items list")?;
        for item in items {
            let plugin = map_catalog_plugin(item)?;
            ensure!(
                repositories.insert(plugin.repository.to_ascii_lowercase()),
                "Plugin catalog contains a duplicate repository."
            );
            catalog.push(plugin);
        }
        if page as u64 >= total_pages {
            return Ok(catalog);
        }
    }
    bail!("Plugin catalog exceeds the page limit.")
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ModRequirement {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub version: String,
    #[serde(default = "required_by_default")]
    pub required: bool,
}

fn required_by_default() -> bool {
    true
}

impl std::fmt::Display for ModRequirement {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{} {}", self.label, self.version.trim()).map(|_| ())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CatalogMod {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub download_url: String,
    #[serde(default)]
    pub repository: String,
    #[serde(default)]
    pub dll_name: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub canonical_url: String,
    #[serde(default)]
    pub requirements: Vec<ModRequirement>,
    #[serde(default)]
    pub published_at: String,
    #[serde(default)]
    pub cover_url: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub source_url: String,
    #[serde(default)]
    pub downloads: Option<u64>,
    #[serde(default)]
    pub fast_furious_supported: bool,
    #[serde(default)]
    pub games: Option<Vec<String>>,
    #[serde(default)]
    pub fh3_catalog: bool,
}

impl CatalogMod {
    pub fn supports_game(&self, game: Game) -> bool {
        if let Some(games) = &self.games {
            let id = match game {
                Game::Fh2 => "fh2",
                Game::Fh2FastFurious => "fh2-fast-furious",
                Game::Fh3 => "fh3",
                Game::Plugin(_) => return false,
            };
            return games.iter().any(|entry| entry.eq_ignore_ascii_case(id));
        }
        match game {
            Game::Fh2 => true,
            Game::Fh2FastFurious => self.fast_furious_supported,
            Game::Fh3 | Game::Plugin(_) => false,
        }
    }
}

fn default_kind() -> String {
    "mod".into()
}

fn text(item: &Value, keys: &[&str]) -> String {
    keys.iter()
        .find_map(|key| item.get(*key).and_then(Value::as_str).map(str::trim))
        .filter(|value| !value.is_empty())
        .unwrap_or_default()
        .to_owned()
}

fn items_from_payload(value: &Value) -> Result<Vec<Value>> {
    if let Some(items) = value.as_array() {
        return Ok(items
            .iter()
            .filter(|item| item.is_object())
            .cloned()
            .collect());
    }
    if let Some(object) = value.as_object() {
        for key in ["mods", "items", "results", "data"] {
            if let Some(items) = object.get(key) {
                if items.is_array() {
                    return Ok(items
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|item| item.is_object())
                        .cloned()
                        .collect());
                }
                if items.is_object() {
                    return items_from_payload(items);
                }
            }
        }
    }
    bail!("The registry response did not contain a recognized mod list.")
}

fn requirements(item: &Value) -> Vec<ModRequirement> {
    let mut result = Vec::new();
    for field in ["requirements", "dependencies"] {
        let Some(values) = item.get(field).and_then(Value::as_array) else {
            continue;
        };
        for dependency in values {
            if !dependency.is_object() {
                continue;
            }
            let key = text(dependency, &["key", "id", "slug"]);
            let label = text(dependency, &["label", "name"]);
            let label = if label.is_empty() { key.clone() } else { label };
            if label.is_empty() {
                continue;
            }
            let identity = if key.is_empty() {
                label.to_lowercase()
            } else {
                key.to_lowercase()
            };
            let version = text(dependency, &["version", "minimumVersion", "minVersion"]);
            if let Some(existing) = result.iter_mut().find(|entry: &&mut ModRequirement| {
                let entry: &ModRequirement = entry;
                (if entry.key.is_empty() {
                    &entry.label
                } else {
                    &entry.key
                })
                .eq_ignore_ascii_case(&identity)
            }) {
                if existing.version.is_empty() {
                    existing.version = version;
                }
                if existing.label.eq_ignore_ascii_case(&existing.key)
                    && !label.eq_ignore_ascii_case(&existing.key)
                {
                    existing.label = label;
                }
                if dependency.get("required").and_then(Value::as_bool) == Some(false) {
                    existing.required = false;
                }
                continue;
            }
            result.push(ModRequirement {
                key,
                label,
                version,
                required: dependency.get("required").and_then(Value::as_bool) != Some(false),
            });
        }
    }
    result
}

fn repository_from_source(source: &str) -> String {
    let Ok(url) = Url::parse(source) else {
        return String::new();
    };
    if url.scheme() != "https" || url.host_str() != Some("github.com") {
        return String::new();
    }
    url.path_segments()
        .map(|mut segments| {
            let owner = segments.next().unwrap_or_default();
            let repo = segments.next().unwrap_or_default().trim_end_matches(".git");
            if owner.is_empty() || repo.is_empty() {
                String::new()
            } else {
                format!("{owner}/{repo}")
            }
        })
        .unwrap_or_default()
}

fn map_mod(item: &Value) -> Result<Option<CatalogMod>> {
    let name = text(item, &["title", "name", "display_name"]);
    if name.is_empty() {
        return Ok(None);
    }
    let source_url = text(
        item,
        &["sourceUrl", "source_url", "repository", "repo", "github"],
    );
    let repository = repository_from_source(&source_url);
    let cover_url = item
        .get("screenshots")
        .and_then(Value::as_array)
        .and_then(|screenshots| {
            screenshots
                .iter()
                .find_map(|shot| shot.get("src").and_then(Value::as_str))
        })
        .unwrap_or_default()
        .to_owned();
    let owner = item.get("owner").unwrap_or(&Value::Null);
    let games = match item.get("games") {
        None | Some(Value::Null) => None,
        Some(Value::Array(games)) => Some(
            games
                .iter()
                .map(|game| {
                    game.as_str()
                        .map(str::to_owned)
                        .context("FH2Mods returned an invalid game tag")
                })
                .collect::<Result<Vec<_>>>()?,
        ),
        Some(_) => bail!("FH2Mods returned invalid game tags for {name}"),
    };
    Ok(Some(CatalogMod {
        name,
        description: text(item, &["summary", "description"]),
        version: text(item, &["version", "latest_version", "tag_name"]),
        download_url: text(
            item,
            &["downloadUrl", "download_url", "download", "asset_url"],
        ),
        repository,
        dll_name: text(item, &["dll", "dll_name", "dllName", "primaryDll"]),
        slug: text(item, &["slug", "id"]),
        kind: {
            let kind = text(item, &["kind"]);
            if kind.is_empty() {
                "mod".to_owned()
            } else {
                kind
            }
        },
        category: text(item, &["category"]),
        canonical_url: text(item, &["canonicalUrl", "canonical_url"]),
        requirements: requirements(item),
        published_at: text(item, &["publishedAt", "createdAt"]),
        cover_url,
        author: {
            let author = text(item, &["author", "authorName"]);
            if author.is_empty() {
                text(owner, &["name", "username"])
            } else {
                author
            }
        },
        source_url,
        downloads: item.pointer("/downloads/total").and_then(Value::as_u64),
        fast_furious_supported: games.as_ref().map_or_else(
            || {
                item.get("fastFuriousSupported")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            },
            |games| {
                games
                    .iter()
                    .any(|game| game.eq_ignore_ascii_case("fh2-fast-furious"))
            },
        ),
        games,
        fh3_catalog: false,
    }))
}

fn client(allowed_hosts: &'static [&'static str]) -> Result<Client> {
    Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            let url = attempt.url();
            if attempt.previous().len() >= 10
                || url.scheme() != "https"
                || !url
                    .host_str()
                    .is_some_and(|host| allowed_hosts.contains(&host))
            {
                return attempt.error("redirect outside trusted HTTPS hosts");
            }
            attempt.follow()
        }))
        .build()
        .context("Could not create an HTTPS client")
}

fn page_url(base: &Url, page: usize) -> Url {
    let retained = base
        .query_pairs()
        .filter(|(key, _)| !matches!(key.as_ref(), "kind" | "limit" | "page"))
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect::<Vec<_>>();
    let mut url = base.clone();
    {
        let mut query = url.query_pairs_mut();
        query.clear().extend_pairs(retained);
        query
            .append_pair("kind", "all")
            .append_pair("limit", &PAGE_LIMIT.to_string())
            .append_pair("page", &page.to_string());
    }
    url
}

fn request_page(client: &Client, url: &Url) -> Result<Value> {
    let response = client
        .get(url.clone())
        .header(ACCEPT, "application/json")
        .header(USER_AGENT, crate::USER_AGENT)
        .send()
        .context("Could not read the FH2Mods registry")?;
    let status = response.status();
    if !status.is_success() {
        let retry = response
            .headers()
            .get("Retry-After")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let mut error_bytes = Vec::new();
        response
            .take(64 * 1024 + 1)
            .read_to_end(&mut error_bytes)
            .context("Could not read FH2Mods error response")?;
        let message = serde_json::from_slice::<Value>(&error_bytes)
            .ok()
            .and_then(|body| {
                body.pointer("/error/message")
                    .or_else(|| body.get("message"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .filter(|message| !message.is_empty())
            .unwrap_or_default();
        if status.as_u16() == 429 {
            bail!(
                "FH2Mods rate-limited the catalog request. Retry {}. {}",
                if retry.is_empty() {
                    "later".to_owned()
                } else {
                    format!("after {retry} seconds")
                },
                message
            );
        }
        bail!(
            "FH2Mods registry returned HTTP {}{}.",
            status.as_u16(),
            if message.is_empty() {
                String::new()
            } else {
                format!(": {message}")
            }
        );
    }
    if response
        .content_length()
        .is_some_and(|size| size > PAGE_SIZE_LIMIT)
    {
        bail!("FH2Mods catalog page exceeded the 16 MiB response limit.");
    }
    let mut bytes = Vec::new();
    response
        .take(PAGE_SIZE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .context("Could not read FH2Mods catalog response")?;
    ensure!(
        bytes.len() as u64 <= PAGE_SIZE_LIMIT,
        "FH2Mods catalog page exceeded the 16 MiB response limit."
    );
    let value: Value = serde_json::from_slice(&bytes).context("FH2Mods returned invalid JSON")?;
    ensure!(
        value.is_object(),
        "FH2Mods returned an invalid catalog response."
    );
    Ok(value)
}

pub fn fetch_catalog(url: &str) -> Result<Vec<CatalogMod>> {
    let parsed = Url::parse(url).context("The catalog URL is invalid")?;
    ensure!(
        parsed.scheme() == "https"
            && matches!(parsed.host_str(), Some("fh2mods.com" | "www.fh2mods.com")),
        "The catalog URL must use HTTPS on fh2mods.com."
    );
    let client = client(&["fh2mods.com", "www.fh2mods.com"])?;
    let mut catalog = Vec::new();
    let mut slugs = std::collections::HashSet::new();
    for page in 1..=MAX_PAGES {
        let payload = request_page(&client, &page_url(&parsed, page))?;
        let items = items_from_payload(&payload)?;
        for item in &items {
            let Some(mod_info) = map_mod(item)? else {
                continue;
            };
            if !mod_info.slug.is_empty() && !slugs.insert(mod_info.slug.to_lowercase()) {
                continue;
            }
            catalog.push(mod_info);
        }
        let has_next = payload
            .get("pagination")
            .and_then(|value| value.get("hasNext"))
            .and_then(Value::as_bool);
        if has_next == Some(false) || (has_next.is_none() && items.len() < PAGE_LIMIT) {
            return Ok(catalog);
        }
    }
    bail!("FH2Mods catalog exceeded the {MAX_PAGES}-page safety limit.")
}

fn map_fh3_mod(item: &Value) -> Result<CatalogMod> {
    let name = text(item, &["name"]);
    let id = text(item, &["id"]);
    let collection = text(item, &["collectionId"]);
    let source_url = text(item, &["github_url"]);
    ensure!(
        !name.is_empty() && !id.is_empty() && !collection.is_empty(),
        "FH3 catalog record is missing its name or identity."
    );
    ensure!(
        id.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            && collection
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
        "FH3 catalog record has an invalid identity."
    );
    let source = Url::parse(&source_url).context("FH3 catalog contains an invalid GitHub URL")?;
    let segments = source
        .path_segments()
        .context("FH3 repository has no path")?
        .collect::<Vec<_>>();
    ensure!(
        source.scheme() == "https"
            && source.host_str() == Some("github.com")
            && source.username().is_empty()
            && source.password().is_none()
            && source.query().is_none()
            && source.fragment().is_none()
            && segments.len() == 2,
        "FH3 catalog contains an unsupported GitHub repository URL."
    );
    let repository = repository_from_source(&source_url);
    crate::github::validate_repository(&repository)?;
    let cover = text(item, &["cover"]);
    ensure!(
        cover.is_empty()
            || (cover != "."
                && cover != ".."
                && cover
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))),
        "FH3 catalog record has an invalid cover filename."
    );
    let cover_url = if cover.is_empty() {
        String::new()
    } else {
        let mut url = Url::parse("https://thelapboard.com/api/files/")?;
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("Invalid FH3 cover base URL"))?
            .pop_if_empty()
            .push(&collection)
            .push(&id)
            .push(&cover);
        url.to_string()
    };
    Ok(CatalogMod {
        name,
        author: repository.split('/').next().unwrap_or_default().to_owned(),
        repository,
        slug: format!("fh3-record-{id}"),
        kind: default_kind(),
        cover_url,
        source_url,
        downloads: Some(0),
        games: Some(vec!["fh3".into()]),
        fh3_catalog: true,
        ..Default::default()
    })
}

pub fn fetch_fh3_catalog(force_refresh: bool) -> Result<(Vec<CatalogMod>, Vec<String>)> {
    let client = client(&["thelapboard.com"])?;
    let mut catalog = Vec::new();
    let mut ids = std::collections::HashSet::new();
    let mut warnings = Vec::new();
    for page in 1..=MAX_PAGES {
        let mut url = Url::parse(FH3_REGISTRY_URL)?;
        url.query_pairs_mut()
            .append_pair("perPage", &PAGE_LIMIT.to_string())
            .append_pair("page", &page.to_string());
        let response = client
            .get(url)
            .header(USER_AGENT, crate::USER_AGENT)
            .header(ACCEPT, "application/json")
            .send()
            .context("Could not read the FH3 catalog")?;
        ensure!(
            response.status().is_success(),
            "FH3 catalog returned HTTP {}.",
            response.status().as_u16()
        );
        ensure!(
            !response
                .content_length()
                .is_some_and(|size| size > PAGE_SIZE_LIMIT),
            "FH3 catalog response exceeds the 16 MiB limit."
        );
        let mut bytes = Vec::new();
        response
            .take(PAGE_SIZE_LIMIT + 1)
            .read_to_end(&mut bytes)
            .context("Could not read FH3 catalog response")?;
        ensure!(
            bytes.len() as u64 <= PAGE_SIZE_LIMIT,
            "FH3 catalog response exceeds the 16 MiB limit."
        );
        let payload: Value =
            serde_json::from_slice(&bytes).context("FH3 catalog returned invalid JSON")?;
        let total_pages = payload["totalPages"]
            .as_u64()
            .context("FH3 catalog has invalid pagination")?;
        ensure!(
            total_pages <= MAX_PAGES as u64,
            "FH3 catalog exceeds the page limit."
        );
        let items = payload["items"]
            .as_array()
            .context("FH3 catalog has no items list")?;
        for item in items {
            ensure!(item.is_object(), "FH3 catalog contains an invalid record.");
            let mut item = map_fh3_mod(item)?;
            ensure!(
                ids.insert(item.slug.clone()),
                "FH3 catalog contains a duplicate record."
            );
            match crate::github::repository_details(&item.repository, force_refresh) {
                Ok(details) => {
                    item.description = details.description;
                    item.author = details.author;
                    item.version = details.version;
                    item.published_at = details.published_at;
                    item.repository = details.repository;
                    item.source_url = format!("https://github.com/{}", item.repository);
                }
                Err(error) => warnings.push(format!("{}: {error:#}", item.name)),
            }
            catalog.push(item);
        }
        if page as u64 >= total_pages {
            return Ok((catalog, warnings));
        }
    }
    bail!("FH3 catalog exceeded the {MAX_PAGES}-page safety limit.")
}

pub fn fetch_download_counts(
    catalog: &[CatalogMod],
    mut on_count: impl FnMut(&str, Option<u64>),
) -> Result<()> {
    let client = client(&["fh2mods.com", "www.fh2mods.com"])?;
    for item in catalog.iter().filter(|item| item.kind == "mod") {
        std::thread::sleep(Duration::from_millis(650));
        let mut url = Url::parse("https://fh2mods.com/api/mods/v1/")?;
        url.path_segments_mut()
            .expect("HTTPS URL supports path segments")
            .pop_if_empty()
            .push(&item.slug);
        let payload = request_page(&client, &url)
            .with_context(|| format!("Could not read download count for {}", item.name))?;
        let count = download_count(&payload)?;
        on_count(&item.slug, count);
    }
    Ok(())
}

fn download_count(payload: &Value) -> Result<Option<u64>> {
    let data = payload
        .get("data")
        .context("FH2Mods returned no mod details")?;
    ensure!(data.is_object(), "FH2Mods returned invalid mod details.");
    match data.get("downloads") {
        None | Some(Value::Null) => Ok(None),
        Some(downloads) => {
            let total = downloads
                .get("total")
                .context("FH2Mods returned no download total")?;
            if total.is_null() {
                Ok(None)
            } else {
                total
                    .as_u64()
                    .map(Some)
                    .context("FH2Mods returned an invalid download total")
            }
        }
    }
}

fn find_requirement_section(document: &Html) -> Result<ElementRef<'_>> {
    let heading_selector = Selector::parse("h2").unwrap();
    let section_selector = Selector::parse("section").unwrap();
    for heading in document.select(&heading_selector) {
        if heading
            .text()
            .collect::<String>()
            .trim()
            .eq_ignore_ascii_case("requirements")
        {
            for section in document.select(&section_selector) {
                if section
                    .select(&heading_selector)
                    .any(|candidate| candidate.id() == heading.id())
                {
                    return Ok(section);
                }
            }
            return Ok(heading);
        }
    }
    bail!("FH2Mods did not return its website Requirements section.")
}

fn requirement_from_row(anchor: ElementRef<'_>, section: ElementRef<'_>) -> Result<ModRequirement> {
    let label = anchor.text().collect::<String>().trim().to_owned();
    let href = anchor.value().attr("href").unwrap_or_default();
    let parsed = Url::parse(href)
        .or_else(|_| Url::parse(&format!("https://fh2mods.com{href}")))
        .context("FH2Mods returned an invalid dependency link")?;
    ensure!(
        parsed.scheme() == "https"
            && matches!(parsed.host_str(), Some("fh2mods.com" | "www.fh2mods.com")),
        "FH2Mods returned an unsupported dependency link."
    );
    let key = parsed
        .path()
        .strip_prefix("/mods/")
        .unwrap_or_default()
        .to_owned();
    ensure!(
        Regex::new(r"^[a-z0-9]+(?:-[a-z0-9]+)*$")
            .unwrap()
            .is_match(&key),
        "FH2Mods returned an invalid dependency slug."
    );
    let anchors = Selector::parse("a[href]").unwrap();
    let status = Regex::new(r"(?i)\b(Required|Optional)\b").unwrap();
    let mut row_text = None;
    let mut ancestor = anchor.parent();
    while let Some(node) = ancestor {
        if let Some(element) = ElementRef::wrap(node) {
            let name = element.value().name();
            let text = element.text().collect::<Vec<_>>().join(" ");
            let anchor_count = element.select(&anchors).count();
            if matches!(name, "li" | "tr" | "article")
                || (name == "div" && anchor_count == 1 && status.is_match(&text))
                || (element.id() == section.id() && anchor_count == 1)
            {
                row_text = Some(text);
                break;
            }
        }
        ancestor = node.parent();
    }
    let row_text = row_text.context("Could not identify the FH2Mods website requirement row.")?;
    let status = status
        .captures(&row_text)
        .context("FH2Mods returned an unrecognized website requirement row.")?;
    let version = if Regex::new(r"(?i)\bVersion\b").unwrap().is_match(&row_text) {
        Regex::new(r"(?i)\bVersion\s+([vV]?\d+(?:\.\d+)*)(?:\s+or newer|\+)?")
            .unwrap()
            .captures(&row_text)
            .with_context(|| {
                format!("Could not read the website version requirement for {label}")
            })?[1]
            .to_owned()
    } else {
        String::new()
    };
    Ok(ModRequirement {
        key,
        label,
        version,
        required: status[1].eq_ignore_ascii_case("required"),
    })
}

fn parse_website_requirements(html: &str) -> Result<Vec<ModRequirement>> {
    let document = Html::parse_document(html);
    let section = find_requirement_section(&document)?;
    let selector = Selector::parse("a[href]").unwrap();
    let mut result = Vec::new();
    for anchor in section.select(&selector) {
        let href = anchor.value().attr("href").unwrap_or_default();
        if !href.contains("/mods/") {
            continue;
        }
        let requirement = requirement_from_row(anchor, section)?;
        if !result
            .iter()
            .any(|item: &ModRequirement| item.key == requirement.key)
        {
            result.push(requirement);
        }
    }
    if result.is_empty() {
        let text = section.text().collect::<String>().to_lowercase();
        ensure!(
            text.contains("no requirements") || text.contains("no additional requirements"),
            "Could not confirm whether the FH2Mods website lists any requirements."
        );
    }
    Ok(result)
}

pub fn fetch_website_requirements(slug: &str) -> Result<Vec<ModRequirement>> {
    ensure!(
        Regex::new(r"^[a-z0-9]+(?:-[a-z0-9]+)*$")
            .unwrap()
            .is_match(slug),
        "The website requirement lookup needs a valid catalog slug."
    );
    let url = Url::parse_with_params(
        &format!("https://fh2mods.com/mods/{slug}"),
        &[("tab", "requirements")],
    )?;
    let client = client(&["fh2mods.com", "www.fh2mods.com"])?;
    let response = client
        .get(url.clone())
        .header(ACCEPT, "text/html")
        .header(USER_AGENT, crate::USER_AGENT)
        .send()
        .context("Could not read FH2Mods website requirements")?;
    ensure!(
        response.status().is_success(),
        "FH2Mods website requirements returned HTTP {}.",
        response.status().as_u16()
    );
    ensure!(
        response.url().scheme() == "https"
            && matches!(
                response.url().host_str(),
                Some("fh2mods.com" | "www.fh2mods.com")
            )
            && response.url().path() == format!("/mods/{slug}"),
        "The website requirements lookup redirected outside the selected FH2Mods page."
    );
    if response
        .content_length()
        .is_some_and(|size| size > 5 * 1024 * 1024)
    {
        bail!("The website requirements page exceeded the 5 MiB response limit.");
    }
    let mut bytes = Vec::new();
    response.take(5 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 5 * 1024 * 1024,
        "The website requirements page exceeded the 5 MiB response limit."
    );
    parse_website_requirements(&String::from_utf8_lossy(&bytes))
}

pub fn download_cover(url: &str) -> Result<Vec<u8>> {
    const LIMIT: u64 = 25 * 1024 * 1024;
    const HOSTS: &[&str] = &[
        "media.refil.cc",
        "fh2mods.com",
        "www.fh2mods.com",
        "i.imgur.com",
        "images.unsplash.com",
        "raw.githubusercontent.com",
        "github.com",
        "user-images.githubusercontent.com",
        "private-user-images.githubusercontent.com",
        "gitee.com",
        "img.itch.zone",
        "thelapboard.com",
    ];
    let url = Url::parse(url).context("Cover URL is invalid")?;
    ensure!(
        url.scheme() == "https" && url.host_str().is_some_and(|host| HOSTS.contains(&host)),
        "Cover uses an unsupported image host."
    );
    let client = client(HOSTS)?;
    let response = client
        .get(url)
        .header(USER_AGENT, crate::USER_AGENT)
        .send()
        .context("Could not download cover")?;
    ensure!(
        response.status().is_success(),
        "Cover download returned HTTP {}.",
        response.status().as_u16()
    );
    if response.content_length().is_some_and(|size| size > LIMIT) {
        bail!("Cover exceeds the 25 MiB limit.");
    }
    let mut bytes = Vec::new();
    response.take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= LIMIT,
        "Cover exceeds the 25 MiB limit."
    );
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fh3_records_are_scoped_to_fh3_and_validate_links_and_cover_paths() {
        let record = serde_json::json!({
            "name": "Example", "id": "abc123", "collectionId": "pbc123",
            "github_url": "https://github.com/owner/example", "cover": "cover_name.png"
        });
        let item = map_fh3_mod(&record).unwrap();
        assert_eq!(item.repository, "owner/example");
        assert_eq!(item.author, "owner");
        assert_eq!(item.downloads, Some(0));
        assert_eq!(item.slug, "fh3-record-abc123");
        crate::profiles::Profile {
            format: 1,
            name: "FH3".into(),
            game: Game::Fh3,
            mods: vec![crate::profiles::ProfileMod {
                dll: "example.dll".into(),
                enabled: true,
                root_loader: false,
                slug: item.slug.clone(),
                ini: None,
            }],
        }
        .validate()
        .unwrap();
        assert_eq!(
            item.cover_url,
            "https://thelapboard.com/api/files/pbc123/abc123/cover_name.png"
        );
        assert!(item.supports_game(Game::Fh3));
        assert!(!item.supports_game(Game::Fh2));
        assert!(!item.supports_game(Game::Fh2FastFurious));
        for (field, value) in [
            ("github_url", "https://github.com/owner/example/releases"),
            (
                "github_url",
                "https://github.com.attacker.test/owner/example",
            ),
            ("id", "../other"),
            ("cover", "../secret"),
        ] {
            let mut invalid = record.clone();
            invalid[field] = value.into();
            assert!(map_fh3_mod(&invalid).is_err(), "{field}: {value}");
        }
        let mut no_cover = record;
        no_cover["cover"] = "".into();
        assert!(map_fh3_mod(&no_cover).unwrap().cover_url.is_empty());
    }

    #[test]
    #[ignore = "accesses the live FH3 catalog, GitHub, and a public release"]
    fn live_fh3_catalog_and_installation() {
        let (catalog, warnings) = fetch_fh3_catalog(false).unwrap();
        eprintln!("Loaded {} FH3 catalog entries.", catalog.len());
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(catalog.iter().all(|item| item.downloads == Some(0)));
        assert!(catalog.iter().all(|item| !item.author.is_empty()));
        assert!(catalog.iter().all(|item| !item.version.is_empty()));
        let renamed = catalog
            .iter()
            .find(|item| item.name == "Car Meets")
            .unwrap();
        assert_eq!(renamed.repository, "Laur1sXd/FH3CarMeets");
        let renamed_release = crate::github::latest_release(&renamed.repository, None, false)
            .unwrap()
            .unwrap();
        crate::github::validate_release_repository(
            &renamed_release.download_url,
            &renamed.repository,
        )
        .unwrap();
        let item = catalog
            .iter()
            .find(|item| item.repository == "suderek22/FH3_WhysThisDealer")
            .unwrap();
        assert!(
            !item.description.is_empty() && !item.author.is_empty() && !item.version.is_empty()
        );
        assert!(!download_cover(&item.cover_url).unwrap().is_empty());
        let update = crate::github::latest_release(&item.repository, None, false)
            .unwrap()
            .unwrap();
        crate::github::validate_release_repository(&update.download_url, &item.repository).unwrap();
        let mut archive = tempfile::tempfile().unwrap();
        crate::github::download_release(&update, &mut archive).unwrap();
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("azimuth.exe"), b"test").unwrap();
        let target = root.path().join("fh3-mods");
        let source = crate::core::archive_source_folder(&mut archive, Game::Fh3, false)
            .unwrap()
            .to_owned();
        let result = crate::core::install_mod_archive_file(
            &mut archive,
            root.path(),
            &target,
            None,
            false,
            None,
            false,
            &source,
        )
        .unwrap();
        assert!(!result.installed.is_empty());
        for dll in result.installed {
            assert!(target.join(dll).is_file());
        }
    }

    #[test]
    fn download_totals_preserve_zero_and_unavailable_counts() {
        for (value, expected) in [
            (serde_json::json!({"total": 12345}), Some(12345)),
            (serde_json::json!({"total": 0}), Some(0)),
            (Value::Null, None),
        ] {
            assert_eq!(
                download_count(&serde_json::json!({"data": {"downloads": value}})).unwrap(),
                expected
            );
        }
        assert!(
            download_count(&serde_json::json!({"data": {"downloads": {"total": -1}}})).is_err()
        );
        let catalog = map_mod(&serde_json::json!({"title": "Example", "downloads": {"total": 42}}))
            .unwrap()
            .unwrap();
        assert_eq!(catalog.downloads, Some(42));
        assert_eq!(
            map_mod(&serde_json::json!({"title": "Example"}))
                .unwrap()
                .unwrap()
                .downloads,
            None
        );
    }

    #[test]
    #[ignore = "requires the live FH2Mods service"]
    fn live_download_count_uses_website_total() {
        let catalog = [CatalogMod {
            name: "FH2 ANNA".into(),
            slug: "fh2-anna".into(),
            kind: "mod".into(),
            ..Default::default()
        }];
        let mut counts = Vec::new();
        fetch_download_counts(&catalog, |slug, total| {
            counts.push((slug.to_owned(), total))
        })
        .unwrap();
        assert_eq!(counts.len(), 1);
        assert_eq!(counts[0].0, "fh2-anna");
        assert!(counts[0].1.is_some_and(|total| total > 0));
    }

    #[test]
    #[ignore = "requires the live FH2Mods service"]
    fn live_requirements_include_mod_platform_and_accept_empty_platform_page() {
        let requirements = fetch_website_requirements("tire-smoke-color").unwrap();
        assert!(
            requirements
                .iter()
                .any(|item| item.key == "fh2-mod-platform" && item.required)
        );
        assert!(
            fetch_website_requirements("fh2-mod-platform")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn catalog_maps_author_owner_and_github_repository() {
        let item = serde_json::json!({
            "title": "Example mod",
            "sourceUrl": "https://github.com/owner/project",
            "owner": {"name": "Display Author"},
            "slug": "example-mod",
            "category": "Cars",
            "requirements": [{"id": "azimuth", "name": "Azimuth", "minimumVersion": "1.2.0"}]
        });
        let catalog = map_mod(&item).unwrap().unwrap();
        assert_eq!(catalog.author, "Display Author");
        assert_eq!(catalog.repository, "owner/project");
        assert_eq!(catalog.category, "Cars");
        assert_eq!(catalog.requirements[0].version, "1.2.0");
    }

    #[test]
    fn fast_furious_requires_explicit_catalog_support() {
        for (value, supported) in [
            (serde_json::json!(true), true),
            (serde_json::json!(false), false),
            (serde_json::Value::Null, false),
        ] {
            let item = map_mod(&serde_json::json!({
                "title": "Example",
                "fastFuriousSupported": value
            }))
            .unwrap()
            .unwrap();
            assert!(item.supports_game(Game::Fh2));
            assert_eq!(item.supports_game(Game::Fh2FastFurious), supported);
            assert!(!item.supports_game(Game::Fh3));
        }
    }

    #[test]
    fn catalog_game_tags_override_legacy_compatibility() {
        for (games, legacy, fh2, ff) in [
            (serde_json::json!(["fh2"]), true, true, false),
            (serde_json::json!(["fh2-fast-furious"]), false, false, true),
            (
                serde_json::json!(["fh2", "fh2-fast-furious"]),
                false,
                true,
                true,
            ),
            (serde_json::json!([]), true, false, false),
            (serde_json::json!(["future-game"]), true, false, false),
        ] {
            let item = map_mod(&serde_json::json!({
                "title": "Example", "games": games, "fastFuriousSupported": legacy
            }))
            .unwrap()
            .unwrap();
            assert_eq!(item.supports_game(Game::Fh2), fh2);
            assert_eq!(item.supports_game(Game::Fh2FastFurious), ff);
            assert_eq!(item.fast_furious_supported, ff);
            assert!(!item.supports_game(Game::Fh3));
        }
        for games in [serde_json::json!("invalid"), serde_json::json!(["fh2", 1])] {
            assert!(map_mod(&serde_json::json!({"title": "Example", "games": games})).is_err());
        }
    }

    #[test]
    #[ignore = "requires the live FH2Mods service"]
    fn live_catalog_excludes_fast_furious_only_mod_from_fh2() {
        let catalog = fetch_catalog(DEFAULT_REGISTRY_URL).unwrap();
        let item = catalog
            .iter()
            .find(|item| item.slug == "fast-furious-extra-options")
            .expect("Fast & Furious Extra Options is missing from the catalog");
        assert!(!item.supports_game(Game::Fh2));
        assert!(item.supports_game(Game::Fh2FastFurious));
    }

    #[test]
    fn requirement_records_keep_optional_state_and_version() {
        let item = serde_json::json!({
            "requirements": [{"slug": "base-mod", "version": "2.0"}],
            "dependencies": [{"id": "base-mod", "name": "Base Mod", "required": false}]
        });
        let values = requirements(&item);
        assert_eq!(values.len(), 1);
        assert_eq!(values[0].label, "Base Mod");
        assert_eq!(values[0].version, "2.0");
        assert!(!values[0].required);
    }

    #[test]
    fn repository_parser_rejects_non_github_sources() {
        assert_eq!(
            repository_from_source("https://github.com/owner/project"),
            "owner/project"
        );
        assert!(repository_from_source("http://github.com/owner/project").is_empty());
        assert!(repository_from_source("https://example.org/owner/project").is_empty());
    }

    #[test]
    fn catalog_pagination_replaces_existing_parameters_instead_of_duplicating_them() {
        let base = Url::parse("https://fh2mods.com/api/mods/v1?kind=all&limit=5&page=9&locale=en")
            .unwrap();
        let request = page_url(&base, 2);
        let pairs = request.query_pairs().collect::<Vec<_>>();

        assert_eq!(pairs.iter().filter(|(key, _)| key == "kind").count(), 1);
        assert_eq!(
            pairs.iter().find(|(key, _)| key == "kind").unwrap().1,
            "all"
        );
        assert_eq!(
            pairs.iter().find(|(key, _)| key == "limit").unwrap().1,
            "100"
        );
        assert_eq!(pairs.iter().find(|(key, _)| key == "page").unwrap().1, "2");
        assert_eq!(
            pairs.iter().find(|(key, _)| key == "locale").unwrap().1,
            "en"
        );
    }

    #[test]
    fn website_requirements_parse_visible_rows_without_related_mods_or_scripts() {
        let html = r#"
            <nav><a href="/mods/unrelated">Unrelated</a></nav>
            <section><h2>Requirements</h2><div>
                <div><a href="/mods/fh2-mod-platform">fh2 mod platform</a><span>Required</span>
                    <p>Version <!-- -->2.9.3 or newer</p></div>
                <div><a href="/mods/fh2-anna">FH2 ANNA</a><span>Required</span>
                    <p>Version 1.2.6 or newer</p></div>
                <div><a href="/mods/fh2-nitrosystem">FH2 NitroSystem</a><span>Optional</span>
                    <p>Version 2.0.2</p></div>
                <h3>Game and runtime compatibility</h3><p>Azimuth 1.0.4</p>
            </div></section>
            <aside><h2>More mods</h2><a href="/mods/other">Other</a></aside>
            <script>Requirements <a href="/mods/script">Script</a>Required Version 99.0</script>
        "#;

        let requirements = parse_website_requirements(html).unwrap();

        assert_eq!(
            requirements
                .iter()
                .map(|item| item.key.as_str())
                .collect::<Vec<_>>(),
            ["fh2-mod-platform", "fh2-anna", "fh2-nitrosystem"]
        );
        assert_eq!(
            requirements
                .iter()
                .map(|item| item.version.as_str())
                .collect::<Vec<_>>(),
            ["2.9.3", "1.2.6", "2.0.2"]
        );
        assert_eq!(
            requirements
                .iter()
                .map(|item| item.required)
                .collect::<Vec<_>>(),
            [true, true, false]
        );
    }

    #[test]
    fn website_requirement_pages_must_confirm_empty_or_fail_explicitly() {
        assert!(
            parse_website_requirements(
                "<section><h2>Requirements</h2><p>No requirements listed for this mod.</p></section>"
            )
            .unwrap()
            .is_empty()
        );
        assert!(
            parse_website_requirements(
                "<section><h2>Requirements</h2><p>No additional requirements</p></section>"
            )
            .unwrap()
            .is_empty()
        );
        assert!(parse_website_requirements("<h2>Sign in</h2>").is_err());
        assert!(
            parse_website_requirements(
                "<section><h2>Requirements</h2><a href=\"/mods/base\">Base</a><p>Required Version unknown</p></section>"
            )
            .is_err()
        );
    }
}
