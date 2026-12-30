use super::{App, Dialog, match_catalog};
use crate::core::Game;
use crate::profiles::{self, Profile, ProfileMod};
use crate::registry::CatalogMod;
use crate::settings::{Translator, mod_override_key};
use eframe::egui;
use std::collections::BTreeMap;

fn catalog_match<'a>(
    item: &ProfileMod,
    catalog: &'a [CatalogMod],
    game: Game,
) -> Option<&'a CatalogMod> {
    if !game.supports_shop() {
        return None;
    }
    let mut matches = catalog.iter().filter(|candidate| {
        let matching_dll =
            !candidate.dll_name.is_empty() && candidate.dll_name.eq_ignore_ascii_case(&item.dll);
        candidate.supports_game(game.clone())
            && !candidate.slug.is_empty()
            && ((!item.slug.is_empty()
                && candidate.slug.eq_ignore_ascii_case(&item.slug)
                && (candidate.dll_name.is_empty() || matching_dll))
                || (item.slug.is_empty() && matching_dll))
    });
    let candidate = matches.next()?;
    matches.next().is_none().then_some(candidate)
}

fn installable_missing(
    missing: &[&ProfileMod],
    catalog: &[CatalogMod],
    game: Game,
) -> (Vec<CatalogMod>, Vec<String>) {
    let mut available: Vec<CatalogMod> = Vec::new();
    let mut unavailable = Vec::new();
    for item in missing {
        if let Some(candidate) = catalog_match(item, catalog, game.clone()) {
            if !available
                .iter()
                .any(|entry| entry.slug.eq_ignore_ascii_case(&candidate.slug))
            {
                available.push(candidate.clone());
            }
        } else {
            unavailable.push(item.dll.clone());
        }
    }
    (available, unavailable)
}

fn link_catalog_mod(
    profile: &mut Profile,
    dll: &str,
    slug: &str,
    catalog: &[CatalogMod],
    game: Game,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        game.supports_shop() && profile.game == game,
        "Catalog linking is unavailable for this profile."
    );
    let mut candidates = catalog.iter().filter(|candidate| {
        !candidate.slug.is_empty() && candidate.slug.eq_ignore_ascii_case(slug)
    });
    let candidate = candidates
        .next()
        .ok_or_else(|| anyhow::anyhow!("Selected catalog mod no longer exists."))?;
    anyhow::ensure!(
        candidates.next().is_none(),
        "Selected catalog mod is ambiguous."
    );
    anyhow::ensure!(
        candidate.supports_game(game),
        "Selected catalog mod is not supported for this game."
    );
    let item = profile
        .mods
        .iter_mut()
        .find(|item| item.dll.eq_ignore_ascii_case(dll))
        .ok_or_else(|| anyhow::anyhow!("Profile mod no longer exists."))?;
    anyhow::ensure!(
        candidate.dll_name.is_empty() || candidate.dll_name.eq_ignore_ascii_case(&item.dll),
        "Selected catalog mod declares a different DLL filename."
    );
    item.slug.clone_from(&candidate.slug);
    Ok(())
}

