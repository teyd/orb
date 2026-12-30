use rune::{El, col, el};
use rune_kit::{Button, ButtonVariant, Kit, ScrollBar};

use super::state::{AppState, InspectorState, Route, SettingsCategory};
use super::theme::split_action_pill;
use crate::models::{ExternalTool, RecordedMatch, expand_template};

pub(super) enum Target<'a> {
    Profile(&'a InspectorState, &'a str),
    Match(&'a RecordedMatch),
}

impl Target<'_> {
    fn url(&self, tool: &ExternalTool) -> Option<String> {
        match self {
            Self::Match(rec) => tool.match_url(&rec.match_id, &rec.self_puuid),
            Self::Profile(ins, id) if tool.profile_enabled() => {
                let (name, tag) = id.split_once('#').unwrap_or((id, ""));
                expand_template(&tool.url_template, &ins.puuid, name, tag).ok()
            }
            Self::Profile(..) => None,
        }
    }
}

fn close(s: &mut AppState) {
    s.batch_open_menu = None;
    if let Some(ins) = &mut s.inspector {
        ins.open_in_open = false;
    }
}

fn manage(s: &mut AppState) {
    close(s);
    super::navigate_to(s, Route::Settings);
    s.settings_category = SettingsCategory::ExternalLinks;
}

fn open(s: &mut AppState, url: &str) {
    close(s);
    if let Err(error) = crate::platform::open_external_url(url) {
        s.toast_message = Some(error);
    }
}

pub(super) fn picker(s: &AppState, k: &Kit, menu_slot: &mut Option<El>, target: Target<'_>) -> El {
    let mut links = s
        .settings
        .external_tools
        .iter()
        .filter_map(|tool| Some((tool.name.as_str(), target.url(tool)?)))
        .peekable();
    let Some((name, url)) = links.next() else {
        return Button::new("Set up links")
            .variant(ButtonVariant::Ghost)
            .on_press(manage)
            .build(k);
    };
    let (key, expanded, match_id, help) = match &target {
        Target::Profile(ins, _) => (
            "profile-links",
            ins.open_in_open,
            None,
            format!("Open profile in {name}"),
        ),
        Target::Match(rec) => (
            "match-links",
            s.batch_open_menu.as_deref() == Some(rec.match_id.as_str()),
            Some(rec.match_id.clone()),
            format!("Open match in {name}. External sites may show player names."),
        ),
    };
    let multiple = links.peek().is_some();
    let trigger = split_action_pill(
        k,
        name,
        help,
        multiple,
        move |s: &mut AppState| open(s, &url),
        move |s: &mut AppState| {
            close(s);
            if !expanded {
                if let Some(id) = &match_id {
                    s.batch_open_menu = Some(id.clone());
                } else if let Some(ins) = &mut s.inspector {
                    ins.open_in_open = true;
                }
            }
        },
    );
    if multiple && expanded {
        let mut menu = col()
            .key(key)
            .fill(k.c.layer_02)
            .border(0.5, k.c.border_base)
            .radius(k.radius.md)
            .padding(6.0)
            .gap(4.0)
            .max_h(180.0)
            .scroll(rune::ScrollSpec::default());
        for (name, url) in links {
            let parsed = url::Url::parse(&url).ok();
            let label = match parsed.as_ref().and_then(url::Url::host_str) {
                Some(host) if !host.eq_ignore_ascii_case(name) => format!("{name}  ({host})"),
                _ => name.to_owned(),
            };
            menu = menu.child(
                Button::new(label)
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppState| open(s, &url))
                    .build(k),
            );
        }
        menu = menu.child(el().h(0.5).fill(k.c.border_muted)).child(
            Button::new("Manage external links…")
                .variant(ButtonVariant::Ghost)
                .on_press(manage)
                .build(k),
        );
        *menu_slot = Some(menu.scroll_bar(k));
    }
    trigger
}
