mod bug_report;
mod installed;
mod plugins;
mod profiles;
mod settings;
mod shop;
mod window_effect;

use crate::core::{self, Game, GameInfo, InstallResult, InstalledMod, loader_definitions};
use crate::github::{self, ReleaseUpdate};
use crate::logs;
use crate::protocol::LinkReceiver;
use crate::registry::{self, CatalogMod, ModRequirement};
use crate::settings::{
    CustomTheme, ModOverride, Preferences, ShopView, Translator, install_state_key,
    mod_override_key,
};
use crate::{APP_NAME, APP_VERSION};
use anyhow::{Context, Result};
use eframe::egui;
use egui::{Color32, RichText, TextureHandle};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const MAX_COVER_CACHE_BYTES: usize = 64 * 1024 * 1024;
const MAX_COVER_FRAMES: usize = 2000;
const MAX_COVER_DIMENSION: u32 = 4096;
const ANIMATED_COVER_DIMENSION: u32 = 1024;
const MAX_THUMBNAIL_REQUESTS: usize = 4;
const MAX_THUMBNAILS: usize = 128;
const THUMBNAIL_DIMENSION: u32 = 256;

struct DecodedCover {
    first: egui::ColorImage,
    animation: Option<(Duration, Receiver<AnimationFrame>)>,
    decoded_bytes: usize,
}

struct AnimationFrame {
    image: egui::ColorImage,
    delay: Duration,
}

struct AnimatedCover {
    frames: Receiver<AnimationFrame>,
    texture: TextureHandle,
    next_frame: Instant,
}

mod colors {
    use crate::settings::CustomTheme;
    use eframe::egui::Color32;

    #[derive(Clone, Copy)]
    pub(super) struct Palette {
        pub bg: Color32,
        pub panel: Color32,
        pub editor: Color32,
        pub border: Color32,
        pub fg: Color32,
        pub dim: Color32,
        pub accent: Color32,
        pub select: Color32,
        pub stripe: Color32,
        pub green: Color32,
        pub red: Color32,
        pub orange: Color32,
    }

    impl Palette {
        pub fn custom_background_is_light(theme: &CustomTheme) -> bool {
            let [r, g, b] = theme.background;
            u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114 >= 150_000
        }

        pub fn for_custom(theme: &CustomTheme) -> Self {
            fn color(rgb: [u8; 3], alpha: u8) -> Color32 {
                Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], alpha)
            }
            fn mix(a: [u8; 3], b: [u8; 3], amount: u16) -> [u8; 3] {
                std::array::from_fn(|i| {
                    ((u16::from(a[i]) * (100 - amount) + u16::from(b[i]) * amount) / 100) as u8
                })
            }
            let alpha = ((u16::from(theme.opacity) * 255 + 50) / 100) as u8;
            let light = Self::custom_background_is_light(theme);
            let contrast = if light { [0, 0, 0] } else { [255, 255, 255] };
            Self {
                bg: color(theme.background, alpha),
                panel: color(mix(theme.background, contrast, 6), alpha),
                editor: color(mix(theme.background, contrast, 10), alpha),
                border: color(mix(theme.background, contrast, 25), 255),
                fg: color(theme.text, 255),
                dim: color(theme.secondary_text, 255),
                accent: color(theme.accent, 255),
                select: color(mix(theme.background, theme.accent, 30), alpha),
                stripe: if light {
                    Color32::from_black_alpha(8)
                } else {
                    Color32::from_rgba_premultiplied(5, 5, 5, 5)
                },
                green: color(theme.success_text, 255),
                red: color(theme.error_text, 255),
                orange: color(theme.warning_text, 255),
            }
        }

        pub fn for_theme(name: &str) -> Self {
            // Egui blends premultiplied colors in gamma space; from_white_alpha is much brighter.
            let subtle_stripe = Color32::from_rgba_premultiplied(5, 5, 5, 5);
            if name == "steam2003" {
                Self {
                    bg: Color32::from_rgb(76, 88, 68),
                    panel: Color32::from_rgb(65, 77, 59),
                    editor: Color32::from_rgb(49, 59, 45),
                    border: Color32::from_rgb(112, 124, 101),
                    fg: Color32::from_rgb(235, 236, 218),
                    dim: Color32::from_rgb(188, 195, 175),
                    accent: Color32::from_rgb(111, 101, 42),
                    select: Color32::from_rgb(101, 114, 77),
                    stripe: subtle_stripe,
                    green: Color32::from_rgb(181, 200, 125),
                    red: Color32::from_rgb(255, 164, 151),
                    orange: Color32::from_rgb(235, 197, 121),
                }
            } else if name == "xone" {
                Self {
                    bg: Color32::from_rgb(13, 16, 13),
                    panel: Color32::from_rgb(26, 34, 26),
                    editor: Color32::from_rgb(18, 24, 18),
                    border: Color32::from_rgb(62, 87, 59),
                    fg: Color32::from_rgb(245, 248, 242),
                    dim: Color32::from_rgb(170, 185, 165),
                    accent: Color32::from_rgb(16, 124, 16),
                    select: Color32::from_rgb(40, 100, 34),
                    stripe: subtle_stripe,
                    green: Color32::from_rgb(124, 218, 96),
                    red: Color32::from_rgb(255, 145, 145),
                    orange: Color32::from_rgb(242, 190, 110),
                }
            } else if name == "x360" {
                Self {
                    bg: Color32::from_rgb(142, 145, 145),
                    panel: Color32::from_rgb(205, 207, 204),
                    editor: Color32::from_rgb(235, 237, 233),
                    border: Color32::from_rgb(105, 114, 103),
                    fg: Color32::from_rgb(25, 30, 25),
                    dim: Color32::from_rgb(65, 73, 65),
                    accent: Color32::from_rgb(92, 170, 35),
                    select: Color32::from_rgb(159, 204, 139),
                    stripe: Color32::from_white_alpha(10),
                    green: Color32::from_rgb(33, 111, 21),
                    red: Color32::from_rgb(160, 25, 25),
                    orange: Color32::from_rgb(137, 79, 10),
                }
            } else if name == "acrylic" {
                Self {
                    bg: Color32::from_rgba_unmultiplied(25, 29, 34, 75),
                    panel: Color32::from_rgba_unmultiplied(39, 43, 48, 130),
                    editor: Color32::from_rgba_unmultiplied(29, 34, 39, 160),
                    border: Color32::from_rgb(95, 101, 106),
                    fg: Color32::from_rgb(244, 246, 248),
                    dim: Color32::from_rgb(196, 201, 205),
                    accent: Color32::from_rgb(238, 91, 94),
                    select: Color32::from_rgb(73, 75, 79),
                    stripe: subtle_stripe,
                    green: Color32::from_rgb(135, 218, 147),
                    red: Color32::from_rgb(255, 145, 145),
                    orange: Color32::from_rgb(244, 192, 126),
                }
            } else if name == "frutiger_aero" {
                Self {
                    bg: Color32::from_rgba_unmultiplied(100, 177, 195, 145),
                    panel: Color32::from_rgba_unmultiplied(217, 240, 246, 205),
                    editor: Color32::from_rgba_unmultiplied(244, 252, 255, 220),
                    border: Color32::from_rgb(64, 135, 158),
                    fg: Color32::from_rgb(14, 43, 56),
                    dim: Color32::from_rgb(35, 75, 89),
                    accent: Color32::from_rgb(44, 131, 77),
                    select: Color32::from_rgb(160, 211, 186),
                    stripe: Color32::from_black_alpha(8),
                    green: Color32::from_rgb(25, 113, 69),
                    red: Color32::from_rgb(150, 34, 34),
                    orange: Color32::from_rgb(133, 82, 16),
                }
            } else if name == "rusty" {
                Self {
                    bg: Color32::from_rgb(24, 24, 24),
                    panel: Color32::from_rgb(34, 34, 34),
                    editor: Color32::from_rgb(28, 28, 28),
                    border: Color32::from_rgb(55, 55, 55),
                    fg: Color32::from_rgb(226, 226, 226),
                    dim: Color32::from_rgb(150, 150, 150),
                    accent: Color32::from_rgb(239, 88, 88),
                    select: Color32::from_rgb(65, 52, 52),
                    stripe: subtle_stripe,
                    green: Color32::from_rgb(95, 173, 101),
                    red: Color32::from_rgb(247, 84, 100),
                    orange: Color32::from_rgb(224, 160, 48),
                }
            } else if name == "default" {
                Self {
                    bg: Color32::from_rgb(43, 45, 48),
                    panel: Color32::from_rgb(49, 51, 56),
                    editor: Color32::from_rgb(30, 31, 34),
                    border: Color32::from_rgb(57, 59, 64),
                    fg: Color32::from_rgb(223, 225, 229),
                    dim: Color32::from_rgb(134, 138, 145),
                    accent: Color32::from_rgb(255, 0, 125),
                    select: Color32::from_rgb(46, 67, 110),
                    stripe: subtle_stripe,
                    green: Color32::from_rgb(95, 173, 101),
                    red: Color32::from_rgb(247, 84, 100),
                    orange: Color32::from_rgb(224, 160, 48),
                }
            } else {
                Self {
                    bg: Color32::from_rgb(11, 15, 22),
                    panel: Color32::from_rgb(16, 23, 33),
                    editor: Color32::from_rgb(18, 26, 38),
                    border: Color32::from_rgb(48, 57, 74),
                    fg: Color32::from_rgb(245, 247, 250),
                    dim: Color32::from_rgb(148, 160, 178),
                    accent: Color32::from_rgb(244, 0, 114),
                    select: Color32::from_rgb(43, 30, 43),
                    stripe: subtle_stripe,
                    green: Color32::from_rgb(162, 235, 187),
                    red: Color32::from_rgb(255, 133, 133),
                    orange: Color32::from_rgb(233, 160, 196),
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Installed,
    Shop,
    Plugins,
    Plugin,
    Logs,
    Settings,
    Help,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ShopSort {
    #[default]
    Newest,
    Oldest,
    NameAsc,
    NameDesc,
    MostPopular,
}

fn compare_popularity(left: &CatalogMod, right: &CatalogMod) -> std::cmp::Ordering {
    right
        .downloads
        .cmp(&left.downloads)
        .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
        .then_with(|| left.slug.cmp(&right.slug))
}

fn restore_cached_download_counts(catalog: &mut [CatalogMod], cache: &HashMap<String, u64>) {
    for item in catalog {
        item.downloads = item.downloads.or_else(|| cache.get(&item.slug).copied());
    }
}

#[derive(Clone, Default)]
struct ProfileInstallSummary {
    installed: usize,
    failed: Vec<(String, String)>,
    skipped: Vec<(String, String)>,
}

struct ProfileBatch {
    required: HashMap<String, Vec<String>>,
    failed_slugs: HashMap<String, String>,
    summary: ProfileInstallSummary,
}

impl ProfileBatch {
    fn new(required: HashMap<String, Vec<String>>, unavailable: Vec<String>) -> Self {
        Self {
            required,
            failed_slugs: HashMap::new(),
            summary: ProfileInstallSummary {
                skipped: unavailable
                    .into_iter()
                    .map(|name| (name, "Not available in the catalog".into()))
                    .collect(),
                ..Default::default()
            },
        }
    }

    fn blocked_by(&self, item: &CatalogMod) -> Option<String> {
        let mut pending = vec![item.slug.to_lowercase()];
        let mut visited = HashSet::new();
        while let Some(slug) = pending.pop() {
            if !visited.insert(slug.clone()) {
                continue;
            }
            if let Some(name) = self.failed_slugs.get(&slug) {
                return Some(name.clone());
            }
            if let Some(required) = self.required.get(&slug) {
                pending.extend(required.iter().cloned());
            }
        }
        None
    }

    fn failed(&mut self, item: &CatalogMod, error: String, skipped: bool) {
        self.failed_slugs
            .insert(item.slug.to_lowercase(), item.name.clone());
        let entry = (item.name.clone(), error);
        if skipped {
            self.summary.skipped.push(entry);
        } else {
            self.summary.failed.push(entry);
        }
    }

    fn next(
        &mut self,
        queue: &mut VecDeque<CatalogMod>,
        translator: &Translator,
    ) -> Option<CatalogMod> {
        while let Some(item) = queue.pop_front() {
            if let Some(blocked) = self.blocked_by(&item) {
                self.failed(
                    &item,
                    translator.format("Required dependency {p0} was not installed.", &[&blocked]),
                    true,
                );
            } else {
                return Some(item);
            }
        }
        None
    }
}

struct WorkerActivity {
    count: Arc<AtomicUsize>,
    context: egui::Context,
}

impl Drop for WorkerActivity {
    fn drop(&mut self) {
        self.count.fetch_sub(1, Ordering::AcqRel);
        self.context.request_repaint();
    }
}

fn status_text(status: &str, busy: bool, time: f64) -> String {
    if !busy {
        return status.to_owned();
    }
    let status = status
        .trim_end()
        .trim_end_matches('…')
        .trim_end_matches("...")
        .trim_end();
    let frames = [".  ", ".. ", "...", " ..", "  ."];
    let frame = ((time * 4.0) as usize) % frames.len();
    format!("{status} {}", frames[frame])
}

#[derive(Clone)]
enum PluginRestart {
    Installed(String),
    Changes,
}

#[derive(Clone)]
enum Dialog {
    ChooseLoader,
    ConfirmLoader(CatalogMod),
    ConfirmShop(CatalogMod),
    ConfirmLink(CatalogMod),
    Overwrite(PendingInstall),
    LocalOverwrite(PendingLocalInstall),
    Uninstall(InstalledMod),
    RemovePlugin(String, Option<crate::plugins::Metadata>),
    RestartAfterPluginChange(PluginRestart),
    UpdateAll(u64, Vec<(InstalledMod, ReleaseUpdate)>),
    AppUpdate(ReleaseUpdate),
    InstallCatalogPlugin(registry::CatalogPlugin),
    ApplyProfile(crate::profiles::Profile),
    DeleteProfile(crate::profiles::Profile),
    UpdateProfile(crate::profiles::Profile),
    ConfirmDependencies(u64, CatalogMod, crate::dependencies::DependencyPlan),
    DependencyCheckFailed(u64, CatalogMod, String),
    ConfirmProfileInstalls(u64, crate::dependencies::DependencyPlan, Vec<String>),
    ProfileDependencyCheckFailed(String),
}

#[derive(Clone, Copy)]
enum InstallSource {
    Loader,
    Shop,
}

fn resolve_saved_game(saved: &Game, plugins: &[crate::plugins::Plugin]) -> Option<Game> {
    match saved {
        Game::Plugin(saved) => plugins
            .iter()
            .find(|plugin| plugin.metadata.id == saved.plugin_id)
            .and_then(|plugin| {
                plugin
                    .contributions
                    .games
                    .iter()
                    .find(|game| game.id == saved.id)
                    .map(|game| game.game(&plugin.metadata.id))
            }),
        game => Some(game.clone()),
    }
}

fn compatible_catalog(catalog: &[CatalogMod], game: Game) -> Vec<CatalogMod> {
    catalog
        .iter()
        .filter(|item| item.supports_game(game.clone()))
        .cloned()
        .collect()
}

fn catalog_requirements(game: &Game, slug: &str) -> Result<Vec<ModRequirement>> {
    anyhow::ensure!(
        *game != Game::Fh3,
        "FH3 requirements are not provided by the catalog. Check the GitHub project and install required dependencies manually."
    );
    registry::fetch_website_requirements(slug)
}

fn install_loader_dll(
    game: Game,
    mod_info: &CatalogMod,
    source: InstallSource,
) -> Result<Option<(&'static str, &'static str)>> {
    let loader = loader_definitions(game.clone())
        .into_iter()
        .find(|(_, _, repo)| github::same_repository(repo, &mod_info.repository));
    match source {
        InstallSource::Shop => {
            anyhow::ensure!(
                mod_info.supports_game(game),
                "This catalog mod is not supported for the selected game."
            );
        }
        InstallSource::Loader => {
            anyhow::ensure!(
                loader.is_some_and(|(dll, _, _)| dll.eq_ignore_ascii_case(&mod_info.dll_name))
                    && mod_info.download_url.is_empty(),
                "The selected loader does not match this game's loader definitions."
            );
        }
    }
    Ok(loader.map(|(dll, _, repository)| (dll, repository)))
}

#[derive(Clone)]
struct PendingInstall {
    archive: Arc<Mutex<fs::File>>,
    kind: LocalPackageKind,
    mod_info: CatalogMod,
    root: PathBuf,
    target_dir: PathBuf,
    required_dll: Option<String>,
    root_loader: bool,
    manifest_dir: PathBuf,
    mod_folder: String,
    conflicts: Vec<String>,
}

#[derive(Clone)]
enum LocalPackageKind {
    Dll(String),
    Zip,
}

fn mod_latest_release(
    game: &Game,
    item: &InstalledMod,
    force: bool,
) -> Result<Option<ReleaseUpdate>> {
    if *game == Game::Fh3 && !item.root_loader {
        github::latest_fh3_release(&item.repository, Some(&item.version), force)
    } else {
        github::latest_release(&item.repository, Some(&item.version), force)
    }
}

fn fh3_release_kind(
    update: &ReleaseUpdate,
    required_dll: Option<&str>,
) -> Result<LocalPackageKind> {
    let name = &update.asset_name;
    if name.to_ascii_lowercase().ends_with(".dll") {
        core::validate_downloaded_mod_dll_name(name)?;
        anyhow::ensure!(
            required_dll.is_none_or(|required| required.eq_ignore_ascii_case(name)),
            "The release DLL {name} does not match the installed mod DLL {}.",
            required_dll.unwrap_or_default()
        );
        Ok(LocalPackageKind::Dll(name.clone()))
    } else {
        anyhow::ensure!(
            name.to_ascii_lowercase().ends_with(".zip"),
            "The release asset is not a ZIP or DLL package."
        );
        Ok(LocalPackageKind::Zip)
    }
}

#[derive(Clone)]
struct PendingLocalInstall {
    source: Arc<Mutex<fs::File>>,
    name: String,
    kind: LocalPackageKind,
    root: PathBuf,
    game: Game,
    target_dir: PathBuf,
    manifest_dir: PathBuf,
    conflicts: Vec<String>,
}

enum UiEvent {
    BugReport(Result<bug_report::BugReport, String>),
    Catalog(Result<Vec<CatalogMod>, String>),
    Fh3Catalog(Result<(Vec<CatalogMod>, Vec<String>), String>),
    CatalogDownloadCount {
        slug: String,
        count: Option<u64>,
    },
    CatalogDownloadsFinished(Result<(), String>),
    Cover {
        url: String,
        data: Result<DecodedCover, String>,
    },
    Thumbnail {
        url: String,
        data: Result<egui::ColorImage, String>,
    },
    Requirements {
        slug: String,
        revision: usize,
        result: Result<Vec<ModRequirement>, String>,
    },
    UpdateCheck {
        generation: u64,
        dll_name: String,
        result: Result<Option<ReleaseUpdate>, String>,
    },
    UpdateAll {
        generation: u64,
        available: Vec<(InstalledMod, ReleaseUpdate)>,
        latest: Vec<String>,
        failures: Vec<String>,
        ask_before_install: bool,
    },
    AppUpdate(Result<Option<ReleaseUpdate>, String>),
    PluginCatalog(Result<Vec<registry::CatalogPlugin>, String>),
    PluginUpdateCheck {
        id: String,
        automatic: bool,
        result: Result<Option<ReleaseUpdate>, String>,
    },
    PluginUpdateStaged {
        id: String,
        result: Result<(), String>,
    },
    PluginUpdateDiscarded {
        id: String,
        result: Result<(), String>,
    },
    PluginInstalled(Result<crate::plugins::Metadata, String>),
    PackagePrepared {
        mod_info: CatalogMod,
        result: Result<PendingInstall, String>,
    },
    DependenciesResolved {
        generation: u64,
        primary: CatalogMod,
        result: Result<crate::dependencies::DependencyPlan, String>,
    },
    ProfileDependenciesResolved {
        generation: u64,
        unavailable: Vec<String>,
        result: Result<crate::dependencies::DependencyPlan, String>,
    },
    PackageInstalled {
        mod_info: CatalogMod,
        result: Result<InstallResult, String>,
    },
    LocalPrepared(Result<PendingLocalInstall, String>),
    LocalInstalled {
        root: PathBuf,
        game: Game,
        name: String,
        result: Result<InstallResult, String>,
    },
    ModsUpdated {
        successes: Vec<(String, String)>,
        failures: Vec<String>,
    },
}

fn update_event_is_current(event: &UiEvent, generation: u64) -> bool {
    match event {
        UiEvent::UpdateCheck {
            generation: origin, ..
        }
        | UiEvent::UpdateAll {
            generation: origin, ..
        }
        | UiEvent::DependenciesResolved {
            generation: origin, ..
        }
        | UiEvent::ProfileDependenciesResolved {
            generation: origin, ..
        } => *origin == generation,
        _ => true,
    }
}

fn navigation_color(selected: bool, palette: colors::Palette, theme: &str) -> Color32 {
    if selected {
        if matches!(theme, "steam2003" | "xone" | "x360" | "frutiger_aero") {
            palette.fg
        } else {
            palette.accent
        }
    } else {
        palette.dim
    }
}

fn installation_path_row(
    ui: &mut egui::Ui,
    path: &mut String,
    hint: &str,
    azimuth: &str,
    browse: &str,
    connect: &str,
) -> (egui::Response, egui::Response, egui::Response) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(azimuth).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let connect = ui.button(connect);
            let browse = ui.button(browse);
            let path = ui.add(
                egui::TextEdit::singleline(path)
                    .hint_text(hint)
                    .desired_width(ui.available_width().max(0.0)),
            );
            (path, browse, connect)
        })
        .inner
    })
    .inner
}

fn navigation_tab(
    ui: &mut egui::Ui,
    label: &str,
    selected: bool,
    enabled: bool,
    palette: colors::Palette,
    theme: &str,
) -> egui::Response {
    let color = navigation_color(selected, palette, theme);
    let response = ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).color(color))
            .frame(false)
            .min_size(egui::vec2(98.0, 36.0)),
    );
    if response.hovered() && response.enabled() {
        ui.painter().rect_filled(
            response.rect.shrink2(egui::vec2(2.0, 3.0)),
            4.0,
            palette.fg.gamma_multiply(0.09),
        );
    }
    if selected {
        ui.painter().line_segment(
            [response.rect.left_bottom(), response.rect.right_bottom()],
            egui::Stroke::new(2.0_f32, palette.accent),
        );
    }
    response
}

fn navigation_bar(
    ui: &mut egui::Ui,
    settings_selected: bool,
    settings_label: &str,
    palette: colors::Palette,
    theme: &str,
    tabs: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    ui.horizontal(|ui| {
        let width = (ui.available_width() - 36.0 - ui.spacing().item_spacing.x).max(0.0);
        egui::ScrollArea::horizontal()
            .id_salt("navigation-tabs")
            .max_width(width)
            .auto_shrink([false, true])
            .show(ui, tabs);

        let response = ui
            .add(
                egui::Button::new("")
                    .frame(false)
                    .min_size(egui::vec2(36.0, 36.0)),
            )
            .on_hover_text(settings_label);
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::SelectableLabel,
                ui.is_enabled(),
                settings_selected,
                settings_label,
            )
        });
        if response.hovered() {
            ui.painter().rect_filled(
                response.rect.shrink2(egui::vec2(2.0, 3.0)),
                4.0,
                palette.fg.gamma_multiply(0.09),
            );
        }
        let color = navigation_color(settings_selected, palette, theme);
        let center = response.rect.center();
        let points = (0..32)
            .map(|index| {
                let angle = std::f32::consts::TAU * index as f32 / 32.0;
                let radius = if index % 4 == 0 || index % 4 == 3 {
                    7.5
                } else {
                    10.0
                };
                center + egui::vec2(angle.cos(), angle.sin()) * radius
            })
            .collect();
        ui.painter().add(egui::Shape::closed_line(
            points,
            egui::Stroke::new(1.7_f32, color),
        ));
        ui.painter()
            .circle_stroke(center, 3.5, egui::Stroke::new(1.7_f32, color));
        if settings_selected {
            ui.painter().line_segment(
                [response.rect.left_bottom(), response.rect.right_bottom()],
                egui::Stroke::new(2.0_f32, palette.accent),
            );
        }
        response
    })
    .inner
}

