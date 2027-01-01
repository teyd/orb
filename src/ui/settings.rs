use std::path::PathBuf;

use rune::{Color, Cursor, El, ScrollSpec, TextEdit, WindowBackdrop, col, el, icon, row, text};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, IconButton, IconButtonVariant, Kit, ScrollBar,
    SortableDragPresentation, SortableItem, SortableKeyboardMode, SortableList, SortableMove,
    Switch, TextInput,
};
use rune_theme_opencode::icons as oc_icons;

use crate::config::build_ai_agent_prompt;
use crate::models::{ExternalTool, UiDensity, UiFont, WindowMaterial, validate_url_template};
use crate::platform;
use crate::riot::RiotCommand;
use crate::ui::state::{AppState, SettingsCategory, ToolEditorState};
use crate::ui::theme::{
    CopyTarget, DensityMetrics, copy_button, mono_style, ui_medium_style, ui_style,
};

pub fn view_settings(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let mut cat_list = col().w(172.0).gap(2.0);
    for cat in SettingsCategory::ALL {
        let active = s.settings_category == cat;
        let mut item = row()
            .key(format!("settings-cat-{}", cat.label()))
            .h(m.nav_h)
            .px(10.0)
            .radius(k.radius.md)
            .center_y()
            .fill(if active {
                k.c.pressed
            } else {
                Color::TRANSPARENT
            })
            .on_press(move |s: &mut AppState| s.settings_category = cat)
            .child(
                text(cat.label())
                    .font(if active {
                        ui_medium_style(k, 13.0)
                    } else {
                        ui_style(k, 13.0)
                    })
                    .color(if active {
                        k.c.text_base
                    } else {
                        k.c.text_muted
                    }),
            );
        if !active {
            item = item.hover(k.c.hover);
        }
        cat_list = cat_list.child(item);
    }

    let detail = match s.settings_category {
        SettingsCategory::General => view_general(s, k, m),
        SettingsCategory::AppearancePrivacy => view_appearance(s, k, m),
        SettingsCategory::Features => view_features(s, k, m),
        SettingsCategory::ExternalLinks => view_external_links(s, k, m),
        SettingsCategory::AboutUpdates => view_about(s, k, m),
    };

    row()
        .key("settings-root")
        .grow(1.0)
        .min_h(0.0)
        .padding(m.page_inset)
        .gap(20.0)
        .child(cat_list)
        .child(
            col()
                .key("settings-detail-scroll")
                .grow(1.0)
                .min_w(0.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(detail)
                .scroll_bar(k),
        )
}

fn setting_toggle_row(
    title: &str,
    description: &str,
    checked: bool,
    on_toggle: impl Fn(&mut AppState) + 'static,
    k: &Kit,
) -> El {
    row()
        .py(4.0)
        .gap(20.0)
        .justify_between()
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text(title)
                        .font(ui_medium_style(k, 13.5))
                        .color(k.c.text_base),
                )
                .child(
                    text(description)
                        .wrap()
                        .font(ui_style(k, 12.0))
                        .color(k.c.text_muted),
                ),
        )
        .child(
            Switch::new(checked)
                .web()
                .label(title)
                .hide_label()
                .on_toggle(on_toggle)
                .build(k)
                .key(format!("setting-{title}")),
        )
}

