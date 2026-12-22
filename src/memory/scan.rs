//! Signature (pattern) scanning: find a known byte sequence in the target's
//! executable memory. osu! moves its objects every launch, but the machine
//! code that references them looks the same, so we search for that code and
//! read the addresses embedded in it.
//!
//! Patterns are written like `"7D 15 A1 ?? ?? ?? ?? 85 C0"`; `??` matches any byte.

use std::io;

use super::{MemSource, Region};

/// Read regions in chunks so a huge region never needs one huge buffer.
const CHUNK_SIZE: usize = 64 * 1024;

#[derive(Clone, Debug)]
pub struct Pattern {
    /// `None` = wildcard.
    bytes: Vec<Option<u8>>,
    /// Index of the first fixed byte, used as a quick pre-check.
    anchor: usize,
}

impl Pattern {
    pub fn parse(text: &str) -> io::Result<Self> {
        let invalid = |message: String| io::Error::new(io::ErrorKind::InvalidInput, message);
        let bytes = text
            .split_whitespace()
            .map(|token| match token {
                "??" => Ok(None),
                _ if token.len() == 2 => u8::from_str_radix(token, 16)
                    .map(Some)
                    .map_err(|_| invalid(format!("invalid pattern byte: {token}"))),
                _ => Err(invalid(format!("invalid pattern byte: {token}"))),
            })
            .collect::<io::Result<Vec<_>>>()?;
        let anchor = bytes
            .iter()
            .position(Option::is_some)
            .ok_or_else(|| invalid("pattern must contain a fixed byte".into()))?;
        Ok(Self { bytes, anchor })
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    fn matches(&self, candidate: &[u8]) -> bool {
        candidate.len() >= self.len()
            && self
                .bytes
                .iter()
                .zip(candidate)
                .all(|(expected, actual)| expected.is_none_or(|byte| byte == *actual))
    }
}

/// First match of `pattern`, or `NotFound`.
#[cfg(test)]
pub fn find_pattern(source: &impl MemSource, pattern: &Pattern) -> io::Result<u64> {
    find_patterns(source, pattern, 1)?
        .into_iter()
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "signature not found"))
}

/// Up to `limit` matches, searching osu!'s own regions first.
#[cfg(test)]
pub fn find_patterns(
    source: &impl MemSource,
    pattern: &Pattern,
    limit: usize,
) -> io::Result<Vec<u64>> {
    scan_patterns(source, &[(pattern, limit)])?
        .pop()
        .expect("one result per pattern")
}

/// Search for several patterns in one pass over memory, so each region is
/// read only once. `searches` pairs each pattern with how many matches it
/// wants. Returns one result per search, in order: the matches, or the
/// first read error when nothing was found (e.g. permissions). Fails as a
/// whole only when the region list cannot be read.
pub fn scan_patterns(
    source: &impl MemSource,
    searches: &[(&Pattern, usize)],
) -> io::Result<Vec<io::Result<Vec<u64>>>> {
    let mut regions: Vec<Region> = source
        .regions()?
        .into_iter()
        .filter(|region| region.readable && region.executable)
        .collect();
    regions.sort_by_key(region_priority);

    let mut scan = Scan::new(searches);
    let mut first_error = None;
    let mut buffer = Vec::with_capacity(CHUNK_SIZE + scan.overlap);
    for region in &regions {
        if scan.done() {
            break;
        }
        if let Err(error) = scan.region(source, region, &mut buffer) {
            first_error.get_or_insert(error);
        }
    }

    Ok(scan
        .matches
        .into_iter()
        .map(|matches| match (&first_error, matches.is_empty()) {
            (Some(error), true) => Err(io::Error::new(error.kind(), error.to_string())),
            _ => Ok(matches),
        })
        .collect())
}

/// .NET JIT code lives in anonymous regions, so those come right after
/// regions named after osu!; shared libraries are searched last.
fn region_priority(region: &Region) -> u8 {
    let name = region
        .name
        .as_ref()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if name.contains("osu!") {
        0
    } else if name.is_empty() || name.starts_with("[anon") || name.starts_with("[heap") {
        1
    } else {
        2
    }
}

/// State of one multi-pattern scan.
struct Scan<'a> {
    searches: &'a [(&'a Pattern, usize)],
    matches: Vec<Vec<u64>>,
    /// Per search: every start address below this has been checked, so the
    /// overlap between chunks is not matched twice.
    checked_until: Vec<u64>,
    /// Bytes kept from the end of a chunk so matches across chunk edges
    /// are found: enough for the longest pattern.
    overlap: usize,
}

