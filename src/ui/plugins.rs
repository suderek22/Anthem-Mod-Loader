use super::{App, Tab};
use crate::plugins::{Plugin, View, Widget};
use anyhow::{Context, Result};
use eframe::egui;

enum PluginRow {
    Installed(String, Option<crate::plugins::Metadata>),
    Available(crate::registry::CatalogPlugin),
}

fn plugin_rows(
    installed: Vec<(String, Option<crate::plugins::Metadata>)>,
    catalog: &[crate::registry::CatalogPlugin],
    query: &str,
    sort_by_name: bool,
) -> Vec<PluginRow> {
    let available = catalog.iter().filter(|plugin| {
        !installed
            .iter()
            .filter_map(|(_, metadata)| metadata.as_ref())
            .any(|metadata| {
                crate::github::same_repository(&metadata.repository, &plugin.repository)
            })
    });
    let mut rows: Vec<_> = installed
        .iter()
        .cloned()
        .map(|(folder, metadata)| PluginRow::Installed(folder, metadata))
        .chain(available.cloned().map(PluginRow::Available))
        .collect();
    let query = query.trim().to_lowercase();
    rows.retain(|row| {
        match row {
            PluginRow::Installed(folder, metadata) => metadata.as_ref().map_or_else(
                || folder.to_lowercase(),
                |item| format!("{} {} {}", item.name, item.author, item.description).to_lowercase(),
            ),
            PluginRow::Available(item) => {
                format!("{} {} {}", item.name, item.repository, item.description).to_lowercase()
            }
        }
        .contains(&query)
    });
    if sort_by_name {
        rows.sort_by_cached_key(|row| match row {
            PluginRow::Installed(folder, metadata) => metadata
                .as_ref()
                .map_or(folder.as_str(), |item| item.name.as_str())
                .to_lowercase(),
            PluginRow::Available(item) => item.name.to_lowercase(),
        });
    }
    rows
}

fn automatic_update_targets<'a>(
    opted_in: &std::collections::HashSet<String>,
    candidates: impl IntoIterator<Item = &'a crate::plugins::Metadata>,
    all: bool,
) -> Vec<crate::plugins::Metadata> {
    let mut seen = std::collections::HashSet::new();
    candidates
        .into_iter()
        .filter(|metadata| {
            (all || opted_in.contains(&metadata.id))
                && !metadata.repository.is_empty()
                && seen.insert(metadata.id.clone())
        })
        .cloned()
        .collect()
}

fn draw_plugin_panel(
    ui: &mut egui::Ui,
    plugin: &Plugin,
    surface: &str,
    panel: &str,
    context: &serde_json::Value,
) -> Result<Option<String>> {
    let response = plugin.invoke(&serde_json::json!({
        "method": "render",
        "surface": surface,
        "panel": panel,
        "context": context,
    }))?;
    let view: View = serde_json::from_value(response).context("Invalid plugin panel")?;
    view.validate()?;
    if let Some(milliseconds) = view.repaint_after_ms {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(
                milliseconds.clamp(100, 60_000),
            ));
    }
    let mut event = None;
    let mut status = None;
    ui.push_id((&plugin.metadata.id, surface, panel), |ui| {
        draw_plugin_widgets(ui, view.widgets, &mut event, &mut status)
    })
    .inner?;
    if let Some((id, value)) = event {
        let response = plugin.invoke(&serde_json::json!({
            "method": "event",
            "surface": surface,
            "panel": panel,
            "id": id,
            "value": value,
            "context": context,
        }))?;
        return Ok(response
            .get("status")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned));
    }
    Ok(status)
}

fn draw_plugin_widgets(
    ui: &mut egui::Ui,
    widgets: Vec<Widget>,
    event: &mut Option<(String, serde_json::Value)>,
    status: &mut Option<String>,
) -> Result<()> {
    for widget in widgets {
        match widget {
            Widget::Heading { text } => {
                ui.heading(text);
            }
            Widget::Label { text } => {
                ui.label(text);
            }
            Widget::Markdown { text } => {
                if draw_markdown(ui, &text) {
                    *status = Some("Only HTTP and HTTPS links can be opened.".to_owned());
                }
            }
            Widget::Separator => {
                ui.separator();
            }
            Widget::Button { id, label } => {
                if ui.push_id(&id, |ui| ui.button(label)).inner.clicked() {
                    *event = Some((id, serde_json::Value::Null));
                }
            }
            Widget::Checkbox {
                id,
                label,
                mut value,
            } => {
                if ui
                    .push_id(&id, |ui| ui.checkbox(&mut value, label))
                    .inner
                    .changed()
                {
                    *event = Some((id, serde_json::json!(value)));
                }
            }
            Widget::TextInput {
                id,
                label,
                mut value,
            } => {
                ui.horizontal(|ui| {
                    ui.label(label);
                    if ui
                        .add(egui::TextEdit::singleline(&mut value).id_salt(&id))
                        .changed()
                    {
                        *event = Some((id, serde_json::json!(value)));
                    }
                });
            }
            Widget::Select {
                id,
                label,
                mut value,
                options,
            } => {
                let selected = options
                    .iter()
                    .find(|option| option.id == value)
                    .map_or(value.as_str(), |option| option.label.as_str())
                    .to_owned();
                ui.horizontal(|ui| {
                    ui.label(label);
                    egui::ComboBox::from_id_salt(&id)
                        .selected_text(selected)
                        .show_ui(ui, |ui| {
                            for option in options {
                                if ui
                                    .selectable_value(&mut value, option.id, option.label)
                                    .changed()
                                {
                                    *event = Some((id.clone(), serde_json::json!(value)));
                                }
                            }
                        });
                });
            }
            Widget::ButtonRow { buttons } => {
                ui.horizontal_wrapped(|ui| {
                    for button in buttons {
                        if ui
                            .push_id(&button.id, |ui| ui.button(button.label))
                            .inner
                            .clicked()
                        {
                            *event = Some((button.id, serde_json::Value::Null));
                        }
                    }
                });
            }
            Widget::Columns { id, left, right } => {
                ui.push_id(&id, |ui| -> Result<()> {
                    let (rect, _) =
                        ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
                    let (left_rect, right_rect) = super::split_rect(
                        ui,
                        "split",
                        rect,
                        0.42,
                        180.0,
                        220.0,
                        ui.visuals().widgets.noninteractive.bg_stroke.color,
                    );
                    draw_plugin_widgets(&mut super::pane_ui(ui, left_rect), left, event, status)?;
                    egui::ScrollArea::vertical()
                        .id_salt("details")
                        .auto_shrink([false, false])
                        .show(
                            &mut super::pane_ui(ui, right_rect.shrink2(egui::vec2(6.0, 0.0))),
                            |ui| draw_plugin_widgets(ui, right, event, status),
                        )
                        .inner
                })
                .inner?;
            }
            Widget::Table {
                id,
                columns,
                rows,
                selected,
            } => {
                draw_plugin_table(ui, &id, &columns, &rows, selected.as_deref(), event);
            }
            Widget::Image { id, data, alt } => {
                let texture = plugin_image(ui.ctx(), &id, &data)?;
                ui.add(egui::Image::new(&texture).fit_to_exact_size(
                    texture.size_vec2() * (ui.available_width() / texture.size_vec2().x).min(1.0),
                ))
                .on_hover_text(alt);
            }
        }
    }
    Ok(())
}

