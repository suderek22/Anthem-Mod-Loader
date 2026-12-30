use super::{
    App, Dialog, ShopSort, match_catalog, pane_ui, split_rect, table_row, table_selection,
};
use crate::core::Game;
use crate::registry::CatalogMod;
use crate::settings::{ShopView, Translator};
use eframe::egui;
use egui::{Color32, RichText};
use url::Url;

const SHOP_CATEGORIES: &[&str] = &[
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
    "Radio",
    "ReShade",
    "Tools",
    "Tracks",
    "Trainer",
    "Tuning",
    "Utility",
    "Visuals",
];

fn category_label(category: &str, translator: &Translator) -> String {
    let category = category.trim();
    if translator.language() == "en" {
        return category.to_owned();
    }
    SHOP_CATEGORIES
        .iter()
        .find(|label| label.eq_ignore_ascii_case(category))
        .map_or_else(|| category.to_owned(), |label| translator.translate(label))
}

fn catalog_matches(
    item: &CatalogMod,
    game: Game,
    needle: &str,
    category: Option<&str>,
    translator: &Translator,
) -> bool {
    item.supports_game(game)
        && category.is_none_or(|selected| {
            item.category.trim().to_lowercase() == selected.trim().to_lowercase()
        })
        && (format!(
            "{} {} {} {} {}",
            item.name,
            item.author,
            item.category,
            item.description,
            item.requirements
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(" ")
        )
        .to_lowercase()
        .contains(needle)
            || category_label(&item.category, translator)
                .to_lowercase()
                .contains(needle))
}

fn visible_catalog<'a>(
    catalog: &'a [CatalogMod],
    game: Game,
    needle: &str,
    category: Option<&str>,
    translator: &Translator,
) -> Vec<&'a CatalogMod> {
    catalog
        .iter()
        .filter(|item| catalog_matches(item, game.clone(), needle, category, translator))
        .collect()
}

fn available_categories(catalog: &[CatalogMod], game: Game) -> Vec<String> {
    let mut categories = std::collections::BTreeMap::new();
    for item in catalog
        .iter()
        .filter(|item| item.supports_game(game.clone()))
    {
        let category = item.category.trim();
        if !category.is_empty() {
            categories
                .entry(category.to_lowercase())
                .and_modify(|label: &mut String| {
                    if category < label.as_str() {
                        *label = category.to_owned();
                    }
                })
                .or_insert_with(|| category.to_owned());
        }
    }
    categories.into_values().collect()
}

fn shop_filters(
    ui: &mut egui::Ui,
    sort: &mut ShopSort,
    selected_category: &mut Option<String>,
    catalog: &[CatalogMod],
    game: Game,
    translator: &Translator,
) {
    let categories = available_categories(catalog, game);
    if let Some(selected) = selected_category.as_ref() {
        *selected_category = categories
            .iter()
            .find(|category| category.to_lowercase() == selected.to_lowercase())
            .cloned();
    }
    let all_categories = translator.translate("All categories");
    ui.horizontal(|ui| {
        let width =
            ((ui.available_width() - ui.spacing().item_spacing.x) / 2.0 - 24.0).clamp(0.0, 320.0);
        egui::ComboBox::from_id_salt("shop-sort")
            .width(width)
            .selected_text(translator.translate(match sort {
                ShopSort::Newest => "Newest first",
                ShopSort::Oldest => "Oldest first",
                ShopSort::NameAsc => "Name A–Z",
                ShopSort::NameDesc => "Name Z–A",
                ShopSort::MostPopular => "Most popular",
            }))
            .show_ui(ui, |ui| {
                for (value, label) in [
                    (ShopSort::Newest, "Newest first"),
                    (ShopSort::Oldest, "Oldest first"),
                    (ShopSort::NameAsc, "Name A–Z"),
                    (ShopSort::NameDesc, "Name Z–A"),
                    (ShopSort::MostPopular, "Most popular"),
                ] {
                    ui.selectable_value(sort, value, translator.translate(label));
                }
            });
        egui::ComboBox::from_id_salt("shop-category")
            .width(width)
            .selected_text(
                selected_category
                    .as_deref()
                    .map(|category| category_label(category, translator))
                    .unwrap_or_else(|| all_categories.clone()),
            )
            .show_ui(ui, |ui| {
                ui.selectable_value(selected_category, None, all_categories);
                for category in &categories {
                    ui.selectable_value(
                        selected_category,
                        Some(category.clone()),
                        category_label(category, translator),
                    );
                }
            });
    });
}

fn can_install(item: &CatalogMod, game: Game, connected: bool, installing: bool) -> bool {
    connected
        && item.supports_game(game)
        && (!item.download_url.is_empty() || !item.repository.is_empty())
        && !installing
}

#[derive(Debug, PartialEq, Eq)]
enum TileAction {
    Open,
    Download,
}

fn shop_view_selector(
    ui: &mut egui::Ui,
    current: ShopView,
    translator: &Translator,
) -> Option<ShopView> {
    let mut selected = current;
    egui::ComboBox::from_id_salt("shop-view-selector")
        .width(110.0)
        .selected_text(translator.translate(match current {
            ShopView::List => "List",
            ShopView::Tiles => "Tiles",
        }))
        .show_ui(ui, |ui| {
            for (view, label) in [(ShopView::List, "List"), (ShopView::Tiles, "Tiles")] {
                ui.selectable_value(&mut selected, view, translator.translate(label));
            }
        })
        .response
        .on_hover_text(translator.translate("Shop view"));
    (selected != current).then_some(selected)
}

#[derive(Default)]
struct ShopHeaderActions {
    view: Option<ShopView>,
    open: bool,
    refresh: bool,
}

fn draw_shop_header(
    ui: &mut egui::Ui,
    current: ShopView,
    translator: &Translator,
    can_refresh: bool,
    fh3: bool,
) -> ShopHeaderActions {
    let mut actions = ShopHeaderActions::default();
    ui.horizontal(|ui| {
        ui.label(if fh3 {
            translator.translate("Catalog from thelapboard.com")
        } else {
            translator.translate("Catalog from fh2mods.com")
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().interact_size.y = 34.0;
            actions.view = shop_view_selector(ui, current, translator);
            if !fh3 {
                actions.open = ui
                    .add(egui::Button::new(translator.translate("Open FH2Mods")))
                    .clicked();
            }
            actions.refresh = ui
                .add_enabled(
                    can_refresh,
                    egui::Button::new(translator.translate("Refresh catalog")),
                )
                .clicked();
        });
    });
    actions
}

