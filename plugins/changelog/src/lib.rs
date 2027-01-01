use anthem_plugin_sdk::{DESCRIPTOR_SIZE, Descriptor};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::ffi::c_char;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

const REQUEST_INTERVAL: Duration = Duration::from_secs(16);
const MAX_RESPONSE_BYTES: u64 = 1024 * 1024;
const MAX_BODY_CHARS: usize = 12_000;
const CACHE_CAPACITY: usize = 64;

#[derive(Clone, Debug, Deserialize)]
struct Release {
    name: String,
    tag: String,
    body: String,
    #[serde(rename = "publishedAt")]
    published_at: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct Project {
    slug: String,
    availability: String,
    warning: Option<String>,
    releases: Vec<Release>,
}

#[derive(Deserialize)]
struct ApiResponse {
    data: Vec<Project>,
}

struct FetchFailure {
    message: String,
    retry_delay: Duration,
}

#[derive(Default)]
struct State {
    count: Option<u8>,
    cache: HashMap<String, Result<Project, String>>,
    order: VecDeque<String>,
    loading: Option<String>,
    next_request: Option<Instant>,
}

impl State {
    fn insert(&mut self, slug: String, result: Result<Project, String>) {
        self.order.retain(|entry| entry != &slug);
        self.order.push_back(slug.clone());
        self.cache.insert(slug, result);
        while self.order.len() > CACHE_CAPACITY {
            if let Some(oldest) = self.order.pop_front() {
                self.cache.remove(&oldest);
            }
        }
    }

    fn remove(&mut self, slug: &str) {
        self.cache.remove(slug);
        self.order.retain(|entry| entry != slug);
    }
}

fn state() -> Result<MutexGuard<'static, State>, String> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE
        .get_or_init(|| Mutex::new(State::default()))
        .lock()
        .map_err(|_| "Changelog plugin state is unavailable".into())
}

fn settings_path() -> Result<PathBuf, String> {
    let appdata = std::env::var_os("APPDATA").ok_or("APPDATA is not set")?;
    Ok(PathBuf::from(appdata)
        .join("AnthemModLoader")
        .join("plugin-data")
        .join("changelog")
        .join("settings.txt"))
}

fn read_count(path: &Path) -> Result<u8, String> {
    let data = match fs::read_to_string(path) {
        Ok(data) => data,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(3),
        Err(error) => return Err(format!("Could not read changelog settings: {error}")),
    };
    let count = data
        .trim()
        .parse::<u8>()
        .map_err(|error| format!("Invalid changelog settings: {error}"))?;
    if !(1..=5).contains(&count) {
        return Err("Changelog release count must be between 1 and 5".into());
    }
    Ok(count)
}

fn save_count(path: &Path, count: u8) -> Result<(), String> {
    if !(1..=5).contains(&count) {
        return Err("Changelog release count must be between 1 and 5".into());
    }
    let directory = path.parent().ok_or("Invalid changelog settings path")?;
    fs::create_dir_all(directory)
        .map_err(|error| format!("Could not create changelog settings folder: {error}"))?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)
        .map_err(|error| format!("Could not create changelog settings: {error}"))?;
    write!(temporary, "{count}")
        .and_then(|_| temporary.as_file().sync_all())
        .map_err(|error| format!("Could not write changelog settings: {error}"))?;
    temporary
        .persist(path)
        .map_err(|error| format!("Could not save changelog settings: {}", error.error))?;
    Ok(())
}

fn count(state: &mut State) -> Result<u8, String> {
    if let Some(count) = state.count {
        return Ok(count);
    }
    let count = read_count(&settings_path()?)?;
    state.count = Some(count);
    Ok(count)
}

fn valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 100
        && slug.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
}

fn fetch(slug: &str) -> Result<Project, FetchFailure> {
    let failure = |message: String| FetchFailure {
        message,
        retry_delay: REQUEST_INTERVAL,
    };
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("AnthemModLoader-Changelog/1.0")
        .build()
        .map_err(|error| failure(format!("Could not initialize changelog request: {error}")))?;
    fetch_from(&client, "https://fh2mods.com/api/changelog/v1", slug)
}

