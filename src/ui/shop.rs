use super::{
    App, Dialog, ShopSort, match_catalog, pane_ui, split_rect, table_row, table_selection,
};
use crate::core::Game;
use crate::registry::CatalogMod;
use eframe::egui;
use egui::RichText;
use url::Url;

fn visible_catalog<'a>(catalog: &'a [CatalogMod], game: Game, needle: &str) -> Vec<&'a CatalogMod> {
    catalog
        .iter()
        .filter(|item| {
            item.supports_game(game)
                && format!(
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
        })
        .collect()
}

impl App {
    pub(super) fn draw_shop(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette();
        if self.game == Game::Fh3 {
            ui.label("The FH2Mods shop is not available for Forza Horizon 3.");
            return;
        }
        ui.horizontal(|ui| {
            ui.label(self.t("Catalog from fh2mods.com"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let width = (ui.available_width() / 2.0 - 4.0).max(120.0);
                if ui
                    .add_sized([width, 34.0], egui::Button::new(self.t("Open FH2Mods")))
                    .clicked()
                    && let Err(error) = open::that("https://fh2mods.com/mods")
                {
                    self.status = format!("Could not open FH2Mods: {error}");
                }
                if ui
                    .add_enabled_ui(
                        !self.catalog_loading && !self.catalog_downloads_loading,
                        |ui| {
                            ui.add_sized(
                                [width, 34.0],
                                egui::Button::new(self.t("Refresh catalog")),
                            )
                        },
                    )
                    .inner
                    .clicked()
                {
                    self.refresh_catalog();
                }
            });
        });
        ui.colored_label(
            palette.green,
            if self.catalog_loading {
                self.t("Loading FH2Mods catalog…")
            } else if self.catalog.is_empty() {
                self.t("Registry catalog has not been loaded.")
            } else {
                let count = self
                    .catalog
                    .iter()
                    .filter(|item| item.supports_game(self.game))
                    .count();
                self.translator
                    .format("Loaded {p0} FH2 mods.", &[&count.to_string()])
            },
        );
        if self.catalog_downloads_loading {
            ui.label(self.t("Loading download counts..."));
        } else if let Some(error) = &self.catalog_downloads_error {
            ui.colored_label(
                palette.red,
                format!("Could not load all download counts: {error}"),
            );
        }
        let search_hint = self.t("Search mods, author, category, or summary…");
        let sort_newest = self.t("Newest first");
        let sort_oldest = self.t("Oldest first");
        let sort_name_asc = self.t("Name A–Z");
        let sort_name_desc = self.t("Name Z–A");
        let sort_popular = self.t("Most popular");
        ui.add_sized(
            [ui.available_width(), 34.0],
            egui::TextEdit::singleline(&mut self.shop_query).hint_text(search_hint),
        );
        let prior_sort = self.shop_sort;
        egui::ComboBox::from_id_salt("shop-sort")
            .width((ui.available_width() - 24.0).clamp(0.0, 320.0))
            .selected_text(match self.shop_sort {
                ShopSort::Newest => sort_newest.clone(),
                ShopSort::Oldest => sort_oldest.clone(),
                ShopSort::NameAsc => sort_name_asc.clone(),
                ShopSort::NameDesc => sort_name_desc.clone(),
                ShopSort::MostPopular => sort_popular.clone(),
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.shop_sort, ShopSort::Newest, sort_newest);
                ui.selectable_value(&mut self.shop_sort, ShopSort::Oldest, sort_oldest);
                ui.selectable_value(&mut self.shop_sort, ShopSort::NameAsc, sort_name_asc);
                ui.selectable_value(&mut self.shop_sort, ShopSort::NameDesc, sort_name_desc);
                ui.selectable_value(&mut self.shop_sort, ShopSort::MostPopular, sort_popular);
            });
        if self.shop_sort != prior_sort {
            self.sort_catalog();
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
            .filter_map(|installed| match_catalog(&self.catalog, installed))
            .map(|item| item.slug.as_str())
            .collect();
        let visible = visible_catalog(&self.catalog, self.game, &needle);
        let focus_id = ui.make_persistent_id("shop-table-keyboard-focus");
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
    }

    fn draw_catalog_details(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette();
        let item = self
            .selected_catalog
            .as_ref()
            .and_then(|slug| {
                self.catalog
                    .iter()
                    .find(|item| &item.slug == slug && item.supports_game(self.game))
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
                        RichText::new(format!("Could not load cover: {error}")).color(palette.red),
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
            let tooltip = self.translator.format("Downloads: {p0}", &[&downloads]);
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
            let can_install = self.root.is_some()
                && item.supports_game(self.game)
                && (!item.download_url.is_empty() || !item.repository.is_empty())
                && !self.installing;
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
        if item.requirements.is_empty() && self.requirements_pending.contains(&item.slug) {
            ui.label("Checking the FH2Mods website…");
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
    }
}

fn nonempty<'a>(value: &'a str, fallback: &'a str) -> &'a str {
    if value.is_empty() { fallback } else { value }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_furious_shop_shows_only_supported_search_results() {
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
        let ff = visible_catalog(&catalog, Game::Fh2FastFurious, "author");
        assert_eq!(ff.len(), 1);
        assert_eq!(ff[0].name, "Supported mod");
        assert_eq!(visible_catalog(&catalog, Game::Fh2, "author").len(), 2);
        assert!(visible_catalog(&catalog, Game::Fh3, "").is_empty());
    }
}