fn view_general(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let dev_mode = crate::runtime::is_dev();
    let live_diag = crate::runtime::force_live_diagnostics();
    let logs_desc = format!(
        "Keep up to 7 daily logs in %LOCALAPPDATA%\\{}\\logs.",
        crate::runtime::data_dir_name()
    );
    let autostart_desc = if dev_mode {
        "Disabled in Orb Dev."
    } else {
        "Launch Orb automatically when signing into Windows."
    };
    let updates_desc = if dev_mode {
        "Disabled in Orb Dev."
    } else {
        "Check for updates on startup and every 6 hours from GitHub Releases."
    };
    settings_card(
        "General",
        k,
        m,
        vec![
            setting_toggle_row(
                "Diagnostic Logging",
                &logs_desc,
                s.settings.logging_enabled() || live_diag,
                |s: &mut AppState| {
                    if crate::runtime::force_live_diagnostics() {
                        s.toast_message = Some(
                            "Diagnostic logging is always enabled in Orb Dev live mode.".into(),
                        );
                        return;
                    }
                    s.settings.diagnostic_logging = Some(!s.settings.logging_enabled());
                    s.apply_logging();
                    s.persist_settings();
                },
                k,
            ),
            setting_toggle_row(
                "Local Dev Capture Recorder",
                "Opt-in sanitized lifecycle recorder into separate dev_capture.db (pseudonymized fields only; never stores tokens, IDs, names, or chat; never uploads).",
                s.settings.dev_capture_enabled || live_diag,
                |s: &mut AppState| {
                    if crate::runtime::force_live_diagnostics() {
                        s.toast_message = Some(
                            "Sanitized dev capture is always enabled in Orb Dev live mode.".into(),
                        );
                        return;
                    }
                    let enabled = !s.settings.dev_capture_enabled;
                    s.settings.dev_capture_enabled = enabled;
                    if let Some(tx) = &s.cmd_tx {
                        let _ = tx.send(RiotCommand::SetDevCapture(enabled));
                    }
                    s.persist_settings();
                },
                k,
            ),
            setting_toggle_row(
                "Windows Autostart",
                autostart_desc,
                !dev_mode && s.settings.autostart,
                |s: &mut AppState| {
                    if crate::runtime::isolated() {
                        if crate::runtime::is_dev() {
                            s.toast_message =
                                Some("Windows autostart is disabled in Orb Dev.".into());
                        }
                        return;
                    }
                    let target = !s.settings.autostart;
                    s.settings.autostart = target;
                    let _ = crate::platform::set_autostart(target);
                    s.persist_settings();
                },
                k,
            ),
            setting_toggle_row(
                "Start Minimized to Tray",
                "Keep Orb in the Windows system tray on launch.",
                s.settings.start_minimized,
                |s: &mut AppState| {
                    s.settings.start_minimized = !s.settings.start_minimized;
                    s.persist_settings();
                },
                k,
            ),
            setting_toggle_row(
                "Automatic Updates",
                updates_desc,
                !dev_mode && s.settings.auto_updates,
                |s: &mut AppState| {
                    if crate::runtime::isolated() {
                        if crate::runtime::is_dev() {
                            s.toast_message =
                                Some("Automatic updates are disabled in Orb Dev.".into());
                        }
                        return;
                    }
                    let enabled = !s.settings.auto_updates;
                    s.settings.auto_updates = enabled;
                    if let Some(tx) = &s.cmd_tx {
                        let _ = tx.send(RiotCommand::SetAutoUpdates(enabled));
                    }
                    s.persist_settings();
                },
                k,
            ),
        ],
    )
}

fn view_appearance(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let mat_row = row()
        .py(4.0)
        .gap(20.0)
        .justify_between()
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text("Window Material")
                        .font(ui_medium_style(k, 13.5))
                        .color(k.c.text_base),
                )
                .child(
                    text("Solid Dark renders crisp neutral surfaces; Mica applies translucent Windows 11 backdrop to the outer shell.")
                        .wrap()
                        .font(ui_style(k, 12.0))
                        .color(k.c.text_muted),
                ),
        )
        .child(
            row()
                .gap(6.0)
                .child(
                    Button::new(WindowMaterial::SolidDark.label())
                        .variant(if s.settings.window_material == WindowMaterial::SolidDark {
                            ButtonVariant::Neutral
                        } else {
                            ButtonVariant::Ghost
                        })
                        .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                            s.settings.window_material = WindowMaterial::SolidDark;
                            s.applied_backdrop = Some(WindowMaterial::SolidDark);
                            tx.set_window_backdrop(WindowBackdrop::None);
                            s.persist_settings();
                        })
                        .build(k),
                )
                .child(
                    Button::new(WindowMaterial::Mica.label())
                        .variant(if s.settings.window_material == WindowMaterial::Mica {
                            ButtonVariant::Neutral
                        } else {
                            ButtonVariant::Ghost
                        })
                        .on_press(|s: &mut AppState, tx: &mut rune::Tx| {
                            s.settings.window_material = WindowMaterial::Mica;
                            s.applied_backdrop = Some(WindowMaterial::Mica);
                            tx.set_window_backdrop(WindowBackdrop::Mica);
                            s.persist_settings();
                        })
                        .build(k),
                ),
        );

    let mut fonts = row().gap(6.0).center_y();
    for font in UiFont::ALL {
        fonts = fonts.child(
            Button::new(font.label())
                .variant(if s.settings.ui_font == font {
                    ButtonVariant::Neutral
                } else {
                    ButtonVariant::Ghost
                })
                .on_press(move |s: &mut AppState| {
                    if s.settings.ui_font != font {
                        s.settings.ui_font = font;
                        s.persist_settings();
                    }
                })
                .build(k),
        );
    }
    let font_row = row()
        .py(4.0)
        .gap(16.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text("Interface Font")
                        .font(ui_medium_style(k, 13.5))
                        .color(k.c.text_base),
                )
                .child(
                    text("Ascent  ·  13–9  ·  248 ACS  ·  26% HS")
                        .font(crate::ui::theme::tabular_style(k, 12.0))
                        .color(k.c.text_muted),
                ),
        )
        .child(fonts);

    let density_row = row()
        .py(4.0)
        .gap(20.0)
        .justify_between()
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text("UI Density")
                        .font(ui_medium_style(k, 13.5))
                        .color(k.c.text_base),
                )
                .child(
                    text("Compact fits all 10 match rows comfortably without scrolling.")
                        .wrap()
                        .font(ui_style(k, 12.0))
                        .color(k.c.text_muted),
                ),
        )
        .child(
            row()
                .gap(6.0)
                .child(
                    Button::new(UiDensity::Compact.label())
                        .variant(if s.settings.ui_density == UiDensity::Compact {
                            ButtonVariant::Neutral
                        } else {
                            ButtonVariant::Ghost
                        })
                        .on_press(|s: &mut AppState| {
                            s.settings.ui_density = UiDensity::Compact;
                            s.persist_settings();
                        })
                        .build(k),
                )
                .child(
                    Button::new(UiDensity::Comfortable.label())
                        .variant(if s.settings.ui_density == UiDensity::Comfortable {
                            ButtonVariant::Neutral
                        } else {
                            ButtonVariant::Ghost
                        })
                        .on_press(|s: &mut AppState| {
                            s.settings.ui_density = UiDensity::Comfortable;
                            s.persist_settings();
                        })
                        .build(k),
                ),
        );

    settings_card(
        "Appearance & Privacy",
        k,
        m,
        vec![
            setting_toggle_row(
                "Respect Streamer Mode",
                "Masks Incognito players as their Agent name across Live Match, directories, search, and links. Turn off to reveal real Riot IDs.",
                s.settings.streamer_mode,
                |s: &mut AppState| {
                    s.settings.streamer_mode = !s.settings.streamer_mode;
                    s.invalidate_history_privacy();
                    if s.settings.streamer_mode {
                        s.search_edit = TextEdit::default();
                        if let Some(ins) = &mut s.inspector {
                            ins.open_in_open = false;
                        }
                    }
                    s.persist_settings();
                },
                k,
            ),
            mat_row,
            font_row,
            density_row,
        ],
    )
}

