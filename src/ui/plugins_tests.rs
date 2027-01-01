use super::*;

#[test]
fn plugin_columns_render_tables_and_dispatch_selected_row() {
    let view: View = serde_json::from_value(serde_json::json!({"widgets":[{
        "type":"columns","id":"board",
        "left":[{"type":"table","id":"cars",
            "columns":[{"id":"place","label":"Place"},{"id":"car","label":"Car name"},{"id":"time","label":"Time"}],
            "rows":[{"id":"1","cells":["1","Alpha","0:59.979"]},{"id":"2","cells":["2","Beta","1:05.000"]}],
            "selected":"1"}],
        "right":[{"type":"heading","text":"Player times"},
            {"type":"table","id":"players",
                "columns":[{"id":"place","label":"Place"},{"id":"player","label":"Player"},{"id":"time","label":"Time"}],
                "rows":[{"id":"p1","cells":["1","Driver","0:59.979"]}]}]
    }]})).unwrap();
    view.validate().unwrap();
    let context = egui::Context::default();
    let mut event = None;
    let mut status = None;
    let mut draw = |ctx: &egui::Context| {
        egui::CentralPanel::default().show(ctx, |ui| {
            draw_plugin_widgets(ui, view.widgets.clone(), &mut event, &mut status).unwrap();
        });
    };
    let output = context.run(plugin_test_input(vec![]), &mut draw);
    let position = |label| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                _ => None,
            })
            .unwrap()
    };
    assert!(position("Driver").x > position("Beta").x);
    click_plugin_text(&context, &mut draw, "Beta");
    assert_eq!(event, Some(("cars".into(), serde_json::json!("2"))));
}

#[test]
fn plugin_layout_validation_rejects_malformed_and_deep_tables() {
    for rows in [
        serde_json::json!([{"id":"1","cells":[]}]),
        serde_json::json!([{"id":"1","cells":["A"]},{"id":"1","cells":["B"]}]),
    ] {
        let view: View = serde_json::from_value(serde_json::json!({"widgets":[{
            "type":"table","id":"cars","columns":[{"id":"name","label":"Name"}],"rows":rows
        }]}))
        .unwrap();
        assert!(view.validate().is_err());
    }
    let mut widget = serde_json::json!({"type":"label","text":"deep"});
    for _ in 0..9 {
        widget = serde_json::json!({"type":"columns","id":"nested","left":[widget],"right":[]});
    }
    let view: View = serde_json::from_value(serde_json::json!({"widgets":[widget]})).unwrap();
    assert!(view.validate().is_err());
}

#[test]
fn plugin_images_decode_cache_and_report_invalid_data() {
    use base64::Engine;
    let encode = |color| {
        let image = image::RgbaImage::from_pixel(2, 1, image::Rgba(color));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        base64::engine::general_purpose::STANDARD.encode(bytes.into_inner())
    };
    let context = egui::Context::default();
    let data = encode([255, 0, 0, 255]);
    let first = plugin_image(&context, "car", &data).unwrap();
    assert_eq!(first.size(), [2, 1]);
    assert_eq!(
        first.id(),
        plugin_image(&context, "car", &data).unwrap().id()
    );
    assert_ne!(
        first.id(),
        plugin_image(&context, "car", &encode([0, 255, 0, 255]))
            .unwrap()
            .id()
    );
    assert!(plugin_image(&context, "car", "not base64!").is_err());
    assert!(plugin_image(&context, "car", &"A".repeat(700_001)).is_err());
}

