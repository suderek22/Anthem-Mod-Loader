use super::{App, Tab};
use crate::plugins::{Plugin, View, Widget};
use anyhow::{Context, Result};
use eframe::egui;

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
    if let Some(milliseconds) = view.repaint_after_ms {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(
                milliseconds.clamp(100, 60_000),
            ));
    }
    let mut event = None;
    let mut status = None;
    ui.push_id((&plugin.metadata.id, surface, panel), |ui| {
        for widget in view.widgets {
            match widget {
                Widget::Heading { text } => {
                    ui.heading(text);
                }
                Widget::Label { text } => {
                    ui.label(text);
                }
                Widget::Markdown { text } => {
                    if draw_markdown(ui, &text) {
                        status = Some("Only HTTP and HTTPS links can be opened.".to_owned());
                    }
                }
                Widget::Separator => {
                    ui.separator();
                }
                Widget::Button { id, label } => {
                    if ui.push_id(&id, |ui| ui.button(label)).inner.clicked() {
                        event = Some((id, serde_json::Value::Null));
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
                        event = Some((id, serde_json::json!(value)));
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
                            event = Some((id, serde_json::json!(value)));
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
                                        event = Some((id.clone(), serde_json::json!(value)));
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
                                event = Some((button.id, serde_json::Value::Null));
                            }
                        }
                    });
                }
            }
        }
    });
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

