use super::{App, Dialog, match_catalog, pane_ui, split_rect, table_row, table_selection};
use crate::core::{self, Game};
use crate::github;
use crate::registry::ModRequirement;
use eframe::egui;
use egui::{Color32, RichText};
use std::fs;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModAction {
    Toggle,
    CheckUpdates,
    Uninstall,
    Reveal,
}

fn mod_context_menu(
    ui: &mut egui::Ui,
    item: &core::InstalledMod,
    installing: bool,
    translator: &crate::settings::Translator,
) -> Option<ModAction> {
    let actions = [
        (
            if item.enabled { "Disable" } else { "Enable" },
            !item.root_loader && !installing,
            ModAction::Toggle,
        ),
        (
            "Check updates",
            !item.repository.is_empty() && !installing,
            ModAction::CheckUpdates,
        ),
        ("Uninstall", !installing, ModAction::Uninstall),
        ("Reveal in File Explorer", true, ModAction::Reveal),
    ];
    for (label, enabled, action) in actions {
        if ui
            .add_enabled(enabled, egui::Button::new(translator.translate(label)))
            .clicked()
        {
            ui.close_menu();
            return Some(action);
        }
    }
    None
}

fn mod_row_context_menu(
    response: &egui::Response,
    item: &core::InstalledMod,
    installing: bool,
    translator: &crate::settings::Translator,
    selected_dll: &mut Option<String>,
    plugins: &[crate::plugins::Plugin],
    context: &serde_json::Value,
    plugin_status: &mut Option<String>,
) -> Option<ModAction> {
    if response.secondary_clicked() {
        *selected_dll = Some(item.dll_name.clone());
        response.request_focus();
    }
    let mut action = None;
    response.context_menu(|ui| {
        action = mod_context_menu(ui, item, installing, translator);
        if let Some(message) =
            super::plugins::draw_plugin_actions(ui, plugins, "installed_context", context)
        {
            *plugin_status = Some(message);
        }
    });
    action
}

fn installed_action_buttons(
    ui: &mut egui::Ui,
    loader_label: &str,
    profiles_label: &str,
    profiles_enabled: bool,
) -> (egui::Response, egui::Response) {
    let loader = ui.button(loader_label);
    let profiles = ui.add_enabled(profiles_enabled, egui::Button::new(profiles_label));
    (loader, profiles)
}