fn paint_installed_badge(ui: &egui::Ui, center: egui::Pos2, green: egui::Color32) {
    ui.painter().circle_filled(center, 11.0, green);
    let brightness =
        u32::from(green.r()) * 299 + u32::from(green.g()) * 587 + u32::from(green.b()) * 114;
    let check_color = if brightness >= 150_000 {
        egui::Color32::BLACK
    } else {
        egui::Color32::WHITE
    };
    ui.painter().add(egui::Shape::line(
        vec![
            center + egui::vec2(-5.0, 0.0),
            center + egui::vec2(-1.5, 4.0),
            center + egui::vec2(5.5, -4.0),
        ],
        egui::Stroke::new(2.0_f32, check_color),
    ));
}

pub struct App {
    prefs: Preferences,
    translator: Translator,
    root: Option<PathBuf>,
    path_input: String,
    game: Game,
    missing_plugin_game: Option<String>,
    plugins: crate::plugins::Discovery,
    disabled_plugin_settings: HashMap<std::path::PathBuf, Result<crate::plugins::Plugin, String>>,
    newly_installed_plugins: Vec<crate::plugins::Metadata>,
    pending_plugin_restart: Option<PluginRestart>,
    plugin_updates: HashMap<String, ReleaseUpdate>,
    plugin_update_pending: HashSet<String>,
    plugin_update_errors: HashMap<String, String>,
    plugin_update_installing: HashSet<String>,
    plugin_updates_staged: HashSet<String>,
    selected_plugin_tab: Option<(String, String)>,
    selected_plugin_settings: Option<String>,
    plugin_query: String,
    plugin_sort_by_name: bool,
    plugin_catalog: Vec<registry::CatalogPlugin>,
    plugin_catalog_loading: bool,
    plugin_catalog_error: Option<String>,
    tab: Tab,
    status: String,
    mods: Vec<InstalledMod>,
    selected_dll: Option<String>,
    updates: HashMap<String, ReleaseUpdate>,
    latest_mods: HashSet<String>,
    installation_generation: u64,
    catalog: Vec<CatalogMod>,
    selected_catalog: Option<String>,
    catalog_loading: bool,
    fh3_catalog_loading: bool,
    fh3_catalog_loaded: bool,
    fh3_catalog_error: Option<String>,
    catalog_downloads_loading: bool,
    catalog_downloads_error: Option<String>,
    catalog_revision: usize,
    shop_query: String,
    shop_sort: ShopSort,
    shop_category: Option<String>,
    shop_tile_details: bool,
    requirements_pending: HashSet<String>,
    requirements_checked: HashSet<String>,
    requirements_errors: HashMap<String, String>,
    cover_pending: HashSet<String>,
    cover_errors: HashMap<String, String>,
    cover_textures: HashMap<String, TextureHandle>,
    cover_animations: HashMap<String, AnimatedCover>,
    cover_cache_order: Vec<String>,
    cover_cache_sizes: HashMap<String, usize>,
    cover_cache_bytes: usize,
    thumbnail_textures: HashMap<String, TextureHandle>,
    thumbnail_pending: HashSet<String>,
    thumbnail_errors: HashMap<String, String>,
    thumbnail_order: VecDeque<String>,
    game_texture: Option<TextureHandle>,
    splash_texture: Option<TextureHandle>,
    game_info: GameInfo,
    log_text: String,
    log_path: Option<PathBuf>,
    mod_health: HashMap<String, Result<logs::ModHealth, String>>,
    settings_topic: usize,
    language_choice: String,
    theme_choice: String,
    zebra_tables_choice: bool,
    active_theme: String,
    window_effect: Option<window_effect::Effect>,
    about_update_status: String,
    show_license: bool,
    profiles_open: bool,
    profile_name: String,
    selected_profile: Option<String>,
    profiles: Vec<crate::profiles::Profile>,
    bug_report: Option<bug_report::BugReport>,
    bug_report_pending: bool,
    edit_ini: Option<(PathBuf, String)>,
    dialog: Option<Dialog>,
    pending_slug: Option<String>,
    installing: bool,
    install_queue: Option<VecDeque<CatalogMod>>,
    profile_batch: Option<ProfileBatch>,
    profile_summary: Option<ProfileInstallSummary>,
    active_workers: Arc<AtomicUsize>,
    loader_choice: usize,
    tx: Sender<UiEvent>,
    rx: Receiver<UiEvent>,
    link_receiver: Option<LinkReceiver>,
    last_context: Option<egui::Context>,
}

#[cfg(windows)]
fn wait_for_previous_process(pid: u32) -> Result<()> {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if handle.is_null() {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            return Ok(());
        }
        return Err(error).context("Could not wait for the previous launcher");
    }
    let result = unsafe { WaitForSingleObject(handle, INFINITE) };
    let wait_error = (result != WAIT_OBJECT_0).then(std::io::Error::last_os_error);
    unsafe { CloseHandle(handle) };
    if let Some(error) = wait_error {
        return Err(error).context("Could not wait for the previous launcher");
    }
    Ok(())
}

#[cfg(not(windows))]
fn wait_for_previous_process(_pid: u32) -> Result<()> {
    anyhow::bail!("Restart is only supported on Windows")
}

pub fn run() -> Result<()> {
    let mut arguments = std::env::args_os().skip(1);
    let first = arguments.next();
    if first.as_deref() == Some(std::ffi::OsStr::new("--inspect-plugin")) {
        let directory = arguments.next().context("Missing plugin directory")?;
        let output = arguments.next().context("Missing plugin metadata output")?;
        anyhow::ensure!(
            arguments.next().is_none(),
            "Unexpected plugin inspection argument"
        );
        let plugin = crate::plugins::load(Path::new(&directory))?;
        fs::write(output, serde_json::to_vec(&plugin.metadata)?)?;
        return Ok(());
    }
    if first.as_deref() == Some(std::ffi::OsStr::new("--restart-after")) {
        let pid = arguments
            .next()
            .context("Missing previous process ID")?
            .to_str()
            .context("Invalid previous process ID")?
            .parse::<u32>()
            .context("Invalid previous process ID")?;
        anyhow::ensure!(arguments.next().is_none(), "Unexpected restart argument");
        wait_for_previous_process(pid)?;
    }
    if first.as_deref() == Some(std::ffi::OsStr::new("--validate-plugin")) {
        let directory = arguments.next().context("Missing plugin directory")?;
        let id = arguments.next().context("Missing plugin ID")?;
        let repository = arguments.next().context("Missing plugin repository")?;
        let version = arguments.next().context("Missing plugin version")?;
        anyhow::ensure!(
            arguments.next().is_none(),
            "Unexpected plugin validation argument"
        );
        return crate::plugin_updates::validate_candidate_identity(
            Path::new(&directory),
            id.to_str().context("Plugin ID is not UTF-8")?,
            repository
                .to_str()
                .context("Plugin repository is not UTF-8")?,
            version.to_str().context("Plugin version is not UTF-8")?,
        );
    }
    if std::env::args().any(|argument| argument == "--smoke-test") {
        let translator = Translator::new("en")?;
        anyhow::ensure!(
            translator.translate("Save") == "Save",
            "Translation smoke test failed."
        );
        image::load_from_memory(include_bytes!("../assets/anthem.png"))
            .context("Could not decode the application icon")?;
        Preferences::load()?;
        return Ok(());
    }
    let link = std::env::args()
        .skip(1)
        .find(|argument| argument.to_lowercase().starts_with("fh2mods://"));
    let initial_slug = link
        .as_deref()
        .map(crate::protocol::parse_mod_link)
        .transpose()?;
    let link_receiver = LinkReceiver::start()?;
    if link_receiver.is_none() {
        if let Some(link) = link.as_deref() {
            LinkReceiver::forward(link)?;
        }
        return Ok(());
    }
    let mut prefs = Preferences::load()?;
    if initial_slug.is_some() {
        prefs.game = Game::Fh2;
    }
    let translator = Translator::new(&prefs.preferred_language())?;
    let icon = image::load_from_memory(include_bytes!("../assets/anthem.png"))?.to_rgba8();
    let (width, height) = icon.dimensions();
    let icon = egui::IconData {
        rgba: icon.into_raw(),
        width,
        height,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_transparent(true)
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([920.0, 620.0])
            .with_drag_and_drop(true)
            .with_icon(std::sync::Arc::new(icon)),
        ..Default::default()
    };
    let app_name = format!("{APP_NAME} {APP_VERSION}");
    eframe::run_native(
        &app_name,
        options,
        Box::new(move |context| {
            Ok(Box::new(App::new(
                context,
                prefs,
                translator,
                initial_slug,
                link_receiver,
            )))
        }),
    )
    .map_err(|error| anyhow::anyhow!("{error}"))
}

impl App {
    fn new(
        context: &eframe::CreationContext<'_>,
        mut prefs: Preferences,
        mut translator: Translator,
        initial_slug: Option<String>,
        link_receiver: Option<LinkReceiver>,
    ) -> Self {
        let mut staged = HashSet::new();
        let plugins = match crate::plugins::plugins_dir().and_then(|path| {
            let mut errors = Vec::new();
            if !prefs.pending_plugin_removals.is_empty() {
                match crate::plugin_updates::staged_ids(&path) {
                    Ok(staged) => {
                        let before = prefs.pending_plugin_removals.len();
                        errors.extend(crate::plugins::apply_pending_removals(
                            &path, &mut prefs, &staged,
                        ));
                        if prefs.pending_plugin_removals.len() != before
                            && let Err(error) = prefs.save()
                        {
                            errors.push(format!("Could not save plugin removals: {error:#}"));
                        }
                    }
                    Err(error) => {
                        errors.push(format!("Could not check staged plugin updates: {error:#}"));
                    }
                }
            }
            let mut updates_disabled = prefs.disabled_plugins.clone();
            updates_disabled.extend(prefs.pending_plugin_removals.keys().cloned());
            errors.extend(crate::plugin_updates::apply_staged(
                &path,
                &updates_disabled,
            ));
            let mut discovered = crate::plugins::discover(&path, &prefs.disabled_plugins)?;
            discovered.errors.extend(errors);
            match crate::plugin_updates::staged_ids(&path) {
                Ok(ids) => staged = ids,
                Err(error) => discovered
                    .errors
                    .push(format!("Could not read staged plugin updates: {error:#}")),
            }
            Ok(discovered)
        }) {
            Ok(plugins) => plugins,
            Err(error) => crate::plugins::Discovery {
                loaded: Vec::new(),
                disabled: Vec::new(),
                errors: vec![format!("Could not load plugins: {error:#}")],
            },
        };
        let plugin_language = prefs
            .language
            .as_ref()
            .filter(|language| language.starts_with("plugin:"))
            .cloned();
        let language_error = plugin_language.as_deref().and_then(|language| {
            match translator_with_plugins(language, &plugins.loaded) {
                Ok(selected) => {
                    translator = selected;
                    None
                }
                Err(error) => Some(error),
            }
        });
        let theme_choice = if prefs.theme.starts_with("plugin:") {
            configure_theme_with_plugins(
                &context.egui_ctx,
                &prefs.theme,
                &prefs.custom_theme,
                &plugins.loaded,
            );
            prefs.theme.clone()
        } else {
            initialize_theme(&context.egui_ctx, &prefs.theme, &prefs.custom_theme)
        };
        let font_error =
            configure_fonts_with_plugins(&context.egui_ctx, &prefs.font, &plugins.loaded).err();
        if font_error.is_some() {
            if let Err(error) = configure_fonts(&context.egui_ctx) {
                eprintln!("Could not restore default fonts: {error:#}");
            }
        }
        let resolved_game = resolve_saved_game(&prefs.game, &plugins.loaded);
        let game_unavailable = resolved_game.is_none();
        let missing_plugin_game = game_unavailable.then(|| prefs.game.name().to_owned());
        let game = resolved_game.unwrap_or_default();
        let path_input = if game_unavailable {
            String::new()
        } else {
            prefs.installation(game.clone())
        };
        let root = if path_input.trim().is_empty() {
            None
        } else {
            match core::validate_azimuth(&path_input) {
                Ok(path) => Some(path),
                Err(error) => {
                    eprintln!("Saved Azimuth folder is unavailable: {error:#}");
                    None
                }
            }
        };
        let (tx, rx) = mpsc::channel();
        let language_choice = plugin_language.unwrap_or_else(|| prefs.preferred_language());
        let zebra_tables_choice = prefs.zebra_tables;
        let mut initial_status = match font_error {
            Some(error) => format!("Could not load selected fonts: {error:#}"),
            None => translator.translate("Choose your Azimuth installation to get started."),
        };
        if !plugins.errors.is_empty() {
            initial_status.push_str(" Some plugins could not be loaded; see the Plugins tab.");
        }
        if game_unavailable {
            initial_status.push_str(" The selected plugin game is unavailable; choose a game.");
        }
        if let Some(error) = language_error {
            initial_status.push_str(&format!(" Plugin language unavailable: {error:#}"));
        }
        if theme_choice.starts_with("plugin:")
            && crate::plugins::find_theme(&plugins.loaded, &theme_choice).is_none()
        {
            initial_status.push_str(" The selected plugin theme is unavailable.");
        }
        let mut app = Self {
            prefs,
            translator,
            root,
            path_input,
            game,
            missing_plugin_game,
            plugins,
            plugin_updates: HashMap::new(),
            plugin_update_pending: HashSet::new(),
            plugin_update_errors: HashMap::new(),
            plugin_update_installing: HashSet::new(),
            plugin_updates_staged: staged,
            disabled_plugin_settings: HashMap::new(),
            newly_installed_plugins: Vec::new(),
            pending_plugin_restart: None,
            selected_plugin_tab: None,
            selected_plugin_settings: None,
            plugin_query: String::new(),
            plugin_sort_by_name: false,
            plugin_catalog: Vec::new(),
            plugin_catalog_loading: false,
            plugin_catalog_error: None,
            tab: Tab::Installed,
            status: initial_status,
            mods: Vec::new(),
            selected_dll: None,
            updates: HashMap::new(),
            latest_mods: HashSet::new(),
            installation_generation: 0,
            catalog: Vec::new(),
            selected_catalog: None,
            catalog_loading: false,
            fh3_catalog_loading: false,
            fh3_catalog_loaded: false,
            fh3_catalog_error: None,
            catalog_downloads_loading: false,
            catalog_downloads_error: None,
            catalog_revision: 0,
            shop_query: String::new(),
            shop_sort: ShopSort::Newest,
            shop_category: None,
            shop_tile_details: false,
            requirements_pending: HashSet::new(),
            requirements_checked: HashSet::new(),
            requirements_errors: HashMap::new(),
            cover_pending: HashSet::new(),
            cover_errors: HashMap::new(),
            cover_textures: HashMap::new(),
            cover_animations: HashMap::new(),
            cover_cache_order: Vec::new(),
            cover_cache_sizes: HashMap::new(),
            cover_cache_bytes: 0,
            thumbnail_textures: HashMap::new(),
            thumbnail_pending: HashSet::new(),
            thumbnail_errors: HashMap::new(),
            thumbnail_order: VecDeque::new(),
            game_texture: None,
            splash_texture: None,
            game_info: GameInfo::default(),
            log_text: String::new(),
            log_path: None,
            mod_health: HashMap::new(),
            settings_topic: 0,
            language_choice,
            zebra_tables_choice,
            active_theme: theme_choice.clone(),
            window_effect: None,
            about_update_status: String::new(),
            show_license: false,
            profiles_open: false,
            profile_name: String::new(),
            selected_profile: None,
            profiles: Vec::new(),
            bug_report: None,
            bug_report_pending: false,
            theme_choice,
            edit_ini: None,
            dialog: None,
            pending_slug: initial_slug,
            installing: false,
            install_queue: None,
            profile_batch: None,
            profile_summary: None,
            active_workers: Arc::new(AtomicUsize::new(0)),
            loader_choice: 0,
            tx,
            rx,
            link_receiver,
            last_context: Some(context.egui_ctx.clone()),
        };
        app.refresh_all();
        app.refresh_catalog();
        if app.game == Game::Fh3 {
            app.refresh_fh3_catalog(false);
        }
        app.check_app_update();
        app.refresh_plugin_catalog();
        app.check_automatic_plugin_updates();
        if app.root.is_some() {
            app.check_all_updates(false, false);
        }
        app
    }

    fn palette(&self) -> colors::Palette {
        if let Some(theme) = crate::plugins::find_theme(&self.plugins.loaded, &self.active_theme) {
            colors::Palette::for_custom(&theme.colors)
        } else if self.active_theme == "custom" {
            colors::Palette::for_custom(&self.prefs.custom_theme)
        } else {
            colors::Palette::for_theme(&self.active_theme)
        }
    }

    fn t(&self, text: &str) -> String {
        self.translator.translate(text)
    }

    fn save_preferences(&mut self) {
        if let Err(error) = self.prefs.save() {
            self.status = self
                .translator
                .format("Could not save preferences: {p0}", &[&format!("{error:#}")]);
        }
    }

    fn set_shop_view(&mut self, view: ShopView) {
        if self.prefs.shop_view != view {
            self.prefs.shop_view = view;
            self.shop_tile_details = false;
            self.save_preferences();
        }
    }

    fn sender(&self) -> Sender<UiEvent> {
        self.tx.clone()
    }

    fn worker<F>(&mut self, task: F) -> bool
    where
        F: FnOnce(Sender<UiEvent>) + Send + 'static,
    {
        self.spawn_worker(true, task)
    }

    fn spawn_worker<F>(&mut self, track_activity: bool, task: F) -> bool
    where
        F: FnOnce(Sender<UiEvent>) + Send + 'static,
    {
        let sender = self.sender();
        let context = self.ctx();
        let activity = track_activity.then(|| {
            self.active_workers.fetch_add(1, Ordering::AcqRel);
            WorkerActivity {
                count: Arc::clone(&self.active_workers),
                context: context.clone(),
            }
        });
        if let Err(error) = thread::Builder::new()
            .name("anthem-background-task".into())
            .spawn(move || {
                let _activity = activity;
                task(sender);
                context.request_repaint();
            })
        {
            self.status = format!("Could not start background task: {error}");
            false
        } else {
            true
        }
    }

    fn refresh_all(&mut self) {
        self.refresh_log();
        self.refresh_mods();
        self.refresh_game_info();
    }

    fn refresh_mods(&mut self) {
        let Some(root) = self.root.as_ref() else {
            self.mods.clear();
            self.selected_dll = None;
            self.mod_health.clear();
            return;
        };
        match core::list_installed_mods(root, self.game.clone()) {
            Ok(mut mods) => {
                for item in &mut mods {
                    let key = mod_override_key(root, self.game.clone(), &item.dll_name);
                    if let Some(saved) = self.prefs.mod_overrides.get(&key) {
                        if should_apply_saved_name(&item.name, &item.dll_name, &saved.name) {
                            item.name.clone_from(&saved.name);
                        }
                        if item.description.is_empty() {
                            item.description.clone_from(&saved.description);
                        }
                        if item.repository.is_empty() {
                            item.repository.clone_from(&saved.repository);
                        }
                        if !saved.version.is_empty()
                            && !(github::same_repository(
                                &item.repository,
                                github::EXTRA_OPTIONS_REPOSITORY,
                            ) && !item.version.is_empty())
                        {
                            item.version.clone_from(&saved.version);
                        }
                        if !saved.author.is_empty() {
                            item.author.clone_from(&saved.author);
                        }
                    }
                    if self.game.supports_shop() {
                        let matches: Vec<_> = self
                            .catalog
                            .iter()
                            .filter(|candidate| {
                                candidate.supports_game(self.game.clone())
                                    && ((!item.repository.is_empty()
                                        && github::same_repository(
                                            &candidate.repository,
                                            &item.repository,
                                        ))
                                        || (item.repository.is_empty()
                                            && candidate.name.eq_ignore_ascii_case(&item.name)))
                            })
                            .collect();
                        if matches.len() == 1 && !matches[0].author.is_empty() {
                            item.author.clone_from(&matches[0].author);
                        }
                    }
                }
                self.mods = mods;
                if self.selected_dll.as_ref().is_some_and(|selected| {
                    !self
                        .mods
                        .iter()
                        .any(|item| item.dll_name.eq_ignore_ascii_case(selected))
                }) {
                    self.selected_dll = None;
                }
                if self.selected_dll.is_none() {
                    self.selected_dll = self.mods.first().map(|item| item.dll_name.clone());
                }
                self.refresh_mod_health();
            }
            Err(error) => self.status = format!("Could not read installed mods: {error:#}"),
        }
    }

    fn refresh_log(&mut self) {
        let Some(root) = &self.root else {
            self.log_path = None;
            self.log_text = "No platform.log or session log is available.".into();
            self.refresh_mod_health();
            return;
        };
        let mods_dir = root.join(self.game.mods_folder());
        self.log_path = logs::latest_platform_log(&mods_dir);
        match logs::read_log_excerpt(self.log_path.as_deref(), 1500) {
            Ok(text) => self.log_text = text,
            Err(error) => self.status = format!("Could not read platform log: {error:#}"),
        }
        self.refresh_mod_health();
    }

    fn refresh_mod_health(&mut self) {
        self.mod_health = self
            .mods
            .iter()
            .map(|item| {
                (
                    item.dll_name.to_lowercase(),
                    logs::inspect_mod_health(self.log_path.as_deref(), item)
                        .map_err(|error| format!("{error:#}")),
                )
            })
            .collect();
    }

    fn refresh_game_info(&mut self) {
        self.game_texture = None;
        self.splash_texture = None;
        let Some(root) = &self.root else {
            self.game_info = GameInfo::default();
            return;
        };
        match core::read_game_info(root, self.game.clone()) {
            Ok(info) => {
                if let Some(path) = &info.cover_path
                    && let Ok(image) = image::open(path)
                {
                    self.game_texture = Some(load_texture(
                        &self.ctx(),
                        "game-cover",
                        image.to_rgba8().into_raw(),
                        image.width() as usize,
                        image.height() as usize,
                    ));
                }
                if let Some(path) = &info.splash_path {
                    match image::open(path) {
                        Ok(image) => {
                            self.splash_texture = Some(load_texture(
                                &self.ctx(),
                                "game-splash",
                                image.to_rgba8().into_raw(),
                                image.width() as usize,
                                image.height() as usize,
                            ));
                        }
                        Err(error) => {
                            self.status = format!("Could not read game splash: {error}");
                        }
                    }
                }
                self.game_info = info;
            }
            Err(error) => self.status = format!("Could not read game information: {error:#}"),
        }
    }

    fn ctx(&self) -> egui::Context {
        self.last_context
            .clone()
            .expect("egui context is set before refreshing game information")
    }

    fn refresh_catalog(&mut self) {
        if self.catalog_loading || self.catalog_downloads_loading {
            return;
        }
        self.catalog_loading = true;
        self.status = "Contacting FH2Mods registry…".into();
        self.worker(|sender| {
            let result = registry::fetch_catalog(registry::DEFAULT_REGISTRY_URL)
                .map_err(|error| format!("{error:#}"));
            let _ = sender.send(UiEvent::Catalog(result));
        });
    }

    fn refresh_fh3_catalog(&mut self, force: bool) {
        if self.fh3_catalog_loading {
            return;
        }
        self.fh3_catalog_loading = true;
        self.fh3_catalog_error = None;
        if !self.worker(move |sender| {
            let result = registry::fetch_fh3_catalog(force).map_err(|error| format!("{error:#}"));
            let _ = sender.send(UiEvent::Fh3Catalog(result));
        }) {
            self.fh3_catalog_loading = false;
            self.fh3_catalog_error = Some("Could not start FH3 catalog loader.".into());
        }
    }

    fn check_app_update(&mut self) {
        self.about_update_status = self.t("Checking for updates…");
        self.worker(|sender| {
            let result =
                github::latest_app_release(APP_VERSION).map_err(|error| format!("{error:#}"));
            let _ = sender.send(UiEvent::AppUpdate(result));
        });
    }

    fn check_all_updates(&mut self, force: bool, ask_before_install: bool) {
        let generation = self.installation_generation;
        let game = self.game.clone();
        let targets: Vec<_> = self
            .mods
            .iter()
            .filter(|item| !item.repository.is_empty())
            .cloned()
            .collect();
        if targets.is_empty() {
            self.status = "No installed mods have a GitHub repository configured.".into();
            return;
        }
        self.status = self.translator.format(
            "Checking {p0} GitHub repositories…",
            &[&targets.len().to_string()],
        );
        self.worker(move |sender| {
            let mut available = Vec::new();
            let mut latest = Vec::new();
            let mut failures = Vec::new();
            for item in targets {
                match mod_latest_release(&game, &item, force) {
                    Ok(Some(update)) => available.push((item, update)),
                    Ok(None) => latest.push(item.dll_name.to_lowercase()),
                    Err(error) => failures.push(format!("{}: {error:#}", item.name)),
                }
            }
            let _ = sender.send(UiEvent::UpdateAll {
                generation,
                available,
                latest,
                failures,
                ask_before_install,
            });
        });
    }

