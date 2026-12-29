//! Standalone Tear host. Exercise Orb's event reducer without a window or network.
use orb::models::{AppSettings, GamePhase};
use orb::riot::{LiveMatchSnapshot, RiotEvent};
use orb::ui::state::AppState;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use tear_host::{
    Choice, Failure, Host, HostCtx, Hosts, Test, TestInfo, World, expect_eq, serve_tests,
};

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
enum Step {
    LoginA,
    LoginB,
    Logout,
    Start,
    Menu,
    Limit,
    Clear,
}
#[derive(Clone, Default, Debug, Serialize, PartialEq, Eq)]
struct Model {
    user: Option<String>,
    playing: bool,
    limited: bool,
}

struct Sessions;
impl Host for Sessions {
    type App = AppState;
    type Action = Step;
    type Reply = ();
    type Snap = Model;
    fn open(&self, _: &HostCtx) -> Result<AppState, Failure> {
        let mut s = AppState::from_settings(AppSettings::default(), String::new());
        s.is_fixture_scene = true;
        s.events = Some(Arc::new(Mutex::new(Vec::new())));
        Ok(s)
    }
    fn act(&self, s: &mut AppState, step: Step, _: &HostCtx) -> Result<(), Failure> {
        let phase = |phase, user| RiotEvent::PhaseChanged {
            phase,
            self_puuid: user,
            self_riot_id: None,
        };
        let events = match step {
            Step::LoginA => vec![phase(GamePhase::Menu, Some("alice".into()))],
            Step::LoginB => vec![phase(GamePhase::Menu, Some("bob".into()))],
            Step::Logout => vec![phase(GamePhase::WaitingForRiot, None)],
            Step::Start => vec![
                phase(GamePhase::InGame, s.self_puuid.clone()),
                RiotEvent::MatchUpdated(LiveMatchSnapshot {
                    match_id: "test".into(),
                    ..Default::default()
                }),
            ],
            Step::Menu => vec![phase(GamePhase::Menu, s.self_puuid.clone())],
            Step::Limit => vec![RiotEvent::RateLimitNotice(Some(3))],
            Step::Clear => vec![RiotEvent::RateLimitNotice(None)],
        };
        s.events.as_ref().unwrap().lock().unwrap().extend(events);
        s.drain_riot_events();
        Ok(())
    }
    fn observe(&self, s: &AppState, _: &HostCtx) -> Option<Model> {
        Some(snapshot(s))
    }
}
fn snapshot(s: &AppState) -> Model {
    Model {
        user: s.self_puuid.clone(),
        playing: s.live_match.is_some(),
        limited: s.rate_limit_banner.is_some(),
    }
}
impl Test for Sessions {
    type State = Model;
    type Action = Step;
    fn info(&self) -> TestInfo {
        TestInfo {
            id: "orb-sessions".into(),
            description: Some("Session isolation and lobby lifetime".into()),
            max_steps: Some(24),
            bug: None,
            services: None,
            hosts: vec!["orb".into()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }
    fn hosts(&self) -> Hosts {
        Hosts::new().host("orb", Sessions)
    }
    fn state(&self) -> Model {
        Model::default()
    }
    fn choices(&self, w: &World<'_, Model>) -> Vec<Choice<Step>> {
        let mut options = vec![];
        if w.state.user.as_deref() != Some("alice") {
            options.push(Step::LoginA)
        }
        if w.state.user.as_deref() != Some("bob") {
            options.push(Step::LoginB)
        }
        if w.state.user.is_some() {
            options.push(Step::Logout);
            options.push(if w.state.playing {
                Step::Menu
            } else {
                Step::Start
            });
            options.push(if w.state.limited {
                Step::Clear
            } else {
                Step::Limit
            });
        }
        options.into_iter().map(Choice::exact).collect()
    }
    fn act(&self, w: &mut World<'_, Model>, step: Step) -> Result<(), Failure> {
        match step {
            Step::LoginA | Step::LoginB | Step::Logout => {
                w.state.user = match step {
                    Step::LoginA => Some("alice".into()),
                    Step::LoginB => Some("bob".into()),
                    _ => None,
                };
                w.state.playing = false;
                w.state.limited = false;
            }
            Step::Start => w.state.playing = true,
            Step::Menu => w.state.playing = false,
            Step::Limit => w.state.limited = true,
            Step::Clear => w.state.limited = false,
        }
        w.send("orb", step);
        Ok(())
    }
    fn check(&self, w: &World<'_, Model>) -> Result<(), Failure> {
        let actual = snapshot(w.app::<AppState>("orb"));
        expect_eq!("session", actual, w.state.clone());
        Ok(())
    }
}
fn main() {
    if let Err(e) = serve_tests(vec![Box::new(Sessions)]) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