fn draw_markdown(ui: &mut egui::Ui, text: &str) -> bool {
    let start = ui.ctx().output(|output| output.commands.len());
    ui.scope(|ui| {
        ui.style_mut().url_in_tooltip = true;
        let mut cache = egui_commonmark::CommonMarkCache::default();
        egui_commonmark::CommonMarkViewer::new()
            .explicit_image_uri_scheme(true)
            .show(ui, &mut cache, text);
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
            Ok(()) => self.status = self.t("Restart the launcher to apply plugin changes."),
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
            Ok(()) => self.status = self.t("Plugin will be removed after restarting the launcher."),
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
        ui.heading(self.t("Plugins"));
        ui.label(self.t("Plugins are native code and run with the launcher's permissions."));
        ui.label(self.t("Changes to enabled plugins take effect after restarting the launcher."));
        ui.label(self.t("The FH2Mods plugin catalog is not available yet."));
        if ui.button(self.t("Open plugins folder")).clicked() {
            match crate::plugins::plugins_dir()
                .and_then(|path| open::that(path).context("Could not open plugins folder"))
            {
                Ok(()) => {}
                Err(error) => self.status = format!("{error:#}"),
            }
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
            let metadata = self.prefs.plugin_metadata.get(&folder).cloned();
            Some((folder, metadata))
        }));
        let candidates: Vec<_> = rows
            .iter()
            .filter(|(folder, _)| !self.prefs.pending_plugin_removals.contains_key(folder))
            .filter_map(|(_, metadata)| metadata.clone())
            .collect();

        ui.group(|ui| {
            ui.set_min_width(ui.available_width());
            ui.strong(self.t("Automatically update plugins"));
            ui.label(self.t("Updates are downloaded automatically and installed after restart. Individual plugin settings still apply."));
            let previous = self.prefs.plugin_auto_update_all;
            let label = self.t("Automatically update plugins");
            if ui.checkbox(&mut self.prefs.plugin_auto_update_all, label).changed() {
                if let Err(error) = self.prefs.save() {
                    self.prefs.plugin_auto_update_all = previous;
                    self.status = format!("Could not save plugin settings: {error:#}");
                } else if self.prefs.plugin_auto_update_all {
                    self.check_automatic_plugin_updates();
                }
            }
        });
        ui.group(|ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.vertical(|ui| {
                    ui.strong(self.t("Plugin list"));
                    ui.label(self.t("The FH2Mods plugin catalog is not available yet."));
                });
                if ui.button(self.t("Check all updates")).clicked() {
                    self.check_all_plugin_updates(candidates);
                }
            });
        });
        ui.add_space(8.0);
        ui.strong(format!("{} ({})", self.t("Plugins"), rows.len()));
        let search_hint = self.t("Search plugins");
        let default_label = self.t("Default");
        let name_label = self.t("By name");
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.plugin_query).hint_text(search_hint));
            ui.selectable_value(&mut self.plugin_sort_by_name, false, default_label);
            ui.selectable_value(&mut self.plugin_sort_by_name, true, name_label);
        });
        let query = self.plugin_query.trim().to_lowercase();
        rows.retain(|(folder, metadata)| {
            let text = metadata.as_ref().map_or_else(
                || folder.to_lowercase(),
                |item| format!("{} {} {}", item.name, item.author, item.description).to_lowercase(),
            );
            text.contains(&query)
        });
        if self.plugin_sort_by_name {
            rows.sort_by_cached_key(|(folder, metadata)| {
                metadata
                    .as_ref()
                    .map_or(folder.as_str(), |item| item.name.as_str())
                    .to_lowercase()
            });
        }
        egui::ScrollArea::vertical()
            .id_salt("plugins-list")
            .show(ui, |ui| {
                for (folder, metadata) in rows {
                    let enabled = !self.prefs.disabled_plugins.contains(&folder);
                    let pending = self.prefs.pending_plugin_removals.contains_key(&folder);
                    ui.group(|ui| {
                        ui.set_min_width(ui.available_width());
                        let state =
                            egui::collapsing_header::CollapsingState::load_with_default_open(
                                ui.ctx(),
                                ui.make_persistent_id(("plugin-card", &folder)),
                                false,
                            );
                        let mut name_clicked = false;
                        let mut header = state.show_header(ui, |ui| {
                            let width = (ui.available_width() - 230.0).max(120.0);
                            name_clicked = ui
                                .allocate_ui_with_layout(
                                    egui::vec2(width, 0.0),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        ui.strong(
                                            metadata
                                                .as_ref()
                                                .map_or(folder.as_str(), |item| &item.name),
                                        );
                                        if let Some(metadata) = metadata.as_ref() {
                                            ui.label(format!(
                                                "{} · v{}",
                                                metadata.author, metadata.version
                                            ));
                                            ui.label(&metadata.description);
                                        }
                                    },
                                )
                                .response
                                .interact(egui::Sense::click())
                                .clicked();
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if pending {
                                        if ui.button(self.t("Cancel removal")).clicked() {
                                            self.cancel_plugin_removal(&folder);
                                        }
                                    } else {
                                        if ui
                                            .button(self.t(if enabled {
                                                "Disable"
                                            } else {
                                                "Enable"
                                            }))
                                            .clicked()
                                        {
                                            self.set_plugin_enabled(
                                                &folder,
                                                !enabled,
                                                metadata.as_ref(),
                                            );
                                        }
                                        if ui.button(self.t("Settings")).clicked() {
                                            self.selected_plugin_settings =
                                                metadata.as_ref().map(|item| item.id.clone());
                                            self.settings_topic = 2;
                                            self.tab = Tab::Settings;
                                        }
                                    }
                                },
                            );
                        });
                        if name_clicked {
                            header.toggle();
                        }
                        header.body_unindented(|ui| {
                            ui.separator();
                            if pending {
                                ui.label(
                                    self.t("Plugin will be removed after restarting the launcher."),
                                );
                                if let Some(metadata) = metadata.as_ref()
                                    && self.plugin_updates_staged.contains(&metadata.id)
                                {
                                    self.draw_plugin_update_options(ui, metadata);
                                }
                            } else {
                                ui.horizontal_wrapped(|ui| {
                                    if let Some(metadata) = metadata.as_ref() {
                                        if ui
                                            .add_enabled(
                                                !metadata.repository.is_empty()
                                                    && !self
                                                        .plugin_update_pending
                                                        .contains(&metadata.id)
                                                    && !self
                                                        .plugin_update_installing
                                                        .contains(&metadata.id)
                                                    && !self
                                                        .plugin_updates_staged
                                                        .contains(&metadata.id),
                                                egui::Button::new(self.t("Check updates")),
                                            )
                                            .clicked()
                                        {
                                            self.check_plugin_update(metadata);
                                        }
                                        if let Some(update) =
                                            self.plugin_updates.get(&metadata.id).cloned()
                                        {
                                            let version = update.version.clone();
                                            if ui
                                                .add_enabled(
                                                    !self
                                                        .plugin_update_installing
                                                        .contains(&metadata.id)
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
                                if let Some(metadata) = metadata.as_ref() {
                                    self.draw_plugin_update_options(ui, metadata);
                                }
                            }
                        });
                    });
                    ui.add_space(4.0);
                }
            });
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