#[test]
#[ignore = "requires a built Lapboard plugin DLL and live thelapboard.com access"]
fn lapboard_dll_renders_live_tables_thumbnail_and_stock_filter() {
    let directory = std::env::var_os("ANTHEM_TEST_LAPBOARD_DIR")
        .expect("ANTHEM_TEST_LAPBOARD_DIR must point to the packaged plugin folder");
    let plugin = crate::plugins::load(std::path::Path::new(&directory)).unwrap();
    assert_eq!(plugin.metadata.id, "thelapboard");
    assert_eq!(plugin.metadata.repository, "suderek22/AML-thelapboard");
    let context = egui::Context::default();
    let request = serde_json::json!({"method":"render","surface":"tab","panel":"lapboard"});
    for stock in [false, true] {
        if stock {
            let mut draw = |ctx: &egui::Context| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    draw_plugin_panel(ui, &plugin, "tab", "lapboard", &serde_json::Value::Null)
                        .unwrap();
                });
            };
            click_plugin_text(&context, &mut draw, "Stock cars only");
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let response = loop {
            let response = plugin.invoke(&request).unwrap();
            if response.get("repaint_after_ms").is_none() {
                break response;
            }
            assert!(std::time::Instant::now() < deadline, "Lapboard timed out");
            std::thread::sleep(std::time::Duration::from_millis(100));
        };
        let widgets = response["widgets"].as_array().unwrap();
        assert_eq!(widgets[3]["value"], stock);
        let columns = widgets
            .iter()
            .find(|widget| widget["type"] == "columns")
            .unwrap();
        let cars = columns["left"]
            .as_array()
            .unwrap()
            .iter()
            .find(|widget| widget["type"] == "table")
            .unwrap();
        let rows = cars["rows"].as_array().unwrap();
        assert!(!rows.is_empty(), "{response}");
        let second_car = if !stock {
            rows.get(1).map(|row| {
                (
                    row["id"].as_str().unwrap().to_owned(),
                    row["cells"][1].as_str().unwrap().to_owned(),
                )
            })
        } else {
            None
        };
        let details = columns["right"].as_array().unwrap();
        assert!(
            details.iter().any(|widget| widget["type"] == "image"),
            "{response}"
        );
        assert!(
            details.iter().any(|widget| widget["type"] == "table"
                && !widget["rows"].as_array().unwrap().is_empty())
        );
        let view: View = serde_json::from_value(response).unwrap();
        view.validate().unwrap();
        let output = context.run(plugin_test_input(vec![]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                draw_plugin_panel(ui, &plugin, "tab", "lapboard", &serde_json::Value::Null)
                    .unwrap();
            });
        });
        let thumbnail = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect)
                    if rect.brush.as_ref().is_some_and(|brush| {
                        brush.fill_texture_id != egui::TextureId::default()
                    }) =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .expect("Car thumbnail must be painted");
        assert!(thumbnail.width() > 100.0 && thumbnail.height() > 50.0);
        assert!(thumbnail.right() <= 700.0 && thumbnail.top() >= 0.0);
        if let Some((id, name)) = second_car {
            let mut draw = |ctx: &egui::Context| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    draw_plugin_panel(ui, &plugin, "tab", "lapboard", &serde_json::Value::Null)
                        .unwrap();
                });
            };
            click_plugin_text(&context, &mut draw, &name);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            loop {
                let response = plugin.invoke(&request).unwrap();
                let columns = response["widgets"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|widget| widget["type"] == "columns")
                    .unwrap();
                let table = columns["left"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|widget| widget["type"] == "table")
                    .unwrap();
                assert_eq!(table["selected"], id);
                if response.get("repaint_after_ms").is_none() {
                    assert!(
                        columns["right"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|widget| widget["type"] == "heading" && widget["text"] == name)
                    );
                    assert!(
                        columns["right"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|widget| widget["type"] == "table"
                                && !widget["rows"].as_array().unwrap().is_empty())
                    );
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "Selected car timed out"
                );
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
    }
}

#[test]
fn plugin_list_merges_searches_sorts_and_promotes_installed_catalog_entries() {
    let catalog = vec![
        crate::registry::CatalogPlugin {
            name: "Alpha".into(),
            description: "Available plugin".into(),
            repository: "owner/alpha".into(),
        },
        crate::registry::CatalogPlugin {
            name: "Beta".into(),
            description: "Already installed".into(),
            repository: "owner/beta".into(),
        },
    ];
    let metadata = |name: &str, repository: &str| crate::plugins::Metadata {
        id: name.to_lowercase(),
        name: name.into(),
        author: "Owner".into(),
        version: "1.0".into(),
        repository: repository.into(),
        description: String::new(),
    };
    let installed = vec![("beta".into(), Some(metadata("Beta", "OWNER/BETA")))];
    let rows = plugin_rows(installed.clone(), &catalog, "", false);
    assert!(
        matches!(&rows[..], [PluginRow::Installed(_, _), PluginRow::Available(plugin)] if plugin.name == "Alpha")
    );
    let rows = plugin_rows(installed.clone(), &catalog, "", true);
    assert!(
        matches!(&rows[..], [PluginRow::Available(plugin), PluginRow::Installed(_, _)] if plugin.name == "Alpha")
    );
    let rows = plugin_rows(installed.clone(), &catalog, "OWNER/ALPHA", false);
    assert!(matches!(&rows[..], [PluginRow::Available(plugin)] if plugin.name == "Alpha"));
    let mut installed = installed;
    installed.push(("alpha".into(), Some(metadata("Alpha", "owner/alpha"))));
    let rows = plugin_rows(installed, &catalog, "", false);
    assert!(matches!(
        &rows[..],
        [PluginRow::Installed(_, _), PluginRow::Installed(_, _)]
    ));
}