fn fetch_from(
    client: &reqwest::blocking::Client,
    endpoint: &str,
    slug: &str,
) -> Result<Project, FetchFailure> {
    let failure = |message: String| FetchFailure {
        message,
        retry_delay: REQUEST_INTERVAL,
    };
    let response = client
        .get(endpoint)
        .query(&[("mod", slug), ("limit", "1"), ("releaseLimit", "5")])
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .map_err(|error| failure(format!("Could not load changelog: {error}")))?;
    let status = response.status();
    if !status.is_success() {
        let retry_delay = if status.as_u16() == 429 || status.as_u16() == 503 {
            response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(retry_after)
                .unwrap_or(Duration::from_secs(60))
                .max(REQUEST_INTERVAL)
        } else {
            REQUEST_INTERVAL
        };
        return Err(FetchFailure {
            message: format!("FH2Mods changelog request failed (HTTP {status})"),
            retry_delay,
        });
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_RESPONSE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| failure(format!("Could not read changelog: {error}")))?;
    if bytes.len() as u64 > MAX_RESPONSE_BYTES {
        return Err(failure("FH2Mods changelog response is too large".into()));
    }
    parse_project(&bytes, slug).map_err(failure)
}

fn retry_after(value: &str) -> Option<Duration> {
    if let Ok(seconds) = value.trim().parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let date = chrono::DateTime::parse_from_rfc2822(value).ok()?;
    Some(
        date.signed_duration_since(chrono::Utc::now())
            .to_std()
            .unwrap_or(Duration::ZERO),
    )
}

fn parse_project(bytes: &[u8], slug: &str) -> Result<Project, String> {
    let response: ApiResponse = serde_json::from_slice(bytes)
        .map_err(|error| format!("Invalid changelog data: {error}"))?;
    let mut matching = response
        .data
        .into_iter()
        .filter(|project| project.slug == slug);
    let project = matching.next().ok_or("No changelog found for this mod")?;
    if matching.next().is_some() {
        return Err("FH2Mods returned duplicate changelog projects".into());
    }
    Ok(project)
}

