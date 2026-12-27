use super::App;
use crate::github;
use crate::protocol;
use crate::settings::LANGUAGES;
use crate::{APP_NAME, APP_VERSION};
use eframe::egui;

impl App {
    pub(super) fn draw_settings(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette();
        let previous_language = self.language_choice.clone();
        let previous_zebra = self.zebra_tables_choice;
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
        for (index, topic) in ["General", "Appearance", "Integrations", "Updates", "About"]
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
                    egui::ComboBox::from_id_salt("language-select")
                        .width((ui.available_width() - 24.0).clamp(0.0, 260.0))
                        .height(460.0)
                        .selected_text(
                            LANGUAGES
                                .iter()
                                .find(|(code, _)| *code == self.language_choice)
                                .map(|(_, label)| *label)
                                .unwrap_or("English"),
                        )
                        .show_ui(ui, |ui| {
                            for (code, label) in LANGUAGES {
                                ui.selectable_value(
                                    &mut self.language_choice,
                                    code.to_owned(),
                                    label,
                                );
                            }
                        });
                    ui.label(self.t("English is always used when a translation is unavailable."));
                    ui.add_space(8.0);
                    ui.label(self.t("The manager reads the platform's native platform-disabled.txt switch list. Enable/disable changes apply at the next game launch."));
                    ui.label(self.translator.format("INI edits are saved directly to {p0}. Uninstall removes the selected mod DLL, its matching INI, and tracked package resources.", &[self.game.mods_folder()]));
                }
                1 => {
                    ui.label(self.t("Theme"));
                    let classic_label = self.t("Classic");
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
                            _ => "FH2Mods".into(),
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.theme_choice,
                                "fh2mods".into(),
                                "FH2Mods",
                            );
                            ui.selectable_value(
                                &mut self.theme_choice,
                                "default".into(),
                                classic_label,
                            );
                            ui.selectable_value(&mut self.theme_choice, "rusty".into(), "Rusty");
                            ui.selectable_value(
                                &mut self.theme_choice,
                                "steam2003".into(),
                                "Steam 2003",
                            );
                            ui.selectable_value(&mut self.theme_choice, "xone".into(), "XONE");
                            ui.selectable_value(&mut self.theme_choice, "x360".into(), "X360");
                            ui.selectable_value(
                                &mut self.theme_choice,
                                "acrylic".into(),
                                "Acrylic",
                            );
                            ui.selectable_value(
                                &mut self.theme_choice,
                                "frutiger_aero".into(),
                                "Frutiger Aero",
                            );
                        });
                    if self.theme_choice == "fh2mods" {
                        ui.label(self.t("FH2Mods uses the website's midnight surfaces, pink accents, rounded panels and outlined controls."));
                    }
                    ui.add_space(8.0);
                    let zebra_label = self.t("Zebra pattern for tables");
                    ui.checkbox(&mut self.zebra_tables_choice, zebra_label);
                    ui.add_space(8.0);
                    ui.label(self.t("Shop view"));
                    self.draw_shop_view_switch(ui);
                }
                2 => {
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
                3 => {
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
        if self.language_choice != previous_language {
            match crate::settings::Translator::new(&self.language_choice) {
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
        if preferences_changed {
            self.save_preferences();
        }
        if self.theme_choice != self.active_theme {
            self.active_theme.clone_from(&self.theme_choice);
            super::configure_theme(ui.ctx(), &self.active_theme);
            ui.ctx().request_repaint();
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

fn bug_report_url() -> String {
    let mut url = url::Url::parse("https://github.com/suderek22/Anthem-Mod-Loader/issues/new")
        .expect("static GitHub URL is valid");
    url.query_pairs_mut().append_pair(
        "body",
        &format!("## Description\n\n\n## System\n- Anthem Mod Loader: {APP_VERSION}\n- OS: {}\n- Architecture: {}\n", std::env::consts::OS, std::env::consts::ARCH),
    );
    url.into()
}

#[cfg(test)]
mod tests {
    use super::*;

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