fn catalog_link_selector(
    ui: &mut egui::Ui,
    profile: &str,
    dll: &str,
    catalog: &[CatalogMod],
    game: Game,
    translator: &Translator,
) -> Option<String> {
    let id = ui.make_persistent_id(("profile-catalog-link", profile, dll));
    let mut query = ui
        .data_mut(|data| data.get_temp::<String>(id))
        .unwrap_or_default();
    let mut selected = None;
    let was_open = ui
        .data_mut(|data| data.get_temp::<bool>(id.with("open")))
        .unwrap_or(false);
    let popup = egui::ComboBox::from_id_salt(id)
        .selected_text(translator.translate("Link catalog mod..."))
        .width(180.0)
        .height(240.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            let search = ui.add(
                egui::TextEdit::singleline(&mut query)
                    .hint_text(translator.translate("Search catalog")),
            );
            if !was_open {
                search.request_focus();
            }
            let needle = query.trim().to_lowercase();
            let mut candidates: Vec<_> = catalog
                .iter()
                .filter(|candidate| {
                    candidate.supports_game(game.clone())
                        && !candidate.slug.is_empty()
                        && (candidate.dll_name.is_empty()
                            || candidate.dll_name.eq_ignore_ascii_case(dll))
                        && format!("{} {} {}", candidate.name, candidate.author, candidate.slug)
                            .to_lowercase()
                            .contains(&needle)
                })
                .collect();
            candidates.sort_by_key(|candidate| candidate.name.to_lowercase());
            if candidates.is_empty() {
                ui.label(translator.translate("No matching catalog mods."));
            }
            for candidate in candidates {
                if ui
                    .selectable_label(false, &candidate.name)
                    .on_hover_text(&candidate.repository)
                    .clicked()
                {
                    selected = Some(candidate.slug.clone());
                    ui.memory_mut(|memory| memory.close_popup());
                }
            }
        });
    ui.data_mut(|data| data.insert_temp(id, query));
    ui.data_mut(|data| {
        data.insert_temp(id.with("open"), popup.inner.is_some() && selected.is_none())
    });
    selected
}