fn draw_tile(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    item: &CatalogMod,
    texture: Option<&egui::TextureHandle>,
    error: Option<&str>,
    installed: bool,
    can_install: bool,
    palette: super::colors::Palette,
    translator: &Translator,
) -> Option<TileAction> {
    let expansion = rect.size() * 0.01;
    let hover_rect = rect.expand2(expansion);
    let response = ui.interact(
        hover_rect,
        ui.make_persistent_id(("shop-tile", &item.slug)),
        egui::Sense::click(),
    );
    let hovered = ui.rect_contains_pointer(hover_rect);
    let progress = ui
        .ctx()
        .animate_bool_with_time(response.id.with("hover-scale"), hovered, 0.15);
    let rect = rect.expand2(expansion * progress);
    ui.painter().rect_filled(rect, 5.0, palette.panel);
    let image_rect = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), rect.width()));
    let image_corners = egui::CornerRadius {
        nw: 5,
        ne: 5,
        sw: 0,
        se: 0,
    };
    ui.painter()
        .rect_filled(image_rect, image_corners, palette.editor);
    if let Some(texture) = texture {
        let size = texture.size_vec2();
        let side = size.x.min(size.y);
        let uv_size = egui::vec2(side / size.x, side / size.y);
        let uv = egui::Rect::from_center_size(egui::pos2(0.5, 0.5), uv_size);
        egui::Image::new(texture)
            .uv(uv)
            .corner_radius(image_corners)
            .paint_at(ui, image_rect);
    } else {
        let message = if error.is_some() {
            translator.translate("Cover unavailable")
        } else if item.cover_url.is_empty() {
            translator.translate("No cover available")
        } else {
            translator.translate("Loading cover…")
        };
        ui.painter().text(
            image_rect.center(),
            egui::Align2::CENTER_CENTER,
            message,
            egui::TextStyle::Body.resolve(ui.style()),
            palette.dim,
        );
    }
    if installed {
        super::paint_installed_badge(
            ui,
            image_rect.left_top() + egui::vec2(16.0, 16.0),
            palette.green,
        );
    }
    let download_id = ui.make_persistent_id(("shop-tile-download", &item.slug));
    let show_download =
        hovered || response.has_focus() || ui.memory(|memory| memory.has_focus(download_id));
    let name_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 8.0, image_rect.bottom() + 5.0),
        egui::vec2(
            (rect.width() - if show_download { 52.0 } else { 16.0 }).max(0.0),
            19.0,
        ),
    );
    let unknown_author = translator.translate("Unknown");
    let author = nonempty(&item.author, &unknown_author);
    let author_rect = name_rect.translate(egui::vec2(0.0, 21.0));
    for (text, text_rect, color) in [
        (item.name.as_str(), name_rect, palette.fg),
        (author, author_rect, palette.dim),
    ] {
        let mut job = egui::text::LayoutJob::simple_singleline(
            text.to_owned(),
            egui::TextStyle::Body.resolve(ui.style()),
            color,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(text_rect.width());
        let galley = ui.painter().layout_job(job);
        ui.painter().galley(text_rect.min, galley, color);
    }

    let mut download_clicked = false;
    let mut clicked_download_area = false;
    if show_download {
        let button_rect = egui::Rect::from_min_size(
            rect.right_bottom() - egui::vec2(38.0, 38.0),
            egui::vec2(30.0, 30.0),
        );
        let button = ui.interact(
            button_rect,
            download_id,
            if can_install {
                egui::Sense::click()
            } else {
                egui::Sense::hover()
            },
        );
        clicked_download_area = response
            .interact_pointer_pos()
            .is_some_and(|position| button_rect.contains(position));
        ui.painter().rect_filled(
            button_rect,
            5.0,
            if can_install {
                palette.accent
            } else {
                palette.border
            },
        );
        let c = button_rect.center();
        let stroke = egui::Stroke::new(2.0_f32, Color32::WHITE);
        ui.painter().line_segment(
            [c + egui::vec2(0.0, -7.0), c + egui::vec2(0.0, 3.0)],
            stroke,
        );
        ui.painter().add(egui::Shape::line(
            vec![
                c + egui::vec2(-4.0, -1.0),
                c + egui::vec2(0.0, 3.0),
                c + egui::vec2(4.0, -1.0),
            ],
            stroke,
        ));
        ui.painter().line_segment(
            [c + egui::vec2(-6.0, 7.0), c + egui::vec2(6.0, 7.0)],
            stroke,
        );
        download_clicked = button.clicked();
        button.on_hover_text(translator.translate(if can_install {
            "Download and install"
        } else {
            "Download unavailable"
        }));
    }
    if let Some(error) = error {
        response
            .clone()
            .on_hover_text(translator.format("Could not load cover: {p0}", &[error]));
    }
    if show_download {
        ui.painter().rect_stroke(
            rect,
            5.0,
            egui::Stroke::new(1.0_f32, palette.accent),
            egui::StrokeKind::Inside,
        );
    }
    if download_clicked {
        Some(TileAction::Download)
    } else if response.clicked() && !clicked_download_area {
        Some(TileAction::Open)
    } else {
        None
    }
}

impl App {
    pub(super) fn draw_shop_view_switch(&mut self, ui: &mut egui::Ui) {
        if let Some(view) = shop_view_selector(ui, self.prefs.shop_view, &self.translator) {
            self.set_shop_view(view);
        }
    }