fn view_features(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let accounts = col().gap(10.0).child(setting_toggle_row(
        "Account Manager",
        "Save and switch Riot accounts. Turning this off keeps saved accounts on this PC.",
        s.settings.account_manager_enabled,
        |s: &mut AppState| {
            let enabled = !s.settings.account_manager_enabled;
            s.settings.account_manager_enabled = enabled;
            s.apply_account_manager();
            s.persist_settings();
        },
        k,
    ));

    settings_card(
        "Features",
        k,
        m,
        vec![
            setting_toggle_row(
                "Players",
                "Show the directory of players you’ve met. Saved encounters stay on this PC.",
                s.settings.players_enabled,
                |s| {
                    s.settings.players_enabled = !s.settings.players_enabled;
                    s.apply_feature_settings();
                    s.persist_settings();
                },
                k,
            ),
            setting_toggle_row(
                "Shop",
                "Load your daily offers and Night Market when you open the shop.",
                s.settings.shop_enabled,
                |s| {
                    s.settings.shop_enabled = !s.settings.shop_enabled;
                    s.apply_feature_settings();
                    s.persist_settings();
                },
                k,
            ),
            setting_toggle_row(
                "Friends",
                "Show friends, friend requests and whispers.",
                s.settings.friends_enabled,
                |s| {
                    s.settings.friends_enabled = !s.settings.friends_enabled;
                    s.apply_feature_settings();
                    s.persist_settings();
                },
                k,
            ),
            setting_toggle_row(
                "Blocklist",
                "Manage blocked players on your Riot account. Turning this off keeps existing blocks.",
                s.settings.blocklist_enabled,
                |s| {
                    s.settings.blocklist_enabled = !s.settings.blocklist_enabled;
                    s.apply_feature_settings();
                    s.persist_settings();
                },
                k,
            ),
            setting_toggle_row(
                "Chat Archive",
                "Save Team, All, Agent Select, Party, and Whisper chats on this PC so you can search them in Chat. Never uploaded.",
                s.settings.chat_enabled,
                |s| {
                    s.settings.chat_enabled = !s.settings.chat_enabled;
                    s.apply_feature_settings();
                    s.persist_settings();
                },
                k,
            ),
            accounts,
            setting_toggle_row(
                "Dodge List",
                "Keep private notes about players across accounts. Saved notes stay on this PC.",
                s.settings.dodge_list_enabled,
                |s: &mut AppState| {
                    s.settings.dodge_list_enabled = !s.settings.dodge_list_enabled;
                    s.apply_feature_settings();
                    s.persist_settings();
                },
                k,
            ),
            setting_toggle_row(
                "Rename History Tracking",
                "Record Riot ID changes across accounts. Previous names stay saved when tracking is off.",
                s.settings.rename_history_enabled,
                |s: &mut AppState| {
                    s.settings.rename_history_enabled = !s.settings.rename_history_enabled;
                    if let Some(tx) = &s.cmd_tx {
                        let _ = tx.send(RiotCommand::SetTrackRenames(
                            s.settings.rename_history_enabled,
                        ));
                    }
                    s.persist_settings();
                },
                k,
            ),
            setting_toggle_row(
                "Dodge List Windows Notifications",
                "Post a count-only Windows toast when a flagged player enters your match.",
                s.settings.dodge_toast_enabled && s.settings.dodge_list_enabled,
                |s: &mut AppState| {
                    if s.settings.dodge_list_enabled {
                        s.settings.dodge_toast_enabled = !s.settings.dodge_toast_enabled;
                        s.persist_settings();
                    }
                },
                k,
            ),
            setting_toggle_row(
                "Live Twitch Detection",
                "Check who’s streaming VALORANT in your match. Streamer Mode still applies.",
                s.settings.twitch_live_enabled,
                |s: &mut AppState| {
                    s.settings.twitch_live_enabled = !s.settings.twitch_live_enabled;
                    s.persist_settings();
                    if s.settings.twitch_live_enabled {
                        s.trigger_twitch_check_for_live_match();
                    }
                },
                k,
            ),
        ],
    )
}

