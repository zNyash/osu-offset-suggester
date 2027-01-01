//! Detects when a play starts and ends, and collects its hit errors.
//!
//! Called once per poll. While a play is running it reads only the hit
//! errors added since the last poll. A play ends when osu! leaves the
//! playing state (finished, failed then exited, quit) or when it restarts
//! (retry). Then the play is either recorded or skipped with a reason.

use crate::{
    calc,
    game::{Beatmap, GameSource, Gameplay},
    history::PlayRecord,
};

/// Mods that disqualify a play (no real tapping, or not timed by the player).
mod excluded {
    pub const RELAX: u32 = 1 << 7;
    pub const AUTOPLAY: u32 = 1 << 11;
    pub const AUTOPILOT: u32 = 1 << 13;
    pub const CINEMA: u32 = 1 << 22;
}

/// A play that just ended.
#[derive(Clone, Debug, PartialEq)]
pub struct FinishedPlay {
    pub map_name: String,
    pub mods: u32,
    /// All raw hit errors (song time), for the hit-window graph.
    pub errors: Vec<i32>,
    /// Per hit: local offset at that hit minus the play's base local offset.
    pub shifts: Vec<i32>,
    /// OD after HR/EZ, for drawing the hit windows.
    pub od: f64,
    /// The 100/50 boundary used for this play.
    pub cutoff: i32,
    pub outcome: Outcome,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Recorded(PlayRecord),
    Skipped(SkipReason),
}

#[derive(Clone, Debug, PartialEq)]
pub enum SkipReason {
    NotStandard,
    ExcludedMods,
    /// Fewer than `calc::MIN_HITS` hits after removing 50s.
    TooFewHits(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Started { map_name: String, mods: u32 },
    Finished(FinishedPlay),
}

/// The play being collected.
struct CurrentPlay {
    /// `local_offset` is the play's base: the value before the first hit.
    beatmap: Beatmap,
    global_offset: i32,
    gameplay: Gameplay,
    /// Raw hit errors as osu! reports them.
    errors: Vec<i32>,
    /// Per hit: local offset at that hit minus the base (see `calc::kept_hits`).
    shifts: Vec<i32>,
    /// Latest local offset read during the play.
    local_offset: i32,
}

#[derive(Default)]
pub struct Tracker {
    current: Option<CurrentPlay>,
    /// A replay was seen since osu! last entered the playing screen.
    saw_replay: bool,
}

impl Tracker {
    /// Whether a play is being collected right now.
    pub fn is_tracking(&self) -> bool {
        self.current.is_some()
    }

    /// Hit errors collected so far in the current play.
    #[cfg(test)]
    pub fn live_errors(&self) -> Option<&[i32]> {
        self.current.as_ref().map(|play| play.errors.as_slice())
    }