fn game_selector(
    ui: &mut egui::Ui,
    current: &Game,
    unavailable: Option<&str>,
    contributed: &[Game],
    translator: &crate::settings::Translator,
) -> Option<Game> {
    let selected_text = unavailable
        .map(|name| {
            format!(
                "{}: {name}",
                translator.translate("Unavailable plugin game")
            )
        })
        .unwrap_or_else(|| current.name().to_owned());
    let mut selected = None;
    egui::ComboBox::from_id_salt("game-select")
        .width((ui.available_width() - 24.0).max(0.0))
        .selected_text(selected_text)
        .show_ui(ui, |ui| {
            for candidate in Game::ALL.into_iter().chain(contributed.iter().cloned()) {
                if ui
                    .selectable_label(
                        unavailable.is_none() && *current == candidate,
                        candidate.name(),
                    )
                    .clicked()
                {
                    selected = Some(candidate);
                }
            }
        });
    selected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_selector_exposes_plugin_games_and_allows_explicit_missing_game_fallback() {
        fn choose(unavailable: Option<&str>, target: &str) -> Option<Game> {
            let context = egui::Context::default();
            let translator = crate::settings::Translator::new("en").unwrap();
            let contributed = [crate::plugins::PluginGame {
                id: "example".into(),
                name: "Example game".into(),
                mods_folder: "example-mods".into(),
                title_id: "DEADBEEF".into(),
                command_id: None,
            }
            .game("example-plugin")];
            let mut selected = None;
            let mut draw = |ctx: &egui::Context| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if let Some(game) =
                        game_selector(ui, &Game::Fh2, unavailable, &contributed, &translator)
                    {
                        selected = Some(game);
                    }
                });
            };
            let input = |events| egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 500.0),
                )),
                events,
                ..Default::default()
            };
            let position = |output: &egui::FullOutput, text: &str| {
                output.shapes.iter().find_map(|shape| match &shape.shape {
                    egui::Shape::Text(label) if label.galley.job.text == text => {
                        Some(label.pos + label.galley.size() / 2.0)
                    }
                    _ => None,
                })
            };
            let output = context.run(input(vec![]), &mut draw);
            let label = if unavailable.is_some() {
                "Unavailable plugin game: Missing"
            } else {
                "Forza Horizon 2"
            };
            let opener = position(&output, label).expect("game selector should be visible");
            for pressed in [true, false] {
                let _ = context.run(
                    input(vec![
                        egui::Event::PointerMoved(opener),
                        egui::Event::PointerButton {
                            pos: opener,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ]),
                    &mut draw,
                );
            }
            let output = context.run(input(vec![]), &mut draw);
            let choice = position(&output, target).expect("game choice should be visible");
            for pressed in [true, false] {
                let _ = context.run(
                    input(vec![
                        egui::Event::PointerMoved(choice),
                        egui::Event::PointerButton {
                            pos: choice,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ]),
                    &mut draw,
                );
            }
            drop(draw);
            selected
        }

        assert!(matches!(
            choose(None, "Example game"),
            Some(Game::Plugin(_))
        ));
        assert_eq!(choose(Some("Missing"), "Forza Horizon 2"), Some(Game::Fh2));
    }

    fn click_menu_item(
        item: &core::InstalledMod,
        installing: bool,
        label: &str,
    ) -> Option<ModAction> {
        let context = egui::Context::default();
        let translator = crate::settings::Translator::new("en").unwrap();
        let mut chosen = None;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 400.0));
        let mut draw = |ctx: &egui::Context| {
            egui::CentralPanel::default().show(ctx, |ui| {
                if let Some(action) = mod_context_menu(ui, item, installing, &translator) {
                    chosen = Some(action);
                }
            });
        };
        let input = |events| egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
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
            .expect("menu label should be rendered");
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
        chosen
    }

    #[test]
    fn context_menu_actions_respect_mod_state_and_installation() {
        let mut item = core::InstalledMod {
            enabled: true,
            repository: "owner/repo".into(),
            ..Default::default()
        };
        assert_eq!(
            click_menu_item(&item, false, "Disable"),
            Some(ModAction::Toggle)
        );
        assert_eq!(
            click_menu_item(&item, false, "Check updates"),
            Some(ModAction::CheckUpdates)
        );
        assert_eq!(
            click_menu_item(&item, false, "Uninstall"),
            Some(ModAction::Uninstall)
        );
        assert_eq!(
            click_menu_item(&item, false, "Reveal in File Explorer"),
            Some(ModAction::Reveal)
        );
        item.enabled = false;
        assert_eq!(
            click_menu_item(&item, false, "Enable"),
            Some(ModAction::Toggle)
        );
        item.root_loader = true;
        item.repository.clear();
        assert_eq!(click_menu_item(&item, false, "Enable"), None);
        assert_eq!(click_menu_item(&item, false, "Check updates"), None);
        assert_eq!(click_menu_item(&item, true, "Uninstall"), None);
        assert_eq!(
            click_menu_item(&item, true, "Reveal in File Explorer"),
            Some(ModAction::Reveal)
        );
    }

    #[test]
    fn right_click_selects_and_opens_menu_for_that_row() {
        let context = egui::Context::default();
        let translator = crate::settings::Translator::new("en").unwrap();
        let items = ["first.dll", "second.dll"].map(|dll| core::InstalledMod {
            dll_name: dll.into(),
            enabled: true,
            ..Default::default()
        });
        let mut selected = Some(items[0].dll_name.clone());
        let second_row = std::cell::Cell::new(egui::Rect::NOTHING);
        let mut chosen = None;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 400.0));
        let mut draw = |ctx: &egui::Context| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for item in &items {
                    let response = table_row(
                        ui,
                        &[200.0],
                        &[(&item.dll_name, Color32::WHITE)],
                        selected.as_deref() == Some(&item.dll_name),
                        false,
                        false,
                        super::super::colors::Palette::for_theme("fh2mods"),
                    );
                    if item.dll_name == "second.dll" {
                        second_row.set(response.rect);
                    }
                    if let Some(action) = mod_row_context_menu(
                        &response,
                        item,
                        false,
                        &translator,
                        &mut selected,
                        &[],
                        &serde_json::Value::Null,
                        &mut None,
                    ) {
                        chosen = Some((item.dll_name.clone(), action));
                    }
                }
            });
        };
        let input = |events| egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let _ = context.run(input(vec![]), &mut draw);
        let position = second_row.get().center();
        for pressed in [true, false] {
            let _ = context.run(
                input(vec![
                    egui::Event::PointerMoved(position),
                    egui::Event::PointerButton {
                        pos: position,
                        button: egui::PointerButton::Secondary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]),
                &mut draw,
            );
        }
        let output = context.run(input(vec![]), &mut draw);
        let uninstall = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == "Uninstall" => {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                _ => None,
            })
            .expect("right click should open the menu");
        for pressed in [true, false] {
            let _ = context.run(
                input(vec![
                    egui::Event::PointerMoved(uninstall),
                    egui::Event::PointerButton {
                        pos: uninstall,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ]),
                &mut draw,
            );
        }
        drop(draw);
        assert_eq!(selected.as_deref(), Some("second.dll"));
        assert_eq!(chosen, Some(("second.dll".into(), ModAction::Uninstall)));
    }

    #[test]
    fn profiles_button_is_visible_and_clickable_without_install_loader() {
        let context = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let profile_rect = std::cell::Cell::new(egui::Rect::NOTHING);
        let clicks = std::cell::Cell::new((false, false));
        let mut draw = |ctx: &egui::Context| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (loader, profiles) =
                        installed_action_buttons(ui, "Install loader", "Profiles", true);
                    profile_rect.set(profiles.rect);
                    clicks.set((loader.clicked(), profiles.clicked()));
                });
            });
        };
        let _ = context.run(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            &mut draw,
        );
        assert!(screen.contains_rect(profile_rect.get()));
        let position = profile_rect.get().center();
        for pressed in [true, false] {
            let _ = context.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events: vec![
                        egui::Event::PointerMoved(position),
                        egui::Event::PointerButton {
                            pos: position,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    ..Default::default()
                },
                &mut draw,
            );
        }
        assert_eq!(clicks.get(), (false, true));
    }
}

