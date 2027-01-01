use super::App;
use crate::github;
use crate::protocol;
use crate::settings::{CustomTheme, LANGUAGES, Translator};
use crate::{APP_NAME, APP_VERSION};
use eframe::egui;

impl App {
    pub(super) fn draw_settings(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette();
        let previous_language = self.language_choice.clone();
        let previous_zebra = self.zebra_tables_choice;
        let previous_custom_theme = self.prefs.custom_theme.clone();
        let previous_font = self.prefs.font.clone();
        let size = ui.available_size();
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let sidebar = egui::Rect::from_min_size(rect.min, egui::vec2(190.0, rect.height()));
        if self.active_theme == "frutiger_aero" {
            super::paint_aero_panel(ui, sidebar);
        } else {
            ui.painter().rect_filled(sidebar, 14.0, palette.panel);
        }
        ui.painter().rect_stroke(
            sidebar,
            14.0,
            egui::Stroke::new(1.0_f32, palette.border),
            egui::StrokeKind::Inside,
        );
        let mut navigation = super::pane_ui(ui, sidebar.shrink(8.0));
        for (index, topic) in [
            "General",
            "Appearance",
            "Plugins",
            "Integrations",
            "Updates",
            "About",
        ]
        .iter()
        .enumerate()
        {
            let button = egui::Button::new(self.t(topic))
                .selected(self.settings_topic == index)
                .corner_radius(9.0);
            if navigation
                .add_sized([navigation.available_width(), 37.0], button)
                .clicked()
            {
                self.settings_topic = index;
            }
        }
        let content = egui::Rect::from_min_max(
            egui::pos2(sidebar.right() + 16.0, rect.top() + 4.0),
            rect.max,
        );
        let mut content_ui = super::pane_ui(ui, content);
        {
            let ui = &mut content_ui;
            match self.settings_topic {
                0 => {
                    ui.label(self.t("Language"));
                    let plugin_languages: Vec<_> = self
                        .plugins
                        .loaded
                        .iter()
                        .flat_map(|plugin| {
                            plugin.contributions.languages.iter().map(|language| {
                                (
                                    crate::plugins::contribution_id(
                                        &plugin.metadata.id,
                                        &language.id,
                                    ),
                                    language.label.clone(),
                                )
                            })
                        })
                        .collect();
                    egui::ComboBox::from_id_salt("language-select")
                        .width((ui.available_width() - 24.0).clamp(0.0, 260.0))
                        .height(460.0)
                        .selected_text(
                            LANGUAGES
                                .iter()
                                .find(|(code, _)| *code == self.language_choice)
                                .map(|(_, label)| (*label).to_owned())
                                .or_else(|| {
                                    plugin_languages
                                        .iter()
                                        .find(|(id, _)| id == &self.language_choice)
                                        .map(|(_, label)| label.clone())
                                })
                                .unwrap_or_else(|| {
                                    if self.language_choice.starts_with("plugin:") {
                                        self.t("Unavailable plugin language")
                                    } else {
                                        "English".into()
                                    }
                                }),
                        )
                        .show_ui(ui, |ui| {
                            for (code, label) in LANGUAGES {
                                ui.selectable_value(
                                    &mut self.language_choice,
                                    code.to_owned(),
                                    label,
                                );
                            }
                            for (id, label) in &plugin_languages {
                                ui.selectable_value(&mut self.language_choice, id.clone(), label);
                            }
                        });
                    ui.label(self.t("English is always used when a translation is unavailable."));
                    ui.add_space(8.0);
                    ui.label(self.t("The manager reads the platform's native platform-disabled.txt switch list. Enable/disable changes apply at the next game launch."));
                    ui.label(self.translator.format("INI edits are saved directly to {p0}. Uninstall removes the selected mod DLL, its matching INI, and tracked package resources.", &[self.game.mods_folder()]));
                }
                1 => {
                    appearance_scroll_area(ui, |ui| self.draw_appearance_settings(ui));
                }
                2 => {
                    self.draw_plugin_settings(ui);
                }
                3 => {
                    ui.heading(self.t("Integrations"));
                    ui.label(self.t("Register fh2mods:// links for this Windows user to open mods in this app. No administrator rights are needed. Register again if you move the portable app. Website download buttons will be added later."));
                    if ui.button(self.t("Register FH2Mods links")).clicked() {
                        match protocol::register_protocol() {
                            Ok(()) => {
                                self.status =
                                    "FH2Mods links registered. Register again if you move the app."
                                        .into()
                            }
                            Err(error) => {
                                self.status = format!("Could not register FH2Mods links: {error:#}")
                            }
                        }
                    }
                }
                4 => {
                    ui.heading(self.t("Updates"));
                    ui.label(self.t("GitHub updates use public release pages: no token or GitHub CLI is needed. Mod startup checks reuse release data for one hour. Manual checks and the app's startup check fetch fresh data."));
                    if ui.button(self.t("Clear cached GitHub checks")).clicked() {
                        match github::clear_release_cache() {
                            Ok(()) => self.status = "Cleared cached GitHub release checks.".into(),
                            Err(error) => {
                                self.status = format!("Could not clear GitHub cache: {error:#}")
                            }
                        }
                    }
                }
                _ => self.draw_about(ui),
            }
        }
        let mut preferences_changed = false;
        if self.prefs.font != previous_font {
            match super::configure_fonts_with_plugins(
                ui.ctx(),
                &self.prefs.font,
                &self.plugins.loaded,
            ) {
                Ok(()) => preferences_changed = true,
                Err(error) => {
                    self.prefs.font = previous_font;
                    self.status = format!("Could not apply plugin font: {error:#}");
                }
            }
        }
        if self.language_choice != previous_language {
            match super::translator_with_plugins(&self.language_choice, &self.plugins.loaded) {
                Ok(translator) => {
                    self.translator = translator;
                    self.prefs.language = Some(self.language_choice.clone());
                    preferences_changed = true;
                }
                Err(error) => {
                    self.language_choice = previous_language;
                    self.status = self.translator.format(
                        "Could not load translations: {p0}",
                        &[&format!("{error:#}")],
                    );
                }
            }
        }
        if self.zebra_tables_choice != previous_zebra {
            self.prefs.zebra_tables = self.zebra_tables_choice;
            preferences_changed = true;
        }
        let custom_theme_changed = self.prefs.custom_theme != previous_custom_theme;
        if custom_theme_changed {
            preferences_changed = true;
        }
        if preferences_changed {
            self.save_preferences();
        }
        if self.theme_choice != self.active_theme {
            self.active_theme.clone_from(&self.theme_choice);
            super::configure_theme_with_plugins(
                ui.ctx(),
                &self.active_theme,
                &self.prefs.custom_theme,
                &self.plugins.loaded,
            );
            ui.ctx().request_repaint();
        } else if custom_theme_changed && self.active_theme == "custom" {
            super::configure_theme_with_plugins(
                ui.ctx(),
                &self.active_theme,
                &self.prefs.custom_theme,
                &self.plugins.loaded,
            );
            ui.ctx().request_repaint();
        }
    }