    /// One poll. Returns at most two events (a retry ends one play and
    /// starts the next).
    pub fn poll(&mut self, game: &mut impl GameSource, count_autopilot: bool) -> Vec<Event> {
        let mut events = Vec::new();

        // A failed read is "unknown", not "stopped playing": wait for the
        // next poll instead of ending the play early.
        let (Ok(is_playing), Ok(replay)) = (game.is_playing(), game.is_watching_replay()) else {
            return events;
        };
        // Leaving a replay, osu! drops the flag a moment before it leaves the
        // playing screen, with the replay's hit errors still loaded.
        self.saw_replay = is_playing && (replay || self.saw_replay);
        if !is_playing || self.saw_replay {
            if let Some(play) = self.current.take() {
                events.push(Event::Finished(finish(play, count_autopilot)));
            }
            return events;
        }
        let Ok(gameplay) = game.gameplay() else {
            return events;
        };

        // Retry: the retry counter changed, or the hit-error list got shorter.
        let restarted = self.current.as_ref().is_some_and(|current| {
            gameplay.retries != current.gameplay.retries
                || gameplay.hit_error_count < current.errors.len()
        });
        if restarted && let Some(play) = self.current.take() {
            events.push(Event::Finished(finish(play, count_autopilot)));
        }

        if self.current.is_none() {
            // A new play. If the beatmap or offset cannot be read yet (osu! is
            // still loading), try again next poll.
            let (Ok(beatmap), Ok(global_offset)) = (game.beatmap(), game.global_offset()) else {
                return events;
            };
            events.push(Event::Started {
                map_name: beatmap.name.clone(),
                mods: gameplay.mods,
            });
            let local_offset = beatmap.local_offset;
            self.current = Some(CurrentPlay {
                beatmap,
                global_offset,
                gameplay,
                errors: Vec::new(),
                shifts: Vec::new(),
                local_offset,
            });
        }

        let current = self.current.as_mut().expect("set above");
        // The local offset can change during a play (+/- at the start or in a
        // pause). Before the first hit that just moves the base; after it,
        // later hits are shifted back to the base. A failed read, or a
        // different map, keeps the last known value.
        if let Ok(local) = game.local_offset()
            && local.checksum == current.beatmap.checksum
        {
            current.local_offset = local.offset;
            if current.errors.is_empty() {
                current.beatmap.local_offset = local.offset;
            }
        }
        // A failed read just means "nothing new this poll".
        if let Ok(new) = game.hit_errors_from(current.errors.len()) {
            let shift = current.local_offset - current.beatmap.local_offset;
            current.shifts.extend(std::iter::repeat_n(shift, new.len()));
            current.errors.extend(new);
        }
        events
    }
}

fn finish(play: CurrentPlay, count_autopilot: bool) -> FinishedPlay {
    let mods = play.gameplay.mods;
    let od = calc::effective_od(f64::from(play.beatmap.od), mods);
    let cutoff = calc::cutoff_100(od);

    let mut excluded_mods = excluded::RELAX | excluded::AUTOPLAY | excluded::CINEMA;
    if !count_autopilot {
        excluded_mods |= excluded::AUTOPILOT;
    }

    let outcome = if !play.gameplay.is_standard {
        Outcome::Skipped(SkipReason::NotStandard)
    } else if mods & excluded_mods != 0 {
        Outcome::Skipped(SkipReason::ExcludedMods)
    } else {
        match calc::analyze_play(&play.errors, &play.shifts, f64::from(play.beatmap.od), mods) {
            Some(stats) => {
                let mut record =
                    PlayRecord::new(play.global_offset, play.beatmap.local_offset, mods, stats);
                record.map_checksum = Some(play.beatmap.checksum.clone());
                record.map_name = Some(play.beatmap.name.clone());
                Outcome::Recorded(record)
            }
            None => Outcome::Skipped(SkipReason::TooFewHits(
                calc::filter_50s(&play.errors, cutoff).len(),
            )),
        }
    };

    FinishedPlay {
        map_name: play.beatmap.name,
        mods,
        errors: play.errors,
        shifts: play.shifts,
        od,
        cutoff,
        outcome,
    }
}

#[cfg(test)]
mod tests {
    use anyhow::{Result, anyhow};

    use super::*;
    use crate::game::LocalOffset;

    /// A scripted game: tests change its fields between polls.
    struct FakeGame {
        is_playing: bool,
        replay: bool,
        is_standard: bool,
        mods: u32,
        retries: i32,
        errors: Vec<i32>,
        local_offset: i32,
    }

    impl FakeGame {
        fn playing() -> Self {
            Self {
                is_playing: true,
                replay: false,
                is_standard: true,
                mods: 0,
                retries: 0,
                errors: Vec::new(),
                local_offset: 3,
            }
        }
    }