#[test]
fn available_plugin_card_has_no_installed_badge() {
    let context = egui::Context::default();
    let green = egui::Color32::from_rgb(50, 180, 90);
    let clicked = std::cell::Cell::new(false);
    let open = std::cell::Cell::new(false);
    let metadata = crate::plugins::Metadata {
        id: String::new(),
        name: "Available".into(),
        author: "owner/repo".into(),
        version: String::new(),
        repository: "owner/repo".into(),
        description: "An available plugin".into(),
    };
    let mut draw = |ctx: &egui::Context| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
                ctx,
                egui::Id::new("available-card-test"),
                false,
            );
            plugin_card_header(ui, &mut state, "Available", Some(&metadata), None, |ui| {
                clicked.set(clicked.get() || ui.button("Install").clicked());
            });
            open.set(state.is_open());
            state.store(ctx);
        });
    };
    let output = context.run(plugin_test_input(vec![]), &mut draw);
    assert!(
        !output.shapes.iter().any(
            |shape| matches!(&shape.shape, egui::Shape::Circle(circle) if circle.fill == green)
        )
    );
    assert!(output.shapes.iter().any(
        |shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == "Install")
    ));
    click_plugin_text(&context, &mut draw, "Install");
    assert!(clicked.get());
    assert!(!open.get());
}

#[test]
fn automatic_update_checks_are_opt_in_and_deduplicated() {
    let metadata = |id: &str, repository: &str| crate::plugins::Metadata {
        id: id.into(),
        name: id.into(),
        author: "Example".into(),
        version: "1.0".into(),
        repository: repository.into(),
        description: String::new(),
    };
    let active = metadata("active", "owner/active");
    let disabled = metadata("disabled", "owner/disabled");
    let no_repository = metadata("missing", "");
    let not_selected = metadata("other", "owner/other");
    let legacy: crate::settings::Preferences = serde_json::from_str("{}").unwrap();
    assert!(legacy.plugin_auto_check_updates.is_empty());
    assert!(legacy.plugin_auto_install_updates.is_empty());
    assert!(!legacy.plugin_auto_update_all);
    let prefs = crate::settings::Preferences {
        plugin_auto_check_updates: ["active", "disabled", "missing"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        plugin_auto_install_updates: ["active".to_owned()].into_iter().collect(),
        plugin_auto_update_all: true,
        ..legacy
    };
    let restored: crate::settings::Preferences =
        serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
    assert!(restored.plugin_auto_install_updates.contains("active"));
    assert!(restored.plugin_auto_update_all);
    let targets = automatic_update_targets(
        &restored.plugin_auto_check_updates,
        [&active, &disabled, &active, &no_repository, &not_selected],
        false,
    );
    assert_eq!(
        targets
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        ["active", "disabled"]
    );
    let all = automatic_update_targets(
        &restored.plugin_auto_check_updates,
        [&active, &disabled, &active, &no_repository, &not_selected],
        true,
    );
    assert_eq!(
        all.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(),
        ["active", "disabled", "other"]
    );
}

#[test]
fn markdown_renders_formatting_and_filters_unsafe_links() {
    let context = egui::Context::default();
    let output = context.run(plugin_test_input(vec![]), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            assert!(!draw_markdown(
                ui,
                "# Heading\n\n**Bold** and [link](https://example.com)"
            ));
        });
    });
    let text: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
            _ => None,
        })
        .collect();
    assert!(text.contains(&"Heading"));
    assert!(
        text.iter()
            .any(|text| text.contains("Bold") && !text.contains("**"))
    );
    assert!(text.contains(&"link"));

    let mut commands = vec![
        egui::OutputCommand::OpenUrl(egui::OpenUrl::new_tab("file:///untouched")),
        egui::OutputCommand::OpenUrl(egui::OpenUrl::new_tab("https://example.com")),
        egui::OutputCommand::OpenUrl(egui::OpenUrl::new_tab("file:///secret")),
        egui::OutputCommand::OpenUrl(egui::OpenUrl::new_tab("https://user@example.com")),
    ];
    assert!(remove_unsafe_markdown_links(&mut commands, 1));
    assert_eq!(commands.len(), 2);
}