    fn draw_appearance_settings(&mut self, ui: &mut egui::Ui) {
        ui.label(self.t("Theme"));
        let classic_label = self.t("Classic");
        let custom_label = self.t("Custom");
        let plugin_themes: Vec<_> = self
            .plugins
            .loaded
            .iter()
            .flat_map(|plugin| {
                plugin.contributions.themes.iter().map(|theme| {
                    (
                        crate::plugins::contribution_id(&plugin.metadata.id, &theme.id),
                        theme.label.clone(),
                    )
                })
            })
            .collect();
        egui::ComboBox::from_id_salt("theme-select")
            .width((ui.available_width() - 24.0).clamp(0.0, 260.0))
            .height(390.0)
            .selected_text(match self.theme_choice.as_str() {
                "default" => classic_label.clone(),
                "rusty" => "Rusty".into(),
                "steam2003" => "Steam 2003".into(),
                "xone" => "XONE".into(),
                "x360" => "X360".into(),
                "acrylic" => "Acrylic".into(),
                "frutiger_aero" => "Frutiger Aero".into(),
                "custom" => custom_label.clone(),
                id => plugin_themes
                    .iter()
                    .find(|(theme, _)| theme == id)
                    .map(|(_, label)| label.clone())
                    .unwrap_or_else(|| {
                        if id.starts_with("plugin:") {
                            self.t("Unavailable plugin theme")
                        } else {
                            "FH2Mods".into()
                        }
                    }),
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.theme_choice, "fh2mods".into(), "FH2Mods");
                ui.selectable_value(&mut self.theme_choice, "default".into(), classic_label);
                ui.selectable_value(&mut self.theme_choice, "rusty".into(), "Rusty");
                ui.selectable_value(&mut self.theme_choice, "steam2003".into(), "Steam 2003");
                ui.selectable_value(&mut self.theme_choice, "xone".into(), "XONE");
                ui.selectable_value(&mut self.theme_choice, "x360".into(), "X360");
                ui.selectable_value(&mut self.theme_choice, "acrylic".into(), "Acrylic");
                ui.selectable_value(
                    &mut self.theme_choice,
                    "frutiger_aero".into(),
                    "Frutiger Aero",
                );
                ui.selectable_value(&mut self.theme_choice, "custom".into(), custom_label);
                for (id, label) in &plugin_themes {
                    ui.selectable_value(&mut self.theme_choice, id.clone(), label);
                }
            });
        if self.theme_choice == "fh2mods" {
            ui.label(self.t("FH2Mods uses the website's midnight surfaces, pink accents, rounded panels and outlined controls."));
        }
        let plugin_fonts: Vec<_> = self
            .plugins
            .loaded
            .iter()
            .flat_map(|plugin| {
                plugin.contributions.fonts.iter().map(|font| {
                    (
                        crate::plugins::contribution_id(&plugin.metadata.id, &font.id),
                        font.label.clone(),
                    )
                })
            })
            .collect();
        ui.add_space(8.0);
        ui.label(self.t("Font"));
        let selected_font = plugin_fonts
            .iter()
            .find(|(id, _)| id == &self.prefs.font)
            .map(|(_, label)| label.clone())
            .unwrap_or_else(|| {
                if self.prefs.font == "default" {
                    self.t("Default")
                } else {
                    self.t("Unavailable plugin font")
                }
            });
        let default_font = self.t("Default");
        egui::ComboBox::from_id_salt("font-select")
            .width((ui.available_width() - 24.0).clamp(0.0, 260.0))
            .selected_text(selected_font)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.prefs.font, "default".into(), default_font);
                for (id, label) in &plugin_fonts {
                    ui.selectable_value(&mut self.prefs.font, id.clone(), label);
                }
            });
        ui.add_space(8.0);
        let zebra_label = self.t("Zebra pattern for tables");
        ui.checkbox(&mut self.zebra_tables_choice, zebra_label);
        ui.add_space(8.0);
        ui.label(self.t("Shop view"));
        self.draw_shop_view_switch(ui);
        if self.theme_choice == "custom" {
            ui.add_space(12.0);
            custom_theme_controls(ui, &mut self.prefs.custom_theme, &self.translator);
        }
    }

    fn draw_about(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_salt("settings-about")
            .max_height(ui.available_height())
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
            .show(ui, |ui| {
            ui.heading(self.t("About"));
            ui.add_space(8.0);
            ui.heading(APP_NAME);
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(APP_NAME);
                        ui.label(format!("{}: {APP_VERSION}", self.t("Version")));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(self.t("Copy")).clicked() {
                            ui.ctx().copy_text(format!("{APP_NAME} {APP_VERSION}"));
                            self.status = self.t("Version copied.");
                        }
                    });
                });
            });
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(self.t("Updates"));
                        ui.label(&self.about_update_status);
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(self.t("Check for updates")).clicked() {
                            self.check_app_update();
                        }
                    });
                });
            });
            ui.add_space(8.0);
            ui.heading("GitHub");
            if ui.add_sized([ui.available_width(), 38.0], egui::Button::new(self.t("Star on GitHub"))).clicked() {
                self.update_app_link("https://github.com/suderek22/Anthem-Mod-Loader");
            }
            if ui.add_sized([ui.available_width(), 38.0], egui::Button::new(self.t("Report a bug"))).clicked() {
                self.update_app_link(&bug_report_url());
            }
            ui.label(self.t("Version and system details are included in the issue form; review them before submitting."));
            if ui.add_sized([ui.available_width(), 38.0], egui::Button::new(self.t("Release notes"))).clicked() {
                self.update_app_link("https://github.com/suderek22/Anthem-Mod-Loader/releases");
            }
            ui.add_space(8.0);
            ui.heading(self.t("Community"));
            ui.horizontal_wrapped(|ui| {
                let width = ((ui.available_width() - ui.spacing().item_spacing.x - 4.0) / 2.0).max(130.0);
                if ui.add_sized([width, 64.0], egui::Button::new("FH2Mods.com")).clicked() {
                    self.update_app_link("https://fh2mods.com/");
                }
                if ui.add_sized([width, 64.0], egui::Button::new("Discord")).clicked() {
                    self.update_app_link("https://discord.gg/3ufFsMWwkZ");
                }
            });
            ui.add_space(8.0);
            ui.heading(self.t("Credits"));
            ui.horizontal(|ui| {
                ui.label(self.t("Made by"));
                if ui.link("suderek").clicked() {
                    self.update_app_link("https://github.com/suderek22");
                }
            });
            if ui.button(self.t("License")).clicked() {
                self.show_license = true;
            }
        });
    }
}