    fn check_mod_update(&mut self, item: InstalledMod, force: bool) {
        if item.repository.is_empty() {
            self.status = "This mod has no GitHub repository in platform metadata.".into();
            return;
        }
        let dll_name = item.dll_name.clone();
        let generation = self.installation_generation;
        let game = self.game.clone();
        self.status = self
            .translator
            .format("Checking GitHub releases for {p0}…", &[&item.name]);
        self.worker(move |sender| {
            let result =
                mod_latest_release(&game, &item, force).map_err(|error| format!("{error:#}"));
            let _ = sender.send(UiEvent::UpdateCheck {
                generation,
                dll_name,
                result,
            });
        });
    }

    fn check_app_link_messages(&mut self) {
        let links = self
            .link_receiver
            .as_ref()
            .map(LinkReceiver::take_pending)
            .unwrap_or_default();
        for link in links {
            if self.installing || self.pending_slug.is_some() || self.dialog.is_some() {
                self.status =
                    "A mod request is already in progress; try the link again when it finishes."
                        .into();
                continue;
            }
            match crate::protocol::parse_mod_link(&link) {
                Ok(slug) => self.request_mod_link(&slug),
                Err(error) => self.status = format!("Invalid FH2Mods link: {error:#}"),
            }
        }
    }

    fn open_pending_link(&mut self) {
        let Some(slug) = self.pending_slug.clone() else {
            return;
        };
        if self.catalog_loading {
            return;
        }
        if !self.catalog.iter().any(|item| !item.fh3_catalog) {
            self.refresh_catalog();
            return;
        }
        self.pending_slug = None;
        if let Some(index) = self.catalog.iter().position(|item| item.slug == slug) {
            self.selected_catalog = Some(slug);
            self.shop_tile_details = true;
            self.dialog = Some(Dialog::ConfirmLink(self.catalog[index].clone()));
            self.tab = Tab::Shop;
        } else {
            self.status = format!("The FH2 catalog does not contain '{slug}'.");
        }
    }

    fn change_game(&mut self, game: Game) {
        if self.installing {
            self.status =
                "Wait for the current installation to finish before changing games.".into();
            return;
        }
        if self.game == game && self.missing_plugin_game.is_none() {
            return;
        }
        self.invalidate_installation_updates();
        self.profiles_open = false;
        self.game = game.clone();
        if game == Game::Fh3 && !self.fh3_catalog_loaded {
            self.refresh_fh3_catalog(false);
        }
        self.missing_plugin_game = None;
        self.prefs.game = game.clone();
        self.path_input = self.prefs.installation(game.clone());
        self.root = if self.path_input.trim().is_empty() {
            None
        } else {
            match core::validate_azimuth(&self.path_input) {
                Ok(root) => Some(root),
                Err(error) => {
                    self.status = format!("Saved Azimuth folder is unavailable: {error:#}");
                    None
                }
            }
        };
        self.selected_dll = None;
        self.shop_tile_details = false;
        if self.selected_catalog.as_ref().is_none_or(|slug| {
            !self
                .catalog
                .iter()
                .any(|item| &item.slug == slug && item.supports_game(game.clone()))
        }) {
            self.selected_catalog = self
                .catalog
                .iter()
                .find(|item| item.supports_game(game.clone()))
                .map(|item| item.slug.clone());
        }
        if let Err(error) = self.prefs.save() {
            self.status = format!("Could not save game preference: {error:#}");
        }
        self.refresh_all();
        if self.root.is_some() {
            self.check_all_updates(false, false);
        }
        if !game.supports_shop() {
            self.tab = Tab::Installed;
        }
    }

    fn connect_installation(&mut self) {
        if self.missing_plugin_game.is_some() {
            self.status = self.t("Choose an available game before connecting an installation.");
            return;
        }
        if self.installing {
            self.status =
                "Wait for the current installation to finish before changing paths.".into();
            return;
        }
        self.invalidate_installation_updates();
        self.profiles_open = false;
        match core::validate_azimuth(&self.path_input) {
            Ok(root) => {
                self.path_input = root.display().to_string();
                self.root = Some(root);
                self.prefs
                    .set_installation(self.game.clone(), self.path_input.clone());
                match self.prefs.save() {
                    Ok(()) => self.status = "Azimuth installation connected.".into(),
                    Err(error) => {
                        self.status =
                            format!("Connected, but could not save preferences: {error:#}")
                    }
                }
                self.refresh_all();
                self.check_all_updates(false, false);
            }
            Err(error) => {
                self.root = None;
                self.refresh_all();
                self.status = format!("Invalid Azimuth folder: {error:#}");
            }
        }
    }

    fn invalidate_installation_updates(&mut self) {
        self.installation_generation = self.installation_generation.wrapping_add(1);
        self.updates.clear();
        self.latest_mods.clear();
        if matches!(
            self.dialog,
            Some(
                Dialog::UpdateAll(..)
                    | Dialog::ApplyProfile(..)
                    | Dialog::DeleteProfile(..)
                    | Dialog::UpdateProfile(..)
                    | Dialog::ConfirmDependencies(..)
                    | Dialog::DependencyCheckFailed(..)
                    | Dialog::ConfirmProfileInstalls(..)
                    | Dialog::ProfileDependencyCheckFailed(..)
            )
        ) {
            self.dialog = None;
        }
    }

    fn manifest_dir(&self, loaders: bool) -> Result<PathBuf> {
        let root = self
            .root
            .as_deref()
            .context("Connect an Azimuth installation first")?;
        let base = dirs::data_local_dir()
            .context("Could not locate local application data")?
            .join("AnthemModLoader")
            .join("install-manifests")
            .join(install_state_key(root, self.game.clone()));
        Ok(if loaders { base.join("loaders") } else { base })
    }

    fn start_local_install(&mut self, files: &[egui::DroppedFile]) {
        if self.installing || self.dialog.is_some() {
            self.status = self.t("Wait for the current operation to finish.");
            return;
        }
        let Some(root) = self.root.clone() else {
            self.status = self.t("Connect an Azimuth installation first.");
            return;
        };
        if files.len() != 1 {
            self.status = self.t("Drop one DLL or ZIP file at a time.");
            return;
        }
        let Some(path) = files[0].path.clone() else {
            self.status = self.t("The dropped file has no local path.");
            return;
        };
        let manifest_dir = match self.manifest_dir(false) {
            Ok(path) => path,
            Err(error) => {
                self.status = format!("Could not locate install manifest: {error:#}");
                return;
            }
        };
        let game = self.game.clone();
        self.installing = true;
        self.status = self.t("Preparing dropped mod…");
        if !self.worker(move |sender| {
            let result = prepare_local_install(&path, root, game, manifest_dir)
                .map_err(|error| format!("{error:#}"));
            let _ = sender.send(UiEvent::LocalPrepared(result));
        }) {
            self.installing = false;
        }
    }

    fn install_local(&mut self, pending: PendingLocalInstall, overwrite: bool) {
        self.installing = true;
        self.status = self.translator.format("Installing {p0}…", &[&pending.name]);
        if !self.worker(move |sender| {
            let result = (|| -> Result<InstallResult> {
                let mut source = pending
                    .source
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Package lock was poisoned"))?;
                match &pending.kind {
                    LocalPackageKind::Dll(name) => core::install_local_dll_file(
                        &mut source,
                        &pending.root,
                        &pending.target_dir,
                        name,
                        overwrite,
                    ),
                    LocalPackageKind::Zip => core::install_mod_archive_file(
                        &mut source,
                        &pending.root,
                        &pending.target_dir,
                        None,
                        overwrite,
                        Some(&pending.manifest_dir),
                        false,
                        pending.game.mods_folder(),
                    ),
                }
            })()
            .map_err(|error| format!("{error:#}"));
            let _ = sender.send(UiEvent::LocalInstalled {
                root: pending.root.clone(),
                game: pending.game,
                name: pending.name.clone(),
                result,
            });
        }) {
            self.installing = false;
        }
    }

    fn check_install_dependencies(&mut self, primary: CatalogMod) {
        if self.installing || self.install_queue.is_some() {
            self.status = "An installation is already running.".into();
            return;
        }
        if self.root.is_none() || !primary.supports_game(self.game.clone()) {
            self.status =
                self.t("Connect an installation and select a mod supported for this game.");
            return;
        }
        let catalog = compatible_catalog(&self.catalog, self.game.clone());
        let installed = self.mods.clone();
        let azimuth_version = self.game_info.azimuth_version.clone();
        let generation = self.installation_generation;
        let game = self.game.clone();
        self.installing = true;
        self.status = format!("Checking required dependencies for {}…", primary.name);
        if !self.worker(move |sender| {
            let result = crate::dependencies::resolve(
                &primary,
                &catalog,
                &installed,
                &azimuth_version,
                |slug| catalog_requirements(&game, slug),
            )
            .map_err(|error| format!("{error:#}"));
            let _ = sender.send(UiEvent::DependenciesResolved {
                generation,
                primary,
                result,
            });
        }) {
            self.installing = false;
        }
    }

    fn check_profile_dependencies(&mut self, primary: Vec<CatalogMod>, unavailable: Vec<String>) {
        if self.installing || self.install_queue.is_some() || self.dialog.is_some() {
            self.status = "An installation is already running.".into();
            return;
        }
        if self.root.is_none()
            || primary.is_empty()
            || primary
                .iter()
                .any(|item| !item.supports_game(self.game.clone()))
        {
            self.status = self.t("No available profile mods can be installed.");
            return;
        }
        if self.game == Game::Fh3 {
            let plan = crate::dependencies::DependencyPlan {
                install: primary,
                manual: vec!["FH3 requirements are not provided by the catalog. Check the GitHub projects and install required dependencies manually.".into()],
                ..Default::default()
            };
            self.dialog = Some(Dialog::ConfirmProfileInstalls(
                self.installation_generation,
                plan,
                unavailable,
            ));
            return;
        }
        let catalog = compatible_catalog(&self.catalog, self.game.clone());
        let installed = self.mods.clone();
        let azimuth_version = self.game_info.azimuth_version.clone();
        let generation = self.installation_generation;
        let game = self.game.clone();
        self.installing = true;
        self.status = self.t("Checking required dependencies for profile mods…");
        if !self.worker(move |sender| {
            let result = crate::dependencies::resolve_all(
                &primary,
                &catalog,
                &installed,
                &azimuth_version,
                |slug| catalog_requirements(&game, slug),
            )
            .map_err(|error| format!("{error:#}"));
            let _ = sender.send(UiEvent::ProfileDependenciesResolved {
                generation,
                unavailable,
                result,
            });
        }) {
            self.installing = false;
        }
    }

    fn start_dependency_plan(
        &mut self,
        plan: crate::dependencies::DependencyPlan,
        profile_unavailable: Option<Vec<String>>,
    ) {
        let enable_result = if plan.enable.is_empty() {
            Ok(())
        } else if let Some(root) = &self.root {
            let states: Vec<_> = plan
                .enable
                .iter()
                .map(|name| (name.clone(), true))
                .collect();
            core::set_mod_states(root, &root.join(self.game.mods_folder()), &states)
        } else {
            Err(anyhow::anyhow!("No installation connected"))
        };
        if let Err(error) = enable_result {
            self.status = format!("Could not enable dependencies: {error:#}");
        } else {
            self.refresh_mods();
            self.profile_batch = profile_unavailable
                .map(|unavailable| ProfileBatch::new(plan.required, unavailable));
            self.install_queue = Some(plan.install.into());
            self.start_next_queued_install();
        }
    }

    fn start_next_queued_install(&mut self) {
        loop {
            let next = match (&mut self.install_queue, &mut self.profile_batch) {
                (Some(queue), Some(batch)) => batch.next(queue, &self.translator),
                (Some(queue), None) => queue.pop_front(),
                (None, _) => None,
            };
            let Some(item) = next else { break };
            self.installing = false;
            self.start_catalog_install(item.clone(), InstallSource::Shop);
            if self.installing {
                return;
            }
            if let Some(batch) = &mut self.profile_batch {
                batch.failed(&item, self.status.clone(), false);
            } else {
                self.install_queue = None;
                return;
            }
        }
        self.install_queue = None;
        self.installing = false;
        if let Some(batch) = self.profile_batch.take() {
            self.status = self.translator.format(
                "Profile installation finished: {p0} installed, {p1} failed, {p2} skipped.",
                &[
                    &batch.summary.installed.to_string(),
                    &batch.summary.failed.len().to_string(),
                    &batch.summary.skipped.len().to_string(),
                ],
            );
            self.profile_summary = Some(batch.summary);
        }
    }

    fn package_failed(&mut self, item: &CatalogMod, error: String, skipped: bool) {
        self.installing = false;
        self.status = format!("Could not install {}: {error}", item.name);
        if let Some(batch) = &mut self.profile_batch {
            batch.failed(item, error, skipped);
            self.start_next_queued_install();
        } else {
            self.install_queue = None;
        }
    }

    fn start_catalog_install(&mut self, mod_info: CatalogMod, source: InstallSource) {
        if self.installing {
            self.status = "An installation is already running.".into();
            return;
        }
        let Some(root) = self.root.clone() else {
            self.status = "Connect an Azimuth installation first.".into();
            return;
        };
        let loader = match install_loader_dll(self.game.clone(), &mod_info, source) {
            Ok(loader) => loader,
            Err(error) => {
                self.status = format!("{error:#}");
                return;
            }
        };
        let target_dir = if loader.is_some() {
            root.clone()
        } else {
            root.join(self.game.mods_folder())
        };
        let required_dll = loader
            .map(|(dll, _)| dll.to_owned())
            .or_else(|| (!mod_info.dll_name.is_empty()).then(|| mod_info.dll_name.clone()));
        let root_loader = loader.is_some();
        let manifest_dir = match self.manifest_dir(root_loader) {
            Ok(path) => path,
            Err(error) => {
                self.status = format!("Could not locate install manifest: {error:#}");
                return;
            }
        };
        let game = self.game.clone();
        let allow_fh2_fallback = matches!(source, InstallSource::Shop)
            && !root_loader
            && mod_info.fast_furious_supported;
        self.installing = true;
        self.status = format!("Downloading {} package…", mod_info.name);
        if !self.worker(move |sender| {
            let result = (|| -> Result<PendingInstall> {
                let mut installed_mod = mod_info.clone();
                let mut kind = LocalPackageKind::Zip;
                let mut archive =
                    tempfile::tempfile().context("Could not create temporary package file")?;
                if let Some((_, repository)) = loader {
                    let update = github::latest_release(repository, None, true)?
                        .context("No downloadable ZIP release is available for this loader")?;
                    github::validate_release_repository(&update.download_url, repository)?;
                    github::download_release(&update, &mut archive)?
                } else if !mod_info.download_url.is_empty() {
                    github::download_catalog_asset(&mod_info.download_url, &mut archive)?
                } else if !mod_info.repository.is_empty() {
                    let update = if game == Game::Fh3 && !root_loader {
                        github::latest_fh3_release(&mod_info.repository, None, false)?
                    } else {
                        github::latest_release(&mod_info.repository, None, false)?
                    }
                    .context("No downloadable release is available for this catalog entry")?;
                    if game == Game::Fh3 {
                        installed_mod.version = update.version.clone();
                        kind = fh3_release_kind(&update, required_dll.as_deref())?;
                        github::download_fh3_release(&update, &mut archive)?;
                    } else {
                        github::download_release(&update, &mut archive)?;
                    }
                } else {
                    anyhow::bail!("This catalog entry has no usable package or GitHub repository.")
                }
                core::validate_installation_directory(&root, &target_dir)?;
                let mod_folder = match &kind {
                    LocalPackageKind::Zip => {
                        core::archive_source_folder(&mut archive, game, allow_fh2_fallback)?
                    }
                    LocalPackageKind::Dll(_) => game.mods_folder().to_owned(),
                };
                let conflicts = match &kind {
                    LocalPackageKind::Dll(name) => core::local_dll_conflicts(&target_dir, name)?,
                    LocalPackageKind::Zip => core::archive_conflicts_file(
                        &mut archive,
                        &target_dir,
                        required_dll.as_deref(),
                        root_loader,
                        &mod_folder,
                    )?,
                };
                Ok(PendingInstall {
                    archive: Arc::new(Mutex::new(archive)),
                    kind,
                    mod_info: installed_mod,
                    root,
                    target_dir,
                    required_dll,
                    root_loader,
                    manifest_dir,
                    mod_folder,
                    conflicts,
                })
            })()
            .map_err(|error| format!("{error:#}"));
            let _ = sender.send(UiEvent::PackagePrepared { mod_info, result });
        }) {
            self.installing = false;
        }
    }

    fn install_prepared(&mut self, pending: PendingInstall) {
        self.installing = true;
        self.status = format!("Installing {}…", pending.mod_info.name);
        let mod_info = pending.mod_info.clone();
        if !self.worker(move |sender| {
            let result = (|| -> Result<InstallResult> {
                let mut archive = pending
                    .archive
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Package lock was poisoned"))?;
                match &pending.kind {
                    LocalPackageKind::Dll(name) => core::install_local_dll_file(
                        &mut archive,
                        &pending.root,
                        &pending.target_dir,
                        name,
                        true,
                    ),
                    LocalPackageKind::Zip => core::install_mod_archive_file(
                        &mut archive,
                        &pending.root,
                        &pending.target_dir,
                        pending.required_dll.as_deref(),
                        true,
                        Some(&pending.manifest_dir),
                        pending.root_loader,
                        &pending.mod_folder,
                    ),
                }
            })()
            .map_err(|error| format!("{error:#}"));
            let _ = sender.send(UiEvent::PackageInstalled {
                mod_info: pending.mod_info,
                result,
            });
        }) {
            self.package_failed(&mod_info, self.status.clone(), false);
        }
    }

    fn update_mods(&mut self, updates: Vec<(InstalledMod, ReleaseUpdate)>) {
        if self.installing {
            self.status = "An installation is already running.".into();
            return;
        }
        let Some(root) = self.root.clone() else {
            self.status = "Connect an Azimuth installation first.".into();
            return;
        };
        let game = self.game.clone();
        let updates: Vec<_> = updates
            .into_iter()
            .map(|(item, update)| {
                let allow_fh2_fallback = !item.root_loader
                    && match_catalog(&self.catalog, &item, self.game.clone())
                        .is_some_and(|catalog| catalog.fast_furious_supported);
                (item, update, allow_fh2_fallback)
            })
            .collect();
        let manifest = match self.manifest_dir(false) {
            Ok(path) => path,
            Err(error) => {
                self.status = format!("Could not locate install manifest: {error:#}");
                return;
            }
        };
        self.installing = true;
        self.status = format!(
            "Downloading and installing {} mod update(s)…",
            updates.len()
        );
        self.worker(move |sender| {
            let mut successes = Vec::new();
            let mut failures = Vec::new();
            for (item, update, allow_fh2_fallback) in updates {
                let result = (|| -> Result<()> {
                    let mut archive = tempfile::tempfile()?;
                    let definitions = loader_definitions(game.clone());
                    let required = if item.root_loader {
                        let (dll, _, repository) = definitions
                            .iter()
                            .find(|(_, _, repository)| {
                                github::same_repository(repository, &item.repository)
                            })
                            .context("The installed loader is not recognized for this game")?;
                        github::validate_release_repository(&update.download_url, repository)?;
                        *dll
                    } else {
                        &item.dll_name
                    };
                    let kind = if game == Game::Fh3 && !item.root_loader {
                        let kind = fh3_release_kind(&update, Some(required))?;
                        github::download_fh3_release(&update, &mut archive)?;
                        kind
                    } else {
                        github::download_release(&update, &mut archive)?;
                        LocalPackageKind::Zip
                    };
                    let target = if item.root_loader {
                        &root
                    } else {
                        &root.join(game.mods_folder())
                    };
                    let loader_manifest;
                    let manifest_dir = if item.root_loader {
                        loader_manifest = manifest.join("loaders");
                        &loader_manifest
                    } else {
                        &manifest
                    };
                    match kind {
                        LocalPackageKind::Dll(_) => {
                            core::install_local_dll_file(
                                &mut archive,
                                &root,
                                target,
                                required,
                                true,
                            )?;
                        }
                        LocalPackageKind::Zip => {
                            let mod_folder = core::archive_source_folder(
                                &mut archive,
                                game.clone(),
                                allow_fh2_fallback,
                            )?;
                            core::install_mod_archive_file(
                                &mut archive,
                                &root,
                                target,
                                Some(required),
                                true,
                                Some(manifest_dir),
                                item.root_loader,
                                &mod_folder,
                            )?;
                        }
                    }
                    Ok(())
                })();
                match result {
                    Ok(()) => successes.push((item.dll_name, update.version)),
                    Err(error) => failures.push(format!("{}: {error:#}", item.name)),
                }
            }
            let _ = sender.send(UiEvent::ModsUpdated {
                successes,
                failures,
            });
        });
    }

    fn load_cover(&mut self, url: String) {
        if url.is_empty() || self.cover_pending.contains(&url) {
            return;
        }
        if self.cover_textures.contains_key(&url) || self.cover_animations.contains_key(&url) {
            self.touch_cover(&url);
            return;
        }
        self.cover_pending.insert(url.clone());
        let pending_url = url.clone();
        let context = self.ctx();
        if !self.spawn_worker(false, move |sender| {
            let result = registry::download_cover(&url).and_then(|data| {
                if image::guess_format(&data)? == image::ImageFormat::Gif {
                    stream_gif_cover(data, &url, &sender, &context)
                } else {
                    let cover = decode_cover(&data)?;
                    let _ = sender.send(UiEvent::Cover {
                        url: url.clone(),
                        data: Ok(cover),
                    });
                    Ok(())
                }
            });
            if let Err(error) = result {
                let _ = sender.send(UiEvent::Cover {
                    url,
                    data: Err(format!("{error:#}")),
                });
            }
        }) {
            self.cover_pending.remove(&pending_url);
        }
    }

    fn load_thumbnail(&mut self, url: &str) {
        if url.is_empty()
            || self.thumbnail_textures.contains_key(url)
            || self.thumbnail_pending.contains(url)
            || self.thumbnail_errors.contains_key(url)
            || self.thumbnail_pending.len() >= MAX_THUMBNAIL_REQUESTS
        {
            return;
        }
        let url = url.to_owned();
        self.thumbnail_pending.insert(url.clone());
        let worker_url = url.clone();
        if !self.spawn_worker(false, move |sender| {
            let data = registry::download_cover(&worker_url)
                .and_then(|bytes| decode_thumbnail(&bytes))
                .map_err(|error| format!("{error:#}"));
            let _ = sender.send(UiEvent::Thumbnail {
                url: worker_url,
                data,
            });
        }) {
            self.thumbnail_pending.remove(&url);
            let message = self.t("Could not start thumbnail loader.");
            self.thumbnail_errors.insert(url, message);
        }
    }

    fn touch_thumbnail(&mut self, url: &str) {
        if let Some(index) = self.thumbnail_order.iter().position(|cached| cached == url) {
            self.thumbnail_order.remove(index);
            self.thumbnail_order.push_back(url.to_owned());
        }
    }

    fn touch_cover(&mut self, url: &str) {
        if let Some(index) = self
            .cover_cache_order
            .iter()
            .position(|cached| cached == url)
        {
            self.cover_cache_order.remove(index);
            self.cover_cache_order.push(url.to_owned());
        }
    }