impl<'a> Scan<'a> {
    fn new(searches: &'a [(&'a Pattern, usize)]) -> Self {
        Self {
            searches,
            matches: vec![Vec::new(); searches.len()],
            checked_until: vec![0; searches.len()],
            overlap: searches
                .iter()
                .map(|(pattern, _)| pattern.len() - 1)
                .max()
                .unwrap_or(0),
        }
    }

    fn wants(&self, index: usize) -> bool {
        self.matches[index].len() < self.searches[index].1
    }

    fn done(&self) -> bool {
        (0..self.searches.len()).all(|index| !self.wants(index))
    }

    /// Scan one region in chunks. Errors only when no chunk could be read.
    fn region(
        &mut self,
        source: &impl MemSource,
        region: &Region,
        buffer: &mut Vec<u8>,
    ) -> io::Result<()> {
        let mut last_error = None;
        let mut any_read = false;
        // `buffer` holds the overlap from the previous chunk, then the chunk.
        buffer.clear();
        // Regions are in priority order, not address order.
        self.checked_until.fill(0);
        let mut cursor = region.start;

        while cursor < region.end && !self.done() {
            let len = (region.end - cursor).min(CHUNK_SIZE as u64) as usize;
            let kept = buffer.len();
            buffer.resize(kept + len, 0);
            if let Err(error) = source.read(cursor, &mut buffer[kept..]) {
                last_error = Some(error);
                buffer.clear();
                cursor += len as u64;
                continue;
            }
            any_read = true;
            let window_start = cursor - kept as u64;
            for index in 0..self.searches.len() {
                if self.wants(index) {
                    self.search_window(index, buffer, window_start);
                }
            }

            let keep = self.overlap.min(buffer.len());
            buffer.drain(..buffer.len() - keep);
            cursor += len as u64;
        }

        match (any_read, last_error) {
            (false, Some(error)) => Err(error),
            _ => Ok(()),
        }
    }

    fn search_window(&mut self, index: usize, window: &[u8], window_start: u64) {
        let (pattern, limit) = self.searches[index];
        let anchor_byte = pattern.bytes[pattern.anchor].expect("anchor is a fixed byte");
        // Starts at or past this would run off the end of the window.
        let last_start = window.len().saturating_sub(pattern.len() - 1);
        if pattern.anchor >= window.len() {
            return;
        }
        let first_start = self.checked_until[index].saturating_sub(window_start) as usize;
        let matches = &mut self.matches[index];

        // memchr jumps straight to each occurrence of the anchor byte (SIMD),
        // instead of checking every position one by one.
        for start in memchr::memchr_iter(anchor_byte, &window[pattern.anchor..]) {
            if start >= last_start {
                break;
            }
            if start < first_start || !pattern.matches(&window[start..]) {
                continue;
            }
            matches.push(window_start + start as u64);
            if matches.len() >= limit {
                break;
            }
        }
        self.checked_until[index] = self.checked_until[index].max(window_start + last_start as u64);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::memory::fake::FakeMem;

    fn code_region(start: u64, end: u64) -> Region {
        Region {
            start,
            end,
            readable: true,
            executable: true,
            name: Some(PathBuf::from("/games/osu!.exe")),
        }
    }

    #[test]
    fn finds_wildcard_pattern_across_a_chunk_boundary() {
        let base = 0x1000;
        let mut memory = FakeMem::default();
        memory.regions.push(code_region(base, base + 70_000));
        let mut bytes = vec![0x90; 70_000];
        // Starts 2 bytes before the 64 KiB chunk edge.
        bytes[65_534..65_539].copy_from_slice(&[0xAA, 0x11, 0xBB, 0xCC, 0xDD]);
        memory.write(base, &bytes);

        let pattern = Pattern::parse("AA ?? BB CC DD").unwrap();
        assert_eq!(find_pattern(&memory, &pattern).unwrap(), base + 65_534);
    }

    #[test]
    fn finds_multiple_matches_up_to_limit() {
        let base = 0x1000;
        let mut memory = FakeMem::default();
        memory.regions.push(code_region(base, base + 32));
        let mut bytes = vec![0; 32];
        for offset in [2, 10, 20] {
            bytes[offset] = 0xF8;
            bytes[offset + 1] = 0x01;
        }
        memory.write(base, &bytes);

        let pattern = Pattern::parse("F8 01").unwrap();
        assert_eq!(
            find_patterns(&memory, &pattern, 2).unwrap(),
            vec![base + 2, base + 10]
        );
    }

    #[test]
    fn skips_non_executable_regions() {
        let mut memory = FakeMem::default();
        memory.regions.push(Region {
            executable: false,
            ..code_region(0x1000, 0x1010)
        });
        memory.write(0x1000, &[0xAB; 16]);
        let pattern = Pattern::parse("AB AB").unwrap();
        assert_eq!(
            find_pattern(&memory, &pattern).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    /// Counts reads, to check each chunk is read only once.
    struct Counting {
        inner: FakeMem,
        reads: std::cell::Cell<usize>,
    }

    impl MemSource for Counting {
        fn read(&self, addr: u64, buf: &mut [u8]) -> io::Result<()> {
            self.reads.set(self.reads.get() + 1);
            self.inner.read(addr, buf)
        }
        fn regions(&self) -> io::Result<Vec<Region>> {
            self.inner.regions()
        }
    }

    #[test]
    fn finds_several_patterns_in_one_pass() {
        let base = 0x1000;
        let mut inner = FakeMem::default();
        inner.regions.push(code_region(base, base + 140_000));
        let mut bytes = vec![0x90; 140_000];
        bytes[10..12].copy_from_slice(&[0xF8, 0x01]);
        // The long pattern straddles the first chunk edge.
        bytes[65_530..65_539].copy_from_slice(&[0x7D, 0x15, 0xA1, 1, 2, 3, 4, 0x85, 0xC0]);
        bytes[100_000..100_002].copy_from_slice(&[0xF8, 0x01]);
        inner.write(base, &bytes);
        let memory = Counting {
            inner,
            reads: std::cell::Cell::new(0),
        };

        let short = Pattern::parse("F8 01").unwrap();
        let long = Pattern::parse("7D 15 A1 ?? ?? ?? ?? 85 C0").unwrap();
        let missing = Pattern::parse("DE AD BE EF").unwrap();
        let results = scan_patterns(&memory, &[(&short, 5), (&long, 1), (&missing, 1)]).unwrap();

        assert_eq!(
            results[0].as_ref().unwrap(),
            &vec![base + 10, base + 100_000]
        );
        assert_eq!(results[1].as_ref().unwrap(), &vec![base + 65_530]);
        assert!(results[2].as_ref().unwrap().is_empty());
        // 140 000 bytes in 64 KiB chunks: 3 reads for all three patterns.
        assert_eq!(memory.reads.get(), 3);
    }

    #[test]
    fn short_pattern_in_the_chunk_overlap_is_found_once() {
        let base = 0x1000;
        let mut memory = FakeMem::default();
        memory.regions.push(code_region(base, base + 70_000));
        let mut bytes = vec![0x90; 70_000];
        // Inside the overlap kept for the long pattern, but wholly in chunk 1.
        bytes[65_530..65_532].copy_from_slice(&[0xF8, 0x01]);
        memory.write(base, &bytes);

        let short = Pattern::parse("F8 01").unwrap();
        let long = Pattern::parse("7D 15 A1 ?? ?? ?? ?? 85 C0").unwrap();
        let results = scan_patterns(&memory, &[(&short, 5), (&long, 1)]).unwrap();
        assert_eq!(results[0].as_ref().unwrap(), &vec![base + 65_530]);
    }

    #[test]
    fn lower_region_searched_later_still_matches() {
        // The osu! region sits above an anonymous one but is searched first.
        let mut memory = FakeMem::default();
        memory.regions.push(Region {
            name: None,
            ..code_region(0x1000, 0x1010)
        });
        memory.regions.push(code_region(0x8000, 0x8010));
        memory.write(0x1000, &[0xAB; 16]);
        memory.write(0x8000, &[0x90; 16]);
        let pattern = Pattern::parse("AB AB").unwrap();
        assert_eq!(find_pattern(&memory, &pattern).unwrap(), 0x1000);
    }

    #[test]
    fn rejects_bad_patterns() {
        assert!(Pattern::parse("?? ??").is_err());
        assert!(Pattern::parse("ZZ").is_err());
        assert!(Pattern::parse("ABC").is_err());
        assert!(Pattern::parse("").is_err());
    }
}