fn appearance_scroll_area(
    ui: &mut egui::Ui,
    add_contents: impl FnOnce(&mut egui::Ui),
) -> egui::scroll_area::ScrollAreaOutput<()> {
    egui::ScrollArea::vertical()
        .id_salt("appearance-settings")
        .auto_shrink([false, false])
        .show(ui, add_contents)
}

fn parse_color_hex(value: &str) -> Option<[u8; 3]> {
    let value = value.trim().strip_prefix('#').unwrap_or(value.trim());
    if value.len() != 6 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some([
        u8::from_str_radix(&value[0..2], 16).ok()?,
        u8::from_str_radix(&value[2..4], 16).ok()?,
        u8::from_str_radix(&value[4..6], 16).ok()?,
    ])
}

fn color_hex(color: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", color[0], color[1], color[2])
}

fn color_setting(
    ui: &mut egui::Ui,
    key: &str,
    label: &str,
    color: &mut [u8; 3],
    invalid_message: &str,
) -> egui::Response {
    let id = ui.make_persistent_id(("custom-theme-color", key));
    let mut hex = ui
        .ctx()
        .data_mut(|data| data.get_temp::<String>(id))
        .unwrap_or_else(|| color_hex(*color));
    let response = ui
        .horizontal(|ui| {
            ui.add_sized([200.0, 34.0], egui::Label::new(label));
            if ui.color_edit_button_srgb(color).changed() {
                hex = color_hex(*color);
            }
            let response = ui.add(
                egui::TextEdit::singleline(&mut hex)
                    .id(id)
                    .desired_width(100.0),
            );
            if response.changed()
                && let Some(parsed) = parse_color_hex(&hex)
            {
                *color = parsed;
            }
            response
        })
        .inner;
    if parse_color_hex(&hex).is_none() {
        ui.colored_label(ui.visuals().error_fg_color, invalid_message);
    }
    ui.ctx().data_mut(|data| data.insert_temp(id, hex));
    response
}