    pub(super) fn draw_shop(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette();
        if !self.game.supports_shop() {
            ui.label(self.t("The Mods Shop is not available for this game."));
            return;
        }
        let actions = draw_shop_header(
            ui,
            self.prefs.shop_view,
            &self.translator,
            if self.game == Game::Fh3 {
                !self.fh3_catalog_loading
            } else {
                !self.catalog_loading && !self.catalog_downloads_loading
            },
            self.game == Game::Fh3,
        );
        if let Some(view) = actions.view {
            self.set_shop_view(view);
        }
        if actions.open
            && let Err(error) = open::that("https://fh2mods.com/mods")
        {
            self.status = self
                .translator
                .format("Could not open FH2Mods: {p0}", &[&error.to_string()]);
        }
        if actions.refresh {
            if self.game == Game::Fh3 {
                self.refresh_fh3_catalog(true);
            } else {
                self.refresh_catalog();
            }
        }
        ui.colored_label(
            palette.green,
            if self.game == Game::Fh3 && self.fh3_catalog_loading {
                self.t("Loading FH3 catalog…")
            } else if self.game == Game::Fh3 && !self.fh3_catalog_loaded {
                self.t("FH3 catalog has not been loaded.")
            } else if self.game == Game::Fh3 {
                let count = self
                    .catalog
                    .iter()
                    .filter(|item| item.supports_game(Game::Fh3))
                    .count();
                self.translator
                    .format("Loaded {p0} FH3 mods.", &[&count.to_string()])
            } else if self.catalog_loading {
                self.t("Loading FH2Mods catalog…")
            } else if self.catalog.is_empty() {
                self.t("Registry catalog has not been loaded.")
            } else {
                let count = self
                    .catalog
                    .iter()
                    .filter(|item| item.supports_game(self.game.clone()))
                    .count();
                self.translator
                    .format("Loaded {p0} FH2 mods.", &[&count.to_string()])
            },
        );
        if self.game == Game::Fh3 {
            if let Some(error) = &self.fh3_catalog_error {
                ui.colored_label(
                    palette.orange,
                    self.translator
                        .format("FH3 catalog or GitHub metadata: {p0}", &[error]),
                );
            }
        } else if self.catalog_downloads_loading {
            ui.label(self.t("Loading download counts..."));
        } else if let Some(error) = &self.catalog_downloads_error {
            ui.colored_label(
                palette.red,
                format!("Could not load all download counts: {error}"),
            );
        }
        if self.prefs.shop_view == ShopView::Tiles && self.shop_tile_details {
            if self.selected_catalog.as_ref().is_some_and(|slug| {
                self.catalog
                    .iter()
                    .any(|item| &item.slug == slug && item.supports_game(self.game.clone()))
            }) {
                if ui.button(self.t("Back to shop")).clicked() {
                    self.shop_tile_details = false;
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("shop-tile-details")
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.draw_catalog_details(ui));
                    return;
                }
            } else {
                self.shop_tile_details = false;
            }
        }
        let search_hint = self.t("Search mods, author, category, or summary…");
        ui.add_sized(
            [ui.available_width(), 34.0],
            egui::TextEdit::singleline(&mut self.shop_query).hint_text(search_hint),
        );
        let prior_sort = self.shop_sort;
        let prior_category = self.shop_category.clone();
        shop_filters(
            ui,
            &mut self.shop_sort,
            &mut self.shop_category,
            &self.catalog,
            self.game.clone(),
            &self.translator,
        );
        if self.shop_sort != prior_sort {
            self.sort_catalog();
        }
        if self.shop_category != prior_category {
            let needle = self.shop_query.trim().to_lowercase();
            let visible = visible_catalog(
                &self.catalog,
                self.game.clone(),
                &needle,
                self.shop_category.as_deref(),
                &self.translator,
            );
            if self
                .selected_catalog
                .as_ref()
                .is_some_and(|selected| !visible.iter().any(|item| &item.slug == selected))
            {
                self.selected_catalog = visible.first().map(|item| item.slug.clone());
            }
        }
        if self.prefs.shop_view == ShopView::Tiles {
            self.draw_catalog_tiles(ui);
            return;
        }
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
        let (list_rect, detail_rect) =
            split_rect(ui, "shop-split", rect, 0.42, 250.0, 300.0, palette.border);
        ui.painter().rect_filled(list_rect, 8.0, palette.editor);
        self.draw_catalog_list(&mut pane_ui(ui, list_rect));
        let mut detail = pane_ui(ui, detail_rect.shrink2(egui::vec2(6.0, 0.0)));
        egui::ScrollArea::vertical()
            .id_salt("shop-details")
            .auto_shrink([false, false])
            .show(&mut detail, |ui| self.draw_catalog_details(ui));
    }

    fn draw_catalog_tiles(&mut self, ui: &mut egui::Ui) {
        let needle = self.shop_query.trim().to_lowercase();
        let visible: Vec<usize> = self
            .catalog
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                catalog_matches(
                    item,
                    self.game.clone(),
                    &needle,
                    self.shop_category.as_deref(),
                    &self.translator,
                )
                .then_some(index)
            })
            .collect();
        if visible.is_empty() && !self.catalog.is_empty() {
            ui.label(self.t("No matching catalog mods."));
            return;
        }
        let installed_slugs: std::collections::HashSet<String> = self
            .mods
            .iter()
            .filter_map(|installed| match_catalog(&self.catalog, installed, self.game.clone()))
            .map(|item| item.slug.clone())
            .collect();
        let width = (ui.available_width() - 18.0).max(1.0);
        let gap = 10.0;
        let columns = (((width + gap) / 180.0).floor() as usize).max(1);
        let tile_width = ((width - gap * (columns - 1) as f32) / columns as f32).min(230.0);
        let tile_height = tile_width + 52.0;
        let rows = visible.len().div_ceil(columns);
        let palette = self.palette();
        egui::ScrollArea::vertical()
            .id_salt("shop-tiles")
            .auto_shrink([false, false])
            .show_rows(ui, tile_height + 6.0, rows, |ui, row_range| {
                for row in row_range {
                    let (row_rect, _) = ui.allocate_exact_size(
                        egui::vec2(width + 6.0, tile_height + 6.0),
                        egui::Sense::hover(),
                    );
                    for column in 0..columns {
                        let Some(&index) = visible.get(row * columns + column) else {
                            break;
                        };
                        let item = self.catalog[index].clone();
                        let rect = egui::Rect::from_min_size(
                            row_rect.min
                                + egui::vec2(3.0 + column as f32 * (tile_width + gap), 3.0),
                            egui::vec2(tile_width, tile_height),
                        );
                        if !ui.is_rect_visible(rect) {
                            continue;
                        }
                        self.load_thumbnail(&item.cover_url);
                        self.touch_thumbnail(&item.cover_url);
                        let selected = draw_tile(
                            ui,
                            rect,
                            &item,
                            self.thumbnail_textures.get(&item.cover_url),
                            self.thumbnail_errors
                                .get(&item.cover_url)
                                .map(String::as_str),
                            installed_slugs.contains(&item.slug),
                            can_install(
                                &item,
                                self.game.clone(),
                                self.root.is_some(),
                                self.installing,
                            ),
                            palette,
                            &self.translator,
                        );
                        match selected {
                            Some(TileAction::Open) => {
                                self.selected_catalog = Some(item.slug);
                                self.shop_tile_details = true;
                            }
                            Some(TileAction::Download) => {
                                self.dialog = Some(Dialog::ConfirmShop(item))
                            }
                            None => {}
                        }
                    }
                }
            });
    }

    fn draw_catalog_list(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette();
        let width = (ui.available_width() - 12.0).max(0.0);
        let widths = [width * 0.35, width * 0.19, width * 0.29, width * 0.17];
        let header = [
            (self.t("Mod"), palette.dim),
            (self.t("Version"), palette.dim),
            (self.t("Author"), palette.dim),
            (self.t("Created"), palette.dim),
        ];
        let header_cells: Vec<_> = header
            .iter()
            .map(|(text, color)| (text.as_str(), *color))
            .collect();
        let response = table_row(ui, &widths, &header_cells, false, true, false, palette);
        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let x = pos.x - response.rect.left();
            if x < widths[0] {
                self.shop_sort = if self.shop_sort == ShopSort::NameAsc {
                    ShopSort::NameDesc
                } else {
                    ShopSort::NameAsc
                };
                self.sort_catalog();
            } else if x >= widths[0] + widths[1] + widths[2] {
                self.shop_sort = if self.shop_sort == ShopSort::Newest {
                    ShopSort::Oldest
                } else {
                    ShopSort::Newest
                };
                self.sort_catalog();
            }
        }
        let needle = self.shop_query.trim().to_lowercase();
        let installed_slugs: std::collections::HashSet<_> = self
            .mods
            .iter()
            .filter_map(|installed| match_catalog(&self.catalog, installed, self.game.clone()))
            .map(|item| item.slug.as_str())
            .collect();
        let visible = visible_catalog(
            &self.catalog,
            self.game.clone(),
            &needle,
            self.shop_category.as_deref(),
            &self.translator,
        );
        if visible.is_empty() && !self.catalog.is_empty() {
            ui.label(self.t("No matching catalog mods."));
            return;
        }
        let focus_id = ui.make_persistent_id("shop-table-keyboard-focus");
        let mut plugin_status = None;
        egui::ScrollArea::vertical()
            .id_salt("shop-list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (index, item) in visible.iter().enumerate() {
                    let installed = installed_slugs.contains(item.slug.as_str());
                    let selected = self.selected_catalog.as_deref() == Some(&item.slug);
                    let label = if installed {
                        format!("✓ {}", item.name)
                    } else {
                        item.name.clone()
                    };
                    let cells = [
                        (
                            label.as_str(),
                            if installed { palette.green } else { palette.fg },
                        ),
                        (nonempty(&item.version, "—"), palette.fg),
                        (nonempty(&item.author, "—"), palette.fg),
                        (item.published_at.get(..10).unwrap_or("Unknown"), palette.fg),
                    ];
                    let response = table_row(
                        ui,
                        &widths,
                        &cells,
                        selected,
                        false,
                        self.zebra_tables_choice && index % 2 == 1,
                        palette,
                    );
                    response.context_menu(|ui| {
                        if let Some(message) = super::plugins::draw_plugin_actions(
                            ui,
                            &self.plugins.loaded,
                            "shop_context",
                            &serde_json::json!({"game": self.game.name(), "root": self.root, "mod": item}),
                        ) {
                            plugin_status = Some(message);
                        }
                    });
                    if let Some(slug) = table_selection(
                        ui,
                        &response,
                        &item.slug,
                        index.checked_sub(1).map(|i| visible[i].slug.as_str()),
                        visible.get(index + 1).map(|item| item.slug.as_str()),
                        focus_id,
                    ) {
                        self.selected_catalog = Some(slug);
                    }
                }
            });
        if let Some(message) = plugin_status {
            self.status = message;
        }
    }

    fn draw_catalog_details(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette();
        let item = self
            .selected_catalog
            .as_ref()
            .and_then(|slug| {
                self.catalog
                    .iter()
                    .find(|item| &item.slug == slug && item.supports_game(self.game.clone()))
            })
            .cloned();
        let Some(item) = item else {
            ui.heading(self.t("Select a catalog mod"));
            ui.label(if self.catalog_loading {
                self.t("Loading FH2Mods catalog…")
            } else if !self.catalog.is_empty() {
                self.t("Select a catalog mod")
            } else {
                self.t("The FH2Mods catalog has not been loaded.")
            });
            return;
        };
        if !item.cover_url.is_empty()
            && !self.cover_textures.contains_key(&item.cover_url)
            && !self.cover_animations.contains_key(&item.cover_url)
            && !self.cover_pending.contains(&item.cover_url)
            && !self.cover_errors.contains_key(&item.cover_url)
        {
            self.load_cover(item.cover_url.clone());
        }
        self.touch_cover(&item.cover_url);
        let texture = self.cover_textures.get(&item.cover_url).or_else(|| {
            self.cover_animations
                .get(&item.cover_url)
                .map(|cover| &cover.texture)
        });
        let cover_width = ui.available_width();
        ui.allocate_ui_with_layout(
            egui::vec2(cover_width, 250.0),
            egui::Layout::centered_and_justified(egui::Direction::TopDown),
            |ui| {
                ui.set_min_size(egui::vec2(cover_width, 250.0));
                if let Some(texture) = texture {
                    ui.add(
                        egui::Image::new(texture)
                            .fit_to_exact_size(egui::vec2(cover_width.min(520.0), 250.0))
                            .maintain_aspect_ratio(true),
                    );
                } else if !item.cover_url.is_empty() && self.cover_pending.contains(&item.cover_url)
                {
                    ui.label(RichText::new(self.t("Loading cover…")).color(palette.dim));
                } else if let Some(error) = self.cover_errors.get(&item.cover_url) {
                    ui.label(
                        RichText::new(
                            self.translator
                                .format("Could not load cover: {p0}", &[error]),
                        )
                        .color(palette.red),
                    );
                } else {
                    ui.label(RichText::new(self.t("No cover available")).color(palette.dim));
                }
            },
        );
        ui.heading(&item.name);
        let unknown = self.t("Unknown");
        let metadata = self.translator.format(
            "Created: {p0}  ·  Author: {p1}  ·  Latest version: {p2}",
            &[
                item.published_at.get(..10).unwrap_or(&unknown),
                nonempty(&item.author, &unknown),
                nonempty(&item.version, &unknown),
            ],
        );
        let downloads = item
            .downloads
            .map(|count| count.to_string())
            .unwrap_or_else(|| unknown.clone());
        ui.horizontal(|ui| {
            let font = egui::TextStyle::Body.resolve(ui.style());
            let metadata_width = ui
                .painter()
                .layout_no_wrap(metadata.clone(), font.clone(), palette.fg)
                .size()
                .x;
            let count_width = ui
                .painter()
                .layout_no_wrap(downloads.clone(), font, palette.fg)
                .size()
                .x;
            let available =
                (ui.available_width() - count_width - 30.0 - 3.0 * ui.spacing().item_spacing.x)
                    .max(0.0);
            ui.add_sized(
                [
                    metadata_width.min(available),
                    ui.text_style_height(&egui::TextStyle::Body),
                ],
                egui::Label::new(&metadata).truncate(),
            )
            .on_hover_text(&metadata);
            ui.label("·");
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
            let stroke = egui::Stroke::new(1.5_f32, palette.fg);
            let center = rect.center();
            ui.painter().line_segment(
                [
                    center + egui::vec2(0.0, -5.0),
                    center + egui::vec2(0.0, 2.0),
                ],
                stroke,
            );
            ui.painter().add(egui::Shape::line(
                vec![
                    center + egui::vec2(-3.0, -1.0),
                    center + egui::vec2(0.0, 2.0),
                    center + egui::vec2(3.0, -1.0),
                ],
                stroke,
            ));
            ui.painter().add(egui::Shape::line(
                vec![
                    center + egui::vec2(-5.0, 3.0),
                    center + egui::vec2(-5.0, 5.0),
                    center + egui::vec2(5.0, 5.0),
                    center + egui::vec2(5.0, 3.0),
                ],
                stroke,
            ));
            let tooltip = self.translator.format(
                if item.fh3_catalog {
                    "Downloads currently unavailable: {p0}"
                } else {
                    "Downloads: {p0}"
                },
                &[&downloads],
            );
            response.on_hover_text(&tooltip);
            ui.label(&downloads).on_hover_text(tooltip);
        });
        if !item.description.is_empty() {
            ui.label(&item.description);
        }
        let source = if item.source_url.is_empty() && !item.repository.is_empty() {
            format!("https://github.com/{}", item.repository)
        } else {
            item.source_url.clone()
        };
        if let Ok(source_url) = Url::parse(&source)
            && matches!(source_url.scheme(), "https" | "http")
            && source_url.host_str().is_some()
            && source_url.username().is_empty()
            && source_url.password().is_none()
        {
            if ui
                .link(format!("Source: {}", source.trim_start_matches("https://")))
                .clicked()
                && let Err(error) = open::that(source)
            {
                self.status = format!("Could not open source link: {error}");
            }
        } else {
            ui.label(self.t("Source: not listed"));
        }
        {
            if self.game != Game::Fh3 {
                let page_url = if item.canonical_url.is_empty() {
                    format!("https://fh2mods.com/mods/{}", item.slug)
                } else {
                    item.canonical_url.clone()
                };
                if ui
                    .add_sized(
                        [ui.available_width(), 34.0],
                        egui::Button::new(self.t("View on FH2Mods")),
                    )
                    .clicked()
                {
                    if Url::parse(&page_url).is_ok_and(|url| {
                        url.scheme() == "https" && url.host_str() == Some("fh2mods.com")
                    }) {
                        if let Err(error) = open::that(page_url) {
                            self.status = format!("Could not open FH2Mods page: {error}");
                        }
                    } else {
                        self.status =
                            "The catalog page URL is not a trusted FH2Mods HTTPS link.".into();
                    }
                }
            }
            let can_install = can_install(
                &item,
                self.game.clone(),
                self.root.is_some(),
                self.installing,
            );
            if ui
                .add_enabled_ui(can_install, |ui| {
                    ui.add_sized(
                        [ui.available_width(), 34.0],
                        egui::Button::new(self.t("Download and install")).fill(palette.accent),
                    )
                })
                .inner
                .clicked()
            {
                self.dialog = Some(Dialog::ConfirmShop(item.clone()));
            }
        }
        self.ensure_requirements(item.clone());
        ui.separator();
        ui.strong(self.t("Requirements"));
        if self.game == Game::Fh3 {
            ui.label(self.t("Requirements are not provided by the catalog. Check the GitHub project before installing."));
        } else if item.requirements.is_empty() && self.requirements_pending.contains(&item.slug) {
            ui.label(self.t("Checking the FH2Mods website…"));
        } else if item.requirements.is_empty()
            && let Some(error) = self.requirements_errors.get(&item.slug)
        {
            ui.colored_label(
                palette.orange,
                self.t("Requirements could not be verified."),
            );
            ui.label(error);
        } else {
            self.draw_requirement_rows(ui, &item.requirements);
            if self.requirements_pending.contains(&item.slug) {
                ui.label(
                    self.t("Checking the FH2Mods website; API requirements may be incomplete."),
                );
            }
            if let Some(error) = self.requirements_errors.get(&item.slug) {
                ui.colored_label(palette.orange, error);
                ui.label(
                    self.t("API requirements may be incomplete. Refresh the catalog to retry."),
                );
            }
        }
        let plugin_context =
            serde_json::json!({"game": self.game.name(), "root": self.root, "mod": item});
        if let Some(message) = super::plugins::draw_plugin_surface_panels(
            ui,
            &self.plugins.loaded,
            "shop_requirements",
            &plugin_context,
        ) {
            self.status = message;
        }
        if let Some(message) = super::plugins::draw_plugin_actions(
            ui,
            &self.plugins.loaded,
            "shop_requirements",
            &plugin_context,
        ) {
            self.status = message;
        }
    }
}