impl App {
    pub(super) fn draw_installed(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette();
        ui.horizontal(|ui| {
            let (loader, profiles) = installed_action_buttons(
                ui,
                &self.t("Install loader"),
                &self.t("Profiles"),
                self.root.is_some() && !self.installing,
            );
            if loader.clicked() {
                if matches!(self.game, Game::Plugin(_)) {
                    self.status = self.t("No built-in loader is available for this plugin game.");
                } else if self.root.is_some() {
                    self.dialog = Some(Dialog::ChooseLoader);
                } else {
                    self.status = "Connect an Azimuth installation first.".into();
                }
            }
            if profiles.clicked() {
                self.open_profiles();
            }
            if let Some(message) = super::plugins::draw_plugin_actions(
                ui,
                &self.plugins.loaded,
                "installed_toolbar",
                &serde_json::json!({"game": self.game.name(), "root": self.root}),
            ) {
                self.status = message;
            }
            ui.label(if self.root.is_some() {
                self.translator.format(
                    "{p0} mod/loader DLL(s) · {p1}",
                    &[&self.mods.len().to_string(), self.game.name()],
                )
            } else {
                self.t("No installation connected")
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(self.t("Refresh")).clicked() {
                    self.refresh_all();
                }

                if ui.button(self.t("Check all updates")).clicked() {
                    self.check_all_updates(true, false);
                }
                if ui
                    .add(egui::Button::new(self.t("Update all")).fill(palette.accent))
                    .clicked()
                {
                    self.check_all_updates(false, true);
                }
            });
        });
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
        let layout = crate::plugins::find_theme(&self.plugins.loaded, &self.active_theme)
            .map(|theme| theme.layout)
            .unwrap_or_default();
        let (game_fraction, list_fraction) = match layout {
            crate::plugins::ThemeLayout::Standard => (0.205, 0.59),
            crate::plugins::ThemeLayout::Compact => (0.18, 0.65),
            crate::plugins::ThemeLayout::Spacious => (0.25, 0.53),
        };
        let (game, rest) = split_rect(
            ui,
            "installed-game-split",
            rect,
            game_fraction,
            175.0,
            570.0,
            palette.border,
        );
        let (list, detail) = split_rect(
            ui,
            "installed-detail-split",
            rest,
            list_fraction,
            300.0,
            250.0,
            palette.border,
        );
        if self.active_theme == "frutiger_aero" {
            super::paint_aero_panel(ui, game);
            super::paint_aero_panel(ui, detail);
        }
        self.draw_game_info(&mut pane_ui(ui, game.shrink2(egui::vec2(4.0, 0.0))));
        ui.painter().rect_filled(list, 8.0, palette.editor);
        if self.active_theme == "frutiger_aero" {
            ui.painter().rect_stroke(
                list,
                8.0,
                egui::Stroke::new(1.0_f32, palette.border),
                egui::StrokeKind::Inside,
            );
        }
        self.draw_mod_list(&mut pane_ui(ui, list));
        self.draw_drop_target(ui, list);
        let mut detail_ui = pane_ui(ui, detail.shrink2(egui::vec2(6.0, 0.0)));
        egui::ScrollArea::vertical()
            .id_salt("installed-mod-detail")
            .auto_shrink([false, false])
            .show(&mut detail_ui, |ui| {
                self.draw_mod_detail(ui, detail.height())
            });
    }

