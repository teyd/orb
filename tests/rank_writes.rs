//! Isolate rank persistence from HTTP and rendering. Run with
//! cargo test --locked --test rank_writes -- --ignored --nocapture
use orb::models::AppSettings;
use orb::riot::{RiotCommand, RiotEvent};
use orb::storage::Storage;
use orb::ui::state::{AppState, SCENES};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[test]
#[ignore = "file-backed timing comparison"]
fn rank_writes() {
    let path = std::env::temp_dir().join(format!(
        "orb-ranks-{}-{}.db",
        std::process::id(),
        chrono::Utc::now().timestamp_micros()
    ));
    assert!(!path.exists());
    let mut s = AppState::from_settings(AppSettings::default(), String::new());
    (SCENES.iter().find(|(name, _)| *name == "ingame").unwrap().1)(&mut s);
    s.is_fixture_scene = false;
    let db = Arc::new(Mutex::new(Storage::open(&path).unwrap()));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    s.cmd_tx = Some(tx);
    // Include persistence in each timing, without a network or UI service.
    let mut flush = |s: &mut AppState| {
        while let Ok(cmd) = rx.try_recv() {
            if let RiotCommand::UpsertRecordedMatch {
                record,
                refresh_list,
                ..
            } = cmd
            {
                let mut conn = db.lock().unwrap();
                conn.upsert_recorded_match(&record).unwrap();
                if refresh_list {
                    s.recorded_matches = conn.list_recorded_matches(200).unwrap();
                }
            }
        }
    };
    s.record_live_match_snapshot();
    flush(&mut s);
    let mut prior = s.recorded_matches[0].clone();
    assert_eq!(prior.players.len(), 10);
    {
        let mut conn = db.lock().unwrap();
        for p in &prior.players {
            conn.observe_player(&p.puuid, "Test", "EU", false, 1, true)
                .unwrap();
        }
        for i in 1..200 {
            prior.match_id = format!("history-{i}");
            prior.started_at -= 1;
            conn.upsert_recorded_match(&prior).unwrap();
        }
        s.recorded_matches = conn.list_recorded_matches(200).unwrap();
    }
    let match_id = s.live_match.as_ref().unwrap().match_id.clone();
    let queue = Arc::new(Mutex::new(Vec::new()));
    s.events = Some(queue.clone());
    let mut timings = [Vec::new(), Vec::new(), Vec::new()];
    for round in 0..12 {
        for offset in 0..3 {
            let mode = (round + offset) % 3;
            let rr = Some((round * 3 + offset) as i32);
            let start = Instant::now();
            for index in 0..10 {
                let p = &mut s.live_match.as_mut().unwrap().players[index];
                let mut rank = p.current_rank.clone().unwrap();
                rank.rr = rr;
                if mode == 0 {
                    // Replay the 0.5.0 call pattern against the same storage implementation.
                    p.record = db.lock().unwrap().get_player_record(&p.puuid).unwrap();
                    p.current_rank = Some(rank);
                    s.record_live_match_snapshot();
                    flush(&mut s);
                } else {
                    queue.lock().unwrap().push(RiotEvent::PlayerRankLoaded {
                        match_id: match_id.clone(),
                        puuid: p.puuid.clone(),
                        current: Some(rank),
                        peak: None,
                    });
                    if mode == 1 || index == 9 {
                        assert!(s.drain_riot_events());
                        flush(&mut s);
                    }
                }
            }
            let elapsed = start.elapsed().as_secs_f64() * 1000.;
            if round > 0 {
                timings[mode].push(elapsed);
            }
            let latest = db.lock().unwrap().list_recorded_matches(1).unwrap();
            assert_eq!(latest[0], s.recorded_matches[0]);
            assert!(latest[0].players.iter().all(|p| p.recorded_rr == rr));
        }
    }
    for (name, mut samples) in ["full reload", "individual", "batch"]
        .into_iter()
        .zip(timings)
    {
        samples.sort_by(f64::total_cmp);
        println!("{name}: {:.3} ms median per ten players", samples[5]);
    }
    drop(s);
    drop(db);
    std::fs::remove_file(path).unwrap();
}
