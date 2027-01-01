//! What the app needs from a running osu!, no matter which library reads it.

use anyhow::Result;

/// A game to read from. An `Err` means "can't tell right now": ask again on
/// the next poll.
pub trait GameSource {
    fn is_playing(&mut self) -> Result<bool>;
    fn is_watching_replay(&mut self) -> Result<bool>;
    fn gameplay(&mut self) -> Result<Gameplay>;
    /// The current play's hit errors from index `from` on.
    fn hit_errors_from(&mut self, from: usize) -> Result<Vec<i32>>;
    fn beatmap(&mut self) -> Result<Beatmap>;
    /// Much cheaper than [`Self::beatmap`], for reading on every poll.
    fn local_offset(&mut self) -> Result<LocalOffset>;
    /// The slowest read: not for every poll.
    fn global_offset(&mut self) -> Result<i32>;
}

#[derive(Clone, Debug, PartialEq)]
pub struct Beatmap {
    pub checksum: String,
    /// "Artist - Title [Difficulty]". Saved in the history, so keep the format.
    pub name: String,
    /// Overall difficulty, before mods.
    pub od: f32,
    /// Local (per-beatmap) offset.
    pub local_offset: i32,
}

/// Just the parts of the current beatmap the tracker re-reads every poll.
#[derive(Clone, Debug, PartialEq)]
pub struct LocalOffset {
    pub checksum: String,
    pub offset: i32,
}

/// The current play, readable while playing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gameplay {
    /// The hit-window formulas only apply to osu!standard.
    pub is_standard: bool,
    pub mods: u32,
    /// Increases on every retry of the same map.
    pub retries: i32,
    /// How many hit errors the game has recorded so far.
    pub hit_error_count: usize,
}