fn view_external_links(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let mut rows: Vec<El> = Vec::new();
    rows.push(
        row()
            .justify_between()
            .center_y()
            .child(
                text("Drag to reorder. First enabled site per link type wins.")
                    .font(ui_style(k, 13.0))
                    .color(k.c.text_muted),
            )
            .child(
                row()
                    .gap(8.0)
                    .child(
                        Button::new("Restore Defaults")
                            .variant(ButtonVariant::Ghost)
                            .on_press(|s: &mut AppState| {
                                for def in ExternalTool::defaults() {
                                    if !s.settings.external_tools.iter().any(|t| t.id == def.id) {
                                        s.settings.external_tools.push(def);
                                    }
                                }
                                s.persist_settings();
                                s.toast_message = Some("Default links restored".to_string());
                            })
                            .build(k),
                    )
                    .child(
                        Button::new("Add Site")
                            .variant(ButtonVariant::Contrast)
                            .on_press(|s: &mut AppState| {
                                s.tool_editor = Some(ToolEditorState {
                                    editing_id: None,
                                    name_edit: TextEdit::default(),
                                    url_edit: TextEdit::default(),
                                    match_edit: TextEdit::default(),
                                    enabled: true,
                                });
                            })
                            .build(k),
                    ),
            ),
    );

    const LIST_KEY: &str = "external-tools-sort";
    let mut items = Vec::new();
    for tool in &s.settings.external_tools {
        let match_template = tool.match_template();
        let kind = match (tool.url_template.is_empty(), match_template.is_empty()) {
            (false, false) => "Profile + Match",
            (false, true) => "Profile",
            (true, false) => "Match",
            _ => "No links",
        };
        let tool_id_toggle = tool.id.clone();
        let tool_id_delete = tool.id.clone();
        let tool_clone = tool.clone();

        let info = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(3.0)
            .child(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(
                        text(&tool.name)
                            .font(ui_medium_style(k, 13.0))
                            .color(k.c.text_base),
                    )
                    .child(Badge::new(kind).variant(BadgeVariant::Subtle).build(k)),
            )
            .child(
                text(if tool.url_template.is_empty() {
                    match_template
                } else {
                    &tool.url_template
                })
                .min_w(0.0)
                .shrink()
                .truncate()
                .font(mono_style(k, 11.5))
                .color(k.c.text_faint),
            );

        let controls = row()
            .gap(6.0)
            .center_y()
            .child(
                Switch::new(tool.enabled)
                    .web()
                    .label(format!("Enable {}", tool.name))
                    .hide_label()
                    .on_toggle(move |s: &mut AppState| {
                        if let Some(t) = s
                            .settings
                            .external_tools
                            .iter_mut()
                            .find(|t| t.id == tool_id_toggle)
                        {
                            t.enabled = !t.enabled;
                            s.persist_settings();
                        }
                    })
                    .build(k),
            )
            .child(
                Button::new("Edit")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppState| {
                        s.tool_editor = Some(ToolEditorState {
                            editing_id: Some(tool_clone.id.clone()),
                            name_edit: TextEdit::new(tool_clone.name.clone()),
                            url_edit: TextEdit::new(tool_clone.url_template.clone()),
                            match_edit: TextEdit::new(tool_clone.match_template()),
                            enabled: tool_clone.enabled,
                        });
                    })
                    .build(k),
            )
            .child(
                IconButton::new(&oc_icons::TRASH)
                    .label(format!("Delete {}", tool.name))
                    .variant(IconButtonVariant::GhostDanger)
                    .on_press(move |s: &mut AppState| {
                        s.settings.external_tools.retain(|t| t.id != tool_id_delete);
                        s.persist_settings();
                    })
                    .build(k),
            );

        let grabbing = s.tool_sortable.dragging_id() == Some(tool.id.as_str());
        let grip_label = format!("Reorder {}", tool.name);
        let grip_color = if grabbing {
            k.c.text_base
        } else {
            k.c.text_muted
        };
        let cursor = if grabbing {
            Cursor::Grabbing
        } else {
            Cursor::Grab
        };
        let radius = k.radius.md;
        let hover = k.c.hover;

        items.push(SortableItem::with_handle(
            tool.id.clone(),
            tool.name.clone(),
            move |handle| {
                let grip = row()
                    .w(28.0)
                    .self_stretch()
                    .radius(radius)
                    .center()
                    .hover(hover)
                    .cursor(cursor)
                    .label(grip_label)
                    .help("Drag to reorder (or Alt+Up / Alt+Down)")
                    .child(icon(&crate::ui::theme::ICON_GRIP, 16.0).color(grip_color));

                row()
                    .w_full()
                    .py(6.0)
                    .gap(10.0)
                    .center_y()
                    .child(handle.bind(grip))
                    .child(info)
                    .child(controls)
            },
        ));
    }

    let list = SortableList::new(LIST_KEY)
        .label("External links")
        .gap(4.0)
        .scrollable(false)
        .keyboard_mode(SortableKeyboardMode::Standard)
        .drag_presentation(SortableDragPresentation::Lift)
        .state(&s.tool_sortable, |s: &mut AppState| &mut s.tool_sortable)
        .on_move_tx(|s: &mut AppState, mv: SortableMove, tx: &mut rune::Tx| {
            let tools = &mut s.settings.external_tools;
            if mv.from_index < tools.len() && mv.from_index != mv.to_index {
                let tool = tools.remove(mv.from_index);
                let to = mv.to_index.min(tools.len());
                tools.insert(to, tool);
                s.persist_settings();
                tx.instant();
            }
        })
        .items(items)
        .build(k);

    if s.tool_editor.is_none() {
        rows.push(list);
    }

    rows.push(
        col()
            .pt(4.0)
            .gap(4.0)
            .child(
                text("Profile   {puuid}  {name}  {tag}  {name_url}  {tag_url}  {name_plus}")
                    .font(mono_style(k, 11.5))
                    .color(k.c.text_faint),
            )
            .child(
                text("Match URLs require {match_id}. Optional {puuid} shares your player ID with the site.")
                    .font(ui_style(k, 12.0))
                    .color(k.c.text_faint),
            ),
    );

    if let Some(editor) = &s.tool_editor {
        let profile = editor.url_edit.text.trim();
        let report = editor.match_edit.text.trim();
        let validation = (|| {
            if profile.is_empty() && report.is_empty() {
                return Err("Enter a profile URL, a match URL, or both.".to_owned());
            }
            if !profile.is_empty() {
                validate_url_template(profile).map_err(|e| format!("Profile: {e}"))?;
            }
            if !report.is_empty() {
                crate::models::expand_match_template(
                    report,
                    "00000000-0000-4000-8000-000000000001",
                    "00000000-0000-4000-8000-000000000002",
                )
                .map_err(|e| format!("Match: {e}"))?;
            }
            Ok(())
        })();
        let can_save = !editor.name_edit.text.trim().is_empty() && validation.is_ok();
        let preview_el = match validation {
            Ok(()) => text("Use HTTPS. Leave a URL blank to disable that link type.")
                .font(ui_style(k, 12.0))
                .color(k.c.text_muted),
            Err(err) => text(err).font(ui_style(k, 12.0)).color(k.c.danger.fg),
        };

        rows.push(
            col()
                .key("tool-editor-panel")
                .fill(k.c.layer_02)
                .border(0.5, k.c.border_base)
                .radius(k.radius.lg)
                .padding(14.0)
                .gap(10.0)
                .child(
                    text(if editor.editing_id.is_some() {
                        "Edit Site"
                    } else {
                        "Add Site"
                    })
                    .font(ui_medium_style(k, 14.0))
                    .color(k.c.text_base),
                )
                .child(
                    TextInput::new(&editor.name_edit)
                        .width(None)
                        .placeholder("Display name (e.g., Tracker.gg)")
                        .on_edit(|s: &mut AppState| {
                            &mut s.tool_editor.as_mut().expect("editor active").name_edit
                        })
                        .build(k),
                )
                .child(
                    text("Profile URL")
                        .font(ui_medium_style(k, 12.0))
                        .color(k.c.text_base),
                )
                .child(
                    TextInput::new(&editor.url_edit)
                        .width(None)
                        .placeholder("https://example.com/player/{puuid}")
                        .on_edit(|s: &mut AppState| {
                            &mut s.tool_editor.as_mut().expect("editor active").url_edit
                        })
                        .build(k),
                )
                .child(
                    text("Match URL")
                        .font(ui_medium_style(k, 12.0))
                        .color(k.c.text_base),
                )
                .child(
                    TextInput::new(&editor.match_edit)
                        .width(None)
                        .placeholder("https://example.com/match/{match_id}")
                        .on_edit(|s: &mut AppState| {
                            &mut s.tool_editor.as_mut().expect("editor active").match_edit
                        })
                        .build(k),
                )
                .child(preview_el)
                .child(
                    row()
                        .gap(8.0)
                        .child(
                            Button::new("Save")
                                .disabled(!can_save)
                                .variant(ButtonVariant::Contrast)
                                .on_press(move |s: &mut AppState| {
                                    if !can_save {
                                        return;
                                    }
                                    let Some(ed) = s.tool_editor.take() else {
                                        return;
                                    };
                                    let name = ed.name_edit.text.trim().to_string();
                                    let tmpl = ed.url_edit.text.trim().to_string();
                                    let report = Some(ed.match_edit.text.trim().to_owned());
                                    if let Some(id) = ed.editing_id {
                                        if let Some(t) = s
                                            .settings
                                            .external_tools
                                            .iter_mut()
                                            .find(|t| t.id == id)
                                        {
                                            t.name = name;
                                            t.url_template = tmpl;
                                            t.match_url_template = report;
                                            t.enabled = ed.enabled;
                                        }
                                    } else {
                                        let id = format!(
                                            "custom_{}",
                                            chrono::Utc::now().timestamp_millis()
                                        );
                                        s.settings.external_tools.push(ExternalTool {
                                            id,
                                            name,
                                            url_template: tmpl,
                                            match_url_template: report,
                                            enabled: ed.enabled,
                                            is_builtin: false,
                                        });
                                    }
                                    s.persist_settings();
                                })
                                .build(k),
                        )
                        .child(
                            Button::new("Cancel")
                                .variant(ButtonVariant::Ghost)
                                .on_press(|s: &mut AppState| s.tool_editor = None)
                                .build(k),
                        ),
                ),
        );
    }

    rows.push(setting_toggle_row(
        "Ignore yourself in Open All / Open Team",
        "Skip your own profile when opening everyone or your team in an external tracker.",
        s.settings.bulk_open_ignore_self,
        |s: &mut AppState| {
            s.settings.bulk_open_ignore_self = !s.settings.bulk_open_ignore_self;
            s.persist_settings();
        },
        k,
    ));
    rows.push(setting_toggle_row(
        "Ignore your party in Open All / Open Team",
        "Skip teammates who queued in your party (duo/stack) when bulk-opening tracker profiles.",
        s.settings.bulk_open_ignore_party,
        |s: &mut AppState| {
            s.settings.bulk_open_ignore_party = !s.settings.bulk_open_ignore_party;
            s.persist_settings();
        },
        k,
    ));

    settings_card("External Links", k, m, rows)
}