fn plugin_image(ctx: &egui::Context, id: &str, data: &str) -> Result<egui::TextureHandle> {
    use base64::Engine;
    use std::hash::{Hash, Hasher};
    let key = egui::Id::new(("plugin-image", id));
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    data.hash(&mut hasher);
    let hash = hasher.finish();
    if let Some((cached_hash, texture)) =
        ctx.data_mut(|cache| cache.get_temp::<(u64, egui::TextureHandle)>(key))
        && cached_hash == hash
    {
        return Ok(texture);
    }
    anyhow::ensure!(data.len() <= 700_000, "Plugin image is too large");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .context("Invalid plugin image encoding")?;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .context("Invalid plugin image format")?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let image = reader
        .decode()
        .context("Could not decode plugin image")?
        .to_rgba8();
    let texture = ctx.load_texture(
        id,
        egui::ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        ),
        egui::TextureOptions::LINEAR,
    );
    ctx.data_mut(|cache| cache.insert_temp(key, (hash, texture.clone())));
    Ok(texture)
}

fn draw_plugin_table(
    ui: &mut egui::Ui,
    id: &str,
    columns: &[crate::plugins::WidgetOption],
    rows: &[crate::plugins::TableRow],
    selected: Option<&str>,
    event: &mut Option<(String, serde_json::Value)>,
) {
    let visuals = ui.visuals();
    let palette = super::colors::Palette {
        bg: visuals.panel_fill,
        panel: visuals.widgets.hovered.bg_fill,
        editor: visuals.extreme_bg_color,
        border: visuals.widgets.noninteractive.bg_stroke.color,
        fg: visuals.text_color(),
        dim: visuals.weak_text_color(),
        accent: visuals.selection.stroke.color,
        select: visuals.selection.bg_fill,
        stripe: visuals.faint_bg_color,
        green: visuals.text_color(),
        red: visuals.error_fg_color,
        orange: visuals.warn_fg_color,
    };
    ui.push_id(id, |ui| {
        let width = ui.available_width().max(1.0);
        let widths: Vec<_> = if columns.len() == 3 {
            vec![width * 0.15, width * 0.62, width * 0.23]
        } else {
            vec![width / columns.len() as f32; columns.len()]
        };
        let headers: Vec<_> = columns
            .iter()
            .map(|column| (column.label.as_str(), palette.dim))
            .collect();
        super::table_row(ui, &widths, &headers, false, true, false, palette);
        let focus_id = ui.make_persistent_id("selection");
        egui::ScrollArea::vertical()
            .id_salt("rows")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (index, row) in rows.iter().enumerate() {
                    let cells: Vec<_> = row
                        .cells
                        .iter()
                        .map(|cell| (cell.as_str(), palette.fg))
                        .collect();
                    let response = ui
                        .push_id(&row.id, |ui| {
                            super::table_row(
                                ui,
                                &widths,
                                &cells,
                                selected == Some(&row.id),
                                false,
                                index % 2 == 1,
                                palette,
                            )
                        })
                        .inner
                        .on_hover_text(row.cells.join(" | "));
                    if let Some(value) = super::table_selection(
                        ui,
                        &response,
                        &row.id,
                        index.checked_sub(1).map(|i| rows[i].id.as_str()),
                        rows.get(index + 1).map(|row| row.id.as_str()),
                        focus_id,
                    ) {
                        *event = Some((id.to_owned(), serde_json::json!(value)));
                    }
                }
            });
    });
}

fn remove_unsafe_markdown_links(commands: &mut Vec<egui::OutputCommand>, start: usize) -> bool {
    let mut index = 0;
    let mut rejected = false;
    commands.retain(|command| {
        let generated = index >= start;
        index += 1;
        if generated && let egui::OutputCommand::OpenUrl(link) = command {
            let safe = url::Url::parse(&link.url).is_ok_and(|url| {
                matches!(url.scheme(), "http" | "https")
                    && url.host_str().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
            });
            if !safe {
                rejected = true;
                return false;
            }
        }
        true
    });
    rejected
}