    fn draw_drop_target(&mut self, ui: &mut egui::Ui, list: egui::Rect) {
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
        let position = match super::file_drag_position(ui.ctx()) {
            Ok(position) => position,
            Err(error) => {
                if !dropped.is_empty() {
                    self.status = format!("Could not determine drop position: {error:#}");
                }
                return;
            }
        };
        if list.contains(position) {
            if hovering {
                let palette = self.palette();
                ui.painter()
                    .rect_filled(list, 8.0, palette.bg.gamma_multiply(0.85));
                ui.painter().rect_stroke(
                    list,
                    8.0,
                    egui::Stroke::new(2.0_f32, palette.accent),
                    egui::StrokeKind::Inside,
                );
                ui.painter().text(
                    list.center(),
                    egui::Align2::CENTER_CENTER,
                    self.t("Drop a DLL or ZIP here to install"),
                    egui::TextStyle::Heading.resolve(ui.style()),
                    palette.fg,
                );
            }
            if !dropped.is_empty() {
                self.start_local_install(&dropped);
            }
        } else if !dropped.is_empty() {
            self.status = self.t("Drop the file over the Installed Mods list.");
        }
    }

    fn draw_game_info(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette();
        ui.label(self.t("Game"));
        let contributed: Vec<_> = self
            .plugins
            .loaded
            .iter()
            .flat_map(|plugin| {
                plugin
                    .contributions
                    .games
                    .iter()
                    .map(|game| game.game(&plugin.metadata.id))
            })
            .collect();
        if let Some(game) = game_selector(
            ui,
            &self.game,
            self.missing_plugin_game.as_deref(),
            &contributed,
            &self.translator,
        ) {
            self.change_game(game);
        }
        let cover_width = ui.available_width().min(220.0);
        let splash = self
            .splash_texture
            .as_ref()
            .filter(|_| ui.available_width() >= 280.0);
        if let Some(texture) = splash.or(self.game_texture.as_ref()) {
            let size = if splash.is_some() {
                egui::vec2(ui.available_width(), ui.available_width() * 9.0 / 16.0)
            } else {
                egui::vec2(cover_width, 220.0)
            };
            ui.add(
                egui::Image::new(texture)
                    .fit_to_exact_size(size)
                    .maintain_aspect_ratio(true)
                    .corner_radius(9.0),
            );
        } else {
            ui.allocate_ui_with_layout(
                egui::vec2(cover_width, 220.0),
                egui::Layout::centered_and_justified(egui::Direction::TopDown),
                |ui| {
                    ui.label(
                        RichText::new(if self.root.is_some() {
                            self.t("No cached game cover available")
                        } else {
                            self.t("No installation connected")
                        })
                        .color(palette.dim),
                    );
                },
            );
        }
        let unknown = self.t("Unknown");
        ui.label(self.translator.format(
            "Game version: {p0}",
            &[nonempty(&self.game_info.version, &unknown)],
        ));
        ui.label(self.translator.format(
            "Azimuth version: {p0}",
            &[nonempty(&self.game_info.azimuth_version, &unknown)],
        ));
        if !self.game_info.title_id.is_empty() {
            ui.label(
                self.translator
                    .format("Title: {p0}", &[&self.game_info.title_id]),
            );
        }
        ui.add_space(6.0);
        let play_enabled =
            self.root.is_some() && self.game.command_id().is_some() && !self.installing;
        if ui
            .add_enabled_ui(play_enabled, |ui| {
                ui.add_sized(
                    [ui.available_width(), 34.0],
                    egui::Button::new(self.t("Play")).fill(palette.accent),
                )
            })
            .inner
            .clicked()
        {
            if let (Some(root), Some(command_id)) = (&self.root, self.game.command_id()) {
                if self.installing {
                    self.status = "Wait for the installation to finish before playing.".into();
                } else if let Err(error) = std::process::Command::new(root.join("azimuth.exe"))
                    .args([format!("--game={command_id}"), "--skip-launcher".into()])
                    .current_dir(root)
                    .spawn()
                {
                    self.status = format!("Could not start Azimuth: {error}");
                } else {
                    self.status = "Azimuth started.".into();
                }
            }
        }
        if ui
            .add_enabled_ui(self.root.is_some() && !self.installing, |ui| {
                ui.add_sized(
                    [ui.available_width(), 34.0],
                    egui::Button::new(self.t("Open Azimuth")),
                )
            })
            .inner
            .clicked()
        {
            if let Some(root) = &self.root {
                if let Err(error) = std::process::Command::new(root.join("azimuth.exe"))
                    .current_dir(root)
                    .spawn()
                {
                    self.status = format!("Could not start Azimuth: {error}");
                } else {
                    self.status = "Azimuth started.".into();
                }
            }
        }
        if let Some(message) = super::plugins::draw_plugin_actions(
            ui,
            &self.plugins.loaded,
            "installed_game",
            &serde_json::json!({"game": self.game.name(), "root": self.root}),
        ) {
            self.status = message;
        }
    }

