use orb::models::ProjectedIdentity;
use orb::storage::{PlayerObservation, Storage};

#[tear_pbt::test(runs = 100)]
fn latest_observation_wins(delay: u16, privacy: bool) {
    let mut db = Storage::open_in_memory().unwrap();
    let now = i64::from(delay) + 2;
    db.observe_player("player", "New", "EU", privacy, now, true)
        .unwrap();
    db.observe_player("PLAYER", "Old", "NA", !privacy, 1, true)
        .unwrap();
    let rec = db.get_player_record("player").unwrap().unwrap();
    assert_eq!(rec.riot_id(), "New#EU");
    assert_eq!(rec.last_seen_at, now);
    assert_eq!(rec.last_incognito, privacy);
    assert_eq!(rec.previous_aliases[0].riot_id(), "Old#NA");
}

#[tear_pbt::test(runs = 128)]
fn directory_actions(steps: Vec<u8>) {
    let mut db = Storage::open_in_memory().unwrap();
    let mut note = None;
    let mut masked = false;
    for (i, step) in steps.into_iter().take(40).enumerate() {
        let key = if step & 1 == 0 { "Player" } else { "PLAYER" };
        let at = i as i64 + 1;
        match (step >> 1) % 4 {
            0 => {
                note = Some(format!("note-{i}"));
                db.set_dodge(key, note.as_deref().unwrap(), at).unwrap();
            }
            1 => {
                assert_eq!(db.remove_dodge(key).unwrap().map(|d| d.note), note.take());
            }
            2 => {
                masked = step & 16 != 0;
                db.observe_player(key, "Name", "EU", masked, at, true)
                    .unwrap();
            }
            _ => db
                .observe_players(
                    &[PlayerObservation {
                        puuid: key,
                        game_name: "Rename",
                        tag_line: "NA",
                        incognito: None,
                        seen_at: at,
                    }],
                    true,
                )
                .unwrap(),
        }
        let stored = db.get_player_record("player").unwrap();
        assert_eq!(
            stored
                .as_ref()
                .and_then(|r| r.dodge.as_ref())
                .map(|d| &d.note),
            note.as_ref()
        );
        assert_eq!(stored.is_some_and(|r| r.last_incognito), masked);
        assert!(db.list_all_players(2).unwrap().len() <= 1);
    }
}

#[tear_pbt::test(runs = 256)]
fn masked_identity_never_exposes_links(name: String, incognito: Option<bool>, level: u32) {
    let id = format!("User{name}#EU");
    let display = ProjectedIdentity::project(
        Some(&id),
        Some("Omen"),
        incognito,
        Some(level),
        Some(true),
        true,
    );
    assert_eq!(display.visible_level, None);
    if incognito != Some(false) {
        assert_eq!(display.display_name, "Omen");
        assert!(!display.can_copy_id && !display.can_open_external && !display.can_show_note);
    }
}

#[tear_pbt::test(runs = 64)]
fn delayed_rank_is_scoped_to_its_match(index: u8, rr: u8) {
    use orb::models::AppSettings;
    use orb::riot::RiotEvent;
    use orb::ui::state::{AppState, SCENES};
    use std::sync::{Arc, Mutex};
    let mut state = AppState::from_settings(AppSettings::default(), String::new());
    (SCENES.iter().find(|(name, _)| *name == "ingame").unwrap().1)(&mut state);
    let game = state.live_match.as_ref().unwrap();
    let i = usize::from(index) % game.players.len();
    let player = &game.players[i];
    let mut rank = player.current_rank.clone().unwrap();
    rank.rr = Some(i32::from(rr));
    let event = |match_id| RiotEvent::PlayerRankLoaded {
        match_id,
        puuid: player.puuid.clone(),
        current: Some(rank.clone()),
        peak: None,
    };
    state.events = Some(Arc::new(Mutex::new(vec![
        event(game.match_id.clone()),
        RiotEvent::PlayerRankLoaded {
            match_id: "earlier".into(),
            puuid: player.puuid.clone(),
            current: None,
            peak: None,
        },
    ])));
    state.drain_riot_events();
    assert_eq!(
        state.live_match.unwrap().players[i]
            .current_rank
            .as_ref()
            .unwrap()
            .rr,
        rank.rr
    );
}
