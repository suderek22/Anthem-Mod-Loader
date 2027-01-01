use anyhow::{Context, Result, bail, ensure};
use libloading::Library;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString, c_char};
use std::fs;
use std::path::{Path, PathBuf};

pub const ABI_VERSION: u32 = 1;
const MAX_MESSAGE_BYTES: usize = 1024 * 1024;

#[repr(C)]
pub struct PluginDescriptorV1 {
    pub struct_size: u32,
    pub abi_version: u32,
    pub id: *const c_char,
    pub name: *const c_char,
    pub author: *const c_char,
    pub version: *const c_char,
    pub repository: *const c_char,
    pub description: *const c_char,
    pub invoke: Option<unsafe extern "C" fn(*const c_char) -> *const c_char>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Metadata {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub repository: String,
    pub description: String,
}

pub struct Plugin {
    pub metadata: Metadata,
    pub directory: PathBuf,
    pub contributions: Contributions,
    invoke: unsafe extern "C" fn(*const c_char) -> *const c_char,
    _library: Library,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Contributions {
    pub tabs: Vec<Panel>,
    pub settings: Vec<Panel>,
    pub actions: Vec<Action>,
    pub panels: Vec<SurfacePanel>,
    pub themes: Vec<Theme>,
    pub languages: Vec<Language>,
    pub fonts: Vec<PluginFont>,
    pub games: Vec<PluginGame>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PluginGame {
    pub id: String,
    pub name: String,
    pub mods_folder: String,
    pub title_id: String,
    #[serde(default)]
    pub command_id: Option<String>,
}

impl PluginGame {
    pub fn game(&self, plugin_id: &str) -> crate::core::Game {
        crate::core::Game::Plugin(std::sync::Arc::new(crate::core::PluginGame {
            plugin_id: plugin_id.to_owned(),
            id: self.id.clone(),
            name: self.name.clone(),
            mods_folder: self.mods_folder.clone(),
            title_id: self.title_id.clone(),
            command_id: self.command_id.clone(),
        }))
    }

    fn validate(&self) -> Result<()> {
        let valid_id = |value: &str| {
            !value.is_empty()
                && value.len() <= 64
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        };
        ensure!(valid_id(&self.id), "Invalid plugin game ID");
        ensure!(
            !self.name.trim().is_empty() && self.name.len() <= 120,
            "Invalid plugin game name"
        );
        ensure!(
            valid_id(&self.mods_folder)
                && ![
                    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6",
                    "com7", "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7",
                    "lpt8", "lpt9"
                ]
                .contains(&self.mods_folder.as_str())
                && !["fh2-mods", "fh2ff-mods", "fh3-mods"]
                    .iter()
                    .any(|folder| self.mods_folder.eq_ignore_ascii_case(folder)),
            "Invalid or reserved plugin game mod folder"
        );
        ensure!(
            self.title_id.len() == 8
                && self.title_id.bytes().all(|byte| byte.is_ascii_hexdigit())
                && !["1A96545B", "5A9771A4", "4CE1DFAB"]
                    .iter()
                    .any(|id| self.title_id.eq_ignore_ascii_case(id)),
            "Invalid or reserved Azimuth title ID"
        );
        if let Some(command_id) = &self.command_id {
            ensure!(
                valid_id(command_id) && !["fh2", "fh2-ff", "fh3"].contains(&command_id.as_str()),
                "Invalid or reserved Azimuth game command"
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct PluginFont {
    pub id: String,
    pub label: String,
    pub file: Option<String>,
    pub builtin: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Language {
    pub id: String,
    pub label: String,
    pub translations: HashMap<String, String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Theme {
    pub id: String,
    pub label: String,
    pub colors: crate::settings::CustomTheme,
    #[serde(default)]
    pub layout: ThemeLayout,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThemeLayout {
    #[default]
    Standard,
    Compact,
    Spacious,
}

pub fn contribution_id(plugin_id: &str, item_id: &str) -> String {
    format!("plugin:{plugin_id}:{item_id}")
}

pub fn find_theme<'a>(plugins: &'a [Plugin], id: &str) -> Option<&'a Theme> {
    plugins.iter().find_map(|plugin| {
        plugin
            .contributions
            .themes
            .iter()
            .find(|theme| contribution_id(&plugin.metadata.id, &theme.id) == id)
    })
}

pub fn find_language<'a>(plugins: &'a [Plugin], id: &str) -> Option<&'a Language> {
    plugins.iter().find_map(|plugin| {
        plugin
            .contributions
            .languages
            .iter()
            .find(|language| contribution_id(&plugin.metadata.id, &language.id) == id)
    })
}

pub fn find_font<'a>(plugins: &'a [Plugin], id: &str) -> Option<(&'a Plugin, &'a PluginFont)> {
    plugins.iter().find_map(|plugin| {
        plugin
            .contributions
            .fonts
            .iter()
            .find(|font| contribution_id(&plugin.metadata.id, &font.id) == id)
            .map(|font| (plugin, font))
    })
}

#[derive(Clone, Debug, Deserialize)]
pub struct Action {
    pub id: String,
    pub label: String,
    pub surface: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SurfacePanel {
    pub id: String,
    pub label: String,
    pub surface: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Panel {
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Widget {
    Heading {
        text: String,
    },
    Label {
        text: String,
    },
    Markdown {
        text: String,
    },
    Button {
        id: String,
        label: String,
    },
    Checkbox {
        id: String,
        label: String,
        value: bool,
    },
    TextInput {
        id: String,
        label: String,
        value: String,
    },
    Select {
        id: String,
        label: String,
        value: String,
        options: Vec<WidgetOption>,
    },
    ButtonRow {
        buttons: Vec<WidgetOption>,
    },
    Columns {
        id: String,
        left: Vec<Widget>,
        right: Vec<Widget>,
    },
    Table {
        id: String,
        columns: Vec<WidgetOption>,
        rows: Vec<TableRow>,
        #[serde(default)]
        selected: Option<String>,
    },
    Image {
        id: String,
        data: String,
        alt: String,
    },
    Separator,
}

#[derive(Clone, Debug, Deserialize)]
pub struct TableRow {
    pub id: String,
    pub cells: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct WidgetOption {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Deserialize)]
pub struct View {
    pub widgets: Vec<Widget>,
    pub repaint_after_ms: Option<u64>,
}

impl View {
    pub fn validate(&self) -> Result<()> {
        fn validate(widgets: &[Widget], depth: usize, count: &mut usize) -> Result<()> {
            ensure!(depth <= 8, "Plugin layout is nested too deeply");
            *count += widgets.len();
            ensure!(*count <= 4096, "Plugin panel contains too many widgets");
            for widget in widgets {
                match widget {
                    Widget::Columns { left, right, .. } => {
                        validate(left, depth + 1, count)?;
                        validate(right, depth + 1, count)?;
                    }
                    Widget::Table { columns, rows, .. } => {
                        ensure!(
                            !columns.is_empty() && columns.len() <= 16 && rows.len() <= 4096,
                            "Invalid plugin table size"
                        );
                        let mut ids = HashSet::new();
                        for row in rows {
                            ensure!(
                                !row.id.is_empty() && ids.insert(&row.id)
                                    && row.cells.len() == columns.len(),
                                "Invalid or duplicate plugin table row"
                            );
                        }
                    }
                    Widget::Image { data, .. } => {
                        ensure!(data.len() <= 700_000, "Plugin image is too large");
                    }
                    _ => {}
                }
            }
            Ok(())
        }
        validate(&self.widgets, 0, &mut 0)
    }
}

impl Plugin {
    pub fn invoke(&self, request: &serde_json::Value) -> Result<serde_json::Value> {
        let input = serde_json::to_vec(request)?;
        ensure!(
            input.len() <= MAX_MESSAGE_BYTES,
            "Plugin request is too long"
        );
        let input =
            CString::new(input).context("Plugin request contains an unexpected NUL byte")?;
        // Plugins execute as trusted native code; their descriptor promises a valid response pointer.
        let response = unsafe { (self.invoke)(input.as_ptr()) };
        let response = unsafe { read_string(response, "response")? };
        let response: serde_json::Value =
            serde_json::from_str(&response).context("Plugin returned invalid JSON")?;
        ensure!(
            response.is_object(),
            "Plugin response must be a JSON object"
        );
        if let Some(error) = response.get("error").and_then(serde_json::Value::as_str) {
            bail!("Plugin reported an error: {error}");
        }
        Ok(response)
    }
}

pub fn plugins_dir() -> Result<PathBuf> {
    Ok(dirs::config_dir()
        .context("Could not locate the user's application-data folder")?
        .join("AnthemModLoader")
        .join("plugins"))
}

pub fn apply_pending_removals(
    directory: &Path,
    preferences: &mut crate::settings::Preferences,
    staged: &HashSet<String>,
) -> Vec<String> {
    let mut errors = Vec::new();
    for (folder, expected) in preferences.pending_plugin_removals.clone() {
        let result = (|| -> Result<()> {
            crate::plugin_updates::folder_name(&folder)?;
            if let Some(metadata) = preferences.plugin_metadata.get(&folder) {
                ensure!(
                    !staged.contains(&metadata.id),
                    "Discard the staged plugin update before removing this plugin"
                );
            }
            match fs::symlink_metadata(directory.join(&folder)) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(error.into()),
                Ok(_) => {}
            }
            ensure!(
                crate::plugin_updates::regular_metadata(directory)?.is_dir(),
                "Plugins folder is unavailable"
            );
            let path = directory.join(&folder);
            ensure!(
                crate::plugin_updates::regular_metadata(&path)?.is_dir(),
                "Plugin folder is unavailable"
            );
            ensure!(
                crate::plugin_updates::digest_file(&path.join("plugin.dll"))? == expected,
                "Plugin changed after removal was requested"
            );
            fs::remove_dir_all(&path)
                .with_context(|| format!("Could not remove plugin folder {}", path.display()))?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                preferences.pending_plugin_removals.remove(&folder);
                preferences.disabled_plugins.remove(&folder);
                if let Some(metadata) = preferences.plugin_metadata.remove(&folder) {
                    preferences.plugin_auto_check_updates.remove(&metadata.id);
                    preferences.plugin_auto_install_updates.remove(&metadata.id);
                }
            }
            Err(error) => errors.push(format!("Could not remove {folder}: {error:#}")),
        }
    }
    errors
}

pub struct Discovery {
    pub loaded: Vec<Plugin>,
    pub disabled: Vec<PathBuf>,
    pub errors: Vec<String>,
}

pub fn discover(directory: &Path, disabled: &HashSet<String>) -> Result<Discovery> {
    fs::create_dir_all(directory).context("Could not create the plugins folder")?;
    let mut directories = Vec::new();
    for entry in fs::read_dir(directory).context("Could not read the plugins folder")? {
        let entry = entry.context("Could not read a plugin folder entry")?;
        if entry.file_type()?.is_dir() {
            directories.push(entry.path());
        }
    }
    directories.sort();
    let mut result = Discovery {
        loaded: Vec::new(),
        disabled: Vec::new(),
        errors: Vec::new(),
    };
    let mut ids = HashSet::new();
    let mut game_folders = HashSet::new();
    let mut game_titles = HashSet::new();
    let mut game_commands = HashSet::new();
    for path in directories {
        let folder = path.file_name().unwrap_or_default().to_string_lossy();
        if disabled.contains(folder.as_ref()) {
            result.disabled.push(path);
            continue;
        }
        match load(&path) {
            Ok(plugin) => {
                if ids.contains(&plugin.metadata.id) {
                    result.errors.push(format!(
                        "{}: duplicate plugin ID {}",
                        path.display(),
                        plugin.metadata.id
                    ));
                    continue;
                }
                if plugin.contributions.games.iter().any(|game| {
                    game_folders.contains(&game.mods_folder.to_lowercase())
                        || game_titles.contains(&game.title_id.to_lowercase())
                        || game
                            .command_id
                            .as_ref()
                            .is_some_and(|command| game_commands.contains(command))
                }) {
                    result.errors.push(format!(
                        "{}: plugin game folder, title ID or command conflicts with another plugin",
                        path.display()
                    ));
                    continue;
                }
                ids.insert(plugin.metadata.id.clone());
                for game in &plugin.contributions.games {
                    game_folders.insert(game.mods_folder.to_lowercase());
                    game_titles.insert(game.title_id.to_lowercase());
                    if let Some(command) = &game.command_id {
                        game_commands.insert(command.clone());
                    }
                }
                result.loaded.push(plugin);
            }
            Err(error) => result.errors.push(format!("{}: {error:#}", path.display())),
        }
    }
    Ok(result)
}

pub(crate) fn load(directory: &Path) -> Result<Plugin> {
    let path = directory.join("plugin.dll");
    ensure!(path.is_file(), "plugin.dll was not found");
    let path = path
        .canonicalize()
        .context("Could not resolve plugin DLL")?;
    #[cfg(windows)]
    let library: Library = unsafe {
        use libloading::os::windows::{
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
        };
        libloading::os::windows::Library::load_with_flags(
            &path,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )?
        .into()
    };
    #[cfg(not(windows))]
    let library = unsafe { Library::new(&path)? };
    let entry: libloading::Symbol<unsafe extern "C" fn() -> *const PluginDescriptorV1> = unsafe {
        library
            .get(b"anthem_plugin_v1\0")
            .context("Missing anthem_plugin_v1 entry point")?
    };
    let descriptor = unsafe { entry() };
    ensure!(!descriptor.is_null(), "Plugin returned a null descriptor");
    #[repr(C)]
    struct DescriptorHeader {
        struct_size: u32,
        abi_version: u32,
    }
    // The exported entry point must return at least a valid descriptor header.
    let header = unsafe { &*descriptor.cast::<DescriptorHeader>() };
    ensure!(
        header.struct_size as usize >= std::mem::size_of::<PluginDescriptorV1>(),
        "Plugin descriptor is too small"
    );
    ensure!(
        header.abi_version == ABI_VERSION,
        "Unsupported plugin ABI version {}",
        header.abi_version
    );
    let descriptor = unsafe { &*descriptor };
    let metadata = unsafe {
        Metadata {
            id: read_string(descriptor.id, "id")?,
            name: read_string(descriptor.name, "name")?,
            author: read_string(descriptor.author, "author")?,
            version: read_string(descriptor.version, "version")?,
            repository: read_string(descriptor.repository, "repository")?,
            description: read_string(descriptor.description, "description")?,
        }
    };
    validate_metadata(&metadata)?;
    let invoke = descriptor.invoke.context("Plugin has no invoke function")?;
    let mut plugin = Plugin {
        metadata,
        directory: directory.to_owned(),
        contributions: Contributions::default(),
        invoke,
        _library: library,
    };
    plugin.contributions = serde_json::from_value(
        plugin
            .invoke(&serde_json::json!({"method": "contributions"}))
            .context("Could not read plugin contributions")?,
    )
    .context("Invalid plugin contributions")?;
    for (name, panels) in [
        ("tab", &plugin.contributions.tabs),
        ("settings", &plugin.contributions.settings),
    ] {
        let mut ids = HashSet::new();
        for panel in panels {
            ensure!(!panel.id.trim().is_empty(), "Plugin {name} has an empty ID");
            ensure!(
                !panel.label.trim().is_empty(),
                "Plugin {name} has an empty label"
            );
            ensure!(
                ids.insert(&panel.id),
                "Duplicate plugin {name} ID {}",
                panel.id
            );
        }
    }
    let mut actions = HashSet::new();
    for action in &plugin.contributions.actions {
        ensure!(
            !action.id.trim().is_empty() && !action.label.trim().is_empty(),
            "Plugin action ID and label must not be empty"
        );
        ensure!(
            matches!(
                action.surface.as_str(),
                "installed_toolbar"
                    | "installed_game"
                    | "installed_detail"
                    | "installed_context"
                    | "installed_requirements"
                    | "shop_context"
                    | "shop_requirements"
            ),
            "Unknown plugin action surface {}",
            action.surface
        );
        ensure!(
            actions.insert((&action.surface, &action.id)),
            "Duplicate plugin action ID {}",
            action.id
        );
    }
    let mut surface_panels = HashSet::new();
    for panel in &plugin.contributions.panels {
        ensure!(
            matches!(
                panel.surface.as_str(),
                "installed_requirements" | "shop_requirements"
            ),
            "Unknown plugin panel surface {}",
            panel.surface
        );
        ensure!(
            !panel.id.trim().is_empty() && !panel.label.trim().is_empty(),
            "Plugin panel ID and label must not be empty"
        );
        ensure!(
            surface_panels.insert((&panel.surface, &panel.id)),
            "Duplicate plugin panel ID {}",
            panel.id
        );
    }
    let mut themes = HashSet::new();
    for theme in &plugin.contributions.themes {
        ensure!(
            !theme.id.is_empty()
                && theme.id.bytes().all(|byte| {
                    byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                }),
            "Plugin theme ID must contain lowercase ASCII letters, digits, or hyphens"
        );
        ensure!(
            !theme.label.trim().is_empty(),
            "Plugin theme label is empty"
        );
        ensure!(
            themes.insert(&theme.id),
            "Duplicate plugin theme ID {}",
            theme.id
        );
    }
    let mut languages = HashSet::new();
    for language in &plugin.contributions.languages {
        ensure!(
            !language.id.is_empty()
                && language.id.bytes().all(|byte| {
                    byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                }),
            "Plugin language ID must contain lowercase ASCII letters, digits, or hyphens"
        );
        ensure!(
            !language.label.trim().is_empty(),
            "Plugin language label is empty"
        );
        ensure!(
            languages.insert(&language.id),
            "Duplicate plugin language ID {}",
            language.id
        );
        crate::settings::Translator::for_plugin(
            &contribution_id(&plugin.metadata.id, &language.id),
            &language.translations,
        )
        .context("Invalid plugin translations")?;
    }
    let mut fonts = HashSet::new();
    for font in &plugin.contributions.fonts {
        ensure!(
            !font.id.is_empty()
                && font.id.bytes().all(|byte| {
                    byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                }),
            "Plugin font ID must contain lowercase ASCII letters, digits, or hyphens"
        );
        ensure!(!font.label.trim().is_empty(), "Plugin font label is empty");
        ensure!(
            fonts.insert(&font.id),
            "Duplicate plugin font ID {}",
            font.id
        );
        ensure!(
            matches!(
                (&font.file, &font.builtin),
                (Some(_), None) | (None, Some(_))
            ),
            "Plugin font must specify exactly one file or builtin family"
        );
        if let Some(builtin) = &font.builtin {
            ensure!(
                matches!(builtin.as_str(), "proportional" | "monospace"),
                "Unknown builtin font family {builtin}"
            );
        }
        let mut game_ids = HashSet::new();
        let mut game_folders = HashSet::new();
        let mut game_titles = HashSet::new();
        let mut game_commands = HashSet::new();
        for game in &plugin.contributions.games {
            game.validate()?;
            ensure!(
                game_ids.insert(&game.id)
                    && game_folders.insert(game.mods_folder.to_lowercase())
                    && game_titles.insert(game.title_id.to_lowercase())
                    && game
                        .command_id
                        .as_ref()
                        .is_none_or(|command| game_commands.insert(command.clone())),
                "Duplicate plugin game ID, folder, title or command"
            );
        }
    }
    Ok(plugin)
}

unsafe fn read_string(pointer: *const c_char, field: &str) -> Result<String> {
    ensure!(!pointer.is_null(), "Plugin {field} is null");
    let bytes = unsafe { CStr::from_ptr(pointer) }.to_bytes();
    ensure!(
        bytes.len() <= MAX_MESSAGE_BYTES,
        "Plugin {field} is too long"
    );
    Ok(std::str::from_utf8(bytes)
        .with_context(|| format!("Plugin {field} is not UTF-8"))?
        .to_owned())
}

fn validate_metadata(metadata: &Metadata) -> Result<()> {
    ensure!(
        !metadata.id.is_empty()
            && metadata.id.len() <= 64
            && metadata
                .id
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'),
        "Plugin ID must contain only lowercase ASCII letters, digits, and hyphens"
    );
    for (field, value) in [
        ("name", &metadata.name),
        ("author", &metadata.author),
        ("version", &metadata.version),
        ("description", &metadata.description),
    ] {
        if value.trim().is_empty() {
            bail!("Plugin {field} is empty");
        }
    }
    if !metadata.repository.is_empty() {
        crate::github::validate_repository(&metadata.repository)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata() -> Metadata {
        Metadata {
            id: "hello-plugin".into(),
            name: "Hello Plugin".into(),
            author: "Example".into(),
            version: "1.0.0".into(),
            repository: "owner/repository".into(),
            description: "Example plugin".into(),
        }
    }

    #[test]
    fn validates_plugin_identity_and_repository() {
        assert!(validate_metadata(&metadata()).is_ok());
        let mut invalid = metadata();
        invalid.id = "../bad".into();
        assert!(validate_metadata(&invalid).is_err());
        invalid = metadata();
        invalid.repository = "https://example.com/evil".into();
        assert!(validate_metadata(&invalid).is_err());
        invalid = metadata();
        invalid.name.clear();
        assert!(validate_metadata(&invalid).is_err());
    }

    #[test]
    fn validates_plugin_game_paths_title_and_commands() {
        let valid = PluginGame {
            id: "example".into(),
            name: "Example".into(),
            mods_folder: "example-mods".into(),
            title_id: "DEADBEEF".into(),
            command_id: Some("example".into()),
        };
        assert!(valid.validate().is_ok());
        for folder in ["../mods", "fh2-mods", "FH3-MODS", "c:mods", "con"] {
            let mut invalid = valid.clone();
            invalid.mods_folder = folder.into();
            assert!(invalid.validate().is_err(), "{folder}");
        }
        for title in ["1A96545B", "../path", "0123456g"] {
            let mut invalid = valid.clone();
            invalid.title_id = title.into();
            assert!(invalid.validate().is_err(), "{title}");
        }
        let mut invalid = valid;
        invalid.command_id = Some("fh2".into());
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn discovers_disabled_and_reports_invalid_packages() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("disabled")).unwrap();
        fs::create_dir(dir.path().join("broken")).unwrap();
        let result = discover(dir.path(), &HashSet::from(["disabled".into()])).unwrap();
        assert_eq!(result.disabled, vec![dir.path().join("disabled")]);
        assert_eq!(result.errors.len(), 1);
        assert!(result.errors[0].contains("plugin.dll was not found"));
        assert!(result.loaded.is_empty());
    }

    #[test]
    fn pending_removal_is_confined_and_rejects_replaced_or_staged_plugins() {
        let root = tempfile::tempdir().unwrap();
        let plugins = root.path().join("plugins");
        let folder = plugins.join("Example");
        let other = plugins.join("Other");
        fs::create_dir_all(&folder).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(folder.join("plugin.dll"), b"original").unwrap();
        fs::write(folder.join("resource.txt"), b"resource").unwrap();
        fs::write(other.join("plugin.dll"), b"other").unwrap();
        let digest = crate::plugin_updates::digest_file(&folder.join("plugin.dll")).unwrap();
        let mut prefs = crate::settings::Preferences::default();
        prefs
            .pending_plugin_removals
            .insert("Example".into(), digest);
        prefs.plugin_metadata.insert("Example".into(), metadata());
        assert_eq!(
            apply_pending_removals(
                &plugins,
                &mut prefs,
                &HashSet::from(["hello-plugin".into()])
            )
            .len(),
            1
        );
        fs::write(folder.join("plugin.dll"), b"changed").unwrap();
        assert_eq!(
            apply_pending_removals(&plugins, &mut prefs, &HashSet::new()).len(),
            1
        );
        assert!(folder.exists());
        fs::write(folder.join("plugin.dll"), b"original").unwrap();
        prefs
            .pending_plugin_removals
            .insert("../Other".into(), "invalid".into());
        assert_eq!(
            apply_pending_removals(&plugins, &mut prefs, &HashSet::new()).len(),
            1
        );
        assert!(!folder.exists());
        assert!(other.join("plugin.dll").exists());
        assert!(prefs.pending_plugin_removals.contains_key("../Other"));
        assert!(!prefs.pending_plugin_removals.contains_key("Example"));
    }

    #[test]
    #[ignore = "requires a separately built Hello Plugin DLL"]
    fn loads_and_invokes_hello_plugin() {
        let directory = std::env::var_os("ANTHEM_TEST_PLUGIN_DIR")
            .expect("ANTHEM_TEST_PLUGIN_DIR must point to a built plugin folder");
        let plugin = load(Path::new(&directory)).unwrap();
        assert_eq!(plugin.metadata.id, "hello-plugin");
        assert_eq!(plugin.contributions.tabs[0].id, "hello");
        assert_eq!(plugin.contributions.settings[0].id, "settings");
        assert_eq!(plugin.contributions.actions.len(), 7);
        assert_eq!(plugin.contributions.panels.len(), 2);
        assert_eq!(plugin.contributions.games[0].id, "hello-game");
        let view = plugin
            .invoke(&serde_json::json!({"method":"render","surface":"tab","panel":"hello"}))
            .unwrap();
        let view: View = serde_json::from_value(view).unwrap();
        assert!(
            view.widgets
                .iter()
                .any(|widget| matches!(widget, Widget::Button { id, .. } if id == "hello"))
        );
        let response = plugin
            .invoke(&serde_json::json!({"method":"event","surface":"tab","panel":"hello","id":"hello","value":null}))
            .unwrap();
        assert_eq!(response["status"], "Hello from the plugin!");
    }

    #[test]
    #[ignore = "requires a separately built Hello Plugin DLL"]
    fn hello_plugin_persists_settings_across_processes() {
        if let Ok(phase) = std::env::var("ANTHEM_HELLO_SETTINGS_PHASE") {
            let directory = std::env::var_os("ANTHEM_TEST_PLUGIN_DIR").unwrap();
            let plugin = load(Path::new(&directory)).unwrap();
            let render = plugin
                .invoke(
                    &serde_json::json!({"method":"render","surface":"settings","panel":"settings"}),
                )
                .unwrap();
            let value = render["widgets"][0]["value"].as_bool().unwrap();
            assert_eq!(value, phase == "read-true");
            if phase == "write-true" || phase == "read-true" {
                plugin
                    .invoke(&serde_json::json!({
                        "method":"event", "surface":"settings", "panel":"settings",
                        "id":"demo", "value": phase == "write-true"
                    }))
                    .unwrap();
            }
            return;
        }
        let temporary = tempfile::tempdir().unwrap();
        for phase in ["write-true", "read-true", "read-false"] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "plugins::tests::hello_plugin_persists_settings_across_processes",
                ])
                .env("APPDATA", temporary.path())
                .env("ANTHEM_HELLO_SETTINGS_PHASE", phase)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "Phase {phase}: {}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}