fn custom_theme_controls(ui: &mut egui::Ui, theme: &mut CustomTheme, translator: &Translator) {
    ui.heading(translator.translate("Custom theme"));
    ui.add(
        egui::Slider::new(&mut theme.opacity, 0..=100)
            .text(translator.translate("Background opacity"))
            .suffix("%"),
    );
    let invalid = translator.translate("Enter a colour as #RRGGBB.");
    for (key, label, color) in [
        ("accent", "Theme colour", &mut theme.accent),
        ("background", "Background colour", &mut theme.background),
        ("text", "Primary text", &mut theme.text),
        ("secondary", "Secondary text", &mut theme.secondary_text),
        ("success", "Success text", &mut theme.success_text),
        ("warning", "Warning text", &mut theme.warning_text),
        ("error", "Error text", &mut theme.error_text),
    ] {
        color_setting(ui, key, &translator.translate(label), color, &invalid);
    }
}

fn bug_report_url() -> String {
    let mut url = url::Url::parse("https://github.com/suderek22/Anthem-Mod-Loader/issues/new")
        .expect("static GitHub URL is valid");
    url.query_pairs_mut().append_pair(
        "body",
        &format!("## Description\n\n\n## System\n- Anthem Mod Manager: {APP_VERSION}\n- OS: {}\n- Architecture: {}\n", std::env::consts::OS, std::env::consts::ARCH),
    );
    url.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_editor_applies_valid_values_and_reports_invalid_input() {
        assert_eq!(parse_color_hex("#aB09fF"), Some([171, 9, 255]));
        assert_eq!(parse_color_hex(" 123456 "), Some([18, 52, 86]));
        for invalid in ["", "#123", "#GG0000", "ééé", "#12345678"] {
            assert_eq!(parse_color_hex(invalid), None);
        }

        let context = egui::Context::default();
        let color = std::cell::RefCell::new([1, 2, 3]);
        let field_id = std::cell::Cell::new(egui::Id::NULL);
        let mut draw = |ctx: &egui::Context| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let response = color_setting(
                    ui,
                    "test",
                    "Test",
                    &mut color.borrow_mut(),
                    "Invalid colour",
                );
                field_id.set(response.id);
            });
        };
        let input = |events| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 300.0),
            )),
            events,
            ..Default::default()
        };
        let _ = context.run(input(vec![]), &mut draw);
        context.memory_mut(|memory| memory.request_focus(field_id.get()));
        let _ = context.run(input(vec![]), &mut draw);
        let replace = |text: &str| {
            vec![
                egui::Event::Key {
                    key: egui::Key::A,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                },
                egui::Event::Paste(text.into()),
            ]
        };
        let invalid = context.run(input(replace("#GG0000")), &mut draw);
        assert_eq!(*color.borrow(), [1, 2, 3]);
        assert!(invalid.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == "Invalid colour")
        }));
        let _ = context.run(input(replace("#A0B1C2")), &mut draw);
        assert_eq!(*color.borrow(), [160, 177, 194]);
    }

    #[test]
    fn custom_controls_scroll_to_the_last_color() {
        let context = egui::Context::default();
        let translator = Translator::new("en").unwrap();
        let mut theme = CustomTheme::default();
        let inner = std::cell::Cell::new(egui::Rect::NOTHING);
        let content_height = std::cell::Cell::new(0.0);
        let offset = std::cell::Cell::new(0.0);
        let mut draw = |ctx: &egui::Context| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let scroll = appearance_scroll_area(ui, |ui| {
                    custom_theme_controls(ui, &mut theme, &translator);
                });
                inner.set(scroll.inner_rect);
                content_height.set(scroll.content_size.y);
                offset.set(scroll.state.offset.y);
            });
        };
        let screen = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(600.0, 220.0),
        ));
        for _ in 0..2 {
            let _ = context.run(
                egui::RawInput {
                    screen_rect: screen,
                    ..Default::default()
                },
                &mut draw,
            );
        }
        assert!(content_height.get() > inner.get().height());
        let mut output = None;
        for _ in 0..3 {
            output = Some(context.run(
                egui::RawInput {
                    screen_rect: screen,
                    events: vec![
                        egui::Event::PointerMoved(inner.get().center()),
                        egui::Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            delta: egui::vec2(0.0, -3000.0),
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    ..Default::default()
                },
                &mut draw,
            ));
        }
        assert!(offset.get() > 0.0);
        assert!(output.unwrap().shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text)
                if text.galley.job.text == "Error text" && shape.clip_rect.contains(text.pos))
        }));
    }

    #[test]
    fn bug_report_prefills_version_and_system_for_review() {
        let url = url::Url::parse(&bug_report_url()).unwrap();
        assert_eq!(url.host_str(), Some("github.com"));
        let body = url.query_pairs().find(|(key, _)| key == "body").unwrap().1;
        assert!(body.contains(APP_VERSION));
        assert!(body.contains(std::env::consts::OS));
        assert!(body.contains(std::env::consts::ARCH));
    }
}
