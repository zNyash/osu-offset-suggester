//! Reads osu! through the `nyosu-memory` library.

use anyhow::{Context, Result, ensure};
use nyosu_memory::{Error, LiveMemory, Mode, Osu, ProcessMemory, Screen};

use crate::game::{Beatmap, GameSource, Gameplay, LocalOffset};

/// The only signature the app doesn't need.
const UNUSED_SIGNATURE: &str = "play_time";

pub struct NyosuGame<M: ProcessMemory = LiveMemory> {
    osu: Osu<M>,
}

impl NyosuGame {
    /// Find the running osu! and attach to it. `Ok(None)` when it isn't open.
    pub fn find() -> Result<Option<Self>> {
        match Osu::find() {
            Ok(Some(osu)) => Self::new(osu).map(Some),
            // Closed between finding it and attaching.
            Ok(None) | Err(Error::NotRunning) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}

impl<M: ProcessMemory> NyosuGame<M> {
    /// Fails when a signature is missing: a play can't be recorded without
    /// any of them, and attaching again in a moment finds them once osu! has
    /// loaded.
    fn new(osu: Osu<M>) -> Result<Self> {
        let mut missing = osu.missing_signatures();
        missing.retain(|&name| name != UNUSED_SIGNATURE);
        ensure!(
            missing.is_empty(),
            "can't find {} in osu!'s memory (still loading, or osu! updated?)",
            missing.join(", ")
        );
        Ok(Self { osu })
    }

    pub fn is_closed(&mut self) -> bool {
        matches!(self.osu.screen(), Err(Error::NotRunning))
    }
}

impl<M: ProcessMemory> GameSource for NyosuGame<M> {
    fn is_playing(&mut self) -> Result<bool> {
        Ok(self.osu.screen()? == Screen::Playing)
    }

    fn is_watching_replay(&mut self) -> Result<bool> {
        Ok(self.osu.is_watching_replay()?)
    }

    fn gameplay(&mut self) -> Result<Gameplay> {
        let play = self.osu.gameplay()?.context("no play yet")?;
        Ok(Gameplay {
            is_standard: play.mode == Mode::Osu,
            mods: play.mods,
            retries: play.retries,
            hit_error_count: play.hit_error_count,
        })
    }

    fn hit_errors_from(&mut self, from: usize) -> Result<Vec<i32>> {
        Ok(self.osu.hit_errors(from)?)
    }

    fn beatmap(&mut self) -> Result<Beatmap> {
        let details = self.osu.beatmap_details()?.context("no beatmap picked")?;
        let local = self.local_offset()?;
        ensure!(
            local.checksum == details.md5,
            "the beatmap changed between the two reads"
        );
        Ok(Beatmap {
            name: format!(
                "{} - {} [{}]",
                details.artist, details.title, details.difficulty
            ),
            checksum: details.md5,
            od: details.od,
            local_offset: local.offset,
        })
    }

    fn local_offset(&mut self) -> Result<LocalOffset> {
        let local = self.osu.local_offset()?.context("no beatmap picked")?;
        Ok(LocalOffset {
            checksum: local.md5,
            offset: local.ms,
        })
    }

    fn global_offset(&mut self) -> Result<i32> {
        Ok(self.osu.offsets()?.global_ms.round() as i32)
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, io, rc::Rc};

    use nyosu_memory::{FakeMemory, Region};

    use super::*;

    // Where the fake osu! keeps its code (what the signatures match)...
    const BEATMAP_CODE: u64 = 0x1_0000;
    const SCREEN_CODE: u64 = 0x1_1000;
    const CONFIG_CODE: u64 = 0x1_2000;
    const RULESET_CODE: u64 = 0x1_3000;
    const REPLAY_CODE: u64 = 0x1_4000;
    // ...and its values.
    const BEATMAP_SLOT: u64 = 0x2_0000;
    const PLAY_STATS: u64 = 0x2_1000;
    const SCREEN: u64 = 0x2_2000;
    const CONFIG_SLOT: u64 = 0x2_3000;
    const RULESET_SLOT: u64 = 0x2_4000;
    const REPLAY_FLAG: u64 = 0x2_5000;
    const BEATMAP: u64 = 0x3_0000;
    const GAMEPLAY: u64 = 0x3_1000;
    const SCORE: u64 = 0x3_2000;
    const GLOBAL_OFFSET: u64 = 0x3_3000;
    const HIT_ERRORS: u64 = 0x3_4000;

    const MD5: &str = "0123456789abcdef0123456789abcdef";
    const PLAYING: u32 = 2;
    const SONG_SELECT: u32 = 5;

    /// Fake memory the test can still change after the reader took it.
    #[derive(Clone, Default)]
    struct SharedMemory(Rc<RefCell<FakeMemory>>);

    impl ProcessMemory for SharedMemory {
        fn read(&self, address: u64, buffer: &mut [u8]) -> io::Result<()> {
            self.0.borrow().read(address, buffer)
        }
        fn regions(&self) -> io::Result<Vec<Region>> {
            self.0.borrow().regions()
        }
        fn is_alive(&self) -> bool {
            self.0.borrow().is_alive()
        }
    }

    impl SharedMemory {
        fn put(&self, address: u64, bytes: &[u8]) {
            self.0.borrow_mut().put(address, bytes);
        }

        fn put_u32(&self, address: u64, value: u32) {
            self.0.borrow_mut().put_u32(address, value);
        }

        /// A .NET string object at `address`, and a field pointing to it.
        fn put_string(&self, field: u64, address: u64, text: &str) {
            self.put_u32(field, address as u32);
            self.put_u32(address + 4, text.len() as u32);
            let letters: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
            self.put(address + 8, &letters);
        }

        /// Code matching a signature, with `slot` written `distance` before it.
        fn put_code(&self, code: u64, pattern: &[u8], distance: u64, slot: u64) {
            self.put(code, pattern);
            self.put_u32(code - distance, slot as u32);
        }

        fn put_config_code(&self) {
            let mut code = [0; 26];
            code[..6].copy_from_slice(&[0x8D, 0x45, 0xEC, 0x50, 0x8B, 0x0D]);
            code[6..10].copy_from_slice(&(CONFIG_SLOT as u32).to_le_bytes());
            code[10..15].copy_from_slice(&[0x8B, 0xD7, 0x39, 0x09, 0xE8]);
            code[19..22].copy_from_slice(&[0x85, 0xC0, 0x74]);
            code[23..].copy_from_slice(&[0x8B, 0x4D, 0xEC]);
            self.put(CONFIG_CODE, &code);
        }

        fn put_hit_errors(&self, errors: &[i32]) {
            let (list, items) = (HIT_ERRORS, HIT_ERRORS + 0x100);
            self.put_u32(SCORE + 0x38, list as u32);
            self.put(list, &[0; 16]);
            self.put_u32(list + 0x4, items as u32);
            self.put_u32(list + 0xC, errors.len() as u32);
            self.put_u32(items + 0x4, 64);
            for (index, error) in errors.iter().enumerate() {
                self.put_u32(items + 0x8 + index as u64 * 4, *error as u32);
            }
        }

        fn put_beatmap(&self) {
            self.put(BEATMAP, &[0; 0x120]);
            self.put_u32(BEATMAP_SLOT, BEATMAP as u32);
            for (field, text) in [
                (0x18, "Artist"),
                (0x24, "Song"),
                (0x6C, MD5),
                (0x78, "folder"),
                (0x90, "file.osu"),
                (0xAC, "Insane"),
            ] {
                self.put_string(BEATMAP + field, BEATMAP + 0x1000 * field, text);
            }
            self.put(BEATMAP + 0x38, &8.5_f32.to_le_bytes());
            self.put_u32(BEATMAP + 0x108, -15_i32 as u32);
        }

        fn put_global_offset(&self, offset: f64) {
            let (manager, table, value) =
                (GLOBAL_OFFSET, GLOBAL_OFFSET + 0x100, GLOBAL_OFFSET + 0x200);
            self.put_u32(CONFIG_SLOT, manager as u32);
            self.put_u32(manager + 0x8, table as u32);
            self.put_u32(manager + 0x1C, 1);
            self.put_string(table + 0x8, GLOBAL_OFFSET + 0x300, "Offset");
            self.put_u32(table + 0xC, value as u32);
            self.put(value + 0x4, &offset.to_le_bytes());
        }

        /// An osu!standard play with HDDT on, retried 3 times.
        fn put_play(&self) {
            let (ruleset, mods) = (GAMEPLAY + 0x200, GAMEPLAY + 0x400);
            self.put_u32(RULESET_SLOT, ruleset as u32);
            self.put_u32(ruleset + 0x64, GAMEPLAY as u32);
            self.put(GAMEPLAY, &[0; 0x50]);
            self.put_u32(GAMEPLAY + 0x38, SCORE as u32);
            // The health bar and accuracy objects only have to exist.
            self.put(GAMEPLAY + 0x600, &[0; 0x40]);
            self.put_u32(GAMEPLAY + 0x40, GAMEPLAY as u32 + 0x600);
            self.put_u32(GAMEPLAY + 0x48, GAMEPLAY as u32 + 0x600);
            self.put(SCORE, &[0; 0x100]);
            self.put_u32(SCORE + 0x1C, mods as u32);
            self.put(mods, &[0; 0x10]);
            self.put_u32(mods + 0x8, 0xA5A5);
            self.put_u32(mods + 0xC, 0xA5A5 ^ (8 | 64));
            self.put(PLAY_STATS, &[0; 0x10]);
            self.put_u32(PLAY_STATS + 0x8, 3);
            self.put_hit_errors(&[-5, 0, 8]);
        }
    }

    /// A loaded osu! with a map picked and a play in progress.
    fn fake_osu() -> SharedMemory {
        let memory = SharedMemory::default();
        memory.put_code(
            BEATMAP_CODE,
            &[0xF8, 0x01, 0x74, 0x04, 0x83, 0x65],
            0xC,
            BEATMAP_SLOT,
        );
        memory.put_u32(BEATMAP_CODE - 0x33, PLAY_STATS as u32);
        memory.put_code(
            SCREEN_CODE,
            &[0x48, 0x83, 0xF8, 0x04, 0x73, 0x1E],
            0x4,
            SCREEN,
        );
        memory.put_code(
            RULESET_CODE,
            &[0x7D, 0x15, 0xA1, 0, 0, 0, 0, 0x85, 0xC0],
            0xB,
            RULESET_SLOT - 0x4,
        );
        memory.put(
            REPLAY_CODE,
            &[
                0x55, 0x8B, 0xEC, 0x80, 0x3D, 0, 0, 0, 0, 0x00, 0x75, 0x26, 0x80, 0x3D,
            ],
        );
        memory.put_u32(REPLAY_CODE + 0x46, REPLAY_FLAG as u32);
        memory.put_config_code();

        memory.put_u32(SCREEN, PLAYING);
        memory.put(REPLAY_FLAG, &[0]);
        memory.put_beatmap();
        memory.put_global_offset(-7.4);
        memory.put_play();
        memory
    }

    fn attach(memory: &SharedMemory) -> Result<NyosuGame<SharedMemory>> {
        NyosuGame::new(Osu::attach(memory.clone())?)
    }

    #[test]
    fn reads_the_screen_and_the_replay_flag() {
        let memory = fake_osu();
        let mut game = attach(&memory).unwrap();
        assert!(game.is_playing().unwrap());
        assert!(!game.is_watching_replay().unwrap());

        memory.put_u32(SCREEN, SONG_SELECT);
        memory.put(REPLAY_FLAG, &[1]);
        assert!(!game.is_playing().unwrap());
        assert!(game.is_watching_replay().unwrap());
    }

    #[test]
    fn reads_the_beatmap_with_its_local_offset() {
        assert_eq!(
            attach(&fake_osu()).unwrap().beatmap().unwrap(),
            Beatmap {
                checksum: MD5.into(),
                name: "Artist - Song [Insane]".into(),
                od: 8.5,
                local_offset: -15,
            }
        );
    }

    #[test]
    fn no_beatmap_picked_is_a_failed_read() {
        let memory = fake_osu();
        let mut game = attach(&memory).unwrap();
        memory.put(BEATMAP, &[0; 0x120]);
        assert!(game.beatmap().is_err());
        assert!(game.local_offset().is_err());
    }

    #[test]
    fn rounds_the_global_offset() {
        let memory = fake_osu();
        let mut game = attach(&memory).unwrap();
        assert_eq!(game.global_offset().unwrap(), -7);
        memory.put_global_offset(-7.5);
        assert_eq!(game.global_offset().unwrap(), -8);
    }

    #[test]
    fn reads_the_play_and_only_the_new_hit_errors() {
        let mut game = attach(&fake_osu()).unwrap();
        assert_eq!(
            game.gameplay().unwrap(),
            Gameplay {
                is_standard: true,
                mods: 8 | 64,
                retries: 3,
                hit_error_count: 3,
            }
        );
        assert_eq!(game.hit_errors_from(1).unwrap(), [0, 8]);
        assert!(game.hit_errors_from(3).unwrap().is_empty());
    }

    #[test]
    fn other_modes_are_not_standard() {
        let memory = fake_osu();
        memory.put_u32(SCORE + 0x64, 3);
        assert!(!attach(&memory).unwrap().gameplay().unwrap().is_standard);
    }

    #[test]
    fn no_play_yet_is_a_failed_read() {
        let memory = fake_osu();
        let mut game = attach(&memory).unwrap();
        memory.put_u32(RULESET_SLOT, 0);
        assert!(game.gameplay().is_err());
    }

    #[test]
    fn a_missing_signature_fails_the_attach_and_says_which() {
        let memory = fake_osu();
        memory.put(CONFIG_CODE, &[0]);
        let error = attach(&memory).err().expect("config is missing");
        let text = error.to_string();
        assert!(text.contains("config"), "{text}");
        // The fake never has this one, and the app doesn't use it.
        assert!(!text.contains("play_time"), "{text}");
    }

    #[test]
    fn notices_osu_closing() {
        let memory = fake_osu();
        let mut game = attach(&memory).unwrap();
        assert!(!game.is_closed());
        memory.0.borrow_mut().set_alive(false);
        assert!(game.is_closed());
    }
}