    fn draw_mod_list(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette();
        let width = (ui.available_width() - 12.0).max(0.0);
        let widths = [
            width * 0.32,
            width * 0.13,
            width * 0.20,
            width * 0.16,
            width * 0.19,
        ];
        let header = [
            (self.t("Mod"), palette.dim),
            (self.t("Version"), palette.dim),
            (self.t("Author"), palette.dim),
            (self.t("Last run"), palette.dim),
            (self.t("Update"), palette.dim),
        ];
        let header_cells: Vec<_> = header
            .iter()
            .map(|(text, color)| (text.as_str(), *color))
            .collect();
        table_row(ui, &widths, &header_cells, false, true, false, palette);
        let focus_id = ui.make_persistent_id("installed-table-keyboard-focus");
        let mut action = None;
        let mut plugin_status = None;
        egui::ScrollArea::vertical()
            .id_salt("installed-mods")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (index, item) in self.mods.iter().enumerate() {
                    let selected = self
                        .selected_dll
                        .as_ref()
                        .is_some_and(|dll| dll.eq_ignore_ascii_case(&item.dll_name));
                    let key = item.dll_name.to_lowercase();
                    let (health, health_color) = match self.mod_health.get(&key) {
                        Some(Ok(health)) => (
                            self.t(&health.status),
                            health_color(&health.status, palette),
                        ),
                        Some(Err(_)) => (self.t("ERROR"), palette.red),
                        None => (self.t("Check"), palette.orange),
                    };
                    let (update, update_color) = if let Some(update) = self.updates.get(&key) {
                        (
                            self.translator.format("New {p0}", &[&update.version]),
                            palette.orange,
                        )
                    } else if self.latest_mods.contains(&key) {
                        (self.t("Latest"), palette.green)
                    } else if !item.repository.is_empty() {
                        (self.t("Check"), palette.dim)
                    } else {
                        ("—".to_owned(), palette.dim)
                    };
                    let cells = [
                        (item.name.as_str(), palette.fg),
                        (nonempty(&item.version, "—"), palette.fg),
                        (nonempty(&item.author, "—"), palette.fg),
                        (health.as_str(), health_color),
                        (update.as_str(), update_color),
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
                    if let Some(chosen) = mod_row_context_menu(
                        &response,
                        item,
                        self.installing,
                        &self.translator,
                        &mut self.selected_dll,
                        &self.plugins.loaded,
                        &serde_json::json!({"game": self.game.name(), "root": self.root, "mod": item}),
                        &mut plugin_status,
                    ) {
                        action = Some((item.clone(), chosen));
                    }
                    if let Some(dll) = table_selection(
                        ui,
                        &response,
                        &item.dll_name,
                        index.checked_sub(1).map(|i| self.mods[i].dll_name.as_str()),
                        self.mods.get(index + 1).map(|item| item.dll_name.as_str()),
                        focus_id,
                    ) {
                        self.selected_dll = Some(dll);
                    }
                }
            });
        if let Some(message) = plugin_status {
            self.status = message;
        }
        if let Some((item, action)) = action {
            match action {
                ModAction::Toggle => self.toggle_mod(&item),
                ModAction::CheckUpdates => self.check_mod_update(item, true),
                ModAction::Uninstall => self.dialog = Some(Dialog::Uninstall(item)),
                ModAction::Reveal => self.reveal_mod(&item),
            }
        }
    }

    fn toggle_mod(&mut self, item: &core::InstalledMod) {
        let result = self
            .root
            .as_ref()
            .map(|root| {
                core::set_mod_enabled(
                    root,
                    &root.join(self.game.mods_folder()),
                    &item.dll_name,
                    !item.enabled,
                )
            })
            .unwrap_or_else(|| anyhow::bail!("Connect an Azimuth installation first."));
        match result {
            Ok(()) => {
                self.refresh_mods();
                self.status = self.t("Mod state saved; it takes effect on the next game start.");
            }
            Err(error) => {
                self.status = self
                    .translator
                    .format("Could not change mod state: {p0}", &[&format!("{error:#}")]);
            }
        }
    }

    fn reveal_mod(&mut self, item: &core::InstalledMod) {
        let result = (|| -> anyhow::Result<()> {
            let root = self
                .root
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("Connect an Azimuth installation first."))?;
            let folder = if item.root_loader {
                root.to_path_buf()
            } else {
                root.join(self.game.mods_folder())
            };
            anyhow::ensure!(
                folder.is_dir(),
                "Mod folder does not exist: {}",
                folder.display()
            );
            open::that(&folder)?;
            Ok(())
        })();
        if let Err(error) = result {
            self.status = self
                .translator
                .format("Could not open mod folder: {p0}", &[&format!("{error:#}")]);
        }
    }

    fn draw_mod_detail(&mut self, ui: &mut egui::Ui, viewport_height: f32) {
        let palette = self.palette();
        let selected = self
            .selected_dll
            .as_ref()
            .and_then(|dll| {
                self.mods
                    .iter()
                    .find(|item| item.dll_name.eq_ignore_ascii_case(dll))
            })
            .cloned();
        let Some(item) = selected else {
            ui.heading(self.t("Select a mod"));
            ui.label(self.t("Installed mods and unmanaged DLLs will be listed here."));
            return;
        };
        ui.heading(&item.name);
        ui.label(format!(
            "{} · {}",
            item.dll_name,
            nonempty(&item.version, "version unknown")
        ));
        ui.label(RichText::new(nonempty(
            &item.description,
            "No platform metadata description is available.",
        )));
        if !item.repository.is_empty() {
            let url = format!("https://github.com/{}", item.repository);
            if ui.link(format!("github.com/{}", item.repository)).clicked()
                && let Err(error) = open::that(url)
            {
                self.status = format!("Could not open repository link: {error}");
            }
        }
        match self.mod_health.get(&item.dll_name.to_lowercase()) {
            Some(Ok(health)) => {
                let color = health_color(&health.status, palette);
                let summary = match health
                    .summary
                    .strip_suffix(" error/failure log line(s) found for this mod.")
                {
                    Some(count) => self.translator.format(
                        "{p0} error/failure log line(s) found for this mod.",
                        &[count],
                    ),
                    None => self.t(&health.summary),
                };
                ui.colored_label(color, format!("{}: {}", self.t(&health.status), summary));
                for excerpt in &health.excerpts {
                    ui.label(RichText::new(excerpt).color(color));
                }
            }
            Some(Err(error)) => {
                ui.colored_label(palette.red, format!("Could not inspect mod log: {error}"));
            }
            None => {
                ui.colored_label(palette.orange, "Mod health has not been checked.");
            }
        }
        if let Some(update) = self.updates.get(&item.dll_name.to_lowercase()) {
            ui.colored_label(
                palette.accent,
                format!(
                    "Version {} is available ({})",
                    update.version, update.asset_name
                ),
            );
        }
        ui.add_space(6.0);
        let button_width = ((ui.available_width() - ui.spacing().item_spacing.x) / 2.0).max(0.0);
        egui::Grid::new("installed-actions").show(ui, |ui| {
            if ui
                .add_enabled_ui(!item.root_loader && !self.installing, |ui| {
                    ui.add_sized(
                        [button_width, 34.0],
                        egui::Button::new(self.t(if item.enabled { "Disable" } else { "Enable" })),
                    )
                })
                .inner
                .clicked()
            {
                self.toggle_mod(&item);
            }
            if ui
                .add_enabled_ui(item.ini_path.is_some() && !self.installing, |ui| {
                    ui.add_sized(
                        [button_width, 34.0],
                        egui::Button::new(self.t(if item.ini_path.is_some() {
                            "Edit INI"
                        } else {
                            "No INI"
                        })),
                    )
                })
                .inner
                .clicked()
            {
                if let Some(path) = &item.ini_path {
                    match fs::read(path) {
                        Ok(bytes) => {
                            let text = String::from_utf8_lossy(&bytes)
                                .trim_start_matches('\u{feff}')
                                .to_owned();
                            self.edit_ini = Some((path.clone(), text));
                        }
                        Err(error) => self.status = format!("Could not read INI: {error}"),
                    }
                }
            }
            ui.end_row();
            if ui
                .add_enabled_ui(!item.repository.is_empty() && !self.installing, |ui| {
                    ui.add_sized(
                        [button_width, 34.0],
                        egui::Button::new(self.t("Check updates")),
                    )
                })
                .inner
                .clicked()
            {
                self.check_mod_update(item.clone(), true);
            }
            if ui
                .add_enabled_ui(
                    self.updates.contains_key(&item.dll_name.to_lowercase()) && !self.installing,
                    |ui| {
                        ui.add_sized(
                            [button_width, 34.0],
                            egui::Button::new(self.t("Update now")).fill(palette.accent),
                        )
                    },
                )
                .inner
                .clicked()
            {
                if let Some(update) = self.updates.get(&item.dll_name.to_lowercase()).cloned() {
                    self.update_mods(vec![(item.clone(), update)]);
                }
            }
            ui.end_row();
            if ui
                .add_enabled_ui(!self.installing, |ui| {
                    ui.add_sized([button_width, 34.0], egui::Button::new(self.t("Uninstall")))
                })
                .inner
                .clicked()
            {
                self.dialog = Some(Dialog::Uninstall(item.clone()));
            }
            let has_log = self.root.as_ref().is_some_and(|root| {
                crate::logs::latest_platform_log(&root.join(self.game.mods_folder())).is_some()
            });
            let response = ui.add_enabled(
                has_log
                    && !item.repository.is_empty()
                    && !self.bug_report_pending
                    && !self.installing,
                egui::Button::new(self.t("Report a bug")).min_size(egui::vec2(button_width, 34.0)),
            );
            if response.clicked() {
                if let Some(root) = self.root.clone() {
                    let game = self.game.clone();
                    let report_item = item.clone();
                    let fh2mods_slug = (game == Game::Fh2)
                        .then(|| match_catalog(&self.catalog, &item, self.game.clone()))
                        .flatten()
                        .filter(|candidate| candidate.kind == "mod" && !candidate.slug.is_empty())
                        .map(|candidate| candidate.slug.clone());
                    self.bug_report_pending = self.worker(move |sender| {
                        let result = super::bug_report::prepare(
                            &root,
                            game,
                            &report_item,
                            fh2mods_slug.as_deref(),
                        )
                        .map_err(|error| format!("{error:#}"));
                        let _ = sender.send(super::UiEvent::BugReport(result));
                    });
                }
            }
            response.on_disabled_hover_text("A platform log and GitHub repository are required.");
        });
        let plugin_context =
            serde_json::json!({"game": self.game.name(), "root": self.root, "mod": item});
        if let Some(message) = super::plugins::draw_plugin_actions(
            ui,
            &self.plugins.loaded,
            "installed_detail",
            &plugin_context,
        ) {
            self.status = message;
        }
        let used_height = ui.cursor().top() - ui.max_rect().top();
        ui.add_space((viewport_height - used_height - 90.0).max(0.0));
        if let Some(catalog_item) = match_catalog(&self.catalog, &item, self.game.clone()).cloned()
        {
            self.ensure_requirements(catalog_item.clone());
            ui.separator();
            ui.strong(self.t("Requirements"));
            self.draw_requirement_rows(ui, &catalog_item.requirements);
            if let Some(error) = self.requirements_errors.get(&catalog_item.slug) {
                ui.colored_label(palette.orange, error);
                ui.label(
                    self.t("API requirements may be incomplete. Refresh the catalog to retry."),
                );
            } else if self.requirements_pending.contains(&catalog_item.slug) {
                ui.label(
                    self.t("Checking the FH2Mods website; API requirements may be incomplete."),
                );
            }
        } else {
            ui.separator();
            ui.label(self.t("Requirements: no catalog metadata available."));
        }
        if let Some(message) = super::plugins::draw_plugin_surface_panels(
            ui,
            &self.plugins.loaded,
            "installed_requirements",
            &plugin_context,
        ) {
            self.status = message;
        }
        if let Some(message) = super::plugins::draw_plugin_actions(
            ui,
            &self.plugins.loaded,
            "installed_requirements",
            &plugin_context,
        ) {
            self.status = message;
        }
    }

    pub(super) fn draw_requirement_rows(
        &mut self,
        ui: &mut egui::Ui,
        requirements: &[ModRequirement],
    ) {
        if requirements.is_empty() {
            ui.label(self.t("Requirements: none listed."));
            return;
        }
        for requirement in requirements {
            ui.horizontal_wrapped(|ui| {
                let mut text = requirement.label.clone();
                if !requirement.version.is_empty() {
                    text.push_str(
                        &self
                            .translator
                            .format(" (minimum {p0})", &[&requirement.version]),
                    );
                }
                if !requirement.required {
                    text.push_str(&self.t(" [optional]"));
                }
                if !requirement.key.is_empty() {
                    if ui.link(&text).clicked() {
                        self.open_requirement(&requirement.key);
                    }
                } else {
                    ui.label(text);
                }
                let (status, color) = self.requirement_status(requirement);
                ui.colored_label(color, status);
            });
        }
    }

    pub(super) fn requirement_status(&self, requirement: &ModRequirement) -> (String, Color32) {
        let palette = self.palette();
        let Some(root) = &self.root else {
            return (
                self.t("Not checked: connect your Azimuth installation"),
                palette.dim,
            );
        };
        let mut version = String::new();
        if requirement.key.eq_ignore_ascii_case("azimuth") {
            match core::file_version(&root.join("azimuth.exe")) {
                Ok(value) => version = value,
                Err(error) => {
                    return (
                        self.translator
                            .format("Could not read version: {p0}", &[&format!("{error:#}")]),
                        palette.orange,
                    );
                }
            }
        } else {
            let target = self
                .catalog
                .iter()
                .find(|item| item.slug == requirement.key);
            let repository = target
                .map(|item| item.repository.as_str())
                .unwrap_or_else(|| match requirement.key.to_lowercase().as_str() {
                    "extra-options" => github::EXTRA_OPTIONS_REPOSITORY,
                    "fh2-mod-platform" => "Trinculo54/fh2-mod-platform",
                    "fh3-mod-platform" => "Levilente/FH3_ModPlatform",
                    _ => "",
                });
            let candidates: Vec<_> = self
                .mods
                .iter()
                .filter(|item| {
                    (!repository.is_empty()
                        && github::same_repository(&item.repository, repository))
                        || (target.is_some_and(|target| {
                            !target.dll_name.is_empty()
                                && item.dll_name.eq_ignore_ascii_case(&target.dll_name)
                        }))
                        || self
                            .prefs
                            .mod_overrides
                            .get(&item.dll_name.to_lowercase())
                            .is_some_and(|saved| saved.slug == requirement.key)
                        || item.name.eq_ignore_ascii_case(
                            target
                                .map(|target| target.name.as_str())
                                .unwrap_or(&requirement.label),
                        )
                })
                .collect();
            if candidates.len() != 1 {
                if candidates.is_empty() && !requirement.required {
                    return (self.t("Optional: not installed"), palette.dim);
                }
                return (
                    if candidates.is_empty() {
                        self.t("Missing")
                    } else {
                        self.t("Cannot identify installed dependency")
                    },
                    palette.orange,
                );
            }
            let installed = candidates[0];
            version.clone_from(&installed.version);
            if !installed.enabled {
                return (
                    self.t("Disabled: enable this dependency before playing"),
                    palette.orange,
                );
            }
        }
        if !requirement.version.is_empty() {
            let minimum = requirement
                .version
                .trim()
                .trim_start_matches(">=")
                .trim_start_matches(['v', 'V']);
            if !version
                .chars()
                .all(|character| character.is_ascii_digit() || character == '.')
                || version.is_empty()
            {
                return (self.t("Installed version unknown"), palette.orange);
            }
            if github::has_newer_version(minimum, &version) {
                return (
                    self.translator.format(
                        "Too old: installed {p0}; minimum {p1}",
                        &[&version, minimum],
                    ),
                    palette.orange,
                );
            }
        }
        if version.is_empty() && requirement.key.eq_ignore_ascii_case("azimuth") {
            return (self.t("Installed version unknown"), palette.orange);
        }
        (
            self.translator.format(
                "OK: installed {p0}",
                &[nonempty(&version, &self.t("version unknown"))],
            ),
            palette.green,
        )
    }

    fn open_requirement(&mut self, key: &str) {
        let valid = !key.is_empty()
            && key
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte));
        if !valid {
            self.status = "The catalog dependency does not have a valid mod slug.".into();
            return;
        }
        if let Some(item) = self.catalog.iter().find(|item| item.slug == key) {
            if item.supports_game(self.game.clone()) {
                self.tab = super::Tab::Shop;
                self.selected_catalog = Some(item.slug.clone());
                self.shop_tile_details = true;
                return;
            }
        }
        let url = format!("https://fh2mods.com/mods/{key}");
        if let Err(error) = open::that(url) {
            self.status = format!("Could not open requirement: {error}");
        }
    }
}

fn health_color(status: &str, palette: super::colors::Palette) -> Color32 {
    match status {
        "OK" => palette.green,
        "WARNING" => palette.red,
        "CHECK" => palette.orange,
        _ => palette.dim,
    }
}

fn nonempty<'a>(value: &'a str, fallback: &'a str) -> &'a str {
    if value.is_empty() { fallback } else { value }
}