#[cfg(windows)]
fn pin_module() -> Result<(), String> {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleHandleExW,
    };
    let mut module = std::ptr::null_mut();
    let result = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
            pin_module as *const () as *const u16,
            &mut module,
        )
    };
    if result == 0 {
        return Err(format!(
            "Could not keep the changelog plugin loaded: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

#[cfg(not(windows))]
fn pin_module() -> Result<(), String> {
    Err("The changelog plugin requires Windows".into())
}

fn start_fetch(slug: &str, current: &mut State) -> Result<(), String> {
    pin_module()?;
    let slug = slug.to_owned();
    current.loading = Some(slug.clone());
    current.next_request = Some(Instant::now() + REQUEST_INTERVAL);
    let worker_slug = slug.clone();
    if let Err(error) = std::thread::Builder::new()
        .name("changelog-fetch".into())
        .spawn(move || {
            let result = fetch(&worker_slug);
            if let Ok(mut state) = state() {
                state.loading = None;
                let result = match result {
                    Ok(project) => Ok(project),
                    Err(error) => {
                        let now = Instant::now();
                        let next = now
                            .checked_add(error.retry_delay)
                            .unwrap_or_else(|| now + Duration::from_secs(365 * 24 * 60 * 60));
                        if state.next_request.is_none_or(|current| next > current) {
                            state.next_request = Some(next);
                        }
                        Err(error.message)
                    }
                };
                state.insert(worker_slug, result);
            }
        })
    {
        current.loading = None;
        return Err(format!("Could not start changelog request: {error}"));
    }
    Ok(())
}

fn truncate_body(body: &str) -> String {
    bounded_text(body, MAX_BODY_CHARS)
}

fn bounded_text(body: &str, limit: usize) -> String {
    let mut chars = body.chars();
    let mut text: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        text.push_str("\n[Text truncated]");
    }
    text
}

fn project_widgets(project: &Project, count: u8) -> Vec<Value> {
    let mut widgets = Vec::new();
    if let Some(warning) = project
        .warning
        .as_deref()
        .filter(|warning| !warning.is_empty())
    {
        widgets.push(
            json!({"type": "label", "text": format!("FH2Mods: {}", bounded_text(warning, 1000))}),
        );
    }
    if project.releases.is_empty() {
        let message = if project.availability == "available" {
            "No releases are available for this mod."
        } else {
            "Changelog is not provided or is currently unavailable."
        };
        widgets.push(json!({"type": "label", "text": message}));
    }
    for release in project.releases.iter().take(usize::from(count)) {
        let title = if release.name.trim().is_empty() {
            &release.tag
        } else {
            &release.name
        };
        let date = release
            .published_at
            .as_deref()
            .and_then(|date| date.get(..10))
            .map(|date| format!(" ({date})"))
            .unwrap_or_default();
        widgets.push(json!({"type": "separator"}));
        widgets.push(
            json!({"type": "heading", "text": format!("{}{date}", bounded_text(title, 200))}),
        );
        let body = if release.body.trim().is_empty() {
            "No release notes provided.".into()
        } else {
            truncate_body(&release.body)
        };
        widgets.push(json!({"type": "label", "text": body}));
    }
    widgets
}

fn shop_view(slug: &str) -> Result<Value, String> {
    if !valid_slug(slug) {
        return Ok(json!({"widgets": [
            {"type": "label", "text": "No valid FH2Mods identifier is available for this mod."}
        ]}));
    }
    let mut state = state()?;
    let count = count(&mut state)?;
    let now = Instant::now();
    if !state.cache.contains_key(slug)
        && state.loading.is_none()
        && state.next_request.is_none_or(|next| now >= next)
    {
        start_fetch(slug, &mut state)?;
    }
    let mut widgets = Vec::new();
    if let Some(result) = state.cache.get(slug) {
        match result {
            Ok(project) => widgets.extend(project_widgets(project, count)),
            Err(error) => widgets.push(json!({"type": "label", "text": error})),
        }
        widgets.push(json!({"type": "button", "id": "refresh", "label": "Refresh changelog"}));
        Ok(json!({"widgets": widgets}))
    } else {
        let message = if state.loading.as_deref() == Some(slug) {
            "Loading changelog…".to_owned()
        } else if state.loading.is_some() {
            "Waiting for another changelog request…".to_owned()
        } else {
            let seconds = state
                .next_request
                .map(|next| next.saturating_duration_since(now).as_secs() + 1)
                .unwrap_or(0);
            format!("Waiting {seconds}s to respect the FH2Mods rate limit…")
        };
        widgets.push(json!({"type": "label", "text": message}));
        Ok(json!({"widgets": widgets, "repaint_after_ms": 500}))
    }
}

fn handler(request: &Value) -> Result<Value, String> {
    match request.get("method").and_then(Value::as_str) {
        Some("contributions") => Ok(json!({
            "settings": [{"id": "settings", "label": "Changelog"}],
            "panels": [{"id": "changelog", "label": "Changelog", "surface": "shop_requirements"}]
        })),
        Some("render") if request["surface"] == "settings" && request["panel"] == "settings" => {
            let mut state = state()?;
            let count = count(&mut state)?;
            Ok(json!({"widgets": [{
                "type": "select", "id": "count", "label": "Releases to display",
                "value": count.to_string(),
                "options": (1..=5).map(|number| json!({
                    "id": number.to_string(), "label": number.to_string()
                })).collect::<Vec<_>>()
            }]}))
        }
        Some("event") if request["surface"] == "settings" && request["id"] == "count" => {
            let new_count = request["value"]
                .as_str()
                .ok_or("Missing changelog release count")?
                .parse::<u8>()
                .map_err(|_| "Invalid changelog release count")?;
            save_count(&settings_path()?, new_count)?;
            state()?.count = Some(new_count);
            Ok(json!({}))
        }
        Some("render") if request["surface"] == "shop_requirements" => {
            shop_view(request["context"]["mod"]["slug"].as_str().unwrap_or(""))
        }
        Some("event")
            if request["surface"] == "shop_requirements" && request["id"] == "refresh" =>
        {
            let slug = request["context"]["mod"]["slug"]
                .as_str()
                .filter(|slug| valid_slug(slug))
                .ok_or("Invalid FH2Mods identifier")?;
            state()?.remove(slug);
            Ok(json!({}))
        }
        _ => Err("Unsupported changelog request".into()),
    }
}

extern "C" fn invoke(request: *const c_char) -> *const c_char {
    unsafe { anthem_plugin_sdk::invoke(request, handler) }
}

static DESCRIPTOR: Descriptor = Descriptor {
    size: DESCRIPTOR_SIZE,
    abi_version: 1,
    id: c"changelog".as_ptr(),
    name: c"FH2Mods Changelog".as_ptr(),
    author: c"Anthem Mod Manager".as_ptr(),
    version: c"1.0.0".as_ptr(),
    repository: c"".as_ptr(),
    description: c"Shows FH2Mods release notes under mod requirements.".as_ptr(),
    invoke,
};

#[unsafe(no_mangle)]
pub extern "C" fn anthem_plugin_v1() -> *const Descriptor {
    &DESCRIPTOR
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_defaults_to_three_and_persists_between_one_and_five() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("settings.txt");
        assert_eq!(read_count(&path).unwrap(), 3);
        for count in 1..=5 {
            save_count(&path, count).unwrap();
            assert_eq!(read_count(&path).unwrap(), count);
        }
        assert!(save_count(&path, 0).is_err());
        assert!(save_count(&path, 6).is_err());
        fs::write(&path, "invalid").unwrap();
        assert!(read_count(&path).is_err());
    }

    #[test]
    fn parses_only_selected_project_and_limits_displayed_releases() {
        let data =
            br#"{"data":[{"slug":"demo","availability":"available","warning":null,"releases":[
          {"name":"First","tag":"v1","body":"One","publishedAt":"2026-01-01T00:00:00Z"},
          {"name":"Second","tag":"v2","body":"Two","publishedAt":null},
          {"name":"Third","tag":"v3","body":"Three","publishedAt":null},
          {"name":"Fourth","tag":"v4","body":"Four","publishedAt":null}
        ]}]}"#;
        let project = parse_project(data, "demo").unwrap();
        for count in 1..=4 {
            let widgets = project_widgets(&project, count);
            assert_eq!(
                widgets
                    .iter()
                    .filter(|item| item["type"] == "heading")
                    .count(),
                count as usize
            );
        }
        assert!(parse_project(data, "other").is_err());
    }

    #[test]
    fn reports_unavailable_and_bounds_release_notes() {
        let project = Project {
            slug: "demo".into(),
            availability: "unavailable".into(),
            warning: Some("Provider failed".into()),
            releases: vec![],
        };
        let display = serde_json::to_string(&project_widgets(&project, 3)).unwrap();
        assert!(display.contains("Provider failed"));
        assert!(display.contains("unavailable"));
        assert!(truncate_body(&"x".repeat(MAX_BODY_CHARS + 1)).ends_with("[Text truncated]"));
        assert!(!valid_slug("wrong/slug"));
        assert!(valid_slug("extra-options"));
    }

    #[test]
    fn cache_is_bounded_and_refresh_removes_entry() {
        let mut state = State::default();
        for index in 0..=CACHE_CAPACITY {
            state.insert(index.to_string(), Err("example".into()));
        }
        assert_eq!(state.cache.len(), CACHE_CAPACITY);
        assert!(!state.cache.contains_key("0"));
        state.remove("1");
        assert!(!state.cache.contains_key("1"));
    }

    #[test]
    fn requests_five_releases_and_honors_rate_limit_retry_after() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/api/changelog/v1", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.ends_with(b"\r\n\r\n") {
                let count = stream.read(&mut buffer).unwrap();
                assert_ne!(count, 0);
                request.extend_from_slice(&buffer[..count]);
            }
            stream
                .write_all(
                    b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 45\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .unwrap();
            String::from_utf8(request).unwrap()
        });
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let error = fetch_from(&client, &endpoint, "extra-options").unwrap_err();
        assert_eq!(error.retry_delay, Duration::from_secs(45));
        assert!(error.message.contains("429"));
        let request = server.join().unwrap();
        assert!(request.contains("mod=extra-options"));
        assert!(request.contains("releaseLimit=5"));
        let future = (chrono::Utc::now() + chrono::Duration::seconds(90)).to_rfc2822();
        assert!(retry_after(&future).unwrap() >= Duration::from_secs(88));
    }
}