    impl GameSource for FakeGame {
        fn is_playing(&mut self) -> Result<bool> {
            Ok(self.is_playing)
        }
        fn is_watching_replay(&mut self) -> Result<bool> {
            Ok(self.replay)
        }
        fn gameplay(&mut self) -> Result<Gameplay> {
            if !self.is_playing {
                return Err(anyhow!("no gameplay"));
            }
            Ok(Gameplay {
                is_standard: self.is_standard,
                mods: self.mods,
                retries: self.retries,
                hit_error_count: self.errors.len(),
            })
        }
        fn hit_errors_from(&mut self, from: usize) -> Result<Vec<i32>> {
            Ok(self.errors.get(from..).unwrap_or_default().to_vec())
        }
        fn beatmap(&mut self) -> Result<Beatmap> {
            Ok(Beatmap {
                checksum: "abc".into(),
                name: "Map".into(),
                od: 8.0,
                local_offset: self.local_offset,
            })
        }
        fn local_offset(&mut self) -> Result<LocalOffset> {
            Ok(LocalOffset {
                checksum: "abc".into(),
                offset: self.local_offset,
            })
        }
        fn global_offset(&mut self) -> Result<i32> {
            Ok(-10)
        }
    }

    fn finished(events: &[Event]) -> &FinishedPlay {
        events
            .iter()
            .find_map(|event| match event {
                Event::Finished(play) => Some(play),
                _ => None,
            })
            .expect("a finished play")
    }

    #[test]
    fn collects_errors_across_polls_and_records_on_exit() {
        let mut game = FakeGame::playing();
        let mut tracker = Tracker::default();

        let events = tracker.poll(&mut game, false);
        assert!(matches!(&events[..], [Event::Started { .. }]));

        game.errors = vec![5; 30];
        assert!(tracker.poll(&mut game, false).is_empty());
        game.errors.extend([5; 30]);
        tracker.poll(&mut game, false);
        assert_eq!(tracker.live_errors().unwrap().len(), 60);

        game.is_playing = false;
        let events = tracker.poll(&mut game, false);
        let play = finished(&events);
        let Outcome::Recorded(record) = &play.outcome else {
            panic!("expected a recorded play, got {:?}", play.outcome);
        };
        assert_eq!((record.g, record.l, record.hits), (-10, 3, 60));
        assert_eq!(record.median, 5.0);
        assert_eq!(play.cutoff, 76);
        assert!(tracker.live_errors().is_none());
    }

    fn recorded(events: &[Event]) -> &PlayRecord {
        match &finished(events).outcome {
            Outcome::Recorded(record) => record,
            other => panic!("expected a recorded play, got {other:?}"),
        }
    }

    #[test]
    fn local_offset_changed_before_the_first_hit_becomes_the_base() {
        // The bug: +5 pressed at the start of the map was missed.
        let mut game = FakeGame::playing();
        game.local_offset = 0;
        let mut tracker = Tracker::default();
        tracker.poll(&mut game, false);
        game.local_offset = 5;
        tracker.poll(&mut game, false);
        game.errors = vec![1; 60];
        tracker.poll(&mut game, false);
        game.is_playing = false;
        let events = tracker.poll(&mut game, false);
        let record = recorded(&events);
        assert_eq!((record.l, record.median), (5, 1.0));
        assert!(finished(&events).shifts.iter().all(|&s| s == 0));
    }

    #[test]
    fn local_offset_changed_mid_play_shifts_later_hits() {
        let mut game = FakeGame::playing();
        game.local_offset = 0;
        let mut tracker = Tracker::default();
        tracker.poll(&mut game, false);
        // 40 hits 6 ms late at L = 0.
        game.errors = vec![6; 40];
        tracker.poll(&mut game, false);
        // Paused, pressed +5: now 1 ms late, which is 6 ms at L = 0.
        game.local_offset = 5;
        game.errors.extend([1; 40]);
        tracker.poll(&mut game, false);
        game.is_playing = false;
        let record = recorded(&tracker.poll(&mut game, false)).clone();
        assert_eq!((record.l, record.median, record.hits), (0, 6.0, 80));
        // A consistent 6 ms late, so no spread from the offset change.
        assert_eq!(record.unstable_rate, 0.0);
    }