    fn cache_cover(&mut self, url: String, cover: DecodedCover, context: &egui::Context) {
        if cover.decoded_bytes > MAX_COVER_CACHE_BYTES {
            self.status = "Decoded cover exceeds the 64 MiB cache limit.".into();
            return;
        }
        if let Some(size) = self.cover_cache_sizes.remove(&url) {
            self.cover_cache_bytes = self.cover_cache_bytes.saturating_sub(size);
        }
        self.cover_cache_order.retain(|cached| cached != &url);
        self.cover_textures.remove(&url);
        self.cover_animations.remove(&url);
        while self.cover_cache_bytes + cover.decoded_bytes > MAX_COVER_CACHE_BYTES {
            let Some(oldest) = self.cover_cache_order.first().cloned() else {
                break;
            };
            self.cover_cache_order.remove(0);
            if let Some(size) = self.cover_cache_sizes.remove(&oldest) {
                self.cover_cache_bytes = self.cover_cache_bytes.saturating_sub(size);
            }
            self.cover_textures.remove(&oldest);
            self.cover_animations.remove(&oldest);
        }
        let DecodedCover {
            first,
            animation,
            decoded_bytes,
        } = cover;
        let texture = context.load_texture(&url, first, egui::TextureOptions::LINEAR);
        if let Some((delay, frames)) = animation {
            self.cover_animations.insert(
                url.clone(),
                AnimatedCover {
                    frames,
                    texture,
                    next_frame: Instant::now() + delay,
                },
            );
        } else {
            self.cover_textures.insert(url.clone(), texture);
        }
        self.cover_cache_bytes += decoded_bytes;
        self.cover_cache_sizes.insert(url.clone(), decoded_bytes);
        self.cover_cache_order.push(url);
    }

    fn advance_cover_animation(&mut self, context: &egui::Context) {
        if self.tab != Tab::Shop {
            return;
        }
        let Some(url) = self
            .selected_catalog
            .as_ref()
            .and_then(|slug| self.catalog.iter().find(|item| &item.slug == slug))
            .map(|item| item.cover_url.clone())
        else {
            return;
        };
        let Some(animation) = self.cover_animations.get_mut(&url) else {
            return;
        };
        let now = Instant::now();
        if now >= animation.next_frame {
            if let Ok(frame) = animation.frames.try_recv() {
                animation
                    .texture
                    .set(frame.image, egui::TextureOptions::LINEAR);
                animation.next_frame = now + frame.delay;
            } else {
                animation.next_frame = now + Duration::from_millis(20);
            }
        }
        context.request_repaint_after(animation.next_frame.saturating_duration_since(now));
    }

    fn ensure_requirements(&mut self, item: CatalogMod) {
        if item.supports_game(Game::Fh3)
            || item.slug.is_empty()
            || self.requirements_pending.contains(&item.slug)
            || self.requirements_checked.contains(&item.slug)
        {
            return;
        }
        let slug = item.slug.clone();
        let revision = self.catalog_revision;
        self.requirements_pending.insert(slug.clone());
        self.worker(move |sender| {
            let result =
                registry::fetch_website_requirements(&slug).map_err(|error| format!("{error:#}"));
            let _ = sender.send(UiEvent::Requirements {
                slug,
                revision,
                result,
            });
        });
    }

    fn drain_events(&mut self, context: &egui::Context) {
        while let Ok(event) = self.rx.try_recv() {
            if !update_event_is_current(&event, self.installation_generation) {
                continue;
            }
            match event {
                UiEvent::BugReport(result) => {
                    self.bug_report_pending = false;
                    match result {
                        Ok(report) => self.bug_report = Some(report),
                        Err(error) => {
                            self.status = self
                                .translator
                                .format("Could not prepare bug report: {p0}", &[&error]);
                        }
                    }
                }
                UiEvent::CatalogDownloadCount { slug, count } => {
                    if let Some(count) = count
                        && let Some(item) = self.catalog.iter_mut().find(|item| item.slug == slug)
                    {
                        item.downloads = Some(count);
                        if self.prefs.download_counts.insert(slug, count) != Some(count)
                            && let Err(error) = self.prefs.save()
                        {
                            let error = format!("Could not save download count cache: {error:#}");
                            self.status = error.clone();
                            self.catalog_downloads_error = Some(error);
                        }
                    }
                    if self.shop_sort == ShopSort::MostPopular {
                        self.sort_catalog();
                    }
                }
                UiEvent::CatalogDownloadsFinished(result) => {
                    self.catalog_downloads_loading = false;
                    if let Err(error) = result {
                        self.status = format!("Could not finish loading download counts: {error}");
                        self.catalog_downloads_error = Some(error);
                    }
                }
                UiEvent::Catalog(result) => {
                    self.catalog_loading = false;
                    match result {
                        Ok(catalog) => {
                            self.catalog.retain(|item| item.fh3_catalog);
                            self.catalog
                                .extend(catalog.into_iter().filter(|item| item.kind == "mod"));
                            self.prefs.download_counts.retain(|slug, _| {
                                self.catalog.iter().any(|item| &item.slug == slug)
                            });
                            restore_cached_download_counts(
                                &mut self.catalog,
                                &self.prefs.download_counts,
                            );
                            self.catalog_revision += 1;
                            self.requirements_pending.clear();
                            self.requirements_checked.clear();
                            self.requirements_errors.clear();
                            self.cover_errors.clear();
                            self.thumbnail_errors.clear();
                            self.sort_catalog();
                            if self.selected_catalog.as_ref().is_none_or(|slug| {
                                !self.catalog.iter().any(|item| {
                                    &item.slug == slug && item.supports_game(self.game.clone())
                                })
                            }) {
                                self.shop_tile_details = false;
                                self.selected_catalog = self
                                    .catalog
                                    .iter()
                                    .find(|item| item.supports_game(self.game.clone()))
                                    .map(|item| item.slug.clone());
                            }
                            self.status = self.translator.format(
                                "Loaded {p0} FH2 mods.",
                                &[&self
                                    .catalog
                                    .iter()
                                    .filter(|item| !item.fh3_catalog)
                                    .count()
                                    .to_string()],
                            );
                            self.catalog_downloads_loading = true;
                            self.catalog_downloads_error = None;
                            let catalog: Vec<_> = self
                                .catalog
                                .iter()
                                .filter(|item| !item.fh3_catalog)
                                .cloned()
                                .collect();
                            self.worker(move |sender| {
                                let result =
                                    registry::fetch_download_counts(&catalog, |slug, count| {
                                        let _ = sender.send(UiEvent::CatalogDownloadCount {
                                            slug: slug.to_owned(),
                                            count,
                                        });
                                    })
                                    .map_err(|error| format!("{error:#}"));
                                let _ = sender.send(UiEvent::CatalogDownloadsFinished(result));
                            });
                            if let Some(root) = &self.root {
                                let overrides = self.catalog.clone();
                                for item in &self.mods {
                                    if let Some(info) =
                                        match_catalog(&overrides, item, self.game.clone())
                                    {
                                        if !info.author.is_empty() {
                                            self.prefs
                                                .mod_overrides
                                                .entry(mod_override_key(
                                                    root,
                                                    self.game.clone(),
                                                    &item.dll_name,
                                                ))
                                                .or_default()
                                                .author = info.author.clone();
                                        }
                                    }
                                }
                                if let Err(error) = self.prefs.save() {
                                    self.status =
                                        format!("Could not save catalog author cache: {error:#}");
                                }
                                let _ = root;
                            }
                            self.refresh_mods();
                            self.open_pending_link();
                        }
                        Err(error) => {
                            self.catalog.retain(|item| item.fh3_catalog);
                            self.status = format!("Could not load FH2Mods catalog: {error}");
                        }
                    }
                }
                UiEvent::Fh3Catalog(result) => {
                    self.fh3_catalog_loading = false;
                    match result {
                        Ok((catalog, warnings)) => {
                            self.catalog.retain(|item| !item.fh3_catalog);
                            self.catalog.extend(catalog);
                            self.fh3_catalog_loaded = true;
                            self.fh3_catalog_error =
                                (!warnings.is_empty()).then(|| warnings.join("\n"));
                            self.catalog_revision += 1;
                            self.requirements_pending.clear();
                            self.sort_catalog();
                            if self.game == Game::Fh3
                                && self.selected_catalog.as_ref().is_none_or(|slug| {
                                    !self.catalog.iter().any(|item| {
                                        &item.slug == slug && item.supports_game(Game::Fh3)
                                    })
                                })
                            {
                                self.selected_catalog = self
                                    .catalog
                                    .iter()
                                    .find(|item| item.supports_game(Game::Fh3))
                                    .map(|item| item.slug.clone());
                                self.shop_tile_details = false;
                            }
                            self.refresh_mods();
                        }
                        Err(error) => self.fh3_catalog_error = Some(error),
                    }
                }
                UiEvent::Cover { url, data } => {
                    self.cover_pending.remove(&url);
                    match data {
                        Ok(cover) => self.cache_cover(url, cover, context),
                        Err(error) => {
                            self.status = format!("Could not load cover: {error}");
                            self.cover_animations.remove(&url);
                            self.cover_textures.remove(&url);
                            self.cover_cache_order.retain(|cached| cached != &url);
                            if let Some(size) = self.cover_cache_sizes.remove(&url) {
                                self.cover_cache_bytes =
                                    self.cover_cache_bytes.saturating_sub(size);
                            }
                            self.cover_errors.insert(url, error);
                        }
                    }
                }
                UiEvent::Thumbnail { url, data } => {
                    self.thumbnail_pending.remove(&url);
                    match data {
                        Ok(image) => {
                            while self.thumbnail_order.len() >= MAX_THUMBNAILS {
                                if let Some(oldest) = self.thumbnail_order.pop_front() {
                                    self.thumbnail_textures.remove(&oldest);
                                }
                            }
                            let texture = context.load_texture(
                                format!("thumbnail:{url}"),
                                image,
                                egui::TextureOptions::LINEAR,
                            );
                            self.thumbnail_textures.insert(url.clone(), texture);
                            self.thumbnail_order.push_back(url);
                        }
                        Err(error) => {
                            self.thumbnail_errors.insert(url, error);
                        }
                    }
                }
                UiEvent::Requirements {
                    slug,
                    revision,
                    result,
                } => {
                    if revision != self.catalog_revision {
                        continue;
                    }
                    self.requirements_pending.remove(&slug);
                    self.requirements_checked.insert(slug.clone());
                    match result {
                        Ok(requirements) => {
                            if let Some(item) =
                                self.catalog.iter_mut().find(|item| item.slug == slug)
                            {
                                item.requirements = crate::dependencies::combine_requirements(
                                    &item.requirements,
                                    requirements,
                                );
                            }
                        }
                        Err(error) => {
                            self.requirements_errors.insert(slug, error);
                        }
                    }
                }
                UiEvent::UpdateCheck {
                    generation: _,
                    dll_name,
                    result,
                } => match result {
                    Ok(Some(update)) => {
                        self.latest_mods.remove(&dll_name.to_lowercase());
                        self.updates.insert(dll_name.to_lowercase(), update.clone());
                        self.status = self
                            .translator
                            .format("Version {p0} is available.", &[&update.version]);
                    }
                    Ok(None) => {
                        self.updates.remove(&dll_name.to_lowercase());
                        self.latest_mods.insert(dll_name.to_lowercase());
                        self.status = self.t("Mod is up to date.");
                    }
                    Err(error) => self.status = format!("Update check failed: {error}"),
                },
                UiEvent::UpdateAll {
                    generation,
                    available,
                    latest,
                    failures,
                    ask_before_install,
                } => {
                    for dll in latest {
                        self.latest_mods.insert(dll.clone());
                        self.updates.remove(&dll);
                    }
                    for (item, update) in &available {
                        self.latest_mods.remove(&item.dll_name.to_lowercase());
                        self.updates
                            .insert(item.dll_name.to_lowercase(), update.clone());
                    }
                    if available.is_empty() {
                        self.status = if failures.is_empty() {
                            "All repository-backed mods are up to date.".into()
                        } else {
                            format!(
                                "No updates found; {} repository check(s) failed: {}",
                                failures.len(),
                                failures.join(" · ")
                            )
                        };
                    } else if ask_before_install {
                        self.status = format!(
                            "Found {} update(s).{}",
                            available.len(),
                            if failures.is_empty() {
                                String::new()
                            } else {
                                format!(" {} check(s) failed.", failures.len())
                            }
                        );
                        self.dialog = Some(Dialog::UpdateAll(generation, available));
                    } else {
                        self.status = format!(
                            "Found {} update(s). Review them on Installed Mods.",
                            available.len()
                        );
                    }
                }
                UiEvent::AppUpdate(result) => match result {
                    Ok(Some(update)) => {
                        self.about_update_status = self
                            .translator
                            .format("Version {p0} is available.", &[&update.version]);
                        if let Some(Dialog::RestartAfterPluginChange(change)) = &self.dialog {
                            self.pending_plugin_restart = Some(change.clone());
                        }
                        self.dialog = Some(Dialog::AppUpdate(update));
                    }
                    Ok(None) => {
                        self.about_update_status = self.t("Anthem Mod Manager is up to date.");
                        self.status = format!("v{APP_VERSION} · Latest");
                    }
                    Err(error) => {
                        self.about_update_status = format!("Update check failed: {error}");
                        self.status = format!("App update check failed: {error}");
                    }
                },
                UiEvent::PluginCatalog(result) => {
                    self.plugin_catalog_loading = false;
                    match result {
                        Ok(catalog) => {
                            self.plugin_catalog = catalog;
                            self.plugin_catalog_error = None;
                        }
                        Err(error) => self.plugin_catalog_error = Some(error),
                    }
                }
                UiEvent::PluginUpdateCheck {
                    id,
                    automatic,
                    result,
                } => {
                    self.plugin_update_pending.remove(&id);
                    match result {
                        Ok(Some(update)) => {
                            self.plugin_update_errors.remove(&id);
                            if !automatic {
                                self.status =
                                    format!("Plugin update available: {}.", update.version);
                            }
                            self.plugin_updates.insert(id.clone(), update.clone());
                            if automatic
                                && (self.prefs.plugin_auto_update_all
                                    || self.prefs.plugin_auto_install_updates.contains(&id))
                            {
                                self.stage_plugin_update(&id, update);
                            }
                        }
                        Ok(None) => {
                            self.plugin_update_errors.remove(&id);
                            self.plugin_updates.remove(&id);
                            if !automatic {
                                self.status = "Plugin is up to date.".into();
                            }
                        }
                        Err(error) => {
                            if !automatic {
                                self.status = format!("Plugin update check failed: {error}");
                            }
                            self.plugin_update_errors.insert(id, error);
                        }
                    }
                }
                UiEvent::PluginUpdateStaged { id, result } => {
                    self.plugin_update_installing.remove(&id);
                    match result {
                        Ok(()) => {
                            self.plugin_update_errors.remove(&id);
                            self.plugin_updates_staged.insert(id);
                            self.status =
                                self.t("Plugin update staged. Restart the launcher to install it.");
                        }
                        Err(error) => {
                            self.status = format!("Could not stage plugin update: {error}");
                            self.plugin_update_errors.insert(id, error);
                        }
                    }
                }
                UiEvent::PluginUpdateDiscarded { id, result } => {
                    self.plugin_update_installing.remove(&id);
                    match result {
                        Ok(()) => {
                            self.plugin_updates_staged.remove(&id);
                            self.plugin_update_errors.remove(&id);
                            self.status = self.t("Staged plugin update discarded.");
                        }
                        Err(error) => {
                            self.status = format!("Could not discard plugin update: {error}");
                            self.plugin_update_errors.insert(id, error);
                        }
                    }
                }
                UiEvent::PluginInstalled(result) => {
                    self.installing = false;
                    match result {
                        Ok(metadata) => {
                            self.status = self.translator.format(
                                "Installed {p0}. Restart to initialize it.",
                                &[&metadata.name],
                            );
                            self.pending_plugin_restart =
                                Some(PluginRestart::Installed(metadata.name.clone()));
                            self.newly_installed_plugins.push(metadata);
                        }
                        Err(error) => self.status = format!("Could not install plugin: {error}"),
                    }
                }
                UiEvent::DependenciesResolved {
                    generation,
                    primary,
                    result,
                } => {
                    self.installing = false;
                    match result {
                        Ok(plan)
                            if plan.install.is_empty()
                                && plan.enable.is_empty()
                                && plan.manual.is_empty() =>
                        {
                            self.start_catalog_install(primary, InstallSource::Shop);
                        }
                        Ok(plan) => {
                            self.dialog =
                                Some(Dialog::ConfirmDependencies(generation, primary, plan))
                        }
                        Err(error) => {
                            self.dialog =
                                Some(Dialog::DependencyCheckFailed(generation, primary, error))
                        }
                    }
                }
                UiEvent::ProfileDependenciesResolved {
                    generation,
                    unavailable,
                    result,
                } => {
                    self.installing = false;
                    match result {
                        Ok(plan) => {
                            self.dialog = Some(Dialog::ConfirmProfileInstalls(
                                generation,
                                plan,
                                unavailable,
                            ));
                        }
                        Err(error) => {
                            self.status = self
                                .translator
                                .format("Profile dependency check failed: {p0}", &[&error]);
                            self.dialog = Some(Dialog::ProfileDependencyCheckFailed(error));
                        }
                    }
                }
                UiEvent::PackagePrepared { mod_info, result } => match result {
                    Ok(pending) => {
                        if pending.conflicts.is_empty() {
                            self.install_prepared(pending);
                        } else {
                            self.dialog = Some(Dialog::Overwrite(pending));
                        }
                    }
                    Err(error) => {
                        self.package_failed(
                            &mod_info,
                            format!("Could not prepare package: {error}"),
                            false,
                        );
                    }
                },
                UiEvent::PackageInstalled { mod_info, result } => {
                    self.installing = false;
                    let result = match result {
                        Ok(installed) => {
                            let dll_name = installed.installed.first().cloned().unwrap_or_default();
                            let metadata_result = if let Some(root) = self.root.as_deref() {
                                self.prefs.mod_overrides.insert(
                                    mod_override_key(root, self.game.clone(), &dll_name),
                                    ModOverride {
                                        name: mod_info.name.clone(),
                                        description: mod_info.description.clone(),
                                        repository: mod_info.repository.clone(),
                                        version: mod_info.version.clone(),
                                        author: mod_info.author.clone(),
                                        slug: mod_info.slug.clone(),
                                    },
                                );
                                self.prefs.save().map_err(|error| {
                                    format!(
                                        "Files installed, but could not save metadata: {error:#}"
                                    )
                                })
                            } else {
                                Err("Files installed, but metadata could not be saved because no Azimuth folder is connected.".into())
                            };
                            self.refresh_all();
                            metadata_result.map(|()| installed.files.len())
                        }
                        Err(error) => Err(error),
                    };
                    match result {
                        Ok(file_count) => {
                            self.status = format!(
                                "Installed {}: {file_count} package file(s). Restart the game to load it.",
                                mod_info.name
                            );
                            if let Some(batch) = &mut self.profile_batch {
                                batch.summary.installed += 1;
                            }
                            if self.install_queue.is_some() {
                                self.start_next_queued_install();
                            }
                        }
                        Err(error) => self.package_failed(&mod_info, error, false),
                    }
                }
                UiEvent::LocalPrepared(result) => match result {
                    Ok(pending) if pending.conflicts.is_empty() => {
                        self.install_local(pending, false)
                    }
                    Ok(pending) => self.dialog = Some(Dialog::LocalOverwrite(pending)),
                    Err(error) => {
                        self.installing = false;
                        self.status = format!("Could not prepare dropped mod: {error}");
                    }
                },
                UiEvent::LocalInstalled {
                    root,
                    game,
                    name,
                    result,
                } => {
                    self.installing = false;
                    match result {
                        Ok(installed) => {
                            let Some(dll) = installed.installed.first() else {
                                self.status =
                                    format!("Installed {name}, but no mod DLL was reported.");
                                continue;
                            };
                            let key = mod_override_key(&root, game, dll);
                            let save_result =
                                if let Some(saved) = self.prefs.mod_overrides.get_mut(&key) {
                                    saved.version.clear();
                                    self.prefs.save()
                                } else {
                                    Ok(())
                                };
                            self.updates.remove(&dll.to_lowercase());
                            self.latest_mods.remove(&dll.to_lowercase());
                            self.selected_dll = Some(dll.clone());
                            self.refresh_all();
                            self.status = match save_result {
                                Ok(()) => self
                                    .translator
                                    .format("Installed {p0}. Restart the game to load it.", &[dll]),
                                Err(error) => format!(
                                    "Installed {dll}, but could not save metadata: {error:#}"
                                ),
                            };
                        }
                        Err(error) => self.status = format!("Could not install {name}: {error}"),
                    }
                }
                UiEvent::ModsUpdated {
                    successes,
                    failures,
                } => {
                    self.installing = false;
                    let save_result = if let Some(root) = self.root.as_deref() {
                        self.prefs
                            .record_updated_versions(root, self.game.clone(), &successes);
                        for (dll, _) in &successes {
                            self.updates.remove(&dll.to_lowercase());
                            self.latest_mods.insert(dll.to_lowercase());
                        }
                        self.prefs.save().map_err(|error| format!("{error:#}"))
                    } else {
                        Err("no Azimuth installation is connected".to_owned())
                    };
                    if let Err(error) = save_result {
                        self.status =
                            format!("Updated mods, but could not save preferences: {error}");
                    } else if failures.is_empty() {
                        self.status = self.translator.format(
                            "Successfully updated {p0} mod(s).",
                            &[&successes.len().to_string()],
                        );
                    } else {
                        self.status = format!(
                            "Updated {} mod(s); {} update(s) failed: {}",
                            successes.len(),
                            failures.len(),
                            failures.join(" · ")
                        );
                    }
                    self.refresh_all();
                }
            }
        }
    }

    fn sort_catalog(&mut self) {
        match self.shop_sort {
            ShopSort::Newest | ShopSort::Oldest => {
                self.catalog.sort_by(|a, b| {
                    match (
                        date_key(&a.published_at),
                        date_key(&b.published_at),
                        self.shop_sort,
                    ) {
                        (Some(left), Some(right), ShopSort::Newest) => right.cmp(&left),
                        (Some(left), Some(right), ShopSort::Oldest) => left.cmp(&right),
                        (Some(_), None, _) => std::cmp::Ordering::Less,
                        (None, Some(_), _) => std::cmp::Ordering::Greater,
                        (None, None, _) => std::cmp::Ordering::Equal,
                        _ => std::cmp::Ordering::Equal,
                    }
                });
            }
            ShopSort::NameAsc => self.catalog.sort_by_key(|item| item.name.to_lowercase()),
            ShopSort::NameDesc => self
                .catalog
                .sort_by_key(|item| std::cmp::Reverse(item.name.to_lowercase())),
            ShopSort::MostPopular => self.catalog.sort_by(compare_popularity),
        }
    }