fn profile_scroll_area(
    ui: &mut egui::Ui,
    add_contents: impl FnOnce(&mut egui::Ui),
) -> egui::scroll_area::ScrollAreaOutput<()> {
    egui::ScrollArea::vertical()
        .id_salt("profile-window-content")
        .auto_shrink([false, false])
        .show(ui, add_contents)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_furious_profile_links_only_supported_catalog_mods() {
        let mut profile = Profile {
            format: 1,
            name: "Fast".into(),
            game: Game::Fh2FastFurious,
            mods: vec![profile_mod("sample.dll", "")],
        };
        let mut item = CatalogMod {
            name: "Sample".into(),
            slug: "sample".into(),
            dll_name: "sample.dll".into(),
            ..Default::default()
        };
        assert!(catalog_match(&profile.mods[0], &[item.clone()], profile.game.clone()).is_none());
        assert!(
            link_catalog_mod(
                &mut profile,
                "sample.dll",
                "sample",
                &[item.clone()],
                Game::Fh2FastFurious
            )
            .is_err()
        );
        item.fast_furious_supported = true;
        link_catalog_mod(
            &mut profile,
            "sample.dll",
            "sample",
            &[item.clone()],
            Game::Fh2FastFurious,
        )
        .unwrap();
        let (available, unavailable) =
            installable_missing(&[&profile.mods[0]], &[item], Game::Fh2FastFurious);
        assert_eq!(available.len(), 1);
        assert!(unavailable.is_empty());
    }

    #[test]
    fn catalog_search_focuses_on_open_and_stays_open_until_selection() {
        let context = egui::Context::default();
        let translator = Translator::new("en").unwrap();
        let catalog = vec![
            CatalogMod {
                name: "FH2 NitroSystem".into(),
                slug: "fh2-nitrosystem".into(),
                ..Default::default()
            },
            CatalogMod {
                name: "Other mod".into(),
                slug: "other".into(),
                ..Default::default()
            },
        ];
        let id = std::cell::Cell::new(egui::Id::NULL);
        let selected = std::cell::RefCell::new(None);
        let mut draw = |ctx: &egui::Context| {
            egui::CentralPanel::default().show(ctx, |ui| {
                id.set(ui.make_persistent_id(("profile-catalog-link", "Driving", "FnFNitro.dll")));
                if let Some(slug) = catalog_link_selector(
                    ui,
                    "Driving",
                    "FnFNitro.dll",
                    &catalog,
                    Game::Fh2,
                    &translator,
                ) {
                    *selected.borrow_mut() = Some(slug);
                }
            });
        };
        let mut frame = |events| {
            context.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 600.0),
                    )),
                    events,
                    ..Default::default()
                },
                &mut draw,
            )
        };
        let text_position = |output: &egui::FullOutput, text: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| {
                    if let egui::Shape::Text(shape) = &shape.shape
                        && shape.galley.job.text == text
                    {
                        Some(shape.pos + shape.galley.size() / 2.0)
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| panic!("Missing visible text: {text}"))
        };
        let click_events = |pos, pressed| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        let output = frame(Vec::new());
        let button = text_position(&output, "Link catalog mod...");
        let _ = frame(click_events(button, true));
        let _ = frame(click_events(button, false));
        let output = frame(Vec::new());
        let focused_search = context
            .memory(|memory| memory.focused())
            .expect("search should receive focus on opening");
        let search = text_position(&output, "Search catalog");
        let _ = frame(click_events(search, true));
        let _ = frame(click_events(search, false));
        assert!(
            context
                .data_mut(|data| data.get_temp::<bool>(id.get().with("open")))
                .unwrap()
        );
        assert_eq!(
            context.memory(|memory| memory.focused()),
            Some(focused_search)
        );
        let _ = frame(vec![egui::Event::Text("Nitro".into())]);
        assert_eq!(
            context
                .data_mut(|data| data.get_temp::<String>(id.get()))
                .as_deref(),
            Some("Nitro")
        );
        let output = frame(Vec::new());
        let candidate = text_position(&output, "FH2 NitroSystem");
        let _ = frame(click_events(candidate, true));
        let _ = frame(click_events(candidate, false));
        assert_eq!(selected.borrow().as_deref(), Some("fh2-nitrosystem"));
        assert!(
            !context
                .data_mut(|data| data.get_temp::<bool>(id.get().with("open")))
                .unwrap()
        );
    }

    #[test]
    fn manual_nitro_link_survives_storage_and_export_and_enables_install_all() {
        let mut profile = Profile {
            format: 1,
            name: "Driving".into(),
            game: Game::Fh2,
            mods: vec![profile_mod("FnFNitro.dll", "")],
        };
        let catalog = vec![CatalogMod {
            name: "FH2 NitroSystem".into(),
            slug: "fh2-nitrosystem".into(),
            repository: "qiangqiang101/FH2-NitroSystem".into(),
            ..Default::default()
        }];
        assert!(catalog_match(&profile.mods[0], &catalog, Game::Fh2).is_none());
        link_catalog_mod(
            &mut profile,
            "fnfnitro.DLL",
            "fh2-nitrosystem",
            &catalog,
            Game::Fh2,
        )
        .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("profiles.json");
        profiles::save_all(&path, &[profile]).unwrap();
        let loaded = profiles::load_all(&path).unwrap().remove(0);
        let imported = profiles::parse(&profiles::serialize(&loaded).unwrap()).unwrap();
        assert_eq!(imported.mods[0].slug, "fh2-nitrosystem");
        let (available, unavailable) =
            installable_missing(&[&imported.mods[0]], &catalog, Game::Fh2);
        assert!(unavailable.is_empty());
        assert_eq!(available.len(), 1);
        assert_eq!(available[0].slug, "fh2-nitrosystem");
    }

    #[test]
    fn manual_links_reject_wrong_game_missing_ambiguous_and_conflicting_catalog_entries() {
        let mut profile = Profile {
            format: 1,
            name: "Driving".into(),
            game: Game::Fh2,
            mods: vec![profile_mod("FnFNitro.dll", "")],
        };
        let candidate = CatalogMod {
            slug: "nitro".into(),
            ..Default::default()
        };
        assert!(
            link_catalog_mod(
                &mut profile,
                "FnFNitro.dll",
                "nitro",
                &[candidate.clone()],
                Game::Fh3
            )
            .is_err()
        );
        assert!(
            link_catalog_mod(
                &mut profile,
                "FnFNitro.dll",
                "missing",
                &[candidate.clone()],
                Game::Fh2
            )
            .is_err()
        );
        assert!(
            link_catalog_mod(
                &mut profile,
                "FnFNitro.dll",
                "nitro",
                &[candidate.clone(), candidate.clone()],
                Game::Fh2
            )
            .is_err()
        );
        assert!(
            link_catalog_mod(
                &mut profile,
                "FnFNitro.dll",
                "nitro",
                &[CatalogMod {
                    dll_name: "Other.dll".into(),
                    ..candidate
                }],
                Game::Fh2
            )
            .is_err()
        );
        assert!(profile.mods[0].slug.is_empty());
    }

    fn profile_mod(dll: &str, slug: &str) -> ProfileMod {
        ProfileMod {
            dll: dll.into(),
            enabled: true,
            root_loader: false,
            slug: slug.into(),
            ini: None,
        }
    }

    #[test]
    fn install_all_only_includes_unique_matching_catalog_mods() {
        let first = profile_mod("first.dll", "first");
        let duplicate = profile_mod("other.dll", "first");
        let unknown = profile_mod("unknown.dll", "");
        let mismatch = profile_mod("different.dll", "mismatch");
        let catalog = vec![
            CatalogMod {
                slug: "first".into(),
                ..Default::default()
            },
            CatalogMod {
                slug: "mismatch".into(),
                dll_name: "actual.dll".into(),
                ..Default::default()
            },
        ];
        let missing = [&first, &duplicate, &unknown, &mismatch];
        let (available, unavailable) = installable_missing(&missing, &catalog, Game::Fh2);
        assert_eq!(available.len(), 1);
        assert_eq!(available[0].slug, "first");
        assert_eq!(unavailable, ["unknown.dll", "different.dll"]);
        let (available, unavailable) = installable_missing(&missing, &catalog, Game::Fh3);
        assert!(available.is_empty());
        assert_eq!(unavailable.len(), 4);
    }

    #[test]
    fn profile_window_scrolls_to_missing_mods_and_bottom() {
        let context = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let inner = std::cell::Cell::new(egui::Rect::NOTHING);
        let last = std::cell::Cell::new(egui::Rect::NOTHING);
        let offset = std::cell::Cell::new(0.0);
        let height = std::cell::Cell::new(0.0);
        let mut draw = |ctx: &egui::Context| {
            egui::Window::new("Mod profiles")
                .default_size([560.0, 420.0])
                .show(ctx, |ui| {
                    let scroll = profile_scroll_area(ui, |ui| {
                        let _ = ui.button("Import profile");
                        let _ = ui.button("Export profile");
                        for index in 0..50 {
                            ui.label(format!("Missing mod {index}"));
                        }
                        last.set(ui.button("Install last mod").rect);
                    });
                    inner.set(scroll.inner_rect);
                    height.set(scroll.content_size.y);
                    offset.set(scroll.state.offset.y);
                });
        };
        for _ in 0..2 {
            let _ = context.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                &mut draw,
            );
        }
        assert!(height.get() > inner.get().height());
        let pointer = inner.get().center();
        for _ in 0..3 {
            let _ = context.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events: vec![
                        egui::Event::PointerMoved(pointer),
                        egui::Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            delta: egui::vec2(0.0, -3000.0),
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    ..Default::default()
                },
                &mut draw,
            );
        }
        assert!(offset.get() > 0.0);
        assert!(
            inner.get().contains_rect(last.get()),
            "last item: {:?}; scroll area: {:?}",
            last.get(),
            inner.get()
        );
    }
}