    #[test]
    fn quitting_mid_map_still_counts() {
        let mut game = FakeGame::playing();
        let mut tracker = Tracker::default();
        tracker.poll(&mut game, false);
        game.errors = vec![2; 55];
        tracker.poll(&mut game, false);
        game.is_playing = false;
        let events = tracker.poll(&mut game, false);
        assert!(matches!(finished(&events).outcome, Outcome::Recorded(_)));
    }

    #[test]
    fn retry_ends_one_play_and_starts_the_next() {
        let mut game = FakeGame::playing();
        let mut tracker = Tracker::default();
        tracker.poll(&mut game, false);
        game.errors = vec![1; 20];
        tracker.poll(&mut game, false);

        game.retries = 1;
        game.errors = vec![9; 2];
        let events = tracker.poll(&mut game, false);
        assert_eq!(
            finished(&events).outcome,
            Outcome::Skipped(SkipReason::TooFewHits(20))
        );
        assert!(matches!(events.last(), Some(Event::Started { .. })));
        assert_eq!(tracker.live_errors().unwrap(), &[9, 9]);
    }

    #[test]
    fn replays_are_ignored() {
        let mut game = FakeGame::playing();
        game.replay = true;
        game.errors = vec![1; 100];
        let mut tracker = Tracker::default();
        assert!(tracker.poll(&mut game, false).is_empty());
        assert!(tracker.live_errors().is_none());
    }

    #[test]
    fn leaving_a_replay_does_not_record_it() {
        let mut game = FakeGame::playing();
        game.replay = true;
        game.errors = vec![1; 208];
        let mut tracker = Tracker::default();
        tracker.poll(&mut game, false);

        // osu! drops the flag a moment before the screen changes, with the
        // replay's hit errors still loaded.
        game.replay = false;
        assert_eq!(tracker.poll(&mut game, false), []);
        game.is_playing = false;
        assert_eq!(tracker.poll(&mut game, false), []);
    }

    #[test]
    fn a_play_after_a_replay_is_recorded() {
        let mut game = FakeGame::playing();
        game.replay = true;
        let mut tracker = Tracker::default();
        tracker.poll(&mut game, false);
        game.replay = false;
        game.is_playing = false;
        tracker.poll(&mut game, false);

        game.is_playing = true;
        tracker.poll(&mut game, false);
        game.errors = vec![5; 60];
        tracker.poll(&mut game, false);
        game.is_playing = false;
        assert_eq!(recorded(&tracker.poll(&mut game, false)).hits, 60);
    }

    #[test]
    fn excluded_mods_and_autopilot_setting() {
        for (mods, count_autopilot, recorded) in [
            (excluded::RELAX, false, false),
            (excluded::AUTOPLAY, true, false),
            (excluded::CINEMA, true, false),
            (excluded::AUTOPILOT, false, false),
            (excluded::AUTOPILOT, true, true),
        ] {
            let mut game = FakeGame::playing();
            game.mods = mods;
            let mut tracker = Tracker::default();
            tracker.poll(&mut game, count_autopilot);
            game.errors = vec![0; 60];
            tracker.poll(&mut game, count_autopilot);
            game.is_playing = false;
            let events = tracker.poll(&mut game, count_autopilot);
            assert_eq!(
                matches!(finished(&events).outcome, Outcome::Recorded(_)),
                recorded,
                "mods {mods:#x}, autopilot setting {count_autopilot}"
            );
        }
    }

    #[test]
    fn other_modes_are_skipped() {
        let mut game = FakeGame::playing();
        game.is_standard = false;
        let mut tracker = Tracker::default();
        tracker.poll(&mut game, false);
        game.errors = vec![0; 60];
        tracker.poll(&mut game, false);
        game.is_playing = false;
        let events = tracker.poll(&mut game, false);
        assert_eq!(
            finished(&events).outcome,
            Outcome::Skipped(SkipReason::NotStandard)
        );
    }
}