fn strip_markdown_html(text: &str) -> String {
    #[derive(Default)]
    enum HtmlState {
        #[default]
        Text,
        Tag(Option<char>),
        Comment,
    }

    // Match egui_commonmark's parser options so HTML spans exclude code and links.
    let options = pulldown_cmark::Options::ENABLE_TABLES
        | pulldown_cmark::Options::ENABLE_TASKLISTS
        | pulldown_cmark::Options::ENABLE_STRIKETHROUGH
        | pulldown_cmark::Options::ENABLE_FOOTNOTES
        | pulldown_cmark::Options::ENABLE_DEFINITION_LIST;
    let mut result = String::with_capacity(text.len());
    let mut last = 0;
    let mut state = HtmlState::default();
    for (event, range) in pulldown_cmark::Parser::new_ext(text, options).into_offset_iter() {
        if matches!(
            event,
            pulldown_cmark::Event::Html(_) | pulldown_cmark::Event::InlineHtml(_)
        ) {
            result.push_str(&text[last..range.start]);
            let mut chars = text[range.clone()].chars().peekable();
            while let Some(ch) = chars.next() {
                match &mut state {
                    HtmlState::Text if ch == '<' => {
                        if chars.clone().take(3).collect::<String>() == "!--" {
                            chars.next();
                            chars.next();
                            chars.next();
                            state = HtmlState::Comment;
                        } else {
                            state = HtmlState::Tag(None);
                        }
                    }
                    HtmlState::Text => result.push(ch),
                    HtmlState::Tag(quote) => {
                        if ch == '\n' || ch == '\r' {
                            result.push(ch);
                        }
                        if *quote == Some(ch) {
                            *quote = None;
                        } else if quote.is_none() {
                            if ch == '"' || ch == '\'' {
                                *quote = Some(ch);
                            } else if ch == '>' {
                                state = HtmlState::Text;
                            }
                        }
                    }
                    HtmlState::Comment => {
                        if ch == '\n' || ch == '\r' {
                            result.push(ch);
                        }
                        if ch == '-' && chars.clone().take(2).collect::<String>() == "->" {
                            chars.next();
                            chars.next();
                            state = HtmlState::Text;
                        }
                    }
                }
            }
            last = range.end;
        }
    }
    result.push_str(&text[last..]);
    result
}

fn draw_markdown(ui: &mut egui::Ui, text: &str) -> bool {
    let start = ui.ctx().output(|output| output.commands.len());
    ui.scope(|ui| {
        ui.style_mut().url_in_tooltip = true;
        // Larger launcher interaction sizes misalign list markers with their text.
        ui.spacing_mut().interact_size.y = ui.text_style_height(&egui::TextStyle::Body);
        let mut cache = egui_commonmark::CommonMarkCache::default();
        egui_commonmark::CommonMarkViewer::new()
            .explicit_image_uri_scheme(true)
            .show(ui, &mut cache, &strip_markdown_html(text));
    });
    ui.ctx()
        .output_mut(|output| remove_unsafe_markdown_links(&mut output.commands, start))
}

fn load_disabled_plugin_settings(
    paths: &[std::path::PathBuf],
    cache: &mut std::collections::HashMap<
        std::path::PathBuf,
        Result<crate::plugins::Plugin, String>,
    >,
) {
    for path in paths {
        cache
            .entry(path.clone())
            .or_insert_with(|| crate::plugins::load(path).map_err(|error| format!("{error:#}")));
    }
}

fn plugin_card_header(
    ui: &mut egui::Ui,
    state: &mut egui::collapsing_header::CollapsingState,
    folder: &str,
    metadata: Option<&crate::plugins::Metadata>,
    badge_color: Option<egui::Color32>,
    actions: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let mut badge_left = ui.max_rect().right();
    let row = ui.horizontal(|ui| {
        ui.allocate_space(egui::vec2(32.0, 0.0));
        let width = (ui.available_width() - 230.0).max(60.0);
        ui.allocate_ui_with_layout(
            egui::vec2(width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                let name_size = egui::TextStyle::Body.resolve(ui.style()).size * 1.15;
                ui.label(
                    egui::RichText::new(metadata.map_or(folder, |item| &item.name))
                        .size(name_size)
                        .strong(),
                );
                if let Some(metadata) = metadata {
                    if metadata.version.is_empty() {
                        ui.label(&metadata.author);
                    } else {
                        ui.label(format!("{} · v{}", metadata.author, metadata.version));
                    }
                    ui.label(&metadata.description);
                }
            },
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            actions(ui);
            let (badge, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::hover());
            badge_left = badge.left();
            if let Some(color) = badge_color {
                super::paint_installed_badge(ui, badge.center(), color);
            }
        });
    });
    let rect = row.response.rect;
    let clickable = egui::Rect::from_min_max(
        rect.min,
        egui::pos2(badge_left.max(rect.left()), rect.bottom()),
    );
    let response = ui.interact(clickable, state.id().with("header"), egui::Sense::click());
    if response.clicked() {
        state.toggle(ui);
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::CollapsingHeader,
            ui.is_enabled(),
            state.is_open(),
            metadata.map_or(folder, |item| &item.name),
        )
    });
    let icon = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 16.0, rect.center().y),
        egui::Vec2::splat(ui.spacing().icon_width),
    );
    egui::collapsing_header::paint_default_icon(
        ui,
        state.openness(ui.ctx()),
        &response.clone().with_new_rect(icon),
    );
    response
}

pub(super) fn draw_plugin_actions(
    ui: &mut egui::Ui,
    plugins: &[Plugin],
    surface: &str,
    context: &serde_json::Value,
) -> Option<String> {
    let mut status = None;
    for plugin in plugins {
        for action in plugin
            .contributions
            .actions
            .iter()
            .filter(|action| action.surface == surface)
        {
            if ui
                .push_id((&plugin.metadata.id, surface, &action.id), |ui| {
                    ui.button(&action.label)
                })
                .inner
                .clicked()
            {
                match plugin.invoke(&serde_json::json!({
                    "method": "action",
                    "surface": surface,
                    "id": action.id,
                    "context": context,
                })) {
                    Ok(response) => {
                        status = response
                            .get("status")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_owned);
                    }
                    Err(error) => {
                        status = Some(format!("{}: {error:#}", plugin.metadata.name));
                    }
                }
            }
        }
    }
    status
}

pub(super) fn draw_plugin_surface_panels(
    ui: &mut egui::Ui,
    plugins: &[Plugin],
    surface: &str,
    context: &serde_json::Value,
) -> Option<String> {
    let mut status = None;
    for plugin in plugins {
        for panel in plugin
            .contributions
            .panels
            .iter()
            .filter(|panel| panel.surface == surface)
        {
            ui.strong(&panel.label);
            match draw_plugin_panel(ui, plugin, surface, &panel.id, context) {
                Ok(Some(message)) => status = Some(message),
                Ok(None) => {}
                Err(error) => {
                    ui.colored_label(
                        ui.visuals().error_fg_color,
                        format!("{}: {error:#}", plugin.metadata.name),
                    );
                }
            }
        }
    }
    status
}