    fn draw_profile_install_summary(&mut self, context: &egui::Context) {
        let Some(summary) = self.profile_summary.as_ref() else {
            return;
        };
        let mut open = true;
        let mut close = false;
        egui::Window::new(self.t("Profile installation summary"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(context, |ui| {
                ui.label(self.translator.format(
                    "Successfully installed: {p0}",
                    &[&summary.installed.to_string()],
                ));
                ui.label(self.translator.format(
                    "Failed: {p0}   Skipped: {p1}",
                    &[
                        &summary.failed.len().to_string(),
                        &summary.skipped.len().to_string(),
                    ],
                ));
                egui::ScrollArea::vertical()
                    .id_salt("profile-install-summary")
                    .max_height(280.0)
                    .show(ui, |ui| {
                        for (name, reason) in &summary.failed {
                            ui.colored_label(
                                self.palette().red,
                                self.translator
                                    .format("Failed — {p0}: {p1}", &[name, &self.t(reason)]),
                            );
                        }
                        for (name, reason) in &summary.skipped {
                            ui.colored_label(
                                self.palette().orange,
                                self.translator
                                    .format("Skipped — {p0}: {p1}", &[name, &self.t(reason)]),
                            );
                        }
                    });
                ui.label(self.t("Apply the profile again to restore its saved settings."));
                if ui.button(self.t("Close")).clicked() {
                    close = true;
                }
            });
        if !open || close {
            self.profile_summary = None;
        }
    }

    fn update_dialog(&mut self) {
        if self.dialog.is_none()
            && let Some(change) = self.pending_plugin_restart.take()
        {
            self.dialog = Some(Dialog::RestartAfterPluginChange(change));
        }
        let Some(dialog) = self.dialog.clone() else {
            return;
        };
        let mut answer = None;
        let title = match &dialog {
            Dialog::ChooseLoader => self.t("Install Azimuth loader"),
            Dialog::ConfirmLoader(item) | Dialog::ConfirmShop(item) | Dialog::ConfirmLink(item) => {
                format!("{}: {}", self.t("Install catalog mod"), item.name)
            }
            Dialog::Overwrite(item) => format!(
                "{}: {}",
                self.t("Mod files already exist"),
                item.mod_info.name
            ),
            Dialog::LocalOverwrite(item) => {
                format!("{}: {}", self.t("Mod files already exist"), item.name)
            }
            Dialog::Uninstall(item) => format!("{}: {}", self.t("Uninstall mod"), item.name),
            Dialog::RemovePlugin(folder, metadata) => format!(
                "{}: {}",
                self.t("Remove plugin"),
                metadata.as_ref().map_or(folder.as_str(), |item| &item.name)
            ),
            Dialog::RestartAfterPluginChange(_) => self.t("Restart launcher"),
            Dialog::UpdateAll(..) => self.t("Update all mods"),
            Dialog::AppUpdate(update) => format!(
                "{}: {}",
                self.t("Anthem Mod Manager update available"),
                update.version
            ),
            Dialog::InstallCatalogPlugin(plugin) => {
                format!("{}: {}", self.t("Install plugin"), plugin.name)
            }
            Dialog::ApplyProfile(profile) => self
                .translator
                .format("Apply profile: {p0}", &[&profile.name]),
            Dialog::DeleteProfile(profile) => self
                .translator
                .format("Delete profile: {p0}", &[&profile.name]),
            Dialog::UpdateProfile(profile) => self
                .translator
                .format("Update profile: {p0}", &[&profile.name]),
            Dialog::ConfirmDependencies(_, primary, _) => {
                format!("Required dependencies: {}", primary.name)
            }
            Dialog::DependencyCheckFailed(_, primary, _) => {
                format!("Requirements unavailable: {}", primary.name)
            }
            Dialog::ConfirmProfileInstalls(..) => self.t("Install missing profile mods"),
            Dialog::ProfileDependencyCheckFailed(..) => self.t("Profile requirements unavailable"),
        };
        egui::Window::new(title)
            .collapsible(false)
            .resizable(true)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(&self.last_context.clone().unwrap(), |ui| {
                match &dialog {
                    Dialog::ChooseLoader => {
                        let loaders = loader_definitions(self.game.clone());
                        if loaders.is_empty() {
                            ui.label(self.t("No built-in loader is available for this plugin game."));
                            if ui.button(self.t("Cancel")).clicked() {
                                answer = Some(false);
                            }
                            return;
                        }
                        self.loader_choice = self.loader_choice.min(loaders.len() - 1);
                        egui::ComboBox::from_id_salt("loader-choice")
                            .selected_text(loaders[self.loader_choice].1)
                            .show_ui(ui, |ui| {
                                for (index, (_, name, _)) in loaders.iter().enumerate() {
                                    ui.selectable_value(&mut self.loader_choice, index, *name);
                                }
                            });
                        ui.horizontal(|ui| {
                            if ui.button(self.t("Cancel")).clicked() {
                                answer = Some(false);
                            }
                            if ui.button(self.t("Install loader")).clicked() {
                                answer = Some(true);
                            }
                        });
                    }
                    Dialog::ConfirmLoader(item) | Dialog::ConfirmShop(item) | Dialog::ConfirmLink(item) => {
                        let destination = if loader_definitions(self.game.clone()).iter().any(|(_, _, repo)| github::same_repository(repo, &item.repository)) {
                                self.root.as_ref().map(|root| root.display().to_string()).unwrap_or_default()
                            } else {
                                self.root
                                    .as_ref()
                                    .map(|root| root.join(self.game.mods_folder()).display().to_string())
                                    .unwrap_or_default()
                            };
                        ui.label(self.translator.format("Download and install {p0} into {p1}?", &[&item.name, &destination]));
                        ui.label(self.t("Close the game before replacing files. Existing INI files are preserved."));
                        ui.horizontal(|ui| {
                            if ui.button(self.t("Cancel")).clicked() {
                                answer = Some(false);
                            }
                            if ui.button(self.t("Download and install")).clicked() {
                                answer = Some(true);
                            }
                        });
                    }
                    Dialog::Overwrite(pending) => {
                        ui.label(self.t("Continue to overwrite these files? Existing INI files will be preserved."));
                        egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                            for conflict in &pending.conflicts {
                                ui.label(conflict);
                            }
                        });
                        ui.horizontal(|ui| {
                            if ui.button(self.t("Cancel")).clicked() {
                                answer = Some(false);
                            }
                            if ui.button(self.t("Continue")).clicked() {
                                answer = Some(true);
                            }
                        });
                    }
                    Dialog::LocalOverwrite(pending) => {
                        ui.label(self.t("Continue to overwrite these files? Existing INI files will be preserved."));
                        egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                            for conflict in &pending.conflicts {
                                ui.label(conflict);
                            }
                        });
                        ui.horizontal(|ui| {
                            if ui.button(self.t("Cancel")).clicked() {
                                answer = Some(false);
                            }
                            if ui.button(self.t("Continue")).clicked() {
                                answer = Some(true);
                            }
                        });
                    }
                    Dialog::Uninstall(item) => {
                        let destination = if item.root_loader {
                                self.root.as_ref().map(|root| root.display().to_string()).unwrap_or_default()
                            } else {
                                self.root
                                    .as_ref()
                                    .map(|root| root.join(self.game.mods_folder()).display().to_string())
                                    .unwrap_or_default()
                            };
                        ui.label(self.translator.format("Remove {p0} and this manager's tracked resources from {p1}?\nThis cannot be undone.", &[&item.dll_name, &destination]));
                        ui.horizontal(|ui| {
                            if ui.button(self.t("Cancel")).clicked() {
                                answer = Some(false);
                            }
                            if ui.button(self.t("Uninstall")).clicked() {
                                answer = Some(true);
                            }
                        });
                    }
                    Dialog::RemovePlugin(folder, _) => {
                        ui.label(self.translator.format(
                            "Remove plugin folder {p0} and all its contents after restart? Settings stored outside the folder are preserved. This cannot be undone.",
                            &[folder],
                        ));
                        ui.horizontal(|ui| {
                            if ui.button(self.t("Cancel")).clicked() {
                                answer = Some(false);
                            }
                            if ui.button(self.t("Remove")).clicked() {
                                answer = Some(true);
                            }
                        });
                    }
                    Dialog::RestartAfterPluginChange(change) => {
                        match change {
                            PluginRestart::Installed(name) => {
                                ui.label(self.translator.format(
                                    "{p0} was installed. Restart now to initialize it?",
                                    &[name],
                                ));
                            }
                            PluginRestart::Changes => {
                                ui.label(self.t("Plugin changes are saved. Restart now to apply them?"));
                            }
                        }
                        ui.horizontal(|ui| {
                            if ui.button(self.t("No")).clicked() {
                                answer = Some(false);
                            }
                            if ui.button(self.t("Yes")).clicked() {
                                answer = Some(true);
                            }
                        });
                    }
                    Dialog::UpdateAll(_, items) => {
                        ui.label(self.t("Download and install all available updates now? Existing INI files will be preserved."));
                        egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                            for (item, update) in items {
                                ui.label(format!("{}: {}", item.name, update.version));
                            }
                        });
                        ui.horizontal(|ui| {
                            if ui.button(self.t("Cancel")).clicked() {
                                answer = Some(false);
                            }
                            if ui.button(self.t("Update all")).clicked() {
                                answer = Some(true);
                            }
                        });
                    }
                    Dialog::ConfirmDependencies(_, primary, plan) => {
                        ui.label(format!("Install required dependencies before {}?", primary.name));
                        egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                            for item in &plan.install { ui.label(format!("Install or update: {}", item.name)); }
                            for dll in &plan.enable { ui.label(format!("Enable: {dll}")); }
                            for warning in &plan.manual { ui.colored_label(self.palette().orange, format!("Manual action required: {warning}")); }
                        });
                        ui.label("Optional dependencies are not installed. Existing file conflicts require separate confirmation.");
                        ui.horizontal(|ui| {
                            if ui.button(self.t("Cancel")).clicked() { answer = Some(false); }
                            if ui.button("Continue").clicked() { answer = Some(true); }
                        });
                    }
                    Dialog::DependencyCheckFailed(_, _, error) => {
                        ui.label("Required dependencies could not be verified.");
                        ui.colored_label(self.palette().orange, error);
                        ui.horizontal(|ui| {
                            if ui.button(self.t("Cancel")).clicked() { answer = Some(false); }
                            if ui.button("Install without dependency check").clicked() { answer = Some(true); }
                        });
                    }
                    Dialog::ConfirmProfileInstalls(_, plan, unavailable) => {
                        ui.label(self.t("Install the following profile mods and required dependencies?"));
                        egui::ScrollArea::vertical().id_salt("profile-install-confirmation").max_height(240.0).show(ui, |ui| {
                            for item in &plan.install { ui.label(self.translator.format("Install or update: {p0}", &[&item.name])); }
                            for dll in &plan.enable { ui.label(self.translator.format("Enable: {p0}", &[dll])); }
                            for warning in &plan.manual { ui.colored_label(self.palette().orange, self.translator.format("Manual action required: {p0}", &[warning])); }
                            for dll in unavailable { ui.colored_label(self.palette().orange, self.translator.format("Not available in the catalog: {p0}", &[dll])); }
                        });
                        ui.label(self.t("Optional dependencies are not installed. File conflicts require separate confirmation. Apply the profile again after installing."));
                        ui.horizontal(|ui| {
                            if ui.button(self.t("Cancel")).clicked() { answer = Some(false); }
                            if ui.button(self.t("Install all")).clicked() { answer = Some(true); }
                        });
                    }
                    Dialog::ProfileDependencyCheckFailed(error) => {
                        ui.label(self.t("No profile mods were installed because required dependencies could not be verified."));
                        ui.colored_label(self.palette().orange, error);
                        if ui.button(self.t("Close")).clicked() { answer = Some(false); }
                    }
                    Dialog::AppUpdate(update) => {
                        ui.label(self.translator.format("You are running {p0}. Open the release download page?", &[APP_VERSION]));
                        ui.horizontal(|ui| {
                            if ui.button(self.t("No")).clicked() {
                                answer = Some(false);
                            }
                            if ui.button(format!("{} {}", self.t("Open"), update.version)).clicked() {
                                answer = Some(true);
                            }
                        });
                    }
                    Dialog::InstallCatalogPlugin(plugin) => {
                        ui.label(self.t("Plugins are native code and run with the launcher's permissions."));
                        ui.label(format!("{} ({})", plugin.name, plugin.repository));
                        ui.label(&plugin.description);
                        ui.horizontal(|ui| {
                            if ui.button(self.t("Cancel")).clicked() { answer = Some(false); }
                            if ui.button(self.t("Install")).clicked() { answer = Some(true); }
                        });
                    }
                    Dialog::ApplyProfile(profile) => {
                        let missing = crate::profiles::missing(profile, &self.mods);
                        ui.label(self.t("Apply this profile? Unlisted mods will be disabled and saved INI contents will replace current settings."));
                        if !missing.is_empty() {
                            ui.colored_label(self.palette().orange, self.translator.format("{p0} profile mod(s) are not installed.", &[&missing.len().to_string()]));
                        }
                        ui.label(self.t("Close the game before applying a profile."));
                        ui.horizontal(|ui| {
                            if ui.button(self.t("Cancel")).clicked() { answer = Some(false); }
                            if ui.button(self.t("Apply profile")).clicked() { answer = Some(true); }
                        });
                    }
                    Dialog::DeleteProfile(_) => {
                        ui.label(self.t("Delete this saved profile? Installed mods will not be changed."));
                        ui.horizontal(|ui| {
                            if ui.button(self.t("Cancel")).clicked() { answer = Some(false); }
                            if ui.button(self.t("Delete")).clicked() { answer = Some(true); }
                        });
                    }
                    Dialog::UpdateProfile(_) => {
                        ui.label(self.t("Replace this profile's saved mod states and INI contents with the current configuration?"));
                        ui.horizontal(|ui| {
                            if ui.button(self.t("Cancel")).clicked() { answer = Some(false); }
                            if ui.button(self.t("Update profile")).clicked() { answer = Some(true); }
                        });
                    }
                }
            });
        if let Some(accepted) = answer {
            self.dialog = None;
            match dialog {
                Dialog::ChooseLoader => {
                    if accepted {
                        let loaders = loader_definitions(self.game.clone());
                        if let Some((dll, name, repository)) = loaders.get(self.loader_choice) {
                            self.dialog = Some(Dialog::ConfirmLoader(CatalogMod {
                                name: (*name).to_owned(),
                                repository: (*repository).to_owned(),
                                dll_name: (*dll).to_owned(),
                                ..Default::default()
                            }));
                        } else {
                            self.status = "The selected loader is unavailable.".into();
                        }
                    }
                }
                Dialog::ConfirmLoader(item) => {
                    if accepted {
                        self.start_catalog_install(item, InstallSource::Loader);
                    }
                }
                Dialog::ConfirmShop(item) | Dialog::ConfirmLink(item) => {
                    if accepted {
                        self.check_install_dependencies(item);
                    }
                }
                Dialog::Overwrite(pending) => {
                    if accepted {
                        self.install_prepared(pending);
                    } else {
                        if self.profile_batch.is_some() {
                            self.package_failed(
                                &pending.mod_info,
                                self.t("File replacement was cancelled."),
                                true,
                            );
                        } else {
                            self.installing = false;
                            self.install_queue = None;
                            self.status =
                                "Installation cancelled; existing files were not changed.".into();
                        }
                    }
                }
                Dialog::LocalOverwrite(pending) => {
                    if accepted {
                        self.install_local(pending, true);
                    } else {
                        self.installing = false;
                        self.status =
                            self.t("Installation cancelled; existing files were not changed.");
                    }
                }
                Dialog::Uninstall(item) => {
                    if accepted {
                        self.perform_uninstall(item);
                    }
                }
                Dialog::RemovePlugin(folder, metadata) => {
                    if accepted {
                        self.schedule_plugin_removal(&folder, metadata.as_ref());
                    }
                }
                Dialog::RestartAfterPluginChange(change) => {
                    if accepted {
                        if self.installing || !self.plugin_update_installing.is_empty() {
                            self.status = self.t("Wait for the current operation to finish.");
                            self.dialog = Some(Dialog::RestartAfterPluginChange(change));
                            return;
                        }
                        let restart = std::env::current_exe().and_then(|executable| {
                            std::process::Command::new(executable)
                                .arg("--restart-after")
                                .arg(std::process::id().to_string())
                                .spawn()
                        });
                        match restart {
                            Ok(_) => self.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                            Err(error) => {
                                self.status = format!("Could not restart launcher: {error}")
                            }
                        }
                    }
                }
                Dialog::UpdateAll(generation, items) => {
                    if accepted && generation == self.installation_generation {
                        self.update_mods(items);
                    }
                }
                Dialog::AppUpdate(update) => {
                    if accepted {
                        match github::release_page(&update) {
                            Ok(url) => self.update_app_link(&url),
                            Err(error) => self.status = format!("{error:#}"),
                        }
                    }
                }
                Dialog::InstallCatalogPlugin(plugin) => {
                    if accepted {
                        self.install_catalog_plugin(plugin);
                    }
                }
                Dialog::ApplyProfile(profile) => {
                    if accepted {
                        self.apply_profile(&profile);
                    }
                }
                Dialog::DeleteProfile(profile) => {
                    if accepted {
                        self.delete_profile(&profile.name);
                    }
                }
                Dialog::UpdateProfile(profile) => {
                    if accepted {
                        self.update_profile(&profile.name);
                    }
                }
                Dialog::ConfirmDependencies(generation, primary, plan) => {
                    if accepted && generation == self.installation_generation {
                        let mut plan = plan;
                        plan.install.push(primary);
                        self.start_dependency_plan(plan, None);
                    } else if accepted {
                        self.status = "Installation changed; retry the dependency check.".into();
                    }
                }
                Dialog::DependencyCheckFailed(generation, primary, _) => {
                    if accepted && generation == self.installation_generation {
                        self.start_catalog_install(primary, InstallSource::Shop);
                    } else if accepted {
                        self.status = "Installation changed; retry the dependency check.".into();
                    }
                }
                Dialog::ConfirmProfileInstalls(generation, plan, unavailable) => {
                    if accepted && generation == self.installation_generation {
                        self.start_dependency_plan(plan, Some(unavailable));
                    } else if accepted {
                        self.status = "Installation changed; retry the dependency check.".into();
                    }
                }
                Dialog::ProfileDependencyCheckFailed(_) => {}
            }
        }
    }

    fn perform_uninstall(&mut self, item: InstalledMod) {
        let Some(root) = self.root.as_ref() else {
            return;
        };
        let target = if item.root_loader {
            root.clone()
        } else {
            root.join(self.game.mods_folder())
        };
        let manifest = match self.manifest_dir(item.root_loader) {
            Ok(path) => path,
            Err(error) => {
                self.status = format!("Could not locate install manifest: {error:#}");
                return;
            }
        };
        match core::uninstall_mod(
            root,
            &target,
            &item.dll_name,
            Some(&manifest),
            item.ini_path.as_deref(),
        ) {
            Ok(removed) => {
                self.updates.remove(&item.dll_name.to_lowercase());
                self.latest_mods.remove(&item.dll_name.to_lowercase());
                self.prefs.mod_overrides.remove(&mod_override_key(
                    root,
                    self.game.clone(),
                    &item.dll_name,
                ));
                if let Err(error) = self.prefs.save() {
                    self.status =
                        format!("Removed the mod, but could not save preferences: {error:#}");
                } else {
                    self.status = format!(
                        "Removed {}.",
                        removed
                            .iter()
                            .map(|path| path.file_name().unwrap_or_default().to_string_lossy())
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                }
                self.selected_dll = None;
                self.refresh_all();
            }
            Err(error) => self.status = format!("Could not uninstall mod: {error:#}"),
        }
    }

    fn update_app_link(&mut self, link: &str) {
        if let Err(error) = open::that(link) {
            self.status = format!("Could not open link: {error}");
        }
    }

    fn request_mod_link(&mut self, slug: &str) {
        if self.installing || self.dialog.is_some() || self.pending_slug.is_some() {
            self.status = "Wait for the current mod request or installation to finish.".into();
            return;
        }
        self.change_game(Game::Fh2);
        if self.root.is_none() {
            self.status = "Connect your FH2 Azimuth folder, then open the link again.".into();
            return;
        }
        self.pending_slug = Some(slug.to_owned());
        self.open_pending_link();
    }

    fn draw_top(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette();
        let path_hint = self.translator.format(
            "Select the folder containing azimuth.exe and {p0}",
            &[self.game.mods_folder()],
        );
        let azimuth = self.t("Azimuth");
        let browse_label = self.t("Browse…");
        let connect_label = self.t("Connect");
        let (path, browse, connect) = installation_path_row(
            ui,
            &mut self.path_input,
            &path_hint,
            &azimuth,
            &browse_label,
            &connect_label,
        );
        if path.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
            self.connect_installation();
        }
        if browse.clicked()
            && let Some(path) = rfd::FileDialog::new().pick_folder()
        {
            self.path_input = path.display().to_string();
            self.connect_installation();
        }
        if connect.clicked() {
            self.connect_installation();
        }
        let settings_label = self.t("Settings");
        let theme = self.active_theme.clone();
        let settings = navigation_bar(
            ui,
            self.tab == Tab::Settings,
            &settings_label,
            palette,
            &theme,
            |ui| {
                ui.horizontal(|ui| {
                    for (tab, label) in [
                        (Tab::Installed, self.t("Installed Mods")),
                        (Tab::Shop, self.t("Mods Shop")),
                        (Tab::Plugins, self.t("Plugins")),
                        (Tab::Logs, self.t("Platform Log")),
                        (Tab::Help, self.t("How to?")),
                    ] {
                        let selected = self.tab == tab;
                        let response = navigation_tab(
                            ui,
                            &label,
                            selected,
                            tab != Tab::Shop
                                || (self.missing_plugin_game.is_none()
                                    && self.game.supports_shop()),
                            palette,
                            &self.active_theme,
                        );
                        if response.clicked() {
                            self.tab = tab;
                        }
                    }
                    let plugin_tabs: Vec<_> = self
                        .plugins
                        .loaded
                        .iter()
                        .flat_map(|plugin| {
                            plugin.contributions.tabs.iter().map(|tab| {
                                (
                                    plugin.metadata.id.clone(),
                                    tab.id.clone(),
                                    tab.label.clone(),
                                )
                            })
                        })
                        .collect();
                    for (plugin, id, label) in plugin_tabs {
                        let selected = self.tab == Tab::Plugin
                            && self.selected_plugin_tab.as_ref()
                                == Some(&(plugin.clone(), id.clone()));
                        if navigation_tab(ui, &label, selected, true, palette, &self.active_theme)
                            .clicked()
                        {
                            self.selected_plugin_tab = Some((plugin, id));
                            self.tab = Tab::Plugin;
                        }
                    }
                });
            },
        );
        if settings.clicked() {
            self.tab = Tab::Settings;
        }
        ui.separator();
    }

    fn draw_logs(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                self.log_path
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| self.t("No log selected")),
            );
            if ui.button(self.t("Refresh log")).clicked() {
                self.refresh_log();
            }
            if ui
                .add_enabled(
                    self.log_path.is_some(),
                    egui::Button::new(self.t("Copy log")),
                )
                .clicked()
            {
                if let Some(path) = &self.log_path {
                    match logs::read_log_for_copy(path) {
                        Ok(text) => {
                            ui.ctx().copy_text(text);
                            self.status = self.t("Log copied to clipboard.");
                        }
                        Err(error) => {
                            self.status = format!("Could not read platform log: {error:#}")
                        }
                    }
                }
            }
        });
        ui.add_space(6.0);
        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.log_text)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .desired_rows(34)
                        .interactive(false),
                );
            });
    }

    fn draw_help(&self, ui: &mut egui::Ui) {
        ui.heading(self.t("How to use Anthem Mod Manager"));
        ui.separator();
        egui::ScrollArea::vertical().show(ui, |ui| {
        for (heading, body) in [
            (
                "1. Connect your game",
                "Choose your game on Installed Mods, browse to the folder containing azimuth.exe and click Connect. Play starts the selected game directly; Open Azimuth opens the launcher.",
            ),
            (
                "2. Manage installed mods",
                "Select a mod to enable or disable it, edit its INI, check updates or uninstall it. Changes apply on the next game launch. Updates preserve INIs. Use Install loader for a missing platform and Update all for available updates.",
            ),
            (
                "3. Download mods",
                "Mods Shop is for FH2 only. Search or sort, select a mod, then download and install it. Continue replaces existing package files; Cancel leaves them untouched. Close the game before replacing files. Requirements show missing, disabled or outdated dependencies; click them to open their shop entry or website.",
            ),
            (
                "4. Open website links",
                "In Settings, register FH2Mods links for your Windows user. A link such as fh2mods://fh2mods.com/mods/tire-smoke-color selects FH2 and asks you to confirm installation. Register again after moving the EXE.",
            ),
            (
                "5. Troubleshooting and updates",
                "Last run and Platform Log show initialization status and errors. Startup checks the shop and mod/app updates. The app version is at bottom right. GitHub needs no account or CLI; clear cached checks in Settings if needed. Server retry delays still apply.",
            ),
        ] {
            ui.heading(self.t(heading));
            ui.label(self.t(body));
            ui.add_space(8.0);
        }
        });
    }

    fn draw_ini_editor(&mut self, context: &egui::Context) {
        let Some((path, text)) = self.edit_ini.as_mut() else {
            return;
        };
        let mut close = false;
        egui::Window::new(format!(
            "Edit {}",
            path.file_name().unwrap_or_default().to_string_lossy()
        ))
        .collapsible(false)
        .resizable(true)
        .default_size([760.0, 540.0])
        .show(context, |ui| {
            ui.label(format!(
                "Editing the existing INI in place: {}",
                path.display()
            ));
            draw_ini_text(ui, text);
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    close = true;
                }
                if ui.button("Save").clicked() {
                    match core::save_ini(path, text) {
                        Ok(()) => {
                            self.status = format!("Saved {}.", path.display());
                            close = true;
                        }
                        Err(error) => self.status = format!("Could not save INI: {error:#}"),
                    }
                }
            });
        });
        if close {
            self.edit_ini = None;
        }
    }

    fn handle_events(&mut self, context: &egui::Context) {
        self.drain_events(context);
        self.check_app_link_messages();
    }
}

