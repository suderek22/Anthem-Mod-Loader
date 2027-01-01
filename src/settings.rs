use crate::core::{Game, atomic_write};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub const LANGUAGES: [(&str, &str); 9] = [
    ("en", "English"),
    ("pl", "Polski"),
    ("fr", "Français"),
    ("de", "Deutsch"),
    ("es", "Español"),
    ("zh", "中文"),
    ("pt", "Português"),
    ("ru", "Русский"),
    ("uk", "Українська"),
];

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ModOverride {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub repository: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub slug: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShopView {
    #[default]
    List,
    Tiles,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomTheme {
    #[serde(deserialize_with = "deserialize_opacity")]
    pub opacity: u8,
    pub accent: [u8; 3],
    pub background: [u8; 3],
    pub text: [u8; 3],
    pub secondary_text: [u8; 3],
    pub success_text: [u8; 3],
    pub warning_text: [u8; 3],
    pub error_text: [u8; 3],
}

impl Default for CustomTheme {
    fn default() -> Self {
        Self {
            opacity: 100,
            accent: [244, 0, 114],
            background: [11, 15, 22],
            text: [245, 247, 250],
            secondary_text: [148, 160, 178],
            success_text: [162, 235, 187],
            warning_text: [233, 160, 196],
            error_text: [255, 133, 133],
        }
    }
}

fn deserialize_opacity<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u8, D::Error> {
    let opacity = u8::deserialize(deserializer)?;
    if opacity > 100 {
        return Err(serde::de::Error::custom(
            "custom theme opacity must be 0 to 100",
        ));
    }
    Ok(opacity)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub language: Option<String>,
    pub theme: String,
    pub custom_theme: CustomTheme,
    pub font: String,
    pub disabled_plugins: HashSet<String>,
    pub plugin_metadata: HashMap<String, crate::plugins::Metadata>,
    pub plugin_auto_check_updates: HashSet<String>,
    pub plugin_auto_install_updates: HashSet<String>,
    pub plugin_auto_update_all: bool,
    pub pending_plugin_removals: HashMap<String, String>,
    pub zebra_tables: bool,
    pub shop_view: ShopView,
    pub game: Game,
    pub azimuth_paths: HashMap<String, String>,
    pub legacy_azimuth_dir: String,
    pub mod_overrides: HashMap<String, ModOverride>,
    pub download_counts: HashMap<String, u64>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            language: None,
            theme: "fh2mods".into(),
            custom_theme: CustomTheme::default(),
            font: "default".into(),
            disabled_plugins: HashSet::new(),
            plugin_metadata: HashMap::new(),
            plugin_auto_check_updates: HashSet::new(),
            plugin_auto_install_updates: HashSet::new(),
            plugin_auto_update_all: false,
            pending_plugin_removals: HashMap::new(),
            zebra_tables: false,
            shop_view: ShopView::List,
            game: Game::Fh2,
            azimuth_paths: HashMap::new(),
            legacy_azimuth_dir: String::new(),
            mod_overrides: HashMap::new(),
            download_counts: HashMap::new(),
        }
    }
}

impl Preferences {
    pub fn path() -> Result<PathBuf> {
        let root =
            dirs::config_dir().context("Could not locate the user's application-data folder")?;
        Ok(root.join("AnthemModLoader").join("settings.json"))
    }

    pub fn load() -> Result<Self> {
        let path = Self::path()?;
        if path.is_file() {
            return serde_json::from_slice(&fs::read(&path)?).with_context(|| {
                format!("Could not read application preferences {}", path.display())
            });
        }
        #[cfg(windows)]
        if let Some(preferences) = load_legacy_preferences()? {
            preferences.save()?;
            return Ok(preferences);
        }
        Ok(Self::default())
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::path()?;
        atomic_write(&path, &serde_json::to_vec_pretty(self)?)
    }

    pub fn installation(&self, game: Game) -> String {
        self.azimuth_paths
            .get(&game.storage_key())
            .cloned()
            .filter(|path| !path.is_empty())
            .unwrap_or_else(|| {
                if matches!(game, Game::Plugin(_)) {
                    String::new()
                } else {
                    self.legacy_azimuth_dir.clone()
                }
            })
    }

    pub fn set_installation(&mut self, game: Game, path: String) {
        self.azimuth_paths.insert(game.storage_key(), path.clone());
        if !matches!(game, Game::Plugin(_)) {
            self.legacy_azimuth_dir = path;
        }
    }