#[test]
fn markdown_list_markers_align_with_text_and_html_is_hidden() {
    for (height, spacing) in [(28.0, 4.0), (34.0, 8.0), (40.0, 12.0)] {
        let context = egui::Context::default();
        let output = context.run(plugin_test_input(vec![]), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.style_mut().spacing.interact_size.y = height;
                ui.style_mut().spacing.item_spacing.y = spacing;
                draw_markdown(
                    ui,
                    concat!(
                        "## Highlights\n\n- First item\n\n- New `config.ini` file\n\n",
                        "<img src=\"https://example.com/image.png\" />\n\n",
                        "Normal <b>text</b> and <https://example.com>"
                    ),
                );
            });
        });
        let circles: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Circle(circle) => Some(circle.center),
                _ => None,
            })
            .collect();
        for (index, label) in ["First item", "New "].iter().enumerate() {
            let text = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.job.text == *label => Some(text),
                    _ => None,
                })
                .unwrap();
            assert!(
                (circles[index].y - (text.pos.y + text.galley.size().y / 2.0)).abs() < 3.0,
                "{label}: marker {:?}, text {:?}",
                circles[index],
                text.pos
            );
        }
        let rendered: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            !rendered
                .iter()
                .any(|text| text.contains("<img") || text.contains("<b>") || text.contains("</b>"))
        );
        assert!(rendered.iter().any(|text| text.contains("text")));
        assert!(
            rendered
                .iter()
                .any(|text| text.contains("https://example.com"))
        );
    }
}

#[test]
fn markdown_html_stripping_preserves_text_code_and_autolinks() {
    let input = "Before <b>bold</b> and <https://example.com>\n\n\
<div title=\"a > b\">Visible text</div>\n\n\
<!-- hidden comment -->\n\n\
<img\n src=\"https://example.com/image.png\" />\n\n\
`<tag>` and 1 < 2\n\n```html\n<img src=\"sample\">\n```";
    let stripped = strip_markdown_html(input);
    assert!(stripped.contains("Before bold and <https://example.com>"));
    assert!(stripped.contains("Visible text"));
    assert!(stripped.contains("`<tag>` and 1 < 2"));
    assert!(stripped.contains("```html\n<img src=\"sample\">\n```"));
    assert!(!stripped.contains("hidden comment"));
    assert!(!stripped.contains("example.com/image.png"));
    assert!(!stripped.contains("<div"));
}

#[test]
fn markdown_link_clicks_only_open_safe_urls() {
    for (destination, allowed) in [
        ("https://example.com/notes", true),
        ("file:///C:/sensitive", false),
    ] {
        let context = egui::Context::default();
        let text = format!("[Open notes]({destination})");
        let mut rejected = false;
        let mut draw = |ctx: &egui::Context| {
            egui::CentralPanel::default().show(ctx, |ui| {
                rejected |= draw_markdown(ui, &text);
            });
        };
        let output = context.run(plugin_test_input(vec![]), &mut draw);
        let position = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == "Open notes" => {
                    Some(text.pos + text.galley.size() / 2.0)
                }
                _ => None,
            })
            .unwrap();
        let mut opened = false;
        for pressed in [true, false] {
            let output = context.run(
                plugin_test_input(vec![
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
            opened |= output.platform_output.commands.iter().any(|command| {
                matches!(command, egui::OutputCommand::OpenUrl(link) if link.url == destination)
            });
        }
        assert_eq!(opened, allowed);
        assert_eq!(rejected, !allowed);
    }
}

#[test]
#[ignore = "requires a separately built Hello Plugin DLL and isolated APPDATA"]
fn disabled_plugin_settings_load_without_enabling_other_contributions() {
    let source = std::path::PathBuf::from(std::env::var_os("ANTHEM_TEST_PLUGIN_DIR").unwrap());
    let temporary = tempfile::tempdir().unwrap();
    let folder = temporary.path().join("disabled-example");
    std::fs::create_dir(&folder).unwrap();
    std::fs::copy(source.join("plugin.dll"), folder.join("plugin.dll")).unwrap();
    let discovery = crate::plugins::discover(
        temporary.path(),
        &std::collections::HashSet::from(["disabled-example".to_owned()]),
    )
    .unwrap();
    assert!(discovery.loaded.is_empty());
    let mut cache = std::collections::HashMap::new();
    load_disabled_plugin_settings(&discovery.disabled, &mut cache);
    let plugin = cache[&folder].as_ref().unwrap();
    let settings = plugin
        .invoke(&serde_json::json!({
            "method": "render", "surface": "settings", "panel": "settings"
        }))
        .unwrap();
    assert_eq!(settings["widgets"][0]["id"], "demo");
    plugin
        .invoke(&serde_json::json!({
            "method": "event", "surface": "settings", "panel": "settings",
            "id": "demo", "value": true
        }))
        .unwrap();
    let settings = plugin
        .invoke(&serde_json::json!({
            "method": "render", "surface": "settings", "panel": "settings"
        }))
        .unwrap();
    assert_eq!(settings["widgets"][0]["value"], true);
    assert!(discovery.loaded.is_empty());
}

fn plugin_test_input(events: Vec<egui::Event>) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(700.0, 600.0),
        )),
        events,
        ..Default::default()
    }
}