fn draw_ini_text(
    ui: &mut egui::Ui,
    text: &mut String,
) -> egui::scroll_area::ScrollAreaOutput<egui::Response> {
    let height = (ui.available_height() - 48.0)
        .min(ui.ctx().screen_rect().height() - 160.0)
        .max(80.0);
    egui::ScrollArea::vertical()
        .id_salt("ini-editor-scroll")
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(text)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY)
                    .desired_rows(1),
            )
        })
}

fn background_clear_color(theme: &str, window_effect: Option<window_effect::Effect>) -> [f32; 4] {
    if theme == "custom"
        || theme.starts_with("plugin:")
        || window_effect.is_some_and(|effect| {
            effect != window_effect::Effect::None
                && effect == window_effect::Effect::for_theme(theme)
        })
    {
        [0.0, 0.0, 0.0, 0.0]
    } else if theme == "x360" {
        egui::Rgba::from(colors::Palette::for_theme("x360").bg).to_array()
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        background_clear_color(&self.active_theme, self.window_effect)
    }

    fn update(&mut self, context: &egui::Context, frame: &mut eframe::Frame) {
        let effect = window_effect::Effect::for_theme(&self.active_theme);
        if self.window_effect != Some(effect) {
            let previous = self.window_effect.unwrap_or(window_effect::Effect::None);
            let result = if effect != window_effect::Effect::None
                || previous != window_effect::Effect::None
            {
                window_effect::set_effect(frame, effect)
            } else {
                Ok(())
            };
            match result {
                Ok(()) => self.window_effect = Some(effect),
                Err(error) => {
                    self.status = format!("Could not change window transparency: {error:#}");
                    self.active_theme = previous.theme().into();
                    self.theme_choice.clone_from(&self.active_theme);
                    configure_theme_with_plugins(
                        context,
                        &self.active_theme,
                        &self.prefs.custom_theme,
                        &self.plugins.loaded,
                    );
                    self.window_effect = Some(previous);
                }
            }
        }
        if self.prefs.theme != self.active_theme {
            self.prefs.theme.clone_from(&self.active_theme);
            self.save_preferences();
        }
        let palette = self.palette();
        self.last_context = Some(context.clone());
        self.handle_events(context);
        self.advance_cover_animation(context);
        if self.installing && context.input(|input| input.viewport().close_requested()) {
            context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.status =
                "Wait for the current installation to finish before closing the app.".into();
        }
        if self.active_theme == "frutiger_aero" {
            paint_aero_background(
                &context.layer_painter(egui::LayerId::background()),
                context.screen_rect(),
            );
        } else if self.active_theme == "x360" {
            paint_x360_background(
                &context.layer_painter(egui::LayerId::background()),
                context.screen_rect(),
            );
        }
        egui::TopBottomPanel::bottom("status-bar")
            .frame(
                egui::Frame::new()
                    .fill(
                        if matches!(self.active_theme.as_str(), "x360" | "frutiger_aero") {
                            Color32::TRANSPARENT
                        } else {
                            palette.bg
                        },
                    )
                    .inner_margin(egui::Margin::symmetric(8, 4)),
            )
            .show(context, |ui| {
                let busy = self.active_workers.load(Ordering::Acquire) > 0
                    || !self.cover_pending.is_empty();
                if busy {
                    context.request_repaint_after(Duration::from_millis(250));
                }
                let status = status_text(&self.status, busy, context.input(|input| input.time));
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 125.0).max(0.0);
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(width, 18.0), egui::Sense::hover());
                    let font = egui::TextStyle::Body.resolve(ui.style());
                    let color = if busy { palette.accent } else { palette.dim };
                    let (message, dots) = if busy {
                        (
                            &status[..status.len() - 4],
                            Some(&status[status.len() - 3..]),
                        )
                    } else {
                        (status.as_str(), None)
                    };
                    let message_width = ui
                        .painter()
                        .layout_no_wrap(message.to_owned(), font.clone(), color)
                        .size()
                        .x;
                    let indicator_x = (rect.left() + message_width + 5.0)
                        .min((rect.right() - 24.0).max(rect.left()));
                    let clip = if busy {
                        egui::Rect::from_min_max(rect.min, egui::pos2(indicator_x, rect.bottom()))
                    } else {
                        rect
                    };
                    ui.painter().with_clip_rect(clip).text(
                        rect.left_center(),
                        egui::Align2::LEFT_CENTER,
                        message,
                        font.clone(),
                        color,
                    );
                    if let Some(dots) = dots {
                        ui.painter().with_clip_rect(rect).text(
                            egui::pos2(indicator_x, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            dots,
                            font,
                            color,
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(format!("v{APP_VERSION}")).color(palette.dim));
                    });
                });
            });
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(
                        if matches!(self.active_theme.as_str(), "x360" | "frutiger_aero") {
                            Color32::TRANSPARENT
                        } else {
                            palette.bg
                        },
                    )
                    .inner_margin(12.0),
            )
            .show(context, |ui| {
                self.draw_top(ui);
                match self.tab {
                    Tab::Installed => self.draw_installed(ui),
                    Tab::Shop => self.draw_shop(ui),
                    Tab::Plugins => self.draw_plugins(ui),
                    Tab::Plugin => self.draw_plugin_tab(ui),
                    Tab::Logs => self.draw_logs(ui),
                    Tab::Settings => self.draw_settings(ui),
                    Tab::Help => self.draw_help(ui),
                }
            });
        self.draw_ini_editor(context);
        let translator = &self.translator;
        if let Some(report) = &mut self.bug_report {
            let mut open = true;
            let mut open_fh2mods_issue = false;
            let mut open_github_issue = false;
            egui::Window::new(translator.translate("Review bug report"))
                .open(&mut open)
                .default_size([760.0, 560.0])
                .resizable(true)
                .show(context, |ui| {
                    ui.label(translator.translate("Review and remove sensitive information before copying. Logs are not sent automatically."));
                    egui::ScrollArea::vertical().max_height(430.0).show(ui, |ui| {
                        ui.add(egui::TextEdit::multiline(&mut report.body).desired_width(f32::INFINITY).desired_rows(22));
                    });
                    ui.horizontal_wrapped(|ui| {
                        let fh2mods_label = if report.fh2mods_issue_url.is_some() {
                            "Copy report and open FH2Mods issue"
                        } else {
                            "Copy report and open GitHub issue (FH2Mods unavailable)"
                        };
                        if ui
                            .add(egui::Button::new(translator.translate(fh2mods_label)).fill(palette.accent))
                            .clicked()
                        {
                            context.copy_text(report.body.clone());
                            open_fh2mods_issue = true;
                        }
                        if ui.button(translator.translate("Copy report and open GitHub issue")).clicked() {
                            context.copy_text(report.body.clone());
                            open_github_issue = true;
                        }
                    });
                });
            if open_fh2mods_issue {
                let (url, destination) = if let Some(url) = &report.fh2mods_issue_url {
                    (url.clone(), "FH2Mods".to_owned())
                } else {
                    (
                        format!(
                            "https://github.com/{}/issues/new?labels=bug",
                            report.repository
                        ),
                        translator.translate("GitHub fallback"),
                    )
                };
                if let Err(error) = open::that(url) {
                    self.status = translator.format(
                        "Report copied, but could not open {p0}: {p1}",
                        &[&destination, &error.to_string()],
                    );
                } else {
                    self.status = translator.format(
                        "Report copied. Paste and review it in the {p0} issue form.",
                        &[&destination],
                    );
                }
            }
            if open_github_issue {
                let url = format!(
                    "https://github.com/{}/issues/new?labels=bug",
                    report.repository
                );
                if let Err(error) = open::that(url) {
                    self.status = translator.format(
                        "Report copied, but could not open {p0}: {p1}",
                        &["GitHub", &error.to_string()],
                    );
                } else {
                    self.status = translator.format(
                        "Report copied. Paste and review it in the {p0} issue form.",
                        &["GitHub"],
                    );
                }
            }
            if !open {
                self.bug_report = None;
            }
        }
        if self.show_license {
            egui::Window::new(self.t("License"))
                .open(&mut self.show_license)
                .default_size([640.0, 440.0])
                .show(context, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.label(include_str!("../LICENSE"));
                    });
                });
        }
        self.draw_profiles(context);
        self.update_dialog();
        self.draw_profile_install_summary(context);
    }
}

fn paint_x360_background(painter: &egui::Painter, rect: egui::Rect) {
    let color_at = |y: f32| {
        let t = ((y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
        let gray = (140.0 + 70.0 * t) as u8;
        Color32::from_rgb(gray, gray.saturating_add(2), gray.saturating_add(1))
    };
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), color_at(rect.top()));
    mesh.colored_vertex(rect.right_top(), color_at(rect.top()));
    mesh.colored_vertex(rect.right_bottom(), color_at(rect.bottom()));
    mesh.colored_vertex(rect.left_bottom(), color_at(rect.bottom()));
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

fn paint_aero_background(painter: &egui::Painter, rect: egui::Rect) {
    let color_at = |y: f32| {
        let t = ((y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0);
        Color32::from_rgba_unmultiplied(
            (53.0 + 122.0 * t) as u8,
            (141.0 + 87.0 * t) as u8,
            (163.0 + 58.0 * t) as u8,
            (165.0 - 40.0 * t) as u8,
        )
    };
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), color_at(rect.top()));
    mesh.colored_vertex(rect.right_top(), color_at(rect.top()));
    mesh.colored_vertex(rect.right_bottom(), color_at(rect.bottom()));
    mesh.colored_vertex(rect.left_bottom(), color_at(rect.bottom()));
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));

    let shine = egui::Rect::from_min_max(
        rect.min,
        egui::pos2(rect.right(), (rect.top() + 110.0).min(rect.bottom())),
    );
    if shine.is_positive() {
        paint_aero_gradient(
            painter,
            shine,
            Color32::from_white_alpha(70),
            Color32::TRANSPARENT,
        );
    }
}

fn paint_aero_gradient(painter: &egui::Painter, rect: egui::Rect, top: Color32, bottom: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

fn paint_aero_panel(ui: &egui::Ui, rect: egui::Rect) {
    let rect = rect.shrink(1.0);
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        7.0,
        Color32::from_rgba_unmultiplied(218, 241, 245, 170),
    );
    let shine = egui::Rect::from_min_max(
        rect.min + egui::vec2(4.0, 2.0),
        egui::pos2(
            rect.right() - 4.0,
            (rect.top() + 55.0).min(rect.bottom() - 2.0),
        ),
    );
    if shine.is_positive() {
        painter.rect_filled(shine, 7.0, Color32::from_white_alpha(35));
    }
    painter.rect_stroke(
        rect,
        7.0,
        egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(66, 131, 151, 190)),
        egui::StrokeKind::Inside,
    );
}

fn prepare_local_install(
    path: &Path,
    root: PathBuf,
    game: Game,
    manifest_dir: PathBuf,
) -> Result<PendingLocalInstall> {
    const LIMIT: u64 = core::PACKAGE_DOWNLOAD_LIMIT;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .context("The dropped filename is not valid Unicode")?
        .to_owned();
    let kind = match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("dll") => LocalPackageKind::Dll(name.clone()),
        Some("zip") => LocalPackageKind::Zip,
        _ => anyhow::bail!("Only DLL and ZIP files can be installed."),
    };
    let mut input =
        fs::File::open(path).with_context(|| format!("Could not open {}", path.display()))?;
    anyhow::ensure!(
        input.metadata()?.is_file(),
        "The dropped item is not a file."
    );
    let mut snapshot = tempfile::tempfile().context("Could not create temporary package file")?;
    let copied = std::io::copy(&mut (&mut input).take(LIMIT + 1), &mut snapshot)?;
    anyhow::ensure!(
        copied <= LIMIT,
        "The dropped file exceeds the 512 MiB per-package limit."
    );
    snapshot.flush()?;
    let target_dir = root.join(game.mods_folder());
    core::validate_installation_directory(&root, &target_dir)?;
    let conflicts = match &kind {
        LocalPackageKind::Dll(dll) => core::local_dll_conflicts(&target_dir, dll)?,
        LocalPackageKind::Zip => core::archive_conflicts_file(
            &mut snapshot,
            &target_dir,
            None,
            false,
            game.mods_folder(),
        )?,
    };
    Ok(PendingLocalInstall {
        source: Arc::new(Mutex::new(snapshot)),
        name,
        kind,
        root,
        game,
        target_dir,
        manifest_dir,
        conflicts,
    })
}

#[cfg(windows)]
fn file_drag_position(context: &egui::Context) -> Result<egui::Pos2> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut cursor = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut cursor) } == 0 {
        return Err(std::io::Error::last_os_error()).context("GetCursorPos failed");
    }
    let inner = context
        .input(|input| input.viewport().inner_rect)
        .context("The window position is unavailable")?;
    Ok(drop_position_in_window(
        egui::pos2(cursor.x as f32, cursor.y as f32),
        inner,
        context.pixels_per_point(),
    ))
}

fn drop_position_in_window(
    cursor: egui::Pos2,
    inner: egui::Rect,
    pixels_per_point: f32,
) -> egui::Pos2 {
    egui::pos2(
        cursor.x / pixels_per_point - inner.min.x,
        cursor.y / pixels_per_point - inner.min.y,
    )
}

#[cfg(not(windows))]
fn file_drag_position(context: &egui::Context) -> Result<egui::Pos2> {
    context
        .pointer_hover_pos()
        .context("The pointer position is unavailable")
}

#[cfg(windows)]
fn default_font_definitions() -> Result<egui::FontDefinitions> {
    let fonts_dir =
        PathBuf::from(std::env::var_os("WINDIR").context("WINDIR is not set")?).join("Fonts");
    let mut definitions = egui::FontDefinitions::default();
    for (name, candidates) in [
        ("chinese", &["msyh.ttc", "simsun.ttc"][..]),
        ("symbols", &["seguisym.ttf"][..]),
    ] {
        let mut found = None;
        for candidate in candidates {
            let path = fonts_dir.join(candidate);
            match fs::read(&path) {
                Ok(bytes) => {
                    found = Some(bytes);
                    break;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("Could not read {}", path.display()));
                }
            }
        }
        let bytes = found.with_context(|| format!("No system {name} font is installed"))?;
        definitions
            .font_data
            .insert(name.to_owned(), egui::FontData::from_owned(bytes).into());
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            definitions
                .families
                .entry(family)
                .or_default()
                .push(name.to_owned());
        }
    }
    Ok(definitions)
}

#[cfg(not(windows))]
fn default_font_definitions() -> Result<egui::FontDefinitions> {
    Ok(egui::FontDefinitions::default())
}

fn configure_fonts(context: &egui::Context) -> Result<()> {
    context.set_fonts(default_font_definitions()?);
    Ok(())
}

fn configure_fonts_with_plugins(
    context: &egui::Context,
    selection: &str,
    plugins: &[crate::plugins::Plugin],
) -> Result<()> {
    let mut definitions = default_font_definitions()?;
    if selection != "default" {
        let (plugin, font) = crate::plugins::find_font(plugins, selection)
            .context("The selected plugin font is not loaded")?;
        if let Some(builtin) = &font.builtin {
            let source = match builtin.as_str() {
                "proportional" => egui::FontFamily::Proportional,
                "monospace" => egui::FontFamily::Monospace,
                _ => anyhow::bail!("Unknown builtin font family {builtin}"),
            };
            let family = definitions
                .families
                .get(&source)
                .cloned()
                .context("Builtin font family is unavailable")?;
            definitions
                .families
                .insert(egui::FontFamily::Proportional, family);
        } else {
            let file = font.file.as_ref().context("Plugin font has no file")?;
            let relative = std::path::Path::new(file);
            anyhow::ensure!(
                !relative.as_os_str().is_empty()
                    && relative
                        .components()
                        .all(|part| matches!(part, std::path::Component::Normal(_))),
                "Plugin font path must be relative to the plugin folder"
            );
            let directory = plugin
                .directory
                .canonicalize()
                .context("Could not resolve plugin folder")?;
            let path = directory
                .join(relative)
                .canonicalize()
                .context("Could not resolve plugin font")?;
            anyhow::ensure!(
                path.starts_with(&directory),
                "Plugin font resolves outside its folder"
            );
            let metadata = fs::metadata(&path).context("Could not inspect plugin font")?;
            anyhow::ensure!(
                metadata.is_file() && metadata.len() <= 32 * 1024 * 1024,
                "Plugin font must be a file of at most 32 MiB"
            );
            let mut data = Vec::new();
            fs::File::open(&path)
                .context("Could not open plugin font")?
                .take(32 * 1024 * 1024 + 1)
                .read_to_end(&mut data)
                .context("Could not read plugin font")?;
            anyhow::ensure!(data.len() <= 32 * 1024 * 1024, "Plugin font exceeds 32 MiB");
            ab_glyph::FontRef::try_from_slice(&data)
                .map_err(|_| anyhow::anyhow!("Plugin font is invalid"))?;
            let name = "selected-plugin-font".to_owned();
            definitions
                .font_data
                .insert(name.clone(), egui::FontData::from_owned(data).into());
            definitions
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, name);
        }
    }
    context.set_fonts(definitions);
    Ok(())
}

fn initialize_theme(context: &egui::Context, saved: &str, custom: &CustomTheme) -> String {
    let theme = match saved {
        "default" | "rusty" | "steam2003" | "xone" | "x360" | "acrylic" | "frutiger_aero"
        | "custom" => saved,
        _ => "fh2mods",
    };
    configure_selected_theme(context, theme, custom);
    theme.to_owned()
}

fn configure_selected_theme(context: &egui::Context, name: &str, custom: &CustomTheme) {
    if name == "custom" {
        let light = colors::Palette::custom_background_is_light(custom);
        configure_theme_palette(context, name, colors::Palette::for_custom(custom), light);
    } else {
        configure_theme(context, name);
    }
}

fn configure_theme_with_plugins(
    context: &egui::Context,
    name: &str,
    custom: &CustomTheme,
    plugins: &[crate::plugins::Plugin],
) {
    if let Some(theme) = crate::plugins::find_theme(plugins, name) {
        let palette = colors::Palette::for_custom(&theme.colors);
        configure_theme_palette(
            context,
            "custom",
            palette,
            colors::Palette::custom_background_is_light(&theme.colors),
        );
        let mut style = (*context.style()).clone();
        match theme.layout {
            crate::plugins::ThemeLayout::Standard => {}
            crate::plugins::ThemeLayout::Compact => {
                style.spacing.item_spacing = egui::vec2(4.0, 4.0);
                style.spacing.button_padding = egui::vec2(8.0, 4.0);
                style.spacing.interact_size.y = 28.0;
            }
            crate::plugins::ThemeLayout::Spacious => {
                style.spacing.item_spacing = egui::vec2(12.0, 12.0);
                style.spacing.button_padding = egui::vec2(16.0, 9.0);
                style.spacing.interact_size.y = 40.0;
            }
        }
        context.set_style(style);
    } else {
        configure_selected_theme(context, name, custom);
    }
}

fn translator_with_plugins(
    language: &str,
    plugins: &[crate::plugins::Plugin],
) -> Result<Translator> {
    if language.starts_with("plugin:") {
        let language_data = crate::plugins::find_language(plugins, language)
            .context("The selected plugin language is not loaded")?;
        Translator::for_plugin(language, &language_data.translations)
    } else {
        Translator::new(language)
    }
}

fn configure_theme(context: &egui::Context, name: &str) {
    let palette = colors::Palette::for_theme(name);
    configure_theme_palette(
        context,
        name,
        palette,
        matches!(name, "x360" | "frutiger_aero"),
    );
}

fn configure_theme_palette(
    context: &egui::Context,
    name: &str,
    palette: colors::Palette,
    light: bool,
) {
    let mut visuals = if light {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    visuals.window_fill = palette.bg;
    visuals.panel_fill = palette.bg;
    visuals.extreme_bg_color = palette.editor;
    visuals.faint_bg_color = palette.panel;
    visuals.window_stroke = egui::Stroke::new(1.0_f32, palette.border);
    visuals.widgets.noninteractive.fg_stroke.color = palette.fg;
    visuals.widgets.noninteractive.bg_fill = palette.bg;
    visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, palette.border);
    visuals.widgets.inactive.fg_stroke.color = palette.fg;
    visuals.widgets.inactive.bg_fill = if name == "fh2mods" {
        Color32::from_rgb(21, 30, 41)
    } else {
        palette.panel
    };
    visuals.widgets.inactive.weak_bg_fill = visuals.widgets.inactive.bg_fill;
    visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, palette.border);
    visuals.widgets.hovered.fg_stroke.color = palette.fg;
    visuals.widgets.hovered.bg_fill = palette.panel.gamma_multiply(1.18);
    visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0_f32, palette.accent);
    visuals.widgets.active.fg_stroke.color = palette.fg;
    visuals.widgets.active.bg_fill = palette.select;
    visuals.widgets.active.bg_stroke = egui::Stroke::new(1.0_f32, palette.accent);
    visuals.widgets.open.fg_stroke.color = palette.fg;
    visuals.widgets.open.bg_fill = palette.panel;
    visuals.selection.bg_fill = palette.select;
    visuals.hyperlink_color = palette.accent;
    if name == "custom" {
        visuals.selection.stroke.color = palette.fg;
        visuals.warn_fg_color = palette.orange;
        visuals.error_fg_color = palette.red;
    }
    let mut style = (*context.style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 7.0);
    style.spacing.interact_size.y = 34.0;
    for widget in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.corner_radius = egui::CornerRadius::same(match name {
            "steam2003" | "xone" | "x360" => 1,
            "default" | "rusty" => 5,
            _ => 9,
        });
    }
    style.visuals = visuals;
    context.set_style(style);
}

fn split_rect(
    ui: &mut egui::Ui,
    id: &str,
    rect: egui::Rect,
    default_fraction: f32,
    left_min: f32,
    right_min: f32,
    color: Color32,
) -> (egui::Rect, egui::Rect) {
    let id = ui.make_persistent_id(id);
    let mut fraction = ui
        .ctx()
        .data_mut(|data| data.get_temp::<f32>(id).unwrap_or(default_fraction));
    let width = rect.width().max(1.0);
    let min = (left_min / width).min(0.5);
    let max = (1.0 - right_min / width).max(min);
    fraction = fraction.clamp(min, max);
    let x = rect.left() + width * fraction;
    let handle = egui::Rect::from_min_max(
        egui::pos2(x - 3.0, rect.top()),
        egui::pos2(x + 3.0, rect.bottom()),
    );
    let response = ui.interact(handle, id, egui::Sense::drag());
    if response.dragged() {
        fraction = (fraction + response.drag_delta().x / width).clamp(min, max);
        ui.ctx().data_mut(|data| data.insert_temp(id, fraction));
    }
    let x = rect.left() + width * fraction;
    ui.painter().rect_filled(
        egui::Rect::from_min_max(
            egui::pos2(x - 2.0, rect.top()),
            egui::pos2(x + 2.0, rect.bottom()),
        ),
        0.0,
        color,
    );
    if response.hovered() || response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    (
        egui::Rect::from_min_max(rect.min, egui::pos2(x - 5.0, rect.bottom())),
        egui::Rect::from_min_max(egui::pos2(x + 5.0, rect.top()), rect.max),
    )
}

fn pane_ui(ui: &mut egui::Ui, rect: egui::Rect) -> egui::Ui {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_clip_rect(
        rect.expand(ui.visuals().clip_rect_margin)
            .intersect(ui.clip_rect()),
    );
    child
}

fn table_row(
    ui: &mut egui::Ui,
    widths: &[f32],
    cells: &[(&str, Color32)],
    selected: bool,
    header: bool,
    striped: bool,
    palette: colors::Palette,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(widths.iter().sum(), if header { 37.0 } else { 29.0 }),
        egui::Sense::click(),
    );
    if selected {
        ui.painter().rect_filled(rect, 0.0, palette.select);
    } else if response.hovered() && !header {
        ui.painter().rect_filled(rect, 0.0, palette.panel);
    } else if striped && !header {
        ui.painter().rect_filled(rect, 0.0, palette.stripe);
    }
    ui.painter().line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        egui::Stroke::new(0.5_f32, palette.border.gamma_multiply(0.5)),
    );
    let mut x = rect.left();
    for (width, (text, color)) in widths.iter().zip(cells) {
        let cell =
            egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(*width, rect.height()));
        ui.painter()
            .with_clip_rect(cell.shrink2(egui::vec2(4.0, 0.0)))
            .text(
                if header {
                    cell.center()
                } else {
                    egui::pos2(cell.left() + 6.0, cell.center().y)
                },
                if header {
                    egui::Align2::CENTER_CENTER
                } else {
                    egui::Align2::LEFT_CENTER
                },
                text,
                egui::TextStyle::Body.resolve(ui.style()),
                *color,
            );
        x += width;
    }
    response
}