    pub fn record_updated_versions(
        &mut self,
        root: &Path,
        game: Game,
        updates: &[(String, String)],
    ) {
        for (dll, version) in updates {
            self.mod_overrides
                .entry(mod_override_key(root, game.clone(), dll))
                .or_default()
                .version
                .clone_from(version);
        }
    }

    pub fn preferred_language(&self) -> String {
        if let Some(language) = &self.language
            && LANGUAGES.iter().any(|(code, _)| code == language)
        {
            return language.clone();
        }
        system_language()
    }
}

pub fn install_state_key(root: &Path, game: Game) -> String {
    let mut input = root.to_string_lossy().replace('/', "\\").to_lowercase();
    if game != Game::Fh2 {
        input.push('|');
        input.push_str(&game.storage_key());
    }
    let digest = format!("{:x}", Sha256::digest(input.as_bytes()));
    digest[..24].to_owned()
}

pub fn mod_override_key(root: &Path, game: Game, dll_name: &str) -> String {
    format!(
        "{}|{}",
        install_state_key(root, game),
        dll_name.to_lowercase()
    )
}

#[cfg(windows)]
fn load_legacy_preferences() -> Result<Option<Preferences>> {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    let current_user = RegKey::predef(HKEY_CURRENT_USER);
    let settings = match open_optional(&current_user, "Software\\suderek22\\AnthemModLoader")? {
        Some(settings) => settings,
        None => return Ok(None),
    };
    let mut preferences = Preferences::default();
    preferences.language = get_optional(&settings, "language")?;
    if let Some(theme) = get_optional(&settings, "theme")? {
        preferences.theme = theme;
    }
    if let Some(game) = get_optional(&settings, "game")? {
        preferences.game = Game::ALL
            .into_iter()
            .find(|candidate| candidate.name() == game)
            .unwrap_or_default();
    }
    if let Some(path) = get_optional(&settings, "azimuth_dir")? {
        preferences.legacy_azimuth_dir = path;
    }
    if let Some(paths) = open_optional(&settings, "azimuth_dir")? {
        for game in Game::ALL {
            if let Some(path) = get_optional(&paths, game.name())? {
                preferences
                    .azimuth_paths
                    .insert(game.name().to_owned(), path);
            }
        }
    }
    if let Some(states) = open_optional(&settings, "install_state")? {
        for game in Game::ALL {
            let path = preferences.installation(game.clone());
            if path.is_empty() {
                continue;
            }
            let root = Path::new(&path)
                .canonicalize()
                .unwrap_or_else(|_| PathBuf::from(&path));
            let key = install_state_key(&root, game.clone());
            let Some(json) = get_optional(&states, &key)? else {
                continue;
            };
            let state: LegacyInstallState = serde_json::from_str(&json)
                .with_context(|| format!("Could not migrate saved mod data for {}", game.name()))?;
            for (dll, fields) in state.mods {
                let saved = preferences
                    .mod_overrides
                    .entry(mod_override_key(&root, game.clone(), &dll))
                    .or_default();
                saved.name = legacy_field(&fields, "name");
                saved.description = legacy_field(&fields, "description");
                saved.repository = legacy_field(&fields, "repository");
                saved.version = legacy_field(&fields, "version");
                saved.author = legacy_field(&fields, "author");
                saved.slug = legacy_field(&fields, "slug");
            }
            for (dll, version) in state.versions {
                preferences
                    .mod_overrides
                    .entry(mod_override_key(&root, game.clone(), &dll))
                    .or_default()
                    .version = version;
            }
        }
    }
    Ok(Some(preferences))
}

#[cfg(windows)]
#[derive(Default, Deserialize)]
#[serde(default)]
struct LegacyInstallState {
    versions: HashMap<String, String>,
    mods: HashMap<String, HashMap<String, String>>,
}

#[cfg(windows)]
fn legacy_field(fields: &HashMap<String, String>, name: &str) -> String {
    fields.get(name).cloned().unwrap_or_default()
}

