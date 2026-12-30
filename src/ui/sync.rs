use super::state::{AppState, FriendsStatus, Route, ShopStatus};
use crate::{models::GamePhase, riot::RiotCommand};
use rune::Tx;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Schedule {
    next: Option<Instant>,
    failures: usize,
    dirty: bool,
}

impl Schedule {
    pub fn invalidate(&mut self) {
        self.dirty = true;
        self.next = Some(Instant::now());
    }

    pub fn finish(&mut self, success: bool, interval: u64) {
        let delay = if success {
            self.failures = 0;
            Some(if self.dirty { 2 } else { interval })
        } else {
            let delay = [5, 15, 60].get(self.failures).copied();
            self.failures = self.failures.saturating_add(1);
            delay
        };
        self.dirty = false;
        self.next = delay.map(|d| Instant::now() + Duration::from_secs(d));
    }

    fn due(&mut self, now: f64, tx: &mut Tx) -> bool {
        let Some(next) = self.next else {
            return false;
        };
        let wait = next.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            tx.wake_at(now + wait.as_secs_f64());
            return false;
        }
        self.next = None;
        self.dirty = false;
        true
    }
}

#[derive(Default)]
pub(super) struct SyncState {
    paused: bool,
    pub friends: Schedule,
    pub requests: Schedule,
    pub blocklist: Schedule,
    pub transcript: Schedule,
    pub shop: Schedule,
    shop_at: Option<Instant>,
    minute: u64,
    last_manual: Option<Instant>,
}

impl SyncState {
    pub fn reset_friends(&mut self) {
        self.friends = Schedule::default();
        self.requests = Schedule::default();
        self.transcript = Schedule::default();
    }
    pub fn reset_blocklist(&mut self) {
        self.blocklist = Schedule::default();
    }
    pub fn reset_shop(&mut self) {
        self.shop = Schedule::default();
        self.shop_at = None;
        self.minute = 0;
    }
    pub fn shop_loaded(&mut self) {
        self.shop_at = Some(Instant::now());
        self.minute = 0;
        self.shop.finish(true, 300);
    }
    pub fn remaining(&self, seconds: i64) -> i64 {
        seconds.saturating_sub((self.minute * 60) as i64).max(0)
    }
    pub fn social_changed(&mut self) {
        for schedule in [&mut self.friends, &mut self.requests, &mut self.blocklist] {
            if schedule.failures == 0 && !schedule.dirty {
                schedule.dirty = true;
                schedule.next = Some(Instant::now() + Duration::from_secs(3));
            }
        }
    }
}

impl FriendsStatus {
    pub(super) fn failed(self) -> bool {
        matches!(
            self,
            Self::ChatStopped | Self::ChatUnavailable | Self::Failed
        )
    }
}

impl AppState {
    pub fn set_sync_focus(&mut self, focused: bool) {
        if focused && self.sync.paused {
            if self
                .sync
                .shop_at
                .is_some_and(|at| at.elapsed().as_secs() >= 30)
            {
                self.sync.shop.invalidate();
            }
            if self.route == Route::Blocklist {
                self.sync.blocklist.invalidate();
            }
        }
        self.sync.paused = !focused;
    }

    pub(super) fn request_transcript(&mut self) {
        if !self.is_fixture_scene
            && let Some(w) = &mut self.active_whisper
            && !w.loading
            && let Some(tx) = &self.cmd_tx
        {
            w.read_len = w.messages.len();
            w.loading = tx
                .send(RiotCommand::LoadWhisper { cid: w.cid.clone() })
                .is_ok();
        }
    }

    pub(super) fn retry_view(&mut self) -> bool {
        if self.is_fixture_scene
            || self.rate_limit_banner.is_some()
            || self
                .sync
                .last_manual
                .is_some_and(|t| t.elapsed().as_secs() < 2)
        {
            return false;
        }
        match self.route {
            Route::Friends if self.friend_requests_open => self.request_friend_requests(),
            Route::Friends if self.active_whisper.is_some() => self.request_transcript(),
            Route::Friends => {
                self.request_friends();
                self.request_friend_requests();
            }
            Route::Blocklist => self.request_blocklist(),
            Route::Shop => self.request_shop(true),
            Route::MatchHistory => self.trigger_history_query(),
            _ => return false,
        }
        self.sync.last_manual = Some(Instant::now());
        true
    }

    pub(super) fn poll_sync(&mut self, now: f64, tx: &mut Tx) -> bool {
        if self.sync.paused
            || self.is_fixture_scene
            || self.rate_limit_banner.is_some()
            || matches!(self.phase, GamePhase::WaitingForRiot)
        {
            return false;
        }
        let mut changed = false;
        match self.route {
            Route::Friends if self.settings.friends_enabled => {
                if self.friends_status != FriendsStatus::Loading && self.sync.friends.due(now, tx) {
                    self.request_friends();
                    changed = true;
                }
                if self.friend_requests_status != FriendsStatus::Loading
                    && self.sync.requests.due(now, tx)
                {
                    self.request_friend_requests();
                    changed = true;
                }
                if !self.whisper_inspector_return
                    && !self.friend_requests_open
                    && self.active_whisper.as_ref().is_some_and(|w| !w.loading)
                    && self.sync.transcript.due(now, tx)
                {
                    self.request_transcript();
                    changed = true;
                }
            }
            Route::Blocklist
                if self.settings.blocklist_enabled
                    && self.blocklist_status != FriendsStatus::Loading
                    && self.sync.blocklist.due(now, tx) =>
            {
                self.request_blocklist();
                changed = true;
            }
            Route::Shop
                if self.settings.shop_enabled
                    && !matches!(self.phase, GamePhase::WaitingForValorant { .. }) =>
            {
                if let Some(at) = self.sync.shop_at {
                    let elapsed = at.elapsed().as_secs_f64();
                    let minute = (elapsed / 60.) as u64;
                    changed = self.sync.minute != minute;
                    self.sync.minute = minute;
                    tx.wake_at(now + 60. - elapsed % 60.);
                }
                if matches!(self.shop_status, ShopStatus::Idle | ShopStatus::Failed)
                    && self.sync.shop.due(now, tx)
                {
                    self.request_shop(true);
                    changed = true;
                }
            }
            _ => {}
        }
        changed
    }
}

#[test]
fn retry_budget_resets_only_after_success() {
    let mut schedule = Schedule::default();
    for _ in 0..3 {
        schedule.finish(false, 30);
        assert!(schedule.next.is_some());
    }
    schedule.finish(false, 30);
    assert!(schedule.next.is_none());
    schedule.finish(true, 30);
    assert_eq!(schedule.failures, 0);
    assert!(schedule.next.is_some());
}