fn view_about(s: &AppState, k: &Kit, m: DensityMetrics) -> El {
    let manifest = if s.catalog.manifest_id.is_empty() {
        "Not cached yet".to_string()
    } else {
        s.catalog.manifest_id.clone()
    };
    let cfg_path = s.config_path_display.clone();
    let cfg_path_copy = cfg_path.clone();
    let cfg_path_prompt = cfg_path.clone();
    let cfg_path_open = PathBuf::from(&cfg_path);

    let db_path = s.db_path_display.clone();
    let db_path_open = PathBuf::from(&db_path);

    let about_card = settings_card(
        "About & Updates",
        k,
        m,
        vec![
            row()
                .justify_between()
                .center_y()
                .child({
                    let mut info_col = col()
                        .gap(4.0)
                        .child(
                            text(format!(
                                "{} v{}",
                                crate::runtime::app_display_name(),
                                env!("CARGO_PKG_VERSION")
                            ))
                            .font(ui_medium_style(k, 14.0))
                            .color(k.c.text_base),
                        )
                        .child(
                            text(s.update_state.summary_text())
                                .font(ui_style(k, 12.0))
                                .color(
                                    if matches!(
                                        s.update_state,
                                        crate::updater::UpdateState::Error(_)
                                    ) {
                                        k.c.danger.fg
                                    } else {
                                        k.c.text_muted
                                    },
                                ),
                        );
                    if let crate::updater::UpdateState::Downloading { percent, .. } =
                        &s.update_state
                    {
                        let fill_w = (220.0 * (f32::from(*percent) / 100.0)).clamp(4.0, 220.0);
                        info_col = info_col.child(
                            el().w(220.0)
                                .h(4.0)
                                .radius(2.0)
                                .fill(k.c.layer_02)
                                .child(el().w(fill_w).h(4.0).radius(2.0).fill(k.c.bg_accent)),
                        );
                    }
                    info_col
                })
                .child(match &s.update_state {
                    crate::updater::UpdateState::Checking => Button::new("Checking…")
                        .variant(ButtonVariant::Neutral)
                        .build(k),
                    crate::updater::UpdateState::Available {
                        installed: true, ..
                    } => Button::new("Download Update")
                        .variant(ButtonVariant::Contrast)
                        .on_press(|s: &mut AppState| {
                            if let Some(tx) = &s.cmd_tx {
                                let _ = tx.send(RiotCommand::DownloadUpdate);
                            }
                        })
                        .build(k),
                    crate::updater::UpdateState::Available {
                        installed: false, ..
                    } => Button::new("Open Releases")
                        .variant(ButtonVariant::Contrast)
                        .on_press(|s: &mut AppState| {
                            if let Err(e) = crate::platform::open_external_url(
                                crate::updater::RELEASES_PAGE_URL,
                            ) {
                                s.toast_message = Some(e);
                            }
                        })
                        .build(k),
                    crate::updater::UpdateState::Downloading { percent, .. } => {
                        Button::new(format!("Downloading {percent}%"))
                            .variant(ButtonVariant::Neutral)
                            .build(k)
                    }
                    crate::updater::UpdateState::ReadyToRestart { .. } => {
                        Button::new("Restart to Update")
                            .variant(ButtonVariant::Contrast)
                            .on_press(|s: &mut AppState| {
                                if let Some(tx) = &s.cmd_tx {
                                    let _ = tx.send(RiotCommand::ApplyUpdate);
                                }
                            })
                            .build(k)
                    }
                    crate::updater::UpdateState::Idle
                    | crate::updater::UpdateState::UpToDate
                    | crate::updater::UpdateState::Error(_) => Button::new("Check for Updates")
                        .variant(ButtonVariant::Contrast)
                        .on_press(|s: &mut AppState| {
                            if crate::runtime::isolated() {
                                if crate::runtime::is_dev() {
                                    s.toast_message =
                                        Some("Updates are disabled in Orb Dev.".into());
                                }
                                return;
                            }
                            s.update_state = crate::updater::UpdateState::Checking;
                            if let Some(tx) = &s.cmd_tx {
                                let _ = tx.send(RiotCommand::CheckUpdates);
                            } else {
                                s.update_state = crate::updater::UpdateState::UpToDate;
                            }
                        })
                        .build(k),
                }),
            row()
                .justify_between()
                .center_y()
                .child(
                    col()
                        .gap(2.0)
                        .min_w(0.0)
                        .shrink()
                        .child(
                            text("Static Data Cache (valorant-api.com)")
                                .font(ui_medium_style(k, 13.0))
                                .color(k.c.text_base),
                        )
                        .child({
                            let manifest_copy = s.catalog.manifest_id.clone();
                            row()
                                .gap(2.0)
                                .center_y()
                                .child(
                                    text(format!("manifestId: {manifest}"))
                                        .font(mono_style(k, 11.5))
                                        .color(k.c.text_faint),
                                )
                                .child(copy_button(
                                    k,
                                    s,
                                    CopyTarget::Manifest,
                                    "Copy manifest ID",
                                    move || manifest_copy.clone(),
                                ))
                        }),
                )
                .child(if crate::runtime::is_dev() {
                    Button::new("Check static data")
                        .variant(ButtonVariant::Neutral)
                        .on_press(|s: &mut AppState| {
                            if let Some(tx) = &s.cmd_tx {
                                let _ = tx.send(RiotCommand::RefreshStaticData);
                            }
                        })
                        .build(k)
                } else {
                    rune::el()
                }),
            row()
                .justify_between()
                .center_y()
                .child(
                    col()
                        .gap(2.0)
                        .min_w(0.0)
                        .shrink()
                        .child(
                            text("Shared Cross-Account Database (SQLite WAL)")
                                .font(ui_medium_style(k, 13.0))
                                .color(k.c.text_base),
                        )
                        .child({
                            let db_copy = db_path.to_string();
                            row()
                                .gap(2.0)
                                .center_y()
                                .child(
                                    text(db_path)
                                        .min_w(0.0)
                                        .shrink()
                                        .truncate()
                                        .font(mono_style(k, 11.5))
                                        .color(k.c.text_faint),
                                )
                                .child(copy_button(
                                    k,
                                    s,
                                    CopyTarget::Database,
                                    "Copy database path",
                                    move || db_copy.clone(),
                                ))
                        }),
                )
                .child(
                    Button::new("Open Folder")
                        .variant(ButtonVariant::Ghost)
                        .on_press(move |s: &mut AppState| {
                            if let Err(e) = platform::open_folder_in_explorer(&db_path_open) {
                                s.toast_message = Some(e);
                            }
                        })
                        .build(k),
                ),
        ],
    );

    let config_card = settings_card(
        "Config & AI Agent",
        k,
        m,
        vec![
            row()
                .justify_between()
                .center_y()
                .child(
                    col()
                        .gap(2.0)
                        .min_w(0.0)
                        .shrink()
                        .child(
                            text("Central Configuration (config.toml)")
                                .font(ui_medium_style(k, 13.0))
                                .color(k.c.text_base),
                        )
                        .child(
                            row()
                                .gap(2.0)
                                .center_y()
                                .child(
                                    text(cfg_path)
                                        .min_w(0.0)
                                        .shrink()
                                        .truncate()
                                        .font(mono_style(k, 11.5))
                                        .color(k.c.text_faint),
                                )
                                .child(copy_button(
                                    k,
                                    s,
                                    CopyTarget::Config,
                                    "Copy config path",
                                    move || cfg_path_copy.clone(),
                                )),
                        ),
                )
                .child(
                    Button::new("Open Folder")
                        .variant(ButtonVariant::Ghost)
                        .on_press(move |s: &mut AppState| {
                            if let Err(e) = platform::open_folder_in_explorer(&cfg_path_open) {
                                s.toast_message = Some(e);
                            }
                        })
                        .build(k),
                ),
            prompt_row(
                "Diagnose a Problem",
                "Ask a local AI agent to review Orb logs and draft a GitHub issue. Only instructions are copied. Publishing requires your approval.",
                s,
                CopyTarget::DiagnosticsPrompt,
                "Copy diagnostics prompt",
                crate::config::log_triage_prompt,
                k,
            ),
            prompt_row(
                "Edit Configuration",
                "Ask an AI agent to update your config.toml. The prompt includes the file path and available settings.",
                s,
                CopyTarget::ConfigPrompt,
                "Copy config prompt",
                move || build_ai_agent_prompt(&cfg_path_prompt),
                k,
            ),
        ],
    );

    col().gap(16.0).child(about_card).child(config_card)
}

fn prompt_row(
    title: &str,
    description: &str,
    s: &AppState,
    target: CopyTarget,
    label: &'static str,
    prompt: impl Fn() -> String + 'static,
    k: &Kit,
) -> El {
    row()
        .center_y()
        .gap(16.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text(title)
                        .font(ui_medium_style(k, 13.0))
                        .color(k.c.text_base),
                )
                .child(
                    text(description)
                        .wrap()
                        .font(ui_style(k, 12.0))
                        .color(k.c.text_muted),
                ),
        )
        .child(copy_button(k, s, target, label, prompt))
}

fn settings_card(title: &str, k: &Kit, m: DensityMetrics, children: Vec<El>) -> El {
    let mut inner = col()
        .max_w(740.0)
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .radius(k.radius.lg)
        .padding(m.page_inset)
        .gap(12.0);
    for (idx, c) in children.into_iter().enumerate() {
        if idx > 0 {
            inner = inner.child(el().h(0.5).fill(k.c.border_muted));
        }
        inner = inner.child(c);
    }
    col()
        .gap(10.0)
        .child(
            text(title)
                .font(ui_medium_style(k, 14.0))
                .color(k.c.text_base),
        )
        .child(inner)
}