fn table_selection(
    ui: &mut egui::Ui,
    response: &egui::Response,
    key: &str,
    previous: Option<&str>,
    next: Option<&str>,
    focus_id: egui::Id,
) -> Option<String> {
    let pending = ui.ctx().data_mut(|data| data.get_temp::<String>(focus_id));
    if pending.as_deref() == Some(key) {
        response.request_focus();
        response.scroll_to_me(None);
        ui.ctx().data_mut(|data| data.remove::<String>(focus_id));
        return None;
    }
    if response.clicked() {
        response.request_focus();
        ui.ctx().request_repaint();
        return Some(key.to_owned());
    }
    if response.has_focus() {
        ui.ctx().memory_mut(|memory| {
            memory.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    vertical_arrows: true,
                    ..Default::default()
                },
            );
        });
        let target = ui.input(|input| {
            if input.key_pressed(egui::Key::ArrowDown) {
                next
            } else if input.key_pressed(egui::Key::ArrowUp) {
                previous
            } else {
                None
            }
        });
        if let Some(target) = target {
            ui.ctx()
                .data_mut(|data| data.insert_temp(focus_id, target.to_owned()));
            ui.ctx().request_repaint();
            return Some(target.to_owned());
        }
    }
    None
}

fn load_texture(
    context: &egui::Context,
    name: &str,
    pixels: Vec<u8>,
    width: usize,
    height: usize,
) -> TextureHandle {
    let image = egui::ColorImage::from_rgba_unmultiplied([width, height], &pixels);
    context.load_texture(name, image, egui::TextureOptions::LINEAR)
}

fn decode_cover(bytes: &[u8]) -> Result<DecodedCover> {
    use std::io::Cursor;
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_COVER_DIMENSION);
    limits.max_image_height = Some(MAX_COVER_DIMENSION);
    limits.max_alloc = Some(MAX_COVER_CACHE_BYTES as u64);
    reader.limits(limits);
    let rgba = reader.decode()?.to_rgba8();
    let decoded_bytes = rgba.as_raw().len();
    anyhow::ensure!(
        decoded_bytes <= MAX_COVER_CACHE_BYTES,
        "Decoded cover exceeds the 64 MiB cache limit."
    );
    let (width, height) = rgba.dimensions();
    Ok(DecodedCover {
        first: egui::ColorImage::from_rgba_unmultiplied(
            [width as usize, height as usize],
            rgba.as_raw(),
        ),
        animation: None,
        decoded_bytes,
    })
}

fn decode_thumbnail(bytes: &[u8]) -> Result<egui::ColorImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_COVER_DIMENSION);
    limits.max_image_height = Some(MAX_COVER_DIMENSION);
    limits.max_alloc = Some(MAX_COVER_CACHE_BYTES as u64);
    reader.limits(limits);
    let image = reader
        .decode()?
        .thumbnail(THUMBNAIL_DIMENSION, THUMBNAIL_DIMENSION)
        .to_rgba8();
    let (width, height) = image.dimensions();
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        [width as usize, height as usize],
        image.as_raw(),
    ))
}

fn stream_gif_cover(
    bytes: Vec<u8>,
    url: &str,
    sender: &Sender<UiEvent>,
    context: &egui::Context,
) -> Result<()> {
    use image::{AnimationDecoder, ImageDecoder};
    use std::io::Cursor;
    let (frames_tx, frames_rx) = mpsc::sync_channel(2);
    let mut first_receiver = Some(frames_rx);
    loop {
        let mut decoder = image::codecs::gif::GifDecoder::new(Cursor::new(&bytes))?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(MAX_COVER_DIMENSION);
        limits.max_image_height = Some(MAX_COVER_DIMENSION);
        limits.max_alloc = Some(MAX_COVER_CACHE_BYTES as u64);
        decoder.set_limits(limits)?;
        let mut count = 0;
        for frame in decoder.into_frames() {
            count += 1;
            anyhow::ensure!(
                count <= MAX_COVER_FRAMES,
                "GIF cover exceeds the {MAX_COVER_FRAMES}-frame limit."
            );
            let frame = frame?;
            let (numerator, denominator) = frame.delay().numer_denom_ms();
            let delay = Duration::from_millis(u64::from(numerator) / u64::from(denominator.max(1)))
                .max(Duration::from_millis(20));
            let rgba = frame.into_buffer();
            let (width, height) = rgba.dimensions();
            let scale = (ANIMATED_COVER_DIMENSION as f32 / width.max(height) as f32).min(1.0);
            let target = (
                ((width as f32 * scale).round() as u32).max(1),
                ((height as f32 * scale).round() as u32).max(1),
            );
            let rgba = if (width, height) == target {
                rgba
            } else {
                image::imageops::resize(
                    &rgba,
                    target.0,
                    target.1,
                    image::imageops::FilterType::Triangle,
                )
            };
            let (width, height) = rgba.dimensions();
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [width as usize, height as usize],
                rgba.as_raw(),
            );
            if let Some(receiver) = first_receiver.take() {
                let decoded_bytes = bytes.len().saturating_add(image.pixels.len() * 4 * 4);
                anyhow::ensure!(
                    decoded_bytes <= MAX_COVER_CACHE_BYTES,
                    "GIF cover exceeds the animation cache limit."
                );
                if sender
                    .send(UiEvent::Cover {
                        url: url.to_owned(),
                        data: Ok(DecodedCover {
                            first: image,
                            animation: Some((delay, receiver)),
                            decoded_bytes,
                        }),
                    })
                    .is_err()
                {
                    return Ok(());
                }
                context.request_repaint();
            } else if frames_tx.send(AnimationFrame { image, delay }).is_err() {
                return Ok(());
            }
        }
        anyhow::ensure!(count > 0, "Cover image contains no frames.");
    }
}

fn date_key(value: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(&value.replace('Z', "+00:00"))
        .ok()
        .map(|date| date.timestamp())
}

#[cfg(test)]
mod cover_tests {
    use super::*;
    use image::codecs::gif::GifEncoder;
    use image::{Delay, Frame, ImageEncoder, Rgba, RgbaImage};

    #[test]
    fn thumbnail_decoding_is_bounded_and_accepts_animated_covers() {
        let frame = RgbaImage::from_pixel(800, 400, Rgba([10, 20, 30, 255]));
        let mut bytes = Vec::new();
        GifEncoder::new(&mut bytes)
            .encode_frames(
                (0..2).map(|_| {
                    Frame::from_parts(frame.clone(), 0, 0, Delay::from_numer_denom_ms(30, 1))
                }),
            )
            .unwrap();
        let thumbnail = decode_thumbnail(&bytes).unwrap();
        assert_eq!(thumbnail.size, [256, 128]);
        assert!(decode_thumbnail(b"invalid image").is_err());
    }

    #[test]
    fn cover_decoder_preserves_animated_gif_frames_and_delays() {
        let frames = [
            Frame::from_parts(
                RgbaImage::from_pixel(2, 2, Rgba([255, 0, 0, 255])),
                0,
                0,
                Delay::from_numer_denom_ms(40, 1),
            ),
            Frame::from_parts(
                RgbaImage::from_pixel(2, 2, Rgba([0, 0, 255, 255])),
                0,
                0,
                Delay::from_numer_denom_ms(70, 1),
            ),
        ];
        let mut bytes = Vec::new();
        GifEncoder::new(&mut bytes).encode_frames(frames).unwrap();

        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            stream_gif_cover(bytes, "test", &tx, &egui::Context::default()).unwrap();
        });
        let UiEvent::Cover {
            data: Ok(decoded), ..
        } = rx.recv_timeout(Duration::from_secs(5)).unwrap()
        else {
            panic!("missing GIF");
        };
        assert_eq!(decoded.first.size, [2, 2]);
        let (delay, frames) = decoded.animation.unwrap();
        assert_eq!(delay, Duration::from_millis(40));
        assert_eq!(
            frames.recv_timeout(Duration::from_secs(5)).unwrap().delay,
            Duration::from_millis(70)
        );
        assert_eq!(
            frames.recv_timeout(Duration::from_secs(5)).unwrap().delay,
            Duration::from_millis(40)
        );
        drop(frames);
        worker.join().unwrap();
    }

    #[test]
    fn long_animation_keeps_resolution_and_uses_bounded_memory() {
        let frame = RgbaImage::from_pixel(320, 180, Rgba([10, 20, 30, 255]));
        let mut bytes = Vec::new();
        GifEncoder::new(&mut bytes)
            .encode_frames(
                (0..130).map(|_| {
                    Frame::from_parts(frame.clone(), 0, 0, Delay::from_numer_denom_ms(30, 1))
                }),
            )
            .unwrap();
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            stream_gif_cover(bytes, "test", &tx, &egui::Context::default()).unwrap();
        });
        let UiEvent::Cover {
            data: Ok(decoded), ..
        } = rx.recv_timeout(Duration::from_secs(5)).unwrap()
        else {
            panic!("missing GIF");
        };
        assert_eq!(decoded.first.size, [320, 180]);
        assert!(decoded.decoded_bytes <= MAX_COVER_CACHE_BYTES);
        drop(decoded);
        worker.join().unwrap();
    }

    #[test]
    fn decodes_webp_cover() {
        let mut bytes = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut bytes)
            .write_image(&[255, 0, 0, 255], 1, 1, image::ExtendedColorType::Rgba8)
            .unwrap();
        let decoded = decode_cover(&bytes).unwrap();
        assert_eq!(decoded.first.size, [1, 1]);
    }

    #[cfg(windows)]
    #[test]
    fn windows_fonts_render_chinese_and_checkmarks() {
        let fonts = PathBuf::from(std::env::var_os("WINDIR").unwrap()).join("Fonts");
        if !(fonts.join("msyh.ttc").exists() || fonts.join("simsun.ttc").exists())
            || !fonts.join("seguisym.ttf").exists()
        {
            eprintln!("Skipping: Chinese or symbol system font is not installed");
            return;
        }
        let context = egui::Context::default();
        configure_fonts(&context).unwrap();
        let _ = context.run(egui::RawInput::default(), |ctx| {
            ctx.fonts(|fonts| {
                let font = egui::FontId::proportional(14.0);
                assert!(fonts.has_glyphs(&font, "中文"));
                assert!(fonts.has_glyphs(&font, "✓"));
                assert!(fonts.has_glyphs(&font, "Русский Українська"));
            });
        });
    }
}

fn should_apply_saved_name(current: &str, dll_name: &str, saved: &str) -> bool {
    !saved.is_empty()
        && current
            == Path::new(dll_name)
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
}