impl App {
    pub(super) fn refresh_plugin_catalog(&mut self) {
        if self.plugin_catalog_loading {
            return;
        }
        self.plugin_catalog_loading = true;
        self.plugin_catalog_error = None;
        if !self.worker(|sender| {
            let result =
                crate::registry::fetch_plugin_catalog().map_err(|error| format!("{error:#}"));
            let _ = sender.send(super::UiEvent::PluginCatalog(result));
        }) {
            self.plugin_catalog_loading = false;
            self.plugin_catalog_error = Some("Could not start plugin catalog loader.".into());
        }
    }

    fn installed_plugin_ids(&mut self) -> Option<std::collections::HashSet<String>> {
        let mut ids: std::collections::HashSet<String> = self
            .plugins
            .loaded
            .iter()
            .map(|plugin| plugin.metadata.id.clone())
            .chain(
                self.newly_installed_plugins
                    .iter()
                    .map(|plugin| plugin.id.clone()),
            )
            .collect();
        for path in &self.plugins.disabled {
            let metadata = path
                .file_name()
                .and_then(|folder| folder.to_str())
                .and_then(|folder| self.prefs.plugin_metadata.get(folder))
                .or_else(|| {
                    self.disabled_plugin_settings
                        .get(path)
                        .and_then(|result| result.as_ref().ok())
                        .map(|plugin| &plugin.metadata)
                });
            let Some(metadata) = metadata else {
                self.status = self
                    .t("Open plugin settings first to verify the identity of disabled plugins.");
                return None;
            };
            ids.insert(metadata.id.clone());
        }
        Some(ids)
    }

    pub(super) fn install_catalog_plugin(&mut self, plugin: crate::registry::CatalogPlugin) {
        if self.installing || self.pending_plugin_restart.is_some() {
            self.status = self.t("Wait for the current operation to finish.");
            return;
        }
        let Some(ids) = self.installed_plugin_ids() else {
            return;
        };
        self.installing = true;
        self.status = self.t("Installing plugin…");
        if !self.worker(move |sender| {
            let result = (|| -> anyhow::Result<_> {
                let update = crate::github::latest_release(&plugin.repository, None, true)?
                    .context("Plugin has no release")?;
                crate::github::validate_release_repository(
                    &update.download_url,
                    &plugin.repository,
                )?;
                let scratch = tempfile::tempdir()?;
                let archive = scratch.path().join("plugin.zip");
                let mut file = std::fs::File::create(&archive)?;
                crate::github::download_release(&update, &mut file)?;
                drop(file);
                let directory = crate::plugins::plugins_dir()?;
                crate::plugin_install::install_catalog(
                    &archive,
                    &directory,
                    &ids,
                    &plugin.repository,
                )
            })()
            .map_err(|error| format!("{error:#}"));
            let _ = sender.send(super::UiEvent::PluginInstalled(result));
        }) {
            self.installing = false;
        }
    }

    fn start_plugin_install(&mut self, files: &[egui::DroppedFile]) {
        if self.installing || self.dialog.is_some() || self.pending_plugin_restart.is_some() {
            self.status = self.t("Wait for the current operation to finish.");
            return;
        }
        if files.len() != 1 {
            self.status = self.t("Drop one plugin folder or ZIP at a time.");
            return;
        }
        let Some(source) = files[0].path.clone() else {
            self.status = self.t("The dropped file has no local path.");
            return;
        };
        let Some(ids) = self.installed_plugin_ids() else {
            return;
        };
        self.installing = true;
        self.status = self.t("Installing plugin…");
        if !self.worker(move |sender| {
            let result = crate::plugins::plugins_dir()
                .and_then(|directory| crate::plugin_install::install(&source, &directory, &ids))
                .map_err(|error| format!("{error:#}"));
            let _ = sender.send(super::UiEvent::PluginInstalled(result));
        }) {
            self.installing = false;
        }
    }