#[cfg(windows)]
fn open_optional(parent: &winreg::RegKey, name: &str) -> Result<Option<winreg::RegKey>> {
    match parent.open_subkey(name) {
        Ok(key) => Ok(Some(key)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

#[cfg(windows)]
fn get_optional(parent: &winreg::RegKey, name: &str) -> Result<Option<String>> {
    match parent.get_value(name) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn system_language() -> String {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetUserDefaultUILanguage() -> u16;
        }
        let language = unsafe { GetUserDefaultUILanguage() } & 0x03ff;
        let code = match language {
            0x15 => "pl",
            0x0c => "fr",
            0x07 => "de",
            0x0a => "es",
            0x04 => "zh",
            0x16 => "pt",
            0x19 => "ru",
            0x22 => "uk",
            _ => "en",
        };
        return code.to_owned();
    }
    #[cfg(not(windows))]
    {
        let locale = std::env::var("LANG").unwrap_or_default().to_lowercase();
        let language = locale.split(['-', '_', '.']).next().unwrap_or_default();
        if LANGUAGES.iter().any(|(code, _)| *code == language) {
            language.to_owned()
        } else {
            "en".into()
        }
    }
}

pub struct Translator {
    language: String,
    catalog: HashMap<String, Vec<String>>,
    plugin_catalog: Option<HashMap<String, String>>,
}

impl Translator {
    pub fn new(language: &str) -> Result<Self> {
        let language = if LANGUAGES.iter().any(|(code, _)| *code == language) {
            language.to_owned()
        } else {
            "en".into()
        };
        let catalog: HashMap<String, Vec<String>> =
            serde_json::from_slice(include_bytes!("../assets/translations.json"))
                .context("Could not load application translations")?;
        for (source, translations) in &catalog {
            ensure!(
                translations.len() == 5,
                "Invalid application translation entry: {source}"
            );
            let source_fields = placeholders(source);
            for translated in translations.iter().filter(|value| !value.is_empty()) {
                ensure!(
                    placeholders(translated) == source_fields,
                    "Translation placeholders differ for: {source}"
                );
            }
        }
        let extra: HashMap<String, Vec<String>> =
            serde_json::from_slice(include_bytes!("../assets/translations_extra.json"))
                .context("Could not load additional application translations")?;
        let mut catalog = catalog;
        for values in catalog.values_mut() {
            values.resize(8, String::new());
        }
        for (source, translations) in extra {
            ensure!(
                translations.len() == 8,
                "Invalid additional translation entry: {source}"
            );
            for value in translations.iter().filter(|value| !value.is_empty()) {
                ensure!(
                    placeholders(value) == placeholders(&source),
                    "Translation placeholders differ for: {source}"
                );
            }
            let values = catalog
                .entry(source)
                .or_insert_with(|| vec![String::new(); 8]);
            for (target, translation) in values.iter_mut().zip(translations) {
                if !translation.is_empty() {
                    *target = translation;
                }
            }
        }
        Ok(Self {
            language,
            catalog,
            plugin_catalog: None,
        })
    }

    pub fn for_plugin(language: &str, catalog: &HashMap<String, String>) -> Result<Self> {
        for (source, translated) in catalog {
            ensure!(
                placeholders(translated) == placeholders(source),
                "Translation placeholders differ for: {source}"
            );
        }
        let mut translator = Self::new("en")?;
        translator.language = language.to_owned();
        translator.plugin_catalog = Some(catalog.clone());
        Ok(translator)
    }

    pub fn language(&self) -> &str {
        &self.language
    }

    pub fn translate(&self, source: &str) -> String {
        if let Some(catalog) = &self.plugin_catalog {
            return catalog
                .get(source)
                .filter(|value| !value.is_empty())
                .cloned()
                .unwrap_or_else(|| source.to_owned());
        }
        if self.language == "en" {
            return source.to_owned();
        }
        let Some(values) = self.catalog.get(source) else {
            return source.to_owned();
        };
        let position = LANGUAGES
            .iter()
            .position(|(code, _)| *code == self.language)
            .unwrap_or(0);
        values
            .get(position.saturating_sub(1))
            .filter(|value| !value.is_empty())
            .cloned()
            .unwrap_or_else(|| source.to_owned())
    }

    pub fn format(&self, source: &str, values: &[&str]) -> String {
        let mut translated = self.translate(source);
        for (index, value) in values.iter().enumerate() {
            translated = translated.replace(&format!("{{p{index}}}"), value);
        }
        translated
    }
}

fn placeholders(source: &str) -> std::collections::BTreeSet<String> {
    let mut result = std::collections::BTreeSet::new();
    let mut rest = source;
    while let Some(start) = rest.find('{') {
        let after_start = &rest[start + 1..];
        let Some(end) = after_start.find('}') else {
            break;
        };
        result.insert(after_start[..end].to_owned());
        rest = &rest[start + end + 2..];
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zebra_preference_defaults_off_and_survives_serialization() {
        let legacy: Preferences = serde_json::from_str(r#"{"theme":"x360"}"#).unwrap();
        assert!(!legacy.zebra_tables);
        let preferences = Preferences {
            zebra_tables: true,
            ..legacy
        };
        let saved = serde_json::to_vec(&preferences).unwrap();
        let restored: Preferences = serde_json::from_slice(&saved).unwrap();
        assert!(restored.zebra_tables);
        assert_eq!(restored.theme, "x360");
    }

    #[test]
    fn shop_view_defaults_to_list_and_persists_tiles() {
        let legacy: Preferences = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy.shop_view, ShopView::List);
        let preferences = Preferences {
            shop_view: ShopView::Tiles,
            ..legacy
        };
        let saved = serde_json::to_vec(&preferences).unwrap();
        let restored: Preferences = serde_json::from_slice(&saved).unwrap();
        assert_eq!(restored.shop_view, ShopView::Tiles);
    }

    #[test]
    fn custom_theme_values_survive_theme_switches_and_legacy_preferences() {
        let legacy: Preferences = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy.custom_theme, CustomTheme::default());
        let mut preferences = Preferences {
            theme: "custom".into(),
            custom_theme: CustomTheme {
                opacity: 37,
                accent: [1, 2, 3],
                background: [4, 5, 6],
                text: [7, 8, 9],
                secondary_text: [10, 11, 12],
                success_text: [13, 14, 15],
                warning_text: [16, 17, 18],
                error_text: [19, 20, 21],
            },
            ..legacy
        };
        let expected = preferences.custom_theme.clone();
        preferences.theme = "x360".into();
        let bytes = serde_json::to_vec(&preferences).unwrap();
        let mut restored: Preferences = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored.custom_theme, expected);
        restored.theme = "custom".into();
        let reopened: Preferences =
            serde_json::from_slice(&serde_json::to_vec(&restored).unwrap()).unwrap();
        assert_eq!(reopened.theme, "custom");
        assert_eq!(reopened.custom_theme, expected);
        assert!(
            serde_json::from_str::<Preferences>(r#"{"custom_theme":{"opacity":101}}"#).is_err()
        );
    }

    #[test]
    fn custom_theme_controls_are_translated_in_every_language() {
        for (language, _) in LANGUAGES.iter().skip(1) {
            let translator = Translator::new(language).unwrap();
            for key in [
                "Custom",
                "Custom theme",
                "Background opacity",
                "Theme colour",
                "Background colour",
                "Primary text",
                "Secondary text",
                "Success text",
                "Warning text",
                "Error text",
                "Enter a colour as #RRGGBB.",
            ] {
                assert_ne!(translator.translate(key), key, "{language}: {key}");
            }
        }
    }

    #[test]
    fn plugin_automatic_update_check_strings_are_translated() {
        for (language, _) in LANGUAGES.iter().skip(1) {
            let translator = Translator::new(language).unwrap();
            for key in [
                "Automatically check for updates",
                "Plugin update check failed: {p0}",
                "Plugin update failed: {p0}",
                "Automatically download plugin updates",
                "Updates are installed after restarting the launcher.",
                "Downloading plugin update…",
                "Processing plugin update…",
                "Plugin update staged. Restart the launcher to install it.",
                "Disabled plugins are updated after they are enabled.",
                "Discard staged update",
                "Staged plugin update discarded.",
                "The FH2Mods plugin catalog is not available yet.",
                "Unavailable plugin game",
                "Open plugins folder",
                "No built-in loader is available for this plugin game.",
                "Choose an available game before connecting an installation.",
            ] {
                assert_ne!(translator.translate(key), key, "{language}: {key}");
            }
            assert!(
                translator
                    .format("Plugin update check failed: {p0}", &["reason"])
                    .contains("reason")
            );
        }
    }

    #[test]
    fn plugin_catalog_strings_are_translated() {
        for (language, _) in LANGUAGES.iter().skip(1) {
            let translator = Translator::new(language).unwrap();
            for key in [
                "Available plugins",
                "Installed",
                "Install plugin",
                "Loading plugin catalog…",
                "Plugin catalog failed",
                "Plugin changes are saved. Restart now to apply them?",
            ] {
                assert_ne!(translator.translate(key), key, "{language}: {key}");
            }
        }
    }

    #[test]
    fn fh3_shop_strings_are_translated() {
        for (language, _) in LANGUAGES.iter().skip(1) {
            let translator = Translator::new(language).unwrap();
            for key in [
                "Catalog from thelapboard.com",
                "The Mods Shop is not available for this game.",
                "Downloads currently unavailable: {p0}",
                "Loading FH3 catalog…",
                "FH3 catalog has not been loaded.",
                "Loaded {p0} FH3 mods.",
                "FH3 catalog or GitHub metadata: {p0}",
                "Requirements are not provided by the catalog. Check the GitHub project before installing.",
            ] {
                assert_ne!(translator.translate(key), key, "{language}: {key}");
            }
        }
    }

    #[test]
    fn new_shop_settings_and_report_strings_have_all_translations() {
        let extra: HashMap<String, Vec<String>> =
            serde_json::from_slice(include_bytes!("../assets/translations_extra.json")).unwrap();
        let keys = [
            "Reveal in File Explorer",
            "Zebra pattern for tables",
            "Shop view",
            "List",
            "Tiles",
            "Back to shop",
            "Cover unavailable",
            "Download unavailable",
            "Review bug report",
            "Review and remove sensitive information before copying. Logs are not sent automatically.",
            "Copy report and open FH2Mods issue",
            "Copy report and open GitHub issue (FH2Mods unavailable)",
            "Copy report and open GitHub issue",
            "GitHub fallback",
            "Could not save preferences: {p0}",
            "Could not load translations: {p0}",
            "Could not open mod folder: {p0}",
            "Could not change mod state: {p0}",
            "Mod state saved; it takes effect on the next game start.",
            "Connect an installation and select a mod supported for this game.",
            "Could not start thumbnail loader.",
            "Could not load cover: {p0}",
            "The FH2Mods shop is not available for Forza Horizon 3.",
            "Could not open FH2Mods: {p0}",
            "Checking the FH2Mods website…",
            "Could not prepare bug report: {p0}",
            "Report copied, but could not open {p0}: {p1}",
            "Report copied. Paste and review it in the {p0} issue form.",
        ];
        let categories = [
            "Addons",
            "Audio",
            "Camera",
            "Cameras",
            "Car Packs",
            "Cars",
            "Framework",
            "Gameplay",
            "Graphics",
            "HUD",
            "Immersion",
            "Input",
            "Launchers",
            "Liveries",
            "Menu",
            "Online",
            "QOL",
            "QoL",
            "Radio",
            "ReShade",
            "Tools",
            "Tracks",
            "Trainer",
            "Tuning",
            "Utility",
            "Visuals",
        ];
        for key in keys.iter().chain(categories.iter()) {
            let translations = extra.get(*key).unwrap_or_else(|| panic!("Missing: {key}"));
            assert_eq!(translations.len(), LANGUAGES.len() - 1, "{key}");
            for (index, translation) in translations.iter().enumerate() {
                assert!(!translation.is_empty(), "{}: {key}", LANGUAGES[index + 1].0);
            }
        }
        for (language, _) in LANGUAGES.iter().skip(1) {
            let translator = Translator::new(language).unwrap();
            for key in keys {
                assert_ne!(translator.translate(key), key, "{language}: {key}");
            }
            let message = translator.format(
                "Report copied, but could not open {p0}: {p1}",
                &["FH2Mods", "example error"],
            );
            assert!(message.contains("FH2Mods") && message.contains("example error"));
            assert!(!message.contains("{p"));
        }
    }

    #[test]
    fn profiles_requirements_and_popularity_have_translations_in_every_language() {
        let extra: HashMap<String, Vec<String>> =
            serde_json::from_slice(include_bytes!("../assets/translations_extra.json")).unwrap();
        for (language, _) in LANGUAGES.iter().filter(|(code, _)| *code != "en") {
            let translator = Translator::new(language).unwrap();
            for key in extra.keys().filter(|key| {
                key.to_lowercase().contains("profile")
                    || matches!(
                        key.as_str(),
                        "Most popular"
                            | "All categories"
                            | "Link catalog mod..."
                            | "Search catalog"
                            | "Install all"
                            | "No matching catalog mods."
                    )
            }) {
                assert_ne!(translator.translate(key), *key, "{language}: {key}");
            }
            assert_ne!(
                translator.translate("Requirements"),
                "Requirements",
                "{language}"
            );
            let status = translator.format(
                "Linked {p0} to catalog mod {p1}. The profile association is saved.",
                &["FnFNitro.dll", "fh2-nitrosystem"],
            );
            assert!(status.contains("FnFNitro.dll") && status.contains("fh2-nitrosystem"));
            assert!(!status.contains("{p"));
        }
    }

    #[test]
    fn explicit_language_overrides_system_and_english_is_supported() {
        let mut settings = Preferences::default();
        settings.language = Some("en".into());
        assert_eq!(settings.preferred_language(), "en");
        settings.language = Some("pl".into());
        assert_eq!(settings.preferred_language(), "pl");
        settings.language = Some("unknown".into());
        assert!(
            LANGUAGES
                .iter()
                .any(|(code, _)| *code == settings.preferred_language())
        );
    }

    #[test]
    fn translation_placeholders_are_preserved() {
        let translator = Translator::new("en").unwrap();
        assert_eq!(
            translator.format("Edit {p0}", &["sample.ini"]),
            "Edit sample.ini"
        );
        assert_eq!(Game::Fh3.name(), "Forza Horizon 3");
    }

    #[test]
    fn plugin_settings_have_translations_for_all_supported_languages() {
        let extra: HashMap<String, Vec<String>> =
            serde_json::from_slice(include_bytes!("../assets/translations_extra.json")).unwrap();
        for key in [
            "Plugins",
            "Font",
            "Default",
            "Unavailable plugin font",
            "Unavailable plugin theme",
            "Unavailable plugin language",
            "Plugins are native code and run with the launcher's permissions.",
            "Changes to enabled plugins take effect after restarting the launcher.",
            "Plugin changes take effect after restarting the launcher.",
            "Restart the launcher to apply plugin changes.",
            "Checking for plugin updates…",
            "Open release",
            "Drop a plugin folder or ZIP here to install.",
            "Drop one plugin folder or ZIP at a time.",
            "Drop the folder or ZIP over the Plugins page.",
            "Open plugin settings first to verify the identity of disabled plugins.",
            "Installing plugin…",
            "Installed {p0}. Restart to initialize it.",
            "Restart to initialize this plugin.",
            "Restart launcher",
            "{p0} was installed. Restart now to initialize it?",
        ] {
            let translations = &extra[key];
            assert_eq!(translations.len(), LANGUAGES.len() - 1, "{key}");
            assert!(
                translations
                    .iter()
                    .all(|translation| !translation.is_empty()),
                "{key}"
            );
        }
    }

    #[test]
    fn new_languages_translate_labels_and_help() {
        for language in ["pt", "ru", "uk"] {
            let translator = Translator::new(language).unwrap();
            assert_ne!(translator.translate("Installed Mods"), "Installed Mods");
            assert_ne!(
                translator.translate("1. Connect your game"),
                "1. Connect your game"
            );
            assert!(!translator.format("New {p0}", &["0.2.0"]).contains("{p0}"));
        }
    }

    #[test]
    fn successful_update_creates_saved_version_for_untracked_mod() {
        let mut settings = Preferences::default();
        let root = Path::new(r"C:\Games\Azimuth");
        settings.record_updated_versions(
            root,
            Game::Fh2,
            &[("TheLapBoard.dll".into(), "0.2.0".into())],
        );
        let saved = &settings.mod_overrides[&mod_override_key(root, Game::Fh2, "thelapboard.dll")];
        assert_eq!(saved.version, "0.2.0");
    }

    #[test]
    fn install_state_keys_match_windows_path_case_insensitively_and_isolate_games() {
        let root = Path::new(r"C:\Games\Azimuth");
        assert_eq!(
            install_state_key(root, Game::Fh2),
            install_state_key(Path::new(r"c:\games\azimuth"), Game::Fh2)
        );
        assert_ne!(
            install_state_key(root, Game::Fh2),
            install_state_key(root, Game::Fh3)
        );
        assert_ne!(
            install_state_key(root, Game::Fh2),
            install_state_key(root, Game::Fh2FastFurious)
        );
    }
}