fn match_catalog<'a>(
    catalog: &'a [CatalogMod],
    item: &InstalledMod,
    game: Game,
) -> Option<&'a CatalogMod> {
    let matches: Vec<_> = catalog
        .iter()
        .filter(|candidate| {
            candidate.supports_game(game.clone())
                && ((!item.repository.is_empty()
                    && github::same_repository(&candidate.repository, &item.repository))
                    || (candidate.dll_name.eq_ignore_ascii_case(&item.dll_name)
                        && !candidate.dll_name.is_empty())
                    || candidate.name.eq_ignore_ascii_case(&item.name))
        })
        .collect();
    if matches.len() == 1 {
        Some(matches[0])
    } else {
        None
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn installed_catalog_matching_is_scoped_to_selected_game() {
        let catalog = [
            CatalogMod {
                name: "Shared".into(),
                slug: "fh2-entry".into(),
                ..Default::default()
            },
            CatalogMod {
                name: "Shared".into(),
                slug: "fh3-record-entry".into(),
                games: Some(vec!["fh3".into()]),
                ..Default::default()
            },
        ];
        let installed = InstalledMod {
            name: "Shared".into(),
            ..Default::default()
        };
        assert_eq!(
            match_catalog(&catalog, &installed, Game::Fh2).unwrap().slug,
            "fh2-entry"
        );
        assert_eq!(
            match_catalog(&catalog, &installed, Game::Fh3).unwrap().slug,
            "fh3-record-entry"
        );
        assert!(catalog_requirements(&Game::Fh3, "fh3-record-entry").is_err());
    }

    #[test]
    fn translated_top_bar_buttons_and_settings_fit_and_are_clickable() {
        for (code, _) in crate::settings::LANGUAGES {
            for width in [920.0, 1150.0] {
                let context = egui::Context::default();
                configure_theme(&context, "fh2mods");
                configure_fonts(&context).unwrap();
                let translator = Translator::new(code).unwrap();
                let path_rect = std::cell::Cell::new(egui::Rect::NOTHING);
                let browse_rect = std::cell::Cell::new(egui::Rect::NOTHING);
                let connect_rect = std::cell::Cell::new(egui::Rect::NOTHING);
                let gear_rect = std::cell::Cell::new(egui::Rect::NOTHING);
                let clicked = std::cell::Cell::new(false);
                let mut path = String::new();
                let mut draw = |ctx: &egui::Context| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let bounds = ui.max_rect();
                        let (path, browse, connect) = installation_path_row(
                            ui,
                            &mut path,
                            "",
                            &translator.translate("Azimuth"),
                            &translator.translate("Browse…"),
                            &translator.translate("Connect"),
                        );
                        path_rect.set(path.rect);
                        browse_rect.set(browse.rect);
                        connect_rect.set(connect.rect);
                        assert!(
                            bounds.contains_rect(path.rect),
                            "{code}: path {:?}",
                            path.rect
                        );
                        assert!(
                            bounds.contains_rect(browse.rect),
                            "{code}: browse {:?}",
                            browse.rect
                        );
                        assert!(
                            bounds.contains_rect(connect.rect),
                            "{code}: connect {:?}",
                            connect.rect
                        );
                        let gear = navigation_bar(
                            ui,
                            false,
                            &translator.translate("Settings"),
                            colors::Palette::for_theme("fh2mods"),
                            "fh2mods",
                            |ui| {
                                ui.horizontal(|ui| {
                                    for label in [
                                        "Installed Mods",
                                        "Mods Shop",
                                        "Plugins",
                                        "Platform Log",
                                        "How to?",
                                    ] {
                                        navigation_tab(
                                            ui,
                                            &translator.translate(label),
                                            false,
                                            true,
                                            colors::Palette::for_theme("fh2mods"),
                                            "fh2mods",
                                        );
                                    }
                                });
                            },
                        );
                        assert!(
                            bounds.contains_rect(gear.rect),
                            "{code}: gear {:?}",
                            gear.rect
                        );
                        gear_rect.set(gear.rect);
                        clicked.set(
                            clicked.get()
                                || browse.clicked()
                                || connect.clicked()
                                || gear.clicked(),
                        );
                    });
                };
                let input = |events| egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 600.0),
                    )),
                    events,
                    ..Default::default()
                };
                let _ = context.run(input(vec![]), &mut draw);
                assert!(path_rect.get().right() <= browse_rect.get().left());
                assert!(browse_rect.get().right() <= connect_rect.get().left());
                for position in [
                    browse_rect.get().center(),
                    connect_rect.get().center(),
                    gear_rect.get().center(),
                ] {
                    clicked.set(false);
                    let _ =
                        context.run(input(vec![egui::Event::PointerMoved(position)]), &mut draw);
                    for pressed in [true, false] {
                        let _ = context.run(
                            input(vec![egui::Event::PointerButton {
                                pos: position,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            }]),
                            &mut draw,
                        );
                    }
                    assert!(clicked.get(), "{code}: button at {position:?}");
                }
            }
        }
    }

    #[test]
    fn settings_gear_stays_at_right_and_works_when_tabs_overflow() {
        for (width, tab_count) in [(700.0, 3), (700.0, 12), (250.0, 12)] {
            let context = egui::Context::default();
            let selected = std::cell::Cell::new(false);
            let gear_rect = std::cell::Cell::new(egui::Rect::NOTHING);
            let tab_rect = std::cell::Cell::new(egui::Rect::NOTHING);
            let tabs_clip = std::cell::Cell::new(egui::Rect::NOTHING);
            let palette = colors::Palette::for_theme("fh2mods");
            let mut draw = |ctx: &egui::Context| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let right = ui.max_rect().right();
                    let gear =
                        navigation_bar(ui, selected.get(), "Settings", palette, "fh2mods", |ui| {
                            tabs_clip.set(ui.clip_rect());
                            ui.horizontal(|ui| {
                                for index in 0..tab_count {
                                    let tab = navigation_tab(
                                        ui,
                                        &format!("Tab {index}"),
                                        !selected.get() && index == 0,
                                        true,
                                        palette,
                                        "fh2mods",
                                    );
                                    if index == 0 {
                                        tab_rect.set(tab.rect);
                                        if tab.clicked() {
                                            selected.set(false);
                                        }
                                    }
                                }
                            });
                        });
                    assert!((gear.rect.right() - right).abs() < 1.0);
                    gear_rect.set(gear.rect);
                    if gear.clicked() {
                        selected.set(true);
                    }
                });
            };
            let input = |events| egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 300.0),
                )),
                events,
                ..Default::default()
            };
            let output = context.run(input(vec![]), &mut draw);
            assert!(output.shapes.iter().any(|shape| matches!(
                &shape.shape,
                egui::Shape::Path(path) if path.points.len() == 32 && path.stroke.color == egui::epaint::ColorMode::Solid(palette.dim)
            )));
            assert!(tabs_clip.get().right() <= gear_rect.get().left());
            for (position, expected) in [
                (gear_rect.get().center(), true),
                (tab_rect.get().center(), false),
            ] {
                let _ = context.run(input(vec![egui::Event::PointerMoved(position)]), &mut draw);
                for pressed in [true, false] {
                    let _ = context.run(
                        input(vec![egui::Event::PointerButton {
                            pos: position,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        }]),
                        &mut draw,
                    );
                }
                assert_eq!(selected.get(), expected);
                if expected {
                    let output = context.run(input(vec![]), &mut draw);
                    assert!(output.shapes.iter().any(|shape| matches!(
                        &shape.shape,
                        egui::Shape::Path(path) if path.points.len() == 32 && path.stroke.color == egui::epaint::ColorMode::Solid(palette.accent)
                    )));
                }
            }
            if tab_count == 12 {
                let tab_left = tab_rect.get().left();
                let gear = gear_rect.get();
                let _ = context.run(
                    input(vec![
                        egui::Event::PointerMoved(tab_rect.get().center()),
                        egui::Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            delta: egui::vec2(-300.0, 0.0),
                            modifiers: egui::Modifiers::NONE,
                        },
                    ]),
                    &mut draw,
                );
                let _ = context.run(input(vec![]), &mut draw);
                assert!(
                    tab_rect.get().left() < tab_left,
                    "width {width}: {} -> {}",
                    tab_left,
                    tab_rect.get().left()
                );
                assert_eq!(gear_rect.get(), gear);
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn restart_waits_for_previous_process_to_exit() {
        let mut child = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Milliseconds 800",
            ])
            .spawn()
            .unwrap();
        let started = std::time::Instant::now();
        wait_for_previous_process(child.id()).unwrap();
        assert!(started.elapsed() >= std::time::Duration::from_millis(300));
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn zebra_stripes_only_unselected_data_rows() {
        let palette = colors::Palette::for_theme("fh2mods");
        for (selected, header, striped, expected) in [
            (false, false, false, None),
            (false, false, true, Some(palette.stripe)),
            (true, false, true, Some(palette.select)),
            (false, true, true, None),
        ] {
            let context = egui::Context::default();
            let mut row_rect = egui::Rect::NOTHING;
            let output = context.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    row_rect = table_row(
                        ui,
                        &[100.0],
                        &[("row", palette.fg)],
                        selected,
                        header,
                        striped,
                        palette,
                    )
                    .rect;
                });
            });
            let fill = output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.rect == row_rect => Some(rect.fill),
                _ => None,
            });
            assert_eq!(fill, expected);
        }
    }

    #[test]
    fn zebra_stripes_match_theme_brightness() {
        for theme in [
            "fh2mods",
            "default",
            "rusty",
            "steam2003",
            "xone",
            "acrylic",
        ] {
            let palette = colors::Palette::for_theme(theme);
            for background in [Color32::BLACK, Color32::WHITE] {
                let base = background.blend(palette.editor);
                let striped = base.blend(palette.stripe);
                for (plain, striped) in base.to_array()[..3].iter().zip(&striped.to_array()[..3]) {
                    let difference = i16::from(*striped) - i16::from(*plain);
                    assert!(
                        (2..=6).contains(&difference),
                        "{theme}: {base:?} -> {striped:?}"
                    );
                }
            }
        }
        let x360 = colors::Palette::for_theme("x360");
        assert_eq!(x360.stripe, Color32::from_white_alpha(10));
        let aero = colors::Palette::for_theme("frutiger_aero");
        for background in [Color32::BLACK, Color32::WHITE] {
            let base = background.blend(aero.editor);
            let striped = base.blend(aero.stripe);
            for (plain, striped) in base.to_array()[..3].iter().zip(&striped.to_array()[..3]) {
                let difference = i16::from(*plain) - i16::from(*striped);
                assert!(
                    (5..=9).contains(&difference),
                    "aero: {base:?} -> {striped:?}"
                );
            }
        }
    }

    #[test]
    fn cached_download_counts_survive_restart_and_preserve_fresh_totals() {
        let preferences = Preferences {
            download_counts: HashMap::from([
                ("cached".into(), 937),
                ("fresh".into(), 1000),
                ("zero".into(), 0),
            ]),
            ..Default::default()
        };
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let saved = serde_json::to_vec(&preferences).unwrap();
        crate::core::atomic_write(&path, &saved).unwrap();
        let restored: Preferences = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let mut catalog = [
            ("cached", None),
            ("fresh", Some(1200)),
            ("zero", None),
            ("unknown", None),
        ]
        .map(|(slug, downloads)| CatalogMod {
            slug: slug.into(),
            downloads,
            ..Default::default()
        });
        restore_cached_download_counts(&mut catalog, &restored.download_counts);
        assert_eq!(
            catalog.map(|item| item.downloads),
            [Some(937), Some(1200), Some(0), None]
        );
        let legacy: Preferences = serde_json::from_str(r#"{"theme":"x360"}"#).unwrap();
        assert!(legacy.download_counts.is_empty());
    }

    #[test]
    fn most_popular_orders_download_totals_before_unknown_counts() {
        let mut catalog = [
            ("Unknown", None),
            ("Zero", Some(0)),
            ("Beta", Some(100)),
            ("Popular", Some(12000)),
            ("Alpha", Some(100)),
        ]
        .map(|(name, downloads)| CatalogMod {
            name: name.into(),
            downloads,
            ..Default::default()
        });
        catalog.sort_by(compare_popularity);
        assert_eq!(
            catalog.map(|item| item.name),
            ["Popular", "Alpha", "Beta", "Zero", "Unknown"]
        );
    }

    #[test]
    fn pane_edges_do_not_clip_hovered_button_outlines() {
        for theme in [
            "fh2mods",
            "default",
            "rusty",
            "steam2003",
            "xone",
            "x360",
            "acrylic",
            "frutiger_aero",
        ] {
            let context = egui::Context::default();
            configure_theme(&context, theme);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
            let button_rect = std::cell::Cell::new(egui::Rect::NOTHING);
            let hovered = std::cell::Cell::new(false);
            let mut draw = |ctx: &egui::Context| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let rect =
                        egui::Rect::from_min_size(egui::pos2(50.0, 50.0), egui::vec2(190.0, 100.0));
                    let mut pane = pane_ui(ui, rect);
                    let response = pane.add_sized([190.0, 37.0], egui::Button::new("General"));
                    button_rect.set(response.rect);
                    hovered.set(response.hovered());
                });
            };
            let _ = context.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                &mut draw,
            );
            let output = context.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events: vec![egui::Event::PointerMoved(button_rect.get().center())],
                    ..Default::default()
                },
                &mut draw,
            );
            assert!(hovered.get(), "{theme}");
            let outline = output.shapes.iter().find(|shape| {
                matches!(&shape.shape, egui::Shape::Rect(rect) if rect.stroke.color == colors::Palette::for_theme(theme).accent)
            }).expect("hover outline");
            assert!(
                outline
                    .clip_rect
                    .contains_rect(outline.shape.visual_bounding_rect()),
                "{theme}: hover outline was clipped"
            );
        }
    }

    #[test]
    fn gradient_backgrounds_cover_viewport_instead_of_separate_panel_blocks() {
        for paint in [paint_aero_background, paint_x360_background] {
            let context = egui::Context::default();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
            let output = context.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ctx| {
                    paint(&ctx.layer_painter(egui::LayerId::background()), screen);
                },
            );
            let background = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Mesh(mesh) if mesh.vertices.len() == 4 => {
                        Some((shape.clip_rect, mesh))
                    }
                    _ => None,
                })
                .unwrap();
            assert!(background.0.contains_rect(screen));
            assert_eq!(background.1.vertices[0].pos, screen.left_top());
            assert_eq!(background.1.vertices[3].pos, screen.left_bottom());
        }
    }

    #[test]
    fn fh3_standalone_release_requires_the_expected_safe_mod_dll() {
        let update = |name: &str| ReleaseUpdate {
            asset_name: name.into(),
            ..Default::default()
        };
        assert!(matches!(
            fh3_release_kind(&update("DriftParts.dll"), Some("driftparts.DLL")).unwrap(),
            LocalPackageKind::Dll(_)
        ));
        assert!(fh3_release_kind(&update("DriftParts.dll"), Some("other.dll")).is_err());
        assert!(fh3_release_kind(&update("../DriftParts.dll"), None).is_err());
        assert!(fh3_release_kind(&update("DINPUT8.dll"), None).is_err());
        assert!(fh3_release_kind(&update("readme.txt"), None).is_err());
        assert!(matches!(
            fh3_release_kind(&update("Mod.ZIP"), None).unwrap(),
            LocalPackageKind::Zip
        ));
    }

    #[test]
    #[ignore = "downloads two FH3 release assets and installs them in temporary folders"]
    fn live_fh3_zip_and_standalone_dll_install_and_update() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("fh3-mods");
        let manifest = root.path().join("manifests");
        fs::write(root.path().join("azimuth.exe"), b"test").unwrap();

        let zip = github::latest_fh3_release("Laur1sXd/FH3Achievements", None, true)
            .unwrap()
            .unwrap();
        assert_eq!(zip.asset_name, "FH3-Achievements-1.0.2.zip");
        let mut archive = tempfile::tempfile().unwrap();
        github::download_fh3_release(&zip, &mut archive).unwrap();
        let result = core::install_mod_archive_file(
            &mut archive,
            root.path(),
            &target,
            None,
            false,
            Some(&manifest),
            false,
            "fh3-mods",
        )
        .unwrap();
        assert_eq!(result.installed.len(), 1);
        assert!(target.join(&result.installed[0]).is_file());

        let dll = github::latest_fh3_release("Levilente/FH3_DriftParts", None, true)
            .unwrap()
            .unwrap();
        assert_eq!(dll.asset_name, "DriftParts.dll");
        let LocalPackageKind::Dll(name) = fh3_release_kind(&dll, None).unwrap() else {
            panic!("Expected a standalone DLL");
        };
        let mut file = tempfile::tempfile().unwrap();
        github::download_fh3_release(&dll, &mut file).unwrap();
        assert!(
            core::local_dll_conflicts(&target, &name)
                .unwrap()
                .is_empty()
        );
        core::install_local_dll_file(&mut file, root.path(), &target, &name, false).unwrap();
        fs::write(target.join("DriftParts.ini"), b"user settings").unwrap();
        assert_eq!(
            core::local_dll_conflicts(&target, &name).unwrap(),
            [name.clone()]
        );
        assert!(
            core::install_local_dll_file(&mut file, root.path(), &target, &name, false).is_err()
        );
        assert!(matches!(
            fh3_release_kind(&dll, Some(&name)).unwrap(),
            LocalPackageKind::Dll(_)
        ));
        core::install_local_dll_file(&mut file, root.path(), &target, &name, true).unwrap();
        assert_eq!(
            fs::read(target.join("DriftParts.ini")).unwrap(),
            b"user settings"
        );
    }

    #[test]
    fn profile_batch_continues_after_failure_and_skips_dependent_mods() {
        let item = |slug: &str| CatalogMod {
            slug: slug.into(),
            name: slug.into(),
            ..Default::default()
        };
        let mut batch = ProfileBatch::new(
            HashMap::from([
                ("child".into(), vec!["installed-bridge".into()]),
                ("installed-bridge".into(), vec!["drizzle".into()]),
            ]),
            vec!["unavailable.dll".into()],
        );
        let mut queue: VecDeque<_> = ["drizzle", "child", "independent"]
            .into_iter()
            .map(item)
            .collect();
        let translator = Translator::new("en").unwrap();
        let drizzle = batch.next(&mut queue, &translator).unwrap();
        batch.failed(&drizzle, "Download failed".into(), false);
        assert_eq!(
            batch.next(&mut queue, &translator).unwrap().slug,
            "independent"
        );
        batch.summary.installed += 1;
        assert!(batch.next(&mut queue, &translator).is_none());
        assert_eq!(batch.summary.installed, 1);
        assert_eq!(
            batch.summary.failed,
            [("drizzle".into(), "Download failed".into())]
        );
        assert_eq!(batch.summary.skipped.len(), 2);
        assert!(batch.summary.skipped[1].1.contains("drizzle"));
    }

    #[test]
    fn status_animation_only_changes_while_workers_are_active() {
        assert_eq!(status_text("Installing…", false, 1.0), "Installing…");
        assert_eq!(status_text("Installing…", true, 0.0), "Installing .  ");
        assert_eq!(status_text("Installing...", true, 0.25), "Installing .. ");
        assert_eq!(status_text("Installing…", true, 0.5), "Installing ...");
        assert_eq!(status_text("Installing…", true, 0.75), "Installing  ..");
        assert_eq!(status_text("Installing…", true, 1.0), "Installing   .");
        let count = Arc::new(AtomicUsize::new(1));
        drop(WorkerActivity {
            count: count.clone(),
            context: egui::Context::default(),
        });
        assert_eq!(count.load(Ordering::Acquire), 0);
    }

    #[test]
    fn long_ini_can_scroll_without_hiding_save_controls() {
        let context = egui::Context::default();
        let mut text = (0..400)
            .map(|i| format!("setting{i}=value\n"))
            .collect::<String>();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let inner_rect = std::cell::Cell::new(egui::Rect::NOTHING);
        let content_height = std::cell::Cell::new(0.0);
        let offset = std::cell::Cell::new(0.0);
        let save_rect = std::cell::Cell::new(egui::Rect::NOTHING);
        let mut draw = |ctx: &egui::Context| {
            egui::Window::new("Edit INI")
                .default_size([760.0, 540.0])
                .show(ctx, |ui| {
                    ui.label("Editing INI");
                    let scroll = draw_ini_text(ui, &mut text);
                    inner_rect.set(scroll.inner_rect);
                    content_height.set(scroll.content_size.y);
                    offset.set(scroll.state.offset.y);
                    save_rect.set(ui.button("Save").rect);
                });
        };
        let _ = context.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            &mut draw,
        );
        assert!(content_height.get() > inner_rect.get().height());
        assert!(screen.contains_rect(save_rect.get()));
        let pointer = inner_rect.get().center();
        let _ = context.run(
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![
                    egui::Event::PointerMoved(pointer),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, -180.0),
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            &mut draw,
        );
        assert!(offset.get() > 0.0);
    }

    #[test]
    fn loader_installation_is_independent_of_fh2_shop() {
        for game in Game::ALL {
            for (dll, name, repository) in loader_definitions(game.clone()) {
                let item = CatalogMod {
                    name: name.into(),
                    repository: repository.into(),
                    dll_name: dll.into(),
                    fast_furious_supported: true,
                    ..Default::default()
                };
                assert_eq!(
                    install_loader_dll(game.clone(), &item, InstallSource::Loader).unwrap(),
                    Some((dll, repository))
                );
                assert_eq!(
                    install_loader_dll(game.clone(), &item, InstallSource::Shop).is_ok(),
                    game != Game::Fh3
                );
            }
        }
        let unrelated = CatalogMod {
            repository: "someone/other-mod".into(),
            dll_name: "DINPUT8.dll".into(),
            ..Default::default()
        };
        assert!(install_loader_dll(Game::Fh3, &unrelated, InstallSource::Loader).is_err());
        assert!(install_loader_dll(Game::Fh3, &unrelated, InstallSource::Shop).is_err());
        assert!(install_loader_dll(Game::Fh2FastFurious, &unrelated, InstallSource::Shop).is_err());
        assert_eq!(
            install_loader_dll(Game::Fh2, &unrelated, InstallSource::Shop).unwrap(),
            None
        );
        let wrong_dll = CatalogMod {
            repository: "Levilente/FH3_ModPlatform".into(),
            dll_name: "other.dll".into(),
            ..Default::default()
        };
        assert!(install_loader_dll(Game::Fh3, &wrong_dll, InstallSource::Loader).is_err());
        let external_url = CatalogMod {
            repository: "Levilente/FH3_ModPlatform".into(),
            dll_name: "DINPUT8.dll".into(),
            download_url: "https://example.com/mod.zip".into(),
            ..Default::default()
        };
        assert!(install_loader_dll(Game::Fh3, &external_url, InstallSource::Loader).is_err());
        let spoofed_shop_loader = CatalogMod {
            repository: "Trinculo54/fh2-mod-platform".into(),
            download_url: "https://drive.google.com/attacker.zip".into(),
            ..Default::default()
        };
        assert_eq!(
            install_loader_dll(Game::Fh2, &spoofed_shop_loader, InstallSource::Shop).unwrap(),
            Some(("DWrite.dll", "Trinculo54/fh2-mod-platform"))
        );
        let legacy_extra = CatalogMod {
            repository: "RokkuDayo/ForzaHorizon2_ExtraOptions".into(),
            dll_name: "winmm.dll".into(),
            ..Default::default()
        };
        assert_eq!(
            install_loader_dll(Game::Fh2, &legacy_extra, InstallSource::Loader).unwrap(),
            Some(("winmm.dll", github::EXTRA_OPTIONS_REPOSITORY))
        );
    }

    #[test]
    fn fast_furious_dependency_planning_excludes_unsupported_mods() {
        let mut primary = CatalogMod {
            name: "Primary".into(),
            slug: "primary".into(),
            fast_furious_supported: true,
            ..Default::default()
        };
        primary.requirements = vec![
            ModRequirement {
                key: "supported".into(),
                label: "Supported".into(),
                required: true,
                ..Default::default()
            },
            ModRequirement {
                key: "unsupported".into(),
                label: "Unsupported".into(),
                required: true,
                ..Default::default()
            },
        ];
        let dependency = |slug: &str, supported: bool| CatalogMod {
            name: slug.into(),
            slug: slug.into(),
            repository: format!("owner/{slug}"),
            fast_furious_supported: supported,
            ..Default::default()
        };
        let catalog = compatible_catalog(
            &[
                primary.clone(),
                dependency("supported", true),
                dependency("unsupported", false),
            ],
            Game::Fh2FastFurious,
        );
        let plan =
            crate::dependencies::resolve(&primary, &catalog, &[], "", |_| Ok(Vec::new())).unwrap();
        assert_eq!(plan.install.len(), 1);
        assert_eq!(plan.install[0].slug, "supported");
        assert_eq!(plan.manual.len(), 1);
        assert!(plan.manual[0].contains("Unsupported"));
    }

    #[test]
    fn update_events_from_a_previous_installation_are_discarded() {
        let single = UiEvent::UpdateCheck {
            generation: 1,
            dll_name: "sample.dll".into(),
            result: Ok(None),
        };
        let all = UiEvent::UpdateAll {
            generation: 1,
            available: Vec::new(),
            latest: vec!["sample.dll".into()],
            failures: Vec::new(),
            ask_before_install: true,
        };
        assert!(update_event_is_current(&single, 1));
        assert!(update_event_is_current(&all, 1));
        assert!(!update_event_is_current(&single, 2));
        assert!(!update_event_is_current(&all, 2));
        assert!(!update_event_is_current(&single, 3));
    }

    #[test]
    fn saved_theme_restores_matching_palette_and_controls_after_switching() {
        let context = egui::Context::default();
        for theme in [
            "rusty",
            "fh2mods",
            "default",
            "steam2003",
            "xone",
            "x360",
            "acrylic",
            "frutiger_aero",
            "rusty",
        ] {
            configure_theme(&context, theme);
            let prefs = Preferences {
                theme: theme.to_owned(),
                ..Preferences::default()
            };
            let saved = serde_json::to_vec(&prefs).unwrap();
            let restored: Preferences = serde_json::from_slice(&saved).unwrap();
            let reopened = egui::Context::default();
            let active = initialize_theme(&reopened, &restored.theme, &restored.custom_theme);
            let palette = colors::Palette::for_theme(&active);
            assert_eq!(active, theme);
            assert_eq!(reopened.style().visuals.panel_fill, palette.bg);
            assert_eq!(reopened.style().visuals.selection.bg_fill, palette.select);
            assert_eq!(reopened.style().visuals.hyperlink_color, palette.accent);
            assert_eq!(
                reopened.style().visuals.widgets.inactive.bg_fill,
                context.style().visuals.widgets.inactive.bg_fill
            );
        }
    }

    #[test]
    fn custom_palette_restores_colors_and_surface_opacity_without_fading_text() {
        let mut custom = CustomTheme {
            opacity: 50,
            accent: [25, 50, 75],
            background: [220, 230, 240],
            text: [1, 2, 3],
            secondary_text: [4, 5, 6],
            success_text: [7, 8, 9],
            warning_text: [10, 11, 12],
            error_text: [13, 14, 15],
        };
        let palette = colors::Palette::for_custom(&custom);
        for surface in [palette.bg, palette.panel, palette.editor, palette.select] {
            assert_eq!(surface.a(), 128);
        }
        for (color, rgb) in [
            (palette.accent, custom.accent),
            (palette.fg, custom.text),
            (palette.dim, custom.secondary_text),
            (palette.green, custom.success_text),
            (palette.orange, custom.warning_text),
            (palette.red, custom.error_text),
        ] {
            assert_eq!(color, Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
            assert_eq!(color.a(), 255);
        }
        assert_eq!(background_clear_color("custom", None), [0.0; 4]);
        let context = egui::Context::default();
        assert_eq!(initialize_theme(&context, "custom", &custom), "custom");
        let visuals = context.style().visuals.clone();
        assert!(!visuals.dark_mode);
        assert_eq!(visuals.panel_fill, palette.bg);
        assert_eq!(visuals.hyperlink_color, palette.accent);
        assert_eq!(visuals.widgets.inactive.fg_stroke.color, palette.fg);
        assert_eq!(visuals.warn_fg_color, palette.orange);
        assert_eq!(visuals.error_fg_color, palette.red);
        custom.background = [0, 0, 0];
        custom.opacity = 0;
        custom.text = [200, 190, 180];
        configure_selected_theme(&context, "custom", &custom);
        assert!(context.style().visuals.dark_mode);
        assert_eq!(context.style().visuals.panel_fill.a(), 0);
        assert_eq!(
            context.style().visuals.widgets.inactive.fg_stroke.color,
            Color32::from_rgb(200, 190, 180)
        );
        custom.opacity = 100;
        assert_eq!(colors::Palette::for_custom(&custom).bg.a(), 255);
        configure_selected_theme(&context, "rusty", &custom);
        assert_eq!(
            context.style().visuals.panel_fill,
            colors::Palette::for_theme("rusty").bg
        );
        configure_selected_theme(&context, "custom", &custom);
        assert_eq!(
            context.style().visuals.panel_fill,
            colors::Palette::for_custom(&custom).bg
        );
    }

    #[test]
    fn glass_themes_use_translucent_backgrounds_and_distinct_window_effects() {
        let acrylic = colors::Palette::for_theme("acrylic");
        let aero = colors::Palette::for_theme("frutiger_aero");
        assert!(acrylic.bg.a() < 155);
        assert!(acrylic.panel.a() < 205);
        assert!(aero.bg.a() < 255);
        assert!(aero.panel.a() < 255);
        assert_eq!(
            window_effect::Effect::for_theme("acrylic"),
            window_effect::Effect::Acrylic
        );
        assert_eq!(
            window_effect::Effect::for_theme("frutiger_aero"),
            window_effect::Effect::FrutigerAero
        );
        assert_eq!(
            window_effect::Effect::for_theme("x360"),
            window_effect::Effect::None
        );
    }

    #[test]
    fn unknown_saved_theme_consistently_uses_fh2mods() {
        let context = egui::Context::default();
        let active = initialize_theme(&context, "unknown", &CustomTheme::default());
        let palette = colors::Palette::for_theme("fh2mods");
        assert_eq!(active, "fh2mods");
        assert_eq!(context.style().visuals.panel_fill, palette.bg);
        assert_eq!(context.style().visuals.hyperlink_color, palette.accent);
    }

    #[test]
    fn drop_position_accounts_for_window_origin_and_scaling() {
        let inner = egui::Rect::from_min_size(egui::pos2(100.0, 200.0), egui::vec2(800.0, 600.0));
        let position = drop_position_in_window(egui::pos2(600.0, 900.0), inner, 2.0);
        assert_eq!(position, egui::pos2(200.0, 250.0));
        assert!(
            egui::Rect::from_min_max(egui::pos2(150.0, 200.0), egui::pos2(250.0, 300.0))
                .contains(position)
        );
        assert!(
            !egui::Rect::from_min_max(egui::pos2(300.0, 200.0), egui::pos2(400.0, 300.0))
                .contains(position)
        );
    }

    #[test]
    fn local_package_snapshot_installs_only_to_selected_game() {
        let temp = tempfile::tempdir().unwrap();
        let archive = temp.path().join("package.ZIP");
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        zip.start_file(
            "fh2-mods/sample.dll",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(b"fh2").unwrap();
        zip.start_file(
            "fh2ff-mods/sample.dll",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(b"ff").unwrap();
        zip.finish().unwrap();
        let root = temp.path().join("game");
        fs::create_dir(&root).unwrap();
        let pending = prepare_local_install(
            &archive,
            root.clone(),
            Game::Fh2FastFurious,
            temp.path().join("manifests"),
        )
        .unwrap();
        assert!(pending.conflicts.is_empty());
        fs::write(&archive, b"source changed").unwrap();
        core::install_mod_archive_file(
            &mut pending.source.lock().unwrap(),
            &pending.root,
            &pending.target_dir,
            None,
            false,
            Some(&pending.manifest_dir),
            false,
            pending.game.mods_folder(),
        )
        .unwrap();
        assert_eq!(
            fs::read(root.join("fh2ff-mods").join("sample.dll")).unwrap(),
            b"ff"
        );
        assert!(!root.join("fh2-mods").exists());
        assert_eq!(fs::read(&archive).unwrap(), b"source changed");
        drop(pending);
        assert!(archive.exists());
    }

    #[cfg(windows)]
    #[test]
    fn prepared_package_cannot_be_replaced_before_installation() {
        use std::os::windows::ffi::OsStringExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("game");
        fs::create_dir(&root).unwrap();
        let source = temp.path().join("sample.dll");
        fs::write(&source, b"mod").unwrap();
        let pending =
            prepare_local_install(&source, root, Game::Fh2, temp.path().join("state")).unwrap();
        let snapshot = {
            let file = pending.source.lock().unwrap();
            let mut path = vec![0u16; 32768];
            let len = unsafe {
                GetFinalPathNameByHandleW(
                    file.as_raw_handle(),
                    path.as_mut_ptr(),
                    path.len() as u32,
                    0,
                )
            };
            assert!(len > 0 && (len as usize) < path.len());
            PathBuf::from(std::ffi::OsString::from_wide(&path[..len as usize]))
        };
        assert!(fs::write(&snapshot, b"attacker").is_err());
        assert!(fs::rename(&snapshot, temp.path().join("moved")).is_err());
        drop(pending);
        assert!(!snapshot.exists());
    }

    #[test]
    fn dropped_dll_is_prepared_and_installed_for_each_game() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("game");
        fs::create_dir(&root).unwrap();
        let source = temp.path().join("example.DLL");
        fs::write(&source, b"mod").unwrap();
        for game in [Game::Fh2, Game::Fh2FastFurious, Game::Fh3] {
            let pending = prepare_local_install(
                &source,
                root.clone(),
                game.clone(),
                temp.path().join("state"),
            )
            .unwrap();
            assert!(pending.conflicts.is_empty());
            let LocalPackageKind::Dll(name) = &pending.kind else {
                panic!("expected DLL");
            };
            core::install_local_dll_file(
                &mut pending.source.lock().unwrap(),
                &pending.root,
                &pending.target_dir,
                name,
                false,
            )
            .unwrap();
            assert_eq!(
                fs::read(root.join(game.mods_folder()).join("example.DLL")).unwrap(),
                b"mod"
            );
            let conflict = prepare_local_install(
                &source,
                root.clone(),
                game.clone(),
                temp.path().join("state"),
            )
            .unwrap();
            assert_eq!(conflict.conflicts, vec!["example.DLL"]);
            drop(conflict);
            assert_eq!(
                fs::read(root.join(game.mods_folder()).join("example.DLL")).unwrap(),
                b"mod"
            );
        }
        assert_eq!(fs::read(&source).unwrap(), b"mod");
        let bad = temp.path().join("bad.txt");
        fs::write(&bad, b"mod").unwrap();
        assert!(prepare_local_install(&bad, root, Game::Fh2, temp.path().join("state")).is_err());
    }

    #[test]
    fn empty_cached_name_does_not_hide_mod_name() {
        assert!(!should_apply_saved_name(
            "CustomStartMenu",
            "CustomStartMenu.dll",
            ""
        ));
        assert!(should_apply_saved_name(
            "CustomStartMenu",
            "CustomStartMenu.dll",
            "Custom Start Menu"
        ));
        assert!(!should_apply_saved_name(
            "Platform title",
            "CustomStartMenu.dll",
            "Cached title"
        ));
    }

    #[test]
    fn table_rows_and_splitter_fill_the_available_pane() {
        let context = egui::Context::default();
        let mut measured = None;
        let _ = context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 700.0),
                )),
                ..Default::default()
            },
            |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    let rect = ui.available_rect_before_wrap();
                    let (left, right) =
                        split_rect(ui, "test-split", rect, 0.42, 250.0, 300.0, Color32::GRAY);
                    let mut list = pane_ui(ui, left);
                    let widths = [left.width() * 0.5, left.width() * 0.5];
                    let row = table_row(
                        &mut list,
                        &widths,
                        &[("Mod", Color32::WHITE), ("Version", Color32::WHITE)],
                        false,
                        false,
                        false,
                        colors::Palette::for_theme("fh2mods"),
                    );
                    measured = Some((left, right, row.rect));
                });
            },
        );
        let (left, right, row) = measured.expect("layout was rendered");
        assert!(left.height() > 650.0 && right.height() > 650.0);
        assert!((row.width() - left.width()).abs() < 1.0);
        assert!((row.height() - 29.0).abs() < 1.0);
        assert!(right.left() > left.right());
    }

    #[test]
    fn table_arrow_keys_move_selection_and_focus() {
        let context = egui::Context::default();
        let mut selected = String::from("first");
        let mut set_initial_focus = true;
        let mut focused_second = false;
        let mut draw = |context: &egui::Context| {
            egui::CentralPanel::default().show(context, |ui| {
                let focus_id = ui.make_persistent_id("test-navigation");
                let keys = ["first", "second", "third"];
                for (index, key) in keys.iter().enumerate() {
                    let response = table_row(
                        ui,
                        &[200.0],
                        &[(key, Color32::WHITE)],
                        selected == *key,
                        false,
                        false,
                        colors::Palette::for_theme("fh2mods"),
                    );
                    if set_initial_focus && index == 0 {
                        response.request_focus();
                    }
                    if index == 1 && response.has_focus() {
                        focused_second = true;
                    }
                    if let Some(key) = table_selection(
                        ui,
                        &response,
                        key,
                        index.checked_sub(1).map(|i| keys[i]),
                        keys.get(index + 1).copied(),
                        focus_id,
                    ) {
                        selected = key;
                    }
                }
            });
            set_initial_focus = false;
        };
        let input = |events| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 300.0),
            )),
            events,
            ..Default::default()
        };
        let _ = context.run(input(vec![]), &mut draw);
        let _ = context.run(input(vec![]), &mut draw);
        let _ = context.run(
            input(vec![egui::Event::Key {
                key: egui::Key::ArrowDown,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]),
            &mut draw,
        );
        let _ = context.run(input(vec![]), &mut draw);
        drop(draw);
        assert_eq!(selected, "second");
        assert!(focused_second);
    }
}