#[test]
fn plugin_card_header_has_centered_arrow_large_target_and_separate_actions() {
    let context = egui::Context::default();
    let header_rect = std::cell::Cell::new(egui::Rect::NOTHING);
    let settings_rect = std::cell::Cell::new(egui::Rect::NOTHING);
    let settings_clicked = std::cell::Cell::new(false);
    let open = std::cell::Cell::new(false);
    let metadata = crate::plugins::Metadata {
        id: "example".into(),
        name: "Example".into(),
        author: "Author".into(),
        version: "1.0".into(),
        repository: String::new(),
        description: "A plugin description.".into(),
    };
    let green = egui::Color32::from_rgb(50, 180, 90);
    let mut draw = |ctx: &egui::Context| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
                ctx,
                egui::Id::new("card-test"),
                false,
            );
            let response = plugin_card_header(
                ui,
                &mut state,
                "example",
                Some(&metadata),
                Some(green),
                |ui| {
                    let _ = ui.button("Disable");
                    let settings = ui.button("Settings");
                    settings_rect.set(settings.rect);
                    settings_clicked.set(settings_clicked.get() || settings.clicked());
                },
            );
            header_rect.set(response.rect);
            open.set(state.is_open());
            state.store(ctx);
        });
    };
    let output = context.run(plugin_test_input(vec![]), &mut draw);
    let header = header_rect.get();
    assert!(header.height() >= 50.0);
    assert!(header.width() >= 300.0);
    let text_size = |label: &str| {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == label => {
                    Some(text.galley.job.sections[0].format.font_id.size)
                }
                _ => None,
            })
            .unwrap()
    };
    assert!(text_size("Example") >= text_size("Author · v1.0") * 1.1);
    let badge = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Circle(circle) if circle.fill == green => Some(circle.center),
            _ => None,
        })
        .unwrap();
    assert!((12.0..40.0).contains(&(settings_rect.get().left() - badge.x)));
    let arrow = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Path(path) if path.points.len() == 3 => {
                Some(egui::Rect::from_points(&path.points))
            }
            _ => None,
        })
        .unwrap();
    assert!((arrow.center().y - header.center().y).abs() < 1.0);

    for (position, expected) in [
        (egui::pos2(header.left() + 8.0, header.bottom() - 3.0), true),
        (egui::pos2(header.right() - 8.0, header.center().y), false),
    ] {
        for pressed in [true, false] {
            let _ = context.run(
                plugin_test_input(vec![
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
        assert_eq!(open.get(), expected);
    }
    let position = settings_rect.get().center();
    for pressed in [true, false] {
        let _ = context.run(
            plugin_test_input(vec![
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
    assert!(settings_clicked.get());
    assert!(!open.get());
}

fn click_plugin_text(context: &egui::Context, draw: &mut impl FnMut(&egui::Context), label: &str) {
    let output = context.run(plugin_test_input(vec![]), &mut *draw);
    let position = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == label => {
                Some(text.pos + text.galley.size() / 2.0)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("plugin text {label:?} not found"));
    for pressed in [true, false] {
        let _ = context.run(
            plugin_test_input(vec![
                egui::Event::PointerMoved(position),
                egui::Event::PointerButton {
                    pos: position,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]),
            &mut *draw,
        );
    }
}

#[test]
#[ignore = "requires a separately built calculator plugin DLL"]
fn calculator_buttons_are_rendered_and_invoked() {
    let directory = std::env::var_os("ANTHEM_TEST_CALCULATOR_DIR").unwrap();
    let plugin = crate::plugins::load(std::path::Path::new(&directory)).unwrap();
    let context = egui::Context::default();
    let mut draw = |ctx: &egui::Context| {
        egui::CentralPanel::default().show(ctx, |ui| {
            draw_plugin_panel(ui, &plugin, "tab", "calculator", &serde_json::Value::Null).unwrap();
        });
    };
    for label in ["7", "+", "2", "="] {
        click_plugin_text(&context, &mut draw, label);
    }
    let view = plugin
        .invoke(&serde_json::json!({
            "method": "render", "surface": "tab", "panel": "calculator"
        }))
        .unwrap();
    assert!(
        view["widgets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|widget| widget["type"] == "heading" && widget["text"] == "9")
    );
}

#[test]
#[ignore = "requires a separately built changelog plugin DLL and isolated APPDATA"]
fn changelog_selector_persists_the_selected_count() {
    let directory = std::env::var_os("ANTHEM_TEST_CHANGELOG_DIR").unwrap();
    let plugin = crate::plugins::load(std::path::Path::new(&directory)).unwrap();
    assert!(
        plugin
            .contributions
            .panels
            .iter()
            .any(|panel| panel.surface == "shop_requirements" && panel.id == "changelog")
    );
    let context = egui::Context::default();
    let mut draw = |ctx: &egui::Context| {
        egui::CentralPanel::default().show(ctx, |ui| {
            draw_plugin_panel(
                ui,
                &plugin,
                "settings",
                "settings",
                &serde_json::Value::Null,
            )
            .unwrap();
        });
    };
    click_plugin_text(&context, &mut draw, "3");
    click_plugin_text(&context, &mut draw, "5");
    let path = std::path::PathBuf::from(std::env::var_os("APPDATA").unwrap())
        .join("AnthemModLoader")
        .join("plugin-data")
        .join("changelog")
        .join("settings.txt");
    assert_eq!(std::fs::read_to_string(path).unwrap(), "5");
}

#[test]
#[ignore = "requires a built changelog plugin, isolated APPDATA and live FH2Mods access"]
fn changelog_plugin_loads_live_release_notes() {
    let directory = std::env::var_os("ANTHEM_TEST_CHANGELOG_DIR").unwrap();
    let plugin = crate::plugins::load(std::path::Path::new(&directory)).unwrap();
    let request = serde_json::json!({
        "method": "render", "surface": "shop_requirements", "panel": "changelog",
        "context": {"mod": {"slug": "extra-options"}}
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(25);
    loop {
        let response = plugin.invoke(&request).unwrap();
        if response.get("repaint_after_ms").is_none() {
            let widgets = response["widgets"].as_array().unwrap();
            assert_eq!(
                widgets
                    .iter()
                    .filter(|widget| widget["type"] == "heading")
                    .count(),
                3,
                "{response}"
            );
            plugin
                .invoke(&serde_json::json!({
                    "method": "event", "surface": "settings", "panel": "settings",
                    "id": "count", "value": "1"
                }))
                .unwrap();
            let updated = plugin.invoke(&request).unwrap();
            assert!(updated.get("repaint_after_ms").is_none());
            assert_eq!(
                updated["widgets"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|widget| widget["type"] == "heading")
                    .count(),
                1
            );
            break;
        }
        assert!(std::time::Instant::now() < deadline, "changelog timed out");
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

#[test]
#[ignore = "requires a separately built Hello Plugin DLL"]
fn plugin_game_restores_and_manages_only_its_own_mods() {
    let directory = std::env::var_os("ANTHEM_TEST_PLUGIN_DIR")
        .expect("ANTHEM_TEST_PLUGIN_DIR must point to a built plugin folder");
    let plugin = crate::plugins::load(std::path::Path::new(&directory)).unwrap();
    let game = plugin.contributions.games[0].game(&plugin.metadata.id);
    let saved: crate::core::Game =
        serde_json::from_slice(&serde_json::to_vec(&game).unwrap()).unwrap();
    assert!(super::super::resolve_saved_game(&saved, &[]).is_none());
    let resolved = super::super::resolve_saved_game(&saved, &[plugin]).unwrap();
    assert_eq!(resolved.mods_folder(), "hello-mods");
    assert_eq!(resolved.title_id(), "DEADBEEF");
    assert_eq!(resolved.command_id(), None);
    assert!(!resolved.supports_shop());
    assert!(crate::core::loader_definitions(resolved.clone()).is_empty());

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::create_dir(root.join("hello-mods")).unwrap();
    std::fs::create_dir(root.join("fh2-mods")).unwrap();
    std::fs::write(root.join("fh2-mods").join("other.dll"), b"mod").unwrap();
    let source = root.join("example.dll");
    std::fs::write(&source, b"mod").unwrap();
    let pending = super::super::prepare_local_install(
        &source,
        root.to_owned(),
        resolved.clone(),
        root.join("manifests"),
    )
    .unwrap();
    crate::core::install_local_dll_file(
        &mut pending.source.lock().unwrap(),
        &pending.root,
        &pending.target_dir,
        "example.dll",
        false,
    )
    .unwrap();
    let installed = crate::core::list_installed_mods(root, resolved.clone()).unwrap();
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0].dll_name, "example.dll");
    let profile = crate::profiles::capture(
        "Example",
        root,
        resolved.clone(),
        &installed,
        &std::collections::BTreeMap::new(),
    )
    .unwrap();
    crate::core::set_mod_states(
        root,
        &root.join("hello-mods"),
        &[("example.dll".into(), false)],
    )
    .unwrap();
    let disabled = crate::core::list_installed_mods(root, resolved.clone()).unwrap();
    assert!(!disabled[0].enabled);
    crate::profiles::apply(root, resolved.clone(), &profile, &disabled).unwrap();
    assert!(crate::core::list_installed_mods(root, resolved.clone()).unwrap()[0].enabled);
    let art = root.join("data\\titles\\DEADBEEF\\art\\current");
    std::fs::create_dir_all(&art).unwrap();
    std::fs::write(
        art.join("AppxManifest.xml"),
        b"<Package><Identity Version=\"1.2.3.4\"/></Package>",
    )
    .unwrap();
    let info = crate::core::read_game_info(root, resolved.clone()).unwrap();
    assert_eq!(info.version, "1.2.3.4");
    assert_eq!(info.title_id, "DEADBEEF");
    crate::core::uninstall_mod(root, &root.join("hello-mods"), "example.dll", None, None).unwrap();
    assert!(root.join("fh2-mods").join("other.dll").is_file());
    let mut prefs = crate::settings::Preferences::default();
    prefs.set_installation(crate::core::Game::Fh2, "builtin".into());
    assert_eq!(prefs.installation(resolved.clone()), "");
    prefs.set_installation(resolved.clone(), "plugin".into());
    assert_eq!(prefs.installation(crate::core::Game::Fh2), "builtin");
    assert_eq!(prefs.installation(resolved.clone()), "plugin");
    assert_ne!(
        crate::settings::install_state_key(root, resolved),
        crate::settings::install_state_key(root, crate::core::Game::Fh2)
    );
}

#[test]
#[ignore = "requires a separately built Hello Plugin DLL"]
fn plugin_action_is_rendered_and_invoked() {
    let directory = std::env::var_os("ANTHEM_TEST_PLUGIN_DIR")
        .expect("ANTHEM_TEST_PLUGIN_DIR must point to a built plugin folder");
    let plugin = crate::plugins::load(std::path::Path::new(&directory)).unwrap();
    let plugins = [plugin];
    let context = egui::Context::default();
    let mut status = None;
    let mut draw = |ctx: &egui::Context| {
        egui::CentralPanel::default().show(ctx, |ui| {
            if let Some(message) = draw_plugin_actions(
                ui,
                &plugins,
                "installed_detail",
                &serde_json::json!({"game": "Forza Horizon 2"}),
            ) {
                status = Some(message);
            }
        });
    };
    let input = |events| egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(500.0, 300.0),
        )),
        events,
        ..Default::default()
    };
    let output = context.run(input(vec![]), &mut draw);
    let position = output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.job.text == "Hello detail" => {
                Some(text.pos + text.galley.size() / 2.0)
            }
            _ => None,
        })
        .expect("plugin button should be displayed");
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
    assert_eq!(status.as_deref(), Some("Hello from a plugin action!"));
}

#[test]
#[ignore = "requires a separately built Hello Plugin DLL"]
fn plugin_theme_restores_its_colors_and_layout() {
    let directory = std::env::var_os("ANTHEM_TEST_PLUGIN_DIR")
        .expect("ANTHEM_TEST_PLUGIN_DIR must point to a built plugin folder");
    let plugins = [crate::plugins::load(std::path::Path::new(&directory)).unwrap()];
    let id = crate::plugins::contribution_id("hello-plugin", "hello-theme");
    let prefs = crate::settings::Preferences {
        theme: id.clone(),
        ..Default::default()
    };
    let prefs: crate::settings::Preferences =
        serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
    let context = egui::Context::default();
    super::super::configure_theme_with_plugins(
        &context,
        &prefs.theme,
        &prefs.custom_theme,
        &plugins,
    );
    assert_eq!(
        context.style().visuals.hyperlink_color,
        egui::Color32::from_rgb(60, 180, 200)
    );
    assert_eq!(context.style().spacing.interact_size.y, 28.0);
    assert_eq!(super::super::background_clear_color(&id, None), [0.0; 4]);
    super::super::configure_theme_with_plugins(&context, "rusty", &prefs.custom_theme, &plugins);
    assert_eq!(context.style().spacing.interact_size.y, 34.0);
}

#[test]
#[ignore = "requires a separately built Hello Plugin DLL"]
fn plugin_language_translates_and_preserves_format_placeholders() {
    let directory = std::env::var_os("ANTHEM_TEST_PLUGIN_DIR")
        .expect("ANTHEM_TEST_PLUGIN_DIR must point to a built plugin folder");
    let plugins = [crate::plugins::load(std::path::Path::new(&directory)).unwrap()];
    let id = crate::plugins::contribution_id("hello-plugin", "hello-language");
    let translator = super::super::translator_with_plugins(&id, &plugins).unwrap();
    assert_eq!(translator.translate("Settings"), "Hello settings");
    assert_eq!(translator.translate("Unknown text"), "Unknown text");
    assert_eq!(
        translator.format("Game version: {p0}", &["1.2"]),
        "Hello version: 1.2"
    );
    assert!(super::super::translator_with_plugins(&id, &[]).is_err());
    let invalid = std::collections::HashMap::from([("Value: {p0}".into(), "Missing".into())]);
    assert!(crate::settings::Translator::for_plugin(&id, &invalid).is_err());
}

#[test]
#[ignore = "requires a separately built Hello Plugin DLL"]
fn plugin_fonts_apply_and_reject_unsafe_or_invalid_files() {
    let directory = std::env::var_os("ANTHEM_TEST_PLUGIN_DIR")
        .expect("ANTHEM_TEST_PLUGIN_DIR must point to a built plugin folder");
    let mut plugin = crate::plugins::load(std::path::Path::new(&directory)).unwrap();
    let id = crate::plugins::contribution_id("hello-plugin", "hello-font");
    let context = egui::Context::default();
    super::super::configure_fonts_with_plugins(&context, &id, std::slice::from_ref(&plugin))
        .unwrap();
    let _ = context.run(egui::RawInput::default(), |ctx| {
        ctx.fonts(|fonts| {
            let font = egui::FontId::proportional(14.0);
            assert!((fonts.glyph_width(&font, 'i') - fonts.glyph_width(&font, 'W')).abs() < 0.1);
        });
    });

    let temporary = tempfile::tempdir().unwrap();
    plugin.directory = temporary.path().to_owned();
    let font = &mut plugin.contributions.fonts[0];
    font.builtin = None;
    font.file = Some("../outside.ttf".into());
    assert!(
        super::super::configure_fonts_with_plugins(&context, &id, std::slice::from_ref(&plugin))
            .is_err()
    );
    let path = temporary.path().join("test.ttf");
    std::fs::write(&path, b"not a font").unwrap();
    plugin.contributions.fonts[0].file = Some("test.ttf".into());
    assert!(
        super::super::configure_fonts_with_plugins(&context, &id, std::slice::from_ref(&plugin))
            .is_err()
    );
    let definitions = egui::FontDefinitions::default();
    std::fs::write(&path, &definitions.font_data["Hack"].font).unwrap();
    super::super::configure_fonts_with_plugins(&context, &id, std::slice::from_ref(&plugin))
        .unwrap();
    assert!(super::super::configure_fonts_with_plugins(&context, &id, &[]).is_err());
}
