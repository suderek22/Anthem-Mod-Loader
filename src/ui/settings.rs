use super::App;
use crate::github;
use crate::protocol;
use crate::settings::LANGUAGES;
use eframe::egui;

impl App {
    pub(super) fn draw_settings(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette();
        let size = egui::vec2(
            ui.available_width(),
            (ui.available_height() - 70.0).max(0.0),
        );
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let sidebar = egui::Rect::from_min_size(rect.min, egui::vec2(190.0, rect.height()));
        ui.painter().rect_filled(sidebar, 14.0, palette.panel);
        ui.painter().rect_stroke(
            sidebar,
            14.0,
            egui::Stroke::new(1.0_f32, palette.border),
            egui::StrokeKind::Inside,
        );
        let mut navigation = super::pane_ui(ui, sidebar.shrink(8.0));
        for (index, topic) in ["General", "Appearance", "Integrations", "Updates"]
            .iter()
            .enumerate()
        {
            if navigation
                .add_sized(
                    [navigation.available_width(), 37.0],
                    egui::Button::new(self.t(topic)).selected(self.settings_topic == index),
                )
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
                        .selected_text(match self.theme_choice.as_str() {
                            "default" => classic_label.clone(),
                            "rusty" => "Rusty".into(),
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
                        });
                    ui.label(self.t("FH2Mods uses the website's midnight surfaces, pink accents, rounded panels and outlined controls."));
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
                _ => {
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
            }
        }
        if self.language_choice != self.translator.language() {
            match crate::settings::Translator::new(&self.language_choice) {
                Ok(translator) => self.translator = translator,
                Err(error) => self.status = format!("Could not load translations: {error:#}"),
            }
        }
        if self.theme_choice != self.active_theme {
            self.active_theme.clone_from(&self.theme_choice);
            super::configure_theme(ui.ctx(), &self.active_theme);
        }
        ui.label(self.t("Changes apply immediately. Save preferences to keep them."));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(egui::Button::new(self.t("Save preferences")).fill(palette.accent))
                .clicked()
            {
                self.prefs.language = Some(self.language_choice.clone());
                self.prefs.theme.clone_from(&self.theme_choice);
                match self.prefs.save() {
                    Ok(()) => self.status = self.t("Preferences saved"),
                    Err(error) => self.status = format!("Could not save preferences: {error:#}"),
                }
            }
        });
    }
}