fn nonempty<'a>(value: &'a str, fallback: &'a str) -> &'a str {
    if value.is_empty() { fallback } else { value }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_selector_displays_translations_but_filters_with_api_values() {
        let context = egui::Context::default();
        let translator = Translator::new("pl").unwrap();
        let catalog = vec![
            CatalogMod {
                name: "Example".into(),
                category: "Cars".into(),
                ..Default::default()
            },
            CatalogMod {
                name: "Another".into(),
                category: "cars".into(),
                ..Default::default()
            },
        ];
        let mut sort = ShopSort::Newest;
        let mut category = None;
        let mut draw = |ctx: &egui::Context| {
            egui::CentralPanel::default().show(ctx, |ui| {
                shop_filters(
                    ui,
                    &mut sort,
                    &mut category,
                    &catalog,
                    Game::Fh2,
                    &translator,
                );
            });
        };
        let input = |events| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(920.0, 400.0),
            )),
            events,
            ..Default::default()
        };
        for label in ["Wszystkie kategorie", "Samochody"] {
            let output = context.run(input(vec![]), &mut draw);
            let position = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == label => {
                        Some(text.pos + text.galley.size() / 2.0)
                    }
                    _ => None,
                })
                .expect("translated category should be visible");
            for pressed in [true, false] {
                let _ = context.run(
                    input(vec![
                        egui::Event::PointerMoved(position),
                        egui::Event::PointerButton {
                            pos: position,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ]),
                    &mut draw,
                );
            }
        }
        let output = context.run(input(vec![]), &mut draw);
        assert!(output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == "Samochody")
        }));
        drop(draw);
        assert_eq!(category.as_deref(), Some("Cars"));
        assert_eq!(
            visible_catalog(
                &catalog,
                Game::Fh2,
                "samochody",
                category.as_deref(),
                &translator
            )
            .len(),
            2
        );
        assert_eq!(
            visible_catalog(
                &catalog,
                Game::Fh2,
                "cars",
                category.as_deref(),
                &translator
            )
            .len(),
            2
        );
        assert_eq!(category_label("Unknown", &translator), "Unknown");
        assert_eq!(
            category_label("QoL", &translator),
            category_label("QOL", &translator)
        );
    }

    #[test]
    fn category_selector_is_next_to_sort_and_resets_when_unavailable() {
        let context = egui::Context::default();
        let translator = Translator::new("en").unwrap();
        let catalog = vec![
            CatalogMod {
                category: "Cars".into(),
                fast_furious_supported: true,
                ..Default::default()
            },
            CatalogMod {
                category: "Visuals".into(),
                ..Default::default()
            },
        ];
        let mut sort = ShopSort::Newest;
        let mut category = None;
        let mut game = Game::Fh2;
        let input = |events| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(920.0, 400.0),
            )),
            events,
            ..Default::default()
        };
        let mut draw = |ctx: &egui::Context| {
            egui::CentralPanel::default().show(ctx, |ui| {
                shop_filters(
                    ui,
                    &mut sort,
                    &mut category,
                    &catalog,
                    game.clone(),
                    &translator,
                );
            });
        };
        let output = context.run(input(vec![]), &mut draw);
        let text_position = |output: &egui::FullOutput, label: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == label => {
                        Some(text.pos + text.galley.size() / 2.0)
                    }
                    _ => None,
                })
                .expect("filter option should be visible")
        };
        let sort_pos = text_position(&output, "Newest first");
        let category_pos = text_position(&output, "All categories");
        assert!(category_pos.x > sort_pos.x);
        assert!((category_pos.y - sort_pos.y).abs() < 1.0);
        for target in ["All categories", "Visuals"] {
            let output = context.run(input(vec![]), &mut draw);
            let position = text_position(&output, target);
            for pressed in [true, false] {
                let _ = context.run(
                    input(vec![
                        egui::Event::PointerMoved(position),
                        egui::Event::PointerButton {
                            pos: position,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ]),
                    &mut draw,
                );
            }
        }
        drop(draw);
        assert_eq!(category.as_deref(), Some("Visuals"));
        game = Game::Fh2FastFurious;
        let _ = context.run(input(vec![]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                shop_filters(
                    ui,
                    &mut sort,
                    &mut category,
                    &catalog,
                    game.clone(),
                    &translator,
                );
            });
        });
        assert_eq!(category, None);
        category = Some("cars".into());
        let _ = context.run(input(vec![]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                shop_filters(
                    ui,
                    &mut sort,
                    &mut category,
                    &catalog,
                    game.clone(),
                    &translator,
                );
            });
        });
        assert_eq!(category.as_deref(), Some("Cars"));
        let _ = context.run(input(vec![]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                shop_filters(
                    ui,
                    &mut sort,
                    &mut category,
                    &catalog[1..],
                    game.clone(),
                    &translator,
                );
            });
        });
        assert_eq!(category, None);
    }

    #[test]
    fn shop_view_selector_switches_both_ways() {
        let context = egui::Context::default();
        let translator = Translator::new("en").unwrap();
        let view = std::cell::Cell::new(ShopView::List);
        let mut draw = |ctx: &egui::Context| {
            egui::CentralPanel::default().show(ctx, |ui| {
                if let Some(selected) = shop_view_selector(ui, view.get(), &translator) {
                    view.set(selected);
                }
            });
        };
        let input = |events| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(500.0, 400.0),
            )),
            events,
            ..Default::default()
        };
        for (current, label, expected) in [
            ("List", "Tiles", ShopView::Tiles),
            ("Tiles", "List", ShopView::List),
        ] {
            for target in [current, label] {
                let output = context.run(input(vec![]), &mut draw);
                let position = output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.job.text == target => {
                            Some(text.pos + text.galley.size() / 2.0)
                        }
                        _ => None,
                    })
                    .expect("view option should be visible");
                for pressed in [true, false] {
                    let _ = context.run(
                        input(vec![
                            egui::Event::PointerMoved(position),
                            egui::Event::PointerButton {
                                pos: position,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ]),
                        &mut draw,
                    );
                }
            }
            assert_eq!(view.get(), expected);
        }
    }

    #[test]
    fn shop_header_keeps_compact_controls_on_the_right() {
        let context = egui::Context::default();
        let translator = Translator::new("en").unwrap();
        for width in [920.0, 1180.0] {
            let output = context.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 400.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        draw_shop_header(ui, ShopView::List, &translator, true, false);
                    });
                },
            );
            let text_x = |label: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.job.text == label => {
                            Some(text.pos.x)
                        }
                        _ => None,
                    })
                    .expect("header label should be visible")
            };
            let refresh = text_x("Refresh catalog");
            let open = text_x("Open FH2Mods");
            let selector = text_x("List");
            assert!(
                refresh > width - 440.0,
                "controls should be compact and right-aligned"
            );
            assert!(refresh < open && open < selector);
            assert!(selector > width - 150.0);
            for label in ["Refresh catalog", "Open FH2Mods"] {
                let text_rect = output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.job.text == label => {
                            Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                        }
                        _ => None,
                    })
                    .unwrap();
                let button_width = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Rect(rect)
                            if rect.rect.contains_rect(text_rect)
                                && rect.fill != Color32::TRANSPARENT =>
                        {
                            Some(rect.rect.width())
                        }
                        _ => None,
                    })
                    .fold(f32::INFINITY, f32::min);
                assert!(button_width < 180.0, "{label}: width {button_width}");
            }
        }
    }

    #[test]
    fn installed_tile_renders_cover_name_author_and_badge() {
        let context = egui::Context::default();
        let translator = Translator::new("en").unwrap();
        let item = CatalogMod {
            slug: "example".into(),
            name: "Example".into(),
            author: "Creator".into(),
            ..Default::default()
        };
        let palette = super::super::colors::Palette::for_theme("fh2mods");
        let texture = context.load_texture(
            "test-cover",
            egui::ColorImage::new([2, 2], Color32::WHITE),
            egui::TextureOptions::LINEAR,
        );
        let output = context.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                draw_tile(
                    ui,
                    egui::Rect::from_min_size(egui::pos2(20.0, 20.0), egui::vec2(180.0, 232.0)),
                    &item,
                    Some(&texture),
                    None,
                    true,
                    true,
                    palette,
                    &translator,
                );
            });
        });
        assert!(output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Rect(rect)
                if rect.brush.as_ref().is_some_and(|brush| brush.fill_texture_id == texture.id()))
        }));
        assert!(output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Circle(circle) if circle.fill == palette.green)
        }));
        for label in ["Example", "Creator"] {
            assert!(output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == label)
            }));
        }
    }

    #[test]
    fn hovered_tile_outline_overlays_rounded_image() {
        let context = egui::Context::default();
        let translator = Translator::new("en").unwrap();
        let item = CatalogMod {
            slug: "example".into(),
            name: "Example".into(),
            ..Default::default()
        };
        let palette = super::super::colors::Palette::for_theme("fh2mods");
        let texture = context.load_texture(
            "rounded-cover",
            egui::ColorImage::new([4, 2], Color32::WHITE),
            egui::TextureOptions::LINEAR,
        );
        let rect = egui::Rect::from_min_size(egui::pos2(20.0, 20.0), egui::vec2(180.0, 232.0));
        let mut draw = |ctx: &egui::Context| {
            egui::CentralPanel::default().show(ctx, |ui| {
                draw_tile(
                    ui,
                    rect,
                    &item,
                    Some(&texture),
                    None,
                    false,
                    true,
                    palette,
                    &translator,
                );
            });
        };
        let screen = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(500.0, 400.0),
        ));
        let _ = context.run(
            egui::RawInput {
                screen_rect: screen,
                events: vec![egui::Event::PointerMoved(egui::pos2(60.0, 60.0))],
                ..Default::default()
            },
            &mut draw,
        );
        let output = context.run(
            egui::RawInput {
                screen_rect: screen,
                ..Default::default()
            },
            &mut draw,
        );
        let (image_index, image) = output
            .shapes
            .iter()
            .enumerate()
            .find_map(|(index, shape)| match &shape.shape {
                egui::Shape::Rect(image)
                    if image
                        .brush
                        .as_ref()
                        .is_some_and(|brush| brush.fill_texture_id == texture.id()) =>
                {
                    Some((index, image))
                }
                _ => None,
            })
            .expect("cover should be rendered");
        assert_eq!(
            image.corner_radius,
            egui::CornerRadius {
                nw: 5,
                ne: 5,
                sw: 0,
                se: 0
            }
        );
        assert_eq!(
            image.brush.as_ref().unwrap().uv,
            egui::Rect::from_min_max(egui::pos2(0.25, 0.0), egui::pos2(0.75, 1.0))
        );
        let outline_index = output
            .shapes
            .iter()
            .position(|shape| {
                matches!(
                    &shape.shape, egui::Shape::Rect(outline)
                        if outline.rect.contains_rect(rect) && outline.stroke.color == palette.accent
                )
            })
            .expect("hovered tile should have an outline");
        assert!(outline_index > image_index);
        let output = context.run(
            egui::RawInput {
                screen_rect: screen,
                events: vec![egui::Event::PointerMoved(egui::pos2(180.0, 230.0))],
                ..Default::default()
            },
            &mut draw,
        );
        assert!(output.shapes.iter().any(|shape| matches!(
            &shape.shape, egui::Shape::Rect(outline)
                if outline.rect.contains_rect(rect) && outline.stroke.color == palette.accent
        )));
    }

    #[test]
    fn tile_hover_animates_growing_and_shrinking_without_relayout() {
        let context = egui::Context::default();
        let translator = Translator::new("en").unwrap();
        let item = CatalogMod {
            slug: "animated".into(),
            name: "Animated".into(),
            ..Default::default()
        };
        let palette = super::super::colors::Palette::for_theme("fh2mods");
        let rect = egui::Rect::from_min_size(egui::pos2(20.0, 20.0), egui::vec2(180.0, 232.0));
        let frame = |time, events| {
            let output = context.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(500.0, 400.0),
                    )),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        draw_tile(
                            ui,
                            rect,
                            &item,
                            None,
                            None,
                            false,
                            true,
                            palette,
                            &translator,
                        );
                    });
                },
            );
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Rect(background)
                        if background.fill == palette.panel
                            && background.rect.width() >= rect.width()
                            && background.rect.width() < 190.0 =>
                    {
                        Some(background.rect)
                    }
                    _ => None,
                })
                .expect("tile background should be rendered")
        };
        let baseline = frame(
            0.0,
            vec![egui::Event::PointerMoved(egui::pos2(400.0, 300.0))],
        );
        let growing = frame(
            0.03,
            vec![egui::Event::PointerMoved(egui::pos2(60.0, 60.0))],
        );
        let mut largest = growing;
        for step in 2..=6 {
            largest = frame(step as f64 * 0.03, vec![]);
        }
        assert!(growing.width() > baseline.width() && growing.width() < largest.width());
        assert!((largest.width() / baseline.width() - 1.02).abs() < 0.001);
        assert_eq!(largest.center(), baseline.center());
        let shrinking = frame(
            0.21,
            vec![egui::Event::PointerMoved(egui::pos2(400.0, 300.0))],
        );
        assert!(shrinking.width() < largest.width() && shrinking.width() > baseline.width());
        let mut settled = shrinking;
        for step in 8..=12 {
            settled = frame(step as f64 * 0.03, vec![]);
        }
        assert!((settled.width() - baseline.width()).abs() < 0.01);
    }

    fn click_tile(position: egui::Pos2, enabled: bool) -> Option<TileAction> {
        let context = egui::Context::default();
        let translator = Translator::new("en").unwrap();
        let item = CatalogMod {
            slug: "example".into(),
            name: "Example".into(),
            author: "Author".into(),
            ..Default::default()
        };
        let rect = egui::Rect::from_min_size(egui::pos2(20.0, 20.0), egui::vec2(180.0, 232.0));
        let mut action = None;
        let mut draw = |ctx: &egui::Context| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.allocate_exact_size(egui::vec2(400.0, 250.0), egui::Sense::hover());
                if let Some(selected) = draw_tile(
                    ui,
                    rect,
                    &item,
                    None,
                    None,
                    true,
                    enabled,
                    super::super::colors::Palette::for_theme("fh2mods"),
                    &translator,
                ) {
                    action = Some(selected);
                }
            });
        };
        let input = |events| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(500.0, 400.0),
            )),
            events,
            ..Default::default()
        };
        let _ = context.run(
            input(vec![egui::Event::PointerMoved(egui::pos2(400.0, 300.0))]),
            &mut draw,
        );
        let _ = context.run(input(vec![egui::Event::PointerMoved(position)]), &mut draw);
        for pressed in [true, false] {
            let _ = context.run(
                input(vec![
                    egui::Event::PointerMoved(position),
                    egui::Event::PointerButton {
                        pos: position,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]),
                &mut draw,
            );
        }
        action
    }

    #[test]
    fn tile_opens_details_or_downloads_without_also_opening_details() {
        assert_eq!(
            click_tile(egui::pos2(60.0, 60.0), true),
            Some(TileAction::Open)
        );
        assert_eq!(
            click_tile(egui::pos2(60.0, 211.0), true),
            Some(TileAction::Open)
        );
        assert_eq!(
            click_tile(egui::pos2(180.0, 230.0), true),
            Some(TileAction::Download)
        );
        assert_eq!(click_tile(egui::pos2(180.0, 230.0), false), None);
        assert_eq!(
            click_tile(egui::pos2(18.5, 60.0), true),
            Some(TileAction::Open)
        );
    }

    #[test]
    fn quick_install_requires_the_same_conditions_as_details() {
        let item = CatalogMod {
            repository: "owner/repo".into(),
            fast_furious_supported: false,
            ..Default::default()
        };
        assert!(can_install(&item, Game::Fh2, true, false));
        assert!(!can_install(&item, Game::Fh2, false, false));
        assert!(!can_install(&item, Game::Fh2, true, true));
        assert!(!can_install(&item, Game::Fh2FastFurious, true, false));
        assert!(!can_install(&CatalogMod::default(), Game::Fh2, true, false));
    }

    #[test]
    fn fh3_shop_only_shows_and_installs_its_own_mods() {
        let translator = Translator::new("en").unwrap();
        let catalog = [
            CatalogMod {
                name: "FH2 mod".into(),
                repository: "owner/fh2".into(),
                ..Default::default()
            },
            CatalogMod {
                name: "FH3 mod".into(),
                repository: "owner/fh3".into(),
                games: Some(vec!["fh3".into()]),
                fh3_catalog: true,
                ..Default::default()
            },
        ];
        let visible = visible_catalog(&catalog, Game::Fh3, "", None, &translator);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].name, "FH3 mod");
        assert!(can_install(visible[0], Game::Fh3, true, false));
        assert!(!can_install(visible[0], Game::Fh2, true, false));
        assert!(!can_install(&catalog[0], Game::Fh3, true, false));
    }

    #[test]
    fn fast_furious_shop_shows_only_supported_search_results() {
        let translator = Translator::new("en").unwrap();
        let catalog = vec![
            CatalogMod {
                name: "Supported mod".into(),
                author: "Author".into(),
                fast_furious_supported: true,
                ..Default::default()
            },
            CatalogMod {
                name: "Unsupported mod".into(),
                author: "Author".into(),
                ..Default::default()
            },
        ];
        let ff = visible_catalog(&catalog, Game::Fh2FastFurious, "author", None, &translator);
        assert_eq!(ff.len(), 1);
        assert_eq!(ff[0].name, "Supported mod");
        assert_eq!(
            visible_catalog(&catalog, Game::Fh2, "author", None, &translator).len(),
            2
        );
        assert!(visible_catalog(&catalog, Game::Fh3, "", None, &translator).is_empty());
    }

    #[test]
    fn fast_furious_only_mod_is_excluded_from_fh2_shop_and_installation() {
        let translator = Translator::new("en").unwrap();
        let catalog = vec![
            CatalogMod {
                name: "Fast & Furious Extra Options".into(),
                category: "FF only".into(),
                repository: "owner/ff-extra-options".into(),
                fast_furious_supported: true,
                games: Some(vec!["fh2-fast-furious".into()]),
                ..Default::default()
            },
            CatalogMod {
                name: "Shared".into(),
                games: Some(vec!["fh2".into(), "fh2-fast-furious".into()]),
                ..Default::default()
            },
        ];
        let fh2 = visible_catalog(&catalog, Game::Fh2, "", None, &translator);
        assert_eq!(fh2.len(), 1);
        assert_eq!(fh2[0].name, "Shared");
        assert!(available_categories(&catalog, Game::Fh2).is_empty());
        assert_eq!(
            visible_catalog(&catalog, Game::Fh2FastFurious, "", None, &translator).len(),
            2
        );
        assert!(!can_install(&catalog[0], Game::Fh2, true, false));
        assert!(can_install(&catalog[0], Game::Fh2FastFurious, true, false));
    }

    #[test]
    fn categories_combine_with_game_and_search_and_ignore_empty_or_duplicate_labels() {
        let translator = Translator::new("en").unwrap();
        let catalog = vec![
            CatalogMod {
                name: "Roadster".into(),
                author: "Alex".into(),
                category: " Cars ".into(),
                fast_furious_supported: true,
                ..Default::default()
            },
            CatalogMod {
                name: "Rally".into(),
                author: "Alex".into(),
                category: "cars".into(),
                ..Default::default()
            },
            CatalogMod {
                name: "Lights".into(),
                author: "Alex".into(),
                category: "Visuals".into(),
                fast_furious_supported: true,
                ..Default::default()
            },
            CatalogMod {
                name: "Uncategorized".into(),
                fast_furious_supported: true,
                ..Default::default()
            },
        ];
        assert_eq!(
            available_categories(&catalog, Game::Fh2),
            ["Cars", "Visuals"]
        );
        assert_eq!(
            available_categories(&catalog, Game::Fh2FastFurious),
            ["Cars", "Visuals"]
        );
        assert!(available_categories(&catalog, Game::Fh3).is_empty());
        let matches = visible_catalog(
            &catalog,
            Game::Fh2FastFurious,
            "alex",
            Some("CARS"),
            &translator,
        );
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].name, "Roadster");
        assert_eq!(
            visible_catalog(&catalog, Game::Fh2, "alex", Some("cars"), &translator).len(),
            2
        );
        assert!(
            visible_catalog(&catalog, Game::Fh2, "lights", Some("Cars"), &translator).is_empty()
        );
        assert!(visible_catalog(&catalog, Game::Fh2, "", Some("Car"), &translator).is_empty());
        assert_eq!(
            visible_catalog(&catalog, Game::Fh2, "", None, &translator).len(),
            4
        );
    }
}