impl App {
    fn link_profile_mod(&mut self, profile_name: &str, dll: &str, slug: &str) {
        let result = (|| -> anyhow::Result<()> {
            let mut updated = self.profiles.clone();
            let profile = updated
                .iter_mut()
                .find(|profile| profile.name == profile_name)
                .ok_or_else(|| anyhow::anyhow!("Profile no longer exists."))?;
            link_catalog_mod(profile, dll, slug, &self.catalog, self.game.clone())?;
            self.persist_profiles(updated)
        })();
        match result {
            Ok(()) => {
                self.status = self.translator.format(
                    "Linked {p0} to catalog mod {p1}. The profile association is saved.",
                    &[dll, slug],
                )
            }
            Err(error) => {
                self.status = self
                    .translator
                    .format("Could not link profile mod: {p0}", &[&format!("{error:#}")])
            }
        }
    }

    pub(super) fn open_profiles(&mut self) {
        let Some(root) = self.root.as_deref() else {
            return;
        };
        let result = profiles::store_path(root, self.game.clone())
            .and_then(|path| profiles::load_all(&path));
        match result {
            Ok(profiles) => {
                if profiles.iter().any(|profile| profile.game != self.game) {
                    self.status = self.t("Profile store contains a profile for another game.");
                    return;
                }

                self.profiles = profiles;
                self.selected_profile = self.profiles.first().map(|profile| profile.name.clone());
                self.profiles_open = true;
            }
            Err(error) => {
                self.status = self
                    .translator
                    .format("Could not load profiles: {p0}", &[&format!("{error:#}")])
            }
        }
    }