    fn draw_plugin_drop_target(&mut self, ui: &mut egui::Ui, target: egui::Rect) {
        let (hovering, dropped) = ui.ctx().input(|input| {
            (
                !input.raw.hovered_files.is_empty(),
                input.raw.dropped_files.clone(),
            )
        });
        if !hovering && dropped.is_empty() {
            return;
        }
        if hovering {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(30));
        }
        match super::file_drag_position(ui.ctx()) {
            Ok(position) if target.contains(position) => {
                if hovering {
                    let palette = self.palette();
                    ui.painter()
                        .rect_filled(target, 8.0, palette.bg.gamma_multiply(0.85));
                    ui.painter().rect_stroke(
                        target,
                        8.0,
                        egui::Stroke::new(2.0_f32, palette.accent),
                        egui::StrokeKind::Inside,
                    );
                    ui.painter().text(
                        target.center(),
                        egui::Align2::CENTER_CENTER,
                        self.t("Drop a plugin folder or ZIP here to install."),
                        egui::TextStyle::Heading.resolve(ui.style()),
                        palette.fg,
                    );
                }
                if !dropped.is_empty() {
                    self.start_plugin_install(&dropped);
                }
            }
            Ok(_) if !dropped.is_empty() => {
                self.status = self.t("Drop the folder or ZIP over the Plugins page.");
            }
            Err(error) if !dropped.is_empty() => {
                self.status = format!("Could not determine drop position: {error:#}");
            }
            _ => {}
        }
    }

    pub(super) fn check_automatic_plugin_updates(&mut self) {
        let active = self.plugins.loaded.iter().filter_map(|plugin| {
            let folder = plugin.directory.file_name()?.to_str()?;
            (!self.prefs.pending_plugin_removals.contains_key(folder)).then_some(&plugin.metadata)
        });
        let disabled = self.plugins.disabled.iter().filter_map(|path| {
            path.file_name()
                .and_then(|folder| folder.to_str())
                .filter(|folder| !self.prefs.pending_plugin_removals.contains_key(*folder))
                .and_then(|folder| self.prefs.plugin_metadata.get(folder))
        });
        let candidates: Vec<_> = active.chain(disabled).collect();
        let opted_in: std::collections::HashSet<_> = self
            .prefs
            .plugin_auto_check_updates
            .union(&self.prefs.plugin_auto_install_updates)
            .cloned()
            .collect();
        let targets: Vec<_> =
            automatic_update_targets(&opted_in, candidates, self.prefs.plugin_auto_update_all)
                .into_iter()
                .filter(|metadata| {
                    !self.plugin_updates_staged.contains(&metadata.id)
                        && !self.plugin_update_pending.contains(&metadata.id)
                        && !self.plugin_update_installing.contains(&metadata.id)
                })
                .collect();
        if targets.is_empty() {
            return;
        }

        let ids: Vec<_> = targets.iter().map(|metadata| metadata.id.clone()).collect();
        let context = self.ctx();
        if self.spawn_worker(false, move |sender| {
            for metadata in targets {
                let result = crate::github::latest_release(
                    &metadata.repository,
                    Some(&metadata.version),
                    false,
                )
                .map_err(|error| format!("{error:#}"));
                if sender
                    .send(super::UiEvent::PluginUpdateCheck {
                        id: metadata.id,
                        automatic: true,
                        result,
                    })
                    .is_err()
                {
                    break;
                }
                context.request_repaint();
            }
        }) {
            self.plugin_update_pending.extend(ids);
        }
    }

    fn check_all_plugin_updates(&mut self, candidates: Vec<crate::plugins::Metadata>) {
        let mut seen = std::collections::HashSet::new();
        let targets: Vec<_> = candidates
            .into_iter()
            .filter(|metadata| {
                !metadata.repository.is_empty()
                    && seen.insert(metadata.id.clone())
                    && !self.plugin_update_pending.contains(&metadata.id)
                    && !self.plugin_update_installing.contains(&metadata.id)
                    && !self.plugin_updates_staged.contains(&metadata.id)
            })
            .collect();
        if targets.is_empty() {
            self.status = self.t("No plugin updates can be checked right now.");
            return;
        }
        let ids: Vec<_> = targets.iter().map(|metadata| metadata.id.clone()).collect();
        let context = self.ctx();
        if self.worker(move |sender| {
            for metadata in targets {
                let result = crate::github::latest_release(
                    &metadata.repository,
                    Some(&metadata.version),
                    true,
                )
                .map_err(|error| format!("{error:#}"));
                if sender
                    .send(super::UiEvent::PluginUpdateCheck {
                        id: metadata.id,
                        automatic: false,
                        result,
                    })
                    .is_err()
                {
                    break;
                }
                context.request_repaint();
            }
        }) {
            self.plugin_update_pending.extend(ids);
            self.status = self.t("Checking for plugin updates…");
        }
    }

    fn check_plugin_update(&mut self, metadata: &crate::plugins::Metadata) {
        if metadata.repository.is_empty()
            || self.plugin_update_pending.contains(&metadata.id)
            || self.plugin_update_installing.contains(&metadata.id)
            || self.plugin_updates_staged.contains(&metadata.id)
        {
            return;
        }
        let id = metadata.id.clone();
        let worker_id = id.clone();
        let repository = metadata.repository.clone();
        let version = metadata.version.clone();
        if self.worker(move |sender| {
            let result = crate::github::latest_release(&repository, Some(&version), true)
                .map_err(|error| format!("{error:#}"));
            let _ = sender.send(super::UiEvent::PluginUpdateCheck {
                id: worker_id,
                automatic: false,
                result,
            });
        }) {
            self.plugin_update_pending.insert(id);
            self.status = self.t("Checking for plugin updates…");
        }
    }

    pub(super) fn stage_plugin_update(&mut self, id: &str, update: crate::github::ReleaseUpdate) {
        if self.plugin_update_installing.contains(id) || self.plugin_updates_staged.contains(id) {
            return;
        }
        let active = self.plugins.loaded.iter().find_map(|plugin| {
            (plugin.metadata.id == id).then(|| {
                plugin
                    .directory
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(|folder| (folder.to_owned(), plugin.metadata.clone()))
            })?
        });
        let disabled = self.plugins.disabled.iter().find_map(|path| {
            let folder = path.file_name()?.to_str()?;
            let metadata = self.prefs.plugin_metadata.get(folder)?;
            (metadata.id == id).then(|| (folder.to_owned(), metadata.clone()))
        });
        let Some((folder, metadata)) = active.or(disabled) else {
            self.plugin_update_errors.insert(
                id.to_owned(),
                "Plugin folder or metadata is unavailable.".into(),
            );
            return;
        };
        if self.prefs.pending_plugin_removals.contains_key(&folder) {
            self.plugin_update_errors
                .insert(id.to_owned(), "Plugin removal is pending.".into());
            return;
        }
        let id = id.to_owned();
        let worker_id = id.clone();
        if self.worker(move |sender| {
            let result = crate::plugins::plugins_dir()
                .and_then(|root| {
                    crate::plugin_updates::stage_release(&root, &folder, &metadata, &update)
                })
                .map_err(|error| format!("{error:#}"));
            let _ = sender.send(super::UiEvent::PluginUpdateStaged {
                id: worker_id,
                result,
            });
        }) {
            self.plugin_update_installing.insert(id);
            self.status = self.t("Downloading plugin update…");
        }
    }

    fn discard_plugin_update(&mut self, id: &str) {
        if self.plugin_update_installing.contains(id) {
            return;
        }
        let id = id.to_owned();
        let worker_id = id.clone();
        if self.worker(move |sender| {
            let result = crate::plugins::plugins_dir()
                .and_then(|root| crate::plugin_updates::discard_staged(&root, &worker_id))
                .map_err(|error| format!("{error:#}"));
            let _ = sender.send(super::UiEvent::PluginUpdateDiscarded {
                id: worker_id,
                result,
            });
        }) {
            self.plugin_update_installing.insert(id);
        }
    }

    fn draw_plugin_update_options(
        &mut self,
        ui: &mut egui::Ui,
        metadata: &crate::plugins::Metadata,
    ) {
        if metadata.repository.is_empty() {
            return;
        }
        let mut automatic = self.prefs.plugin_auto_check_updates.contains(&metadata.id);
        if ui
            .checkbox(&mut automatic, self.t("Automatically check for updates"))
            .changed()
        {
            if automatic {
                self.prefs
                    .plugin_auto_check_updates
                    .insert(metadata.id.clone());
            } else {
                self.prefs.plugin_auto_check_updates.remove(&metadata.id);
            }
            if let Err(error) = self.prefs.save() {
                if automatic {
                    self.prefs.plugin_auto_check_updates.remove(&metadata.id);
                } else {
                    self.prefs
                        .plugin_auto_check_updates
                        .insert(metadata.id.clone());
                }
                self.status = format!("Could not save plugin settings: {error:#}");
            }
        }
        let mut automatic_install = self
            .prefs
            .plugin_auto_install_updates
            .contains(&metadata.id);
        if ui
            .checkbox(
                &mut automatic_install,
                self.t("Automatically download plugin updates"),
            )
            .on_hover_text(self.t("Updates are installed after restarting the launcher."))
            .changed()
        {
            if automatic_install {
                self.prefs
                    .plugin_auto_install_updates
                    .insert(metadata.id.clone());
            } else {
                self.prefs.plugin_auto_install_updates.remove(&metadata.id);
            }
            if let Err(error) = self.prefs.save() {
                if automatic_install {
                    self.prefs.plugin_auto_install_updates.remove(&metadata.id);
                } else {
                    self.prefs
                        .plugin_auto_install_updates
                        .insert(metadata.id.clone());
                }
                self.status = format!("Could not save plugin settings: {error:#}");
            }
        }
        if self.plugin_update_pending.contains(&metadata.id) {
            ui.label(self.t("Checking for plugin updates…"));
        }
        if self.plugin_update_installing.contains(&metadata.id) {
            ui.label(self.t("Processing plugin update…"));
        }
        if self.plugin_updates_staged.contains(&metadata.id) {
            ui.label(self.t("Plugin update staged. Restart the launcher to install it."));
            if self.prefs.disabled_plugins.iter().any(|folder| {
                self.prefs
                    .plugin_metadata
                    .get(folder)
                    .is_some_and(|item| item.id == metadata.id)
            }) {
                ui.label(self.t("Disabled plugins are updated after they are enabled."));
            }
            if ui
                .add_enabled(
                    !self.plugin_update_installing.contains(&metadata.id),
                    egui::Button::new(self.t("Discard staged update")),
                )
                .clicked()
            {
                self.discard_plugin_update(&metadata.id);
            }
        }
        if let Some(error) = self.plugin_update_errors.get(&metadata.id) {
            ui.colored_label(
                ui.visuals().error_fg_color,
                self.translator
                    .format("Plugin update failed: {p0}", &[error]),
            );
        }
    }

    fn set_plugin_enabled(
        &mut self,
        folder: &str,
        enabled: bool,
        metadata: Option<&crate::plugins::Metadata>,
    ) {
        let previous_disabled = self.prefs.disabled_plugins.clone();
        let previous_metadata = self.prefs.plugin_metadata.clone();
        if let Some(metadata) = metadata {
            self.prefs
                .plugin_metadata
                .insert(folder.to_owned(), metadata.clone());
        }

        if enabled {
            self.prefs.disabled_plugins.remove(folder);
        } else {
            self.prefs.disabled_plugins.insert(folder.to_owned());
        }
        match self.prefs.save() {
            Ok(()) => {
                self.status = self.t("Restart the launcher to apply plugin changes.");
                self.pending_plugin_restart = Some(super::PluginRestart::Changes);
                self.ctx().request_repaint();
            }
            Err(error) => {
                self.prefs.disabled_plugins = previous_disabled;
                self.prefs.plugin_metadata = previous_metadata;
                self.status = format!("Could not save plugin settings: {error:#}");
            }
        }
    }

    pub(super) fn schedule_plugin_removal(
        &mut self,
        folder: &str,
        metadata: Option<&crate::plugins::Metadata>,
    ) {
        let result = (|| -> Result<String> {
            crate::plugin_updates::folder_name(folder)?;
            if let Some(metadata) = metadata {
                anyhow::ensure!(
                    !self.plugin_updates_staged.contains(&metadata.id)
                        && !self.plugin_update_installing.contains(&metadata.id),
                    "Discard the staged plugin update before removing this plugin"
                );
            }
            let directory = crate::plugins::plugins_dir()?;
            anyhow::ensure!(
                crate::plugin_updates::regular_metadata(&directory)?.is_dir(),
                "Plugins folder is unavailable"
            );
            let plugin = directory.join(folder);
            anyhow::ensure!(
                crate::plugin_updates::regular_metadata(&plugin)?.is_dir(),
                "Plugin folder is unavailable"
            );
            crate::plugin_updates::digest_file(&plugin.join("plugin.dll"))
        })();
        let digest = match result {
            Ok(digest) => digest,
            Err(error) => {
                self.status = format!("Could not schedule plugin removal: {error:#}");
                return;
            }
        };
        let previous = self.prefs.clone();
        self.prefs
            .pending_plugin_removals
            .insert(folder.to_owned(), digest);
        if let Some(metadata) = metadata {
            self.prefs
                .plugin_metadata
                .insert(folder.to_owned(), metadata.clone());
        }
        match self.prefs.save() {
            Ok(()) => {
                self.status = self.t("Plugin will be removed after restarting the launcher.");
                self.pending_plugin_restart = Some(super::PluginRestart::Changes);
                self.ctx().request_repaint();
            }
            Err(error) => {
                self.prefs = previous;
                self.status = format!("Could not save plugin removal: {error:#}");
            }
        }
    }

    fn cancel_plugin_removal(&mut self, folder: &str) {
        let previous = self.prefs.pending_plugin_removals.remove(folder);
        if let Err(error) = self.prefs.save() {
            if let Some(digest) = previous {
                self.prefs
                    .pending_plugin_removals
                    .insert(folder.to_owned(), digest);
            }
            self.status = format!("Could not cancel plugin removal: {error:#}");
        } else {
            self.status = self.t("Plugin removal cancelled.");
        }
    }

    pub(super) fn draw_plugins(&mut self, ui: &mut egui::Ui) {
        let drop_target = ui.max_rect();
        egui::ScrollArea::vertical()
            .id_salt("plugins-page")
            .auto_shrink([false, false])
            .show(ui, |ui| self.draw_plugin_page_contents(ui));
        self.draw_plugin_drop_target(ui, drop_target);
    }

    fn draw_plugin_page_contents(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading(self.t("Plugins"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(self.t("Open plugins folder")).clicked() {
                    match crate::plugins::plugins_dir()
                        .and_then(|path| open::that(path).context("Could not open plugins folder"))
                    {
                        Ok(()) => {}
                        Err(error) => self.status = format!("{error:#}"),
                    }
                }
            });
        });
        ui.label(self.t("Plugins are native code and run with the launcher's permissions."));
        ui.label(self.t("Changes to enabled plugins take effect after restarting the launcher."));
        ui.horizontal(|ui| {
            ui.label(self.t("Catalog from thelapboard.com"));
            if ui
                .add_enabled(
                    !self.plugin_catalog_loading,
                    egui::Button::new(self.t("Refresh")),
                )
                .clicked()
            {
                self.refresh_plugin_catalog();
            }
        });
        if self.plugin_catalog_loading {
            ui.label(self.t("Loading plugin catalog…"));
        }
        if let Some(error) = &self.plugin_catalog_error {
            ui.colored_label(
                ui.visuals().error_fg_color,
                format!("{}: {error}", self.t("Plugin catalog failed")),
            );
        }
        for error in &self.plugins.errors {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }

        let mut rows: Vec<_> = self
            .plugins
            .loaded
            .iter()
            .filter_map(|plugin| {
                plugin.directory.file_name().map(|name| {
                    (
                        name.to_string_lossy().into_owned(),
                        Some(plugin.metadata.clone()),
                    )
                })
            })
            .collect();
        rows.extend(self.plugins.disabled.iter().filter_map(|path| {
            let folder = path.file_name()?.to_string_lossy().into_owned();
            let metadata = self
                .prefs
                .plugin_metadata
                .get(&folder)
                .cloned()
                .or_else(|| {
                    self.disabled_plugin_settings
                        .get(path)
                        .and_then(|result| result.as_ref().ok())
                        .map(|plugin| plugin.metadata.clone())
                });
            Some((folder, metadata))
        }));
        rows.extend(
            self.newly_installed_plugins
                .iter()
                .map(|metadata| (metadata.id.clone(), Some(metadata.clone()))),
        );
        let candidates: Vec<_> = rows
            .iter()
            .filter(|(folder, _)| !self.prefs.pending_plugin_removals.contains_key(folder))
            .filter(|(folder, _)| {
                !self
                    .newly_installed_plugins
                    .iter()
                    .any(|item| item.id == *folder)
            })
            .filter_map(|(_, metadata)| metadata.clone())
            .collect();

        ui.horizontal_wrapped(|ui| {
            let previous = self.prefs.plugin_auto_update_all;
            let label = self.t("Automatically update plugins");
            if ui
                .checkbox(&mut self.prefs.plugin_auto_update_all, label)
                .on_hover_text(self.t("Updates are downloaded automatically and installed after restart. Individual plugin settings still apply."))
                .changed()
            {
                if let Err(error) = self.prefs.save() {
                    self.prefs.plugin_auto_update_all = previous;
                    self.status = format!("Could not save plugin settings: {error:#}");
                } else if self.prefs.plugin_auto_update_all {
                    self.check_automatic_plugin_updates();
                }
            }
            if ui.button(self.t("Check all updates")).clicked() {
                self.check_all_plugin_updates(candidates);
            }
        });
        ui.add_space(8.0);
        let total = plugin_rows(rows.clone(), &self.plugin_catalog, "", false).len();
        ui.strong(format!("{} ({total})", self.t("Plugins")));
        ui.label(self.t("Drop a plugin folder or ZIP here to install."));
        let search_hint = self.t("Search plugins");
        let default_label = self.t("Default");
        let name_label = self.t("By name");
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.plugin_query).hint_text(search_hint));
            ui.selectable_value(&mut self.plugin_sort_by_name, false, default_label);
            ui.selectable_value(&mut self.plugin_sort_by_name, true, name_label);
        });
        let rows = plugin_rows(
            rows,
            &self.plugin_catalog,
            &self.plugin_query,
            self.plugin_sort_by_name,
        );
        for row in rows {
            let (folder, metadata) = match row {
                PluginRow::Installed(folder, metadata) => (folder, metadata),
                PluginRow::Available(plugin) => {
                    let metadata = crate::plugins::Metadata {
                        id: String::new(),
                        name: plugin.name.clone(),
                        author: plugin.repository.clone(),
                        version: String::new(),
                        repository: plugin.repository.clone(),
                        description: plugin.description.clone(),
                    };
                    ui.group(|ui| {
                        ui.set_min_width(ui.available_width());
                        let mut state =
                            egui::collapsing_header::CollapsingState::load_with_default_open(
                                ui.ctx(),
                                ui.make_persistent_id((
                                    "available-plugin-card",
                                    &plugin.repository,
                                )),
                                false,
                            );
                        plugin_card_header(
                            ui,
                            &mut state,
                            &plugin.name,
                            Some(&metadata),
                            None,
                            |ui| {
                                if ui
                                    .add_enabled(
                                        !self.installing,
                                        egui::Button::new(self.t("Install")),
                                    )
                                    .clicked()
                                {
                                    self.dialog =
                                        Some(super::Dialog::InstallCatalogPlugin(plugin.clone()));
                                }
                            },
                        );
                        state.show_body_unindented(ui, |ui| {
                            ui.separator();
                            if ui.button(self.t("Open")).clicked() {
                                self.update_app_link(&format!(
                                    "https://github.com/{}",
                                    plugin.repository
                                ));
                            }
                        });
                    });
                    ui.add_space(4.0);
                    continue;
                }
            };
            let enabled = !self.prefs.disabled_plugins.contains(&folder);
            let pending = self.prefs.pending_plugin_removals.contains_key(&folder);
            let needs_restart = self
                .newly_installed_plugins
                .iter()
                .any(|item| item.id == folder);
            ui.group(|ui| {
                ui.set_min_width(ui.available_width());
                let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
                    ui.ctx(),
                    ui.make_persistent_id(("plugin-card", &folder)),
                    false,
                );
                plugin_card_header(
                    ui,
                    &mut state,
                    &folder,
                    metadata.as_ref(),
                    Some(self.palette().green),
                    |ui| {
                        if pending {
                            if ui.button(self.t("Cancel removal")).clicked() {
                                self.cancel_plugin_removal(&folder);
                            }
                        } else {
                            if ui
                                .button(self.t(if enabled { "Disable" } else { "Enable" }))
                                .clicked()
                            {
                                self.set_plugin_enabled(&folder, !enabled, metadata.as_ref());
                            }
                            if ui
                                .add_enabled(!needs_restart, egui::Button::new(self.t("Settings")))
                                .clicked()
                            {
                                self.selected_plugin_settings =
                                    metadata.as_ref().map(|item| item.id.clone());
                                self.settings_topic = 2;
                                self.tab = Tab::Settings;
                            }
                        }
                    },
                );
                state.show_body_unindented(ui, |ui| {
                    ui.separator();
                    if pending {
                        ui.label(self.t("Plugin will be removed after restarting the launcher."));
                        if let Some(metadata) = metadata.as_ref()
                            && self.plugin_updates_staged.contains(&metadata.id)
                        {
                            self.draw_plugin_update_options(ui, metadata);
                        }
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            if let Some(metadata) = metadata.as_ref().filter(|_| !needs_restart) {
                                if ui
                                    .add_enabled(
                                        !metadata.repository.is_empty()
                                            && !self.plugin_update_pending.contains(&metadata.id)
                                            && !self
                                                .plugin_update_installing
                                                .contains(&metadata.id)
                                            && !self.plugin_updates_staged.contains(&metadata.id),
                                        egui::Button::new(self.t("Check updates")),
                                    )
                                    .clicked()
                                {
                                    self.check_plugin_update(metadata);
                                }
                                if let Some(update) = self.plugin_updates.get(&metadata.id).cloned()
                                {
                                    let version = update.version.clone();
                                    if ui
                                        .add_enabled(
                                            !self.plugin_update_installing.contains(&metadata.id)
                                                && !self
                                                    .plugin_updates_staged
                                                    .contains(&metadata.id),
                                            egui::Button::new(format!(
                                                "{}: {version}",
                                                self.t("Update")
                                            )),
                                        )
                                        .clicked()
                                    {
                                        self.stage_plugin_update(&metadata.id, update);
                                    }
                                    if ui.button(self.t("Open release")).clicked() {
                                        self.update_app_link(&format!(
                                            "https://github.com/{}/releases/latest",
                                            metadata.repository
                                        ));
                                    }
                                }
                                if !metadata.repository.is_empty()
                                    && ui.button(self.t("Report a bug")).clicked()
                                {
                                    self.update_app_link(&format!(
                                        "https://github.com/{}/issues/new?labels=bug",
                                        metadata.repository
                                    ));
                                }
                            }
                            if ui.button(self.t("Remove")).clicked() {
                                self.dialog = Some(super::Dialog::RemovePlugin(
                                    folder.clone(),
                                    metadata.clone(),
                                ));
                            }
                        });
                        if let Some(metadata) = metadata.as_ref().filter(|_| !needs_restart) {
                            self.draw_plugin_update_options(ui, metadata);
                        }
                        if needs_restart {
                            ui.label(self.t("Restart to initialize this plugin."));
                        }
                    }
                });
            });
            ui.add_space(4.0);
        }
    }

    pub(super) fn draw_plugin_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading(self.t("Plugins"));
        ui.label(self.t("Plugin changes take effect after restarting the launcher."));
        load_disabled_plugin_settings(&self.plugins.disabled, &mut self.disabled_plugin_settings);
        let mut status = None;
        let mut retry = None;
        egui::ScrollArea::vertical()
            .id_salt("plugin-settings")
            .show(ui, |ui| {
                ui.strong(self.t("General"));
                ui.label(
                    self.t("Plugins are native code and run with the launcher's permissions."),
                );
                if ui.button(self.t("Open plugins folder")).clicked() {
                    match crate::plugins::plugins_dir()
                        .and_then(|path| open::that(path).context("Could not open plugins folder"))
                    {
                        Ok(()) => {}
                        Err(error) => status = Some(format!("{error:#}")),
                    }
                }
                for (path, result) in &self.disabled_plugin_settings {
                    if let Err(error) = result {
                        ui.colored_label(
                            ui.visuals().error_fg_color,
                            format!("{}: {error}", path.display()),
                        );
                        if ui.button(self.t("Retry")).clicked() {
                            retry = Some(path.clone());
                        }
                    }
                }
                for plugin in self.plugins.loaded.iter().chain(
                    self.disabled_plugin_settings
                        .values()
                        .filter_map(|result| result.as_ref().ok()),
                ) {
                    ui.separator();
                    let heading = ui.heading(&plugin.metadata.name);
                    if self.plugins.disabled.contains(&plugin.directory) {
                        ui.label(self.t("Disabled (settings only)"));
                    }
                    if self.selected_plugin_settings.as_deref() == Some(&plugin.metadata.id) {
                        heading.scroll_to_me(Some(egui::Align::TOP));
                        self.selected_plugin_settings = None;
                    }
                    for panel in &plugin.contributions.settings {
                        ui.strong(&panel.label);
                        match draw_plugin_panel(
                            ui,
                            plugin,
                            "settings",
                            &panel.id,
                            &serde_json::Value::Null,
                        ) {
                            Ok(Some(message)) => status = Some(message),
                            Ok(None) => {}
                            Err(error) => {
                                ui.colored_label(
                                    ui.visuals().error_fg_color,
                                    format!("{}: {error:#}", plugin.metadata.name),
                                );
                            }
                        }
                    }
                }
            });
        if let Some(path) = retry {
            self.disabled_plugin_settings.remove(&path);
        }
        if let Some(message) = status {
            self.status = message;
        }
    }

    pub(super) fn draw_plugin_tab(&mut self, ui: &mut egui::Ui) {
        let Some((plugin_id, panel)) = &self.selected_plugin_tab else {
            return;
        };
        let Some(plugin) = self
            .plugins
            .loaded
            .iter()
            .find(|p| &p.metadata.id == plugin_id)
        else {
            ui.colored_label(
                ui.visuals().error_fg_color,
                "The selected plugin is unavailable.",
            );
            return;
        };
        match draw_plugin_panel(ui, plugin, "tab", panel, &serde_json::Value::Null) {
            Ok(Some(message)) => self.status = message,
            Ok(None) => {}
            Err(error) => {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    format!("{}: {error:#}", plugin.metadata.name),
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "plugins_tests.rs"]
mod tests;