    fn persist_profiles(&mut self, profiles: Vec<Profile>) -> anyhow::Result<()> {
        let root = self
            .root
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("Connect an Azimuth installation first"))?;
        profiles::save_all(&profiles::store_path(root, self.game.clone())?, &profiles)?;
        self.profiles = profiles;
        Ok(())
    }

    fn add_profile(&mut self, profile: Profile) -> anyhow::Result<()> {
        anyhow::ensure!(
            profile.game == self.game,
            "Profile is for a different game."
        );
        anyhow::ensure!(
            !self
                .profiles
                .iter()
                .any(|existing| existing.name.eq_ignore_ascii_case(&profile.name)),
            "A profile with this name already exists."
        );
        let name = profile.name.clone();
        let mut updated = self.profiles.clone();
        updated.push(profile);
        self.persist_profiles(updated)?;
        self.selected_profile = Some(name);
        Ok(())
    }

    fn capture_profile(&self, name: &str) -> anyhow::Result<Profile> {
        let root = self
            .root
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("Connect an Azimuth installation first"))?;
        let slugs: BTreeMap<_, _> = self
            .mods
            .iter()
            .filter_map(|item| {
                let saved = self
                    .prefs
                    .mod_overrides
                    .get(&mod_override_key(root, self.game.clone(), &item.dll_name))
                    .map(|value| value.slug.as_str())
                    .filter(|slug| !slug.is_empty());
                let slug = saved.or_else(|| {
                    match_catalog(&self.catalog, item, self.game.clone())
                        .map(|catalog| catalog.slug.as_str())
                })?;
                Some((item.dll_name.to_lowercase(), slug.to_owned()))
            })
            .collect();
        profiles::capture(name, root, self.game.clone(), &self.mods, &slugs)
    }

    pub(super) fn update_profile(&mut self, name: &str) {
        let result = (|| -> anyhow::Result<()> {
            let profile = self.capture_profile(name)?;
            let mut updated = self.profiles.clone();
            let target = updated
                .iter_mut()
                .find(|item| item.name == name)
                .ok_or_else(|| anyhow::anyhow!("Profile no longer exists"))?;
            *target = profile;
            self.persist_profiles(updated)
        })();
        match result {
            Ok(()) => self.status = self.translator.format("Updated profile {p0}.", &[name]),
            Err(error) => {
                self.status = self
                    .translator
                    .format("Could not update profile: {p0}", &[&format!("{error:#}")])
            }
        }
    }

    pub(super) fn delete_profile(&mut self, name: &str) {
        let mut updated = self.profiles.clone();
        updated.retain(|profile| !profile.name.eq_ignore_ascii_case(name));
        match self.persist_profiles(updated) {
            Ok(()) => {
                self.selected_profile = self.profiles.first().map(|profile| profile.name.clone());
                self.status = self.translator.format("Deleted profile {p0}.", &[name]);
            }
            Err(error) => {
                self.status = self
                    .translator
                    .format("Could not delete profile: {p0}", &[&format!("{error:#}")])
            }
        }
    }

    pub(super) fn apply_profile(&mut self, profile: &Profile) {
        let Some(root) = self.root.as_deref() else {
            return;
        };
        let missing: Vec<_> = profiles::missing(profile, &self.mods)
            .iter()
            .map(|item| item.dll.clone())
            .collect();
        match profiles::apply(root, self.game.clone(), profile, &self.mods) {
            Ok(warnings) => {
                self.refresh_mods();
                let mut messages = warnings;
                if !missing.is_empty() {
                    messages.push(
                        self.translator
                            .format("Missing mods: {p0}", &[&missing.join(", ")]),
                    );
                }
                self.status = if messages.is_empty() {
                    self.translator
                        .format("Applied profile {p0}. Restart the game.", &[&profile.name])
                } else {
                    self.translator.format(
                        "Applied profile {p0}; {p1}.",
                        &[&profile.name, &messages.join("; ")],
                    )
                };
            }
            Err(error) => {
                self.status = self
                    .translator
                    .format("Could not apply profile: {p0}", &[&format!("{error:#}")])
            }
        }
    }

    pub(super) fn draw_profiles(&mut self, context: &egui::Context) {
        if !self.profiles_open {
            return;
        }
        let mut open = true;
        egui::Window::new(self.t("Mod profiles"))
            .open(&mut open)
            .default_size([560.0, 420.0])
            .show(context, |ui| {
                profile_scroll_area(ui, |ui| {
                    ui.label(self.translator.format("{p0} — profiles include enabled states and existing INI contents.", &[self.game.name()]));
                    ui.add_space(8.0);
                    ui.strong(self.t("Create profile"));
                    ui.horizontal(|ui| {
                        let input_width = (ui.available_width() - 115.0).max(80.0);
                        let hint = self.t("Profile name");
                        ui.add_sized(
                            [input_width, 28.0],
                            egui::TextEdit::singleline(&mut self.profile_name)
                                .hint_text(hint),
                        );
                        if ui
                            .add_enabled(!self.installing, egui::Button::new(self.t("Save current")))
                            .clicked()
                        {
                            let result = (|| -> anyhow::Result<()> {
                                let profile = self.capture_profile(&self.profile_name)?;
                                self.add_profile(profile)
                            })();
                            match result {
                                Ok(()) => self.status = self.t("Profile saved."),
                                Err(error) => {
                                    self.status = self.translator.format("Could not save profile: {p0}", &[&format!("{error:#}")])
                                }
                            }
                        }
                    });
                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.strong(self.t("Saved profiles"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let selected = self.selected_profile.as_ref().and_then(|name| {
                                self.profiles.iter().find(|profile| &profile.name == name)
                            }).cloned();
                            if ui.add_enabled(selected.is_some(), egui::Button::new(self.t("Export"))).clicked() {
                                if let Some(profile) = &selected {
                                    if let Some(path) = rfd::FileDialog::new()
                                        .add_filter(self.t("Anthem profile"), &["json"])
                                        .set_file_name("anthem-profile.json")
                                        .save_file()
                                    {
                                        match profiles::serialize(profile)
                                            .and_then(|bytes| crate::core::atomic_write(&path, &bytes))
                                        {
                                            Ok(()) => self.status = self.t("Profile exported. INI contents are included; review them before sharing."),
                                            Err(error) => self.status = self.translator.format("Could not export profile: {p0}", &[&format!("{error:#}")]),
                                        }
                                    }
                                }
                            }
                            if ui.button(self.t("Import")).clicked() {
                                if let Some(path) = rfd::FileDialog::new()
                                    .add_filter(self.t("Anthem profile"), &["json"])
                                    .pick_file()
                                {
                                    match profiles::read(&path).and_then(|profile| self.add_profile(profile)) {
                                        Ok(()) => self.status = self.t("Profile imported. Review missing mods below."),
                                        Err(error) => self.status = self.translator.format("Could not import profile: {p0}", &[&format!("{error:#}")]),
                                    }
                                }
                            }
                        });
                    });
                    egui::ComboBox::from_id_salt("saved-profile-selection")
                        .selected_text(self.selected_profile.clone().unwrap_or_else(|| self.t("No profiles saved")))
                        .width(ui.available_width())
                        .show_ui(ui, |ui| {
                            for profile in &self.profiles {
                                ui.selectable_value(
                                    &mut self.selected_profile,
                                    Some(profile.name.clone()),
                                    &profile.name,
                                );
                            }
                        });
                    let selected = self.selected_profile.as_ref().and_then(|name| {
                        self.profiles.iter().find(|profile| &profile.name == name)
                    }).cloned();
                    if let Some(profile) = selected {
                        ui.horizontal(|ui| {
                            if ui.add_enabled(!self.installing, egui::Button::new(self.t("Apply"))).clicked() {
                                self.dialog = Some(Dialog::ApplyProfile(profile.clone()));
                            }
                            if ui.add_enabled(!self.installing, egui::Button::new(self.t("Update from current"))).clicked() {
                                self.dialog = Some(Dialog::UpdateProfile(profile.clone()));
                            }
                            if ui.button(self.t("Delete")).clicked() {
                                self.dialog = Some(Dialog::DeleteProfile(profile.clone()));
                            }
                        });
                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(6.0);
                        let missing = profiles::missing(&profile, &self.mods);
                        if missing.is_empty() {
                            ui.label(self.t("All profile mods are installed."));
                        } else {
                            let (available, unavailable) = installable_missing(&missing, &self.catalog, self.game.clone());
                            ui.horizontal(|ui| {
                                ui.strong(self.translator.format("Missing mods ({p0})", &[&missing.len().to_string()]));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.add_enabled(!self.installing && self.dialog.is_none() && !available.is_empty(), egui::Button::new(self.t("Install all"))).clicked() {
                                        self.check_profile_dependencies(available.clone(), unavailable.clone());
                                    }
                                });
                            });
                            ui.label(self.t("Install available mods, then apply the profile again."));
                            ui.add_space(4.0);
                            for item in &missing {
                                ui.horizontal(|ui| {
                                    let name_width = (ui.available_width() - 190.0).max(80.0);
                                    ui.add_sized(
                                        [name_width, 28.0],
                                        egui::Label::new(&item.dll).truncate().halign(egui::Align::LEFT),
                                    ).on_hover_text(&item.dll);
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if let Some(candidate) = catalog_match(item, &self.catalog, self.game.clone()) {
                                            if ui.add_enabled(!self.installing && self.dialog.is_none(), egui::Button::new(self.t("Install")).min_size(egui::vec2(80.0, 28.0))).clicked() {
                                                self.dialog = Some(Dialog::ConfirmShop(candidate.clone()));
                                            }
                                        } else {
                                            if self.game.supports_shop() && !self.catalog.is_empty() {
                                                let selected = ui.add_enabled_ui(!self.installing && self.dialog.is_none(), |ui| {
                                                    catalog_link_selector(ui, &profile.name, &item.dll, &self.catalog, self.game.clone(), &self.translator)
                                                }).inner;
                                                if let Some(slug) = selected {
                                                    self.link_profile_mod(&profile.name, &item.dll, &slug);
                                                }
                                            } else {
                                                ui.label(self.t("Not available in the catalog"));
                                            }
                                        }
                                    });
                                });
                            }
                        }
                    } else {
                        ui.label(self.t("Save or import a profile to get started."));
                    }
                    ui.add_space(8.0);
                    ui.label(self.t("Exported profiles contain INI settings. Review them before sharing."));
                });
            });
        self.profiles_open = open;
    }
}
