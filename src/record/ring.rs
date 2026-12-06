//! The replay buffer: encoded packets for the last stretch of the game,
//! bounded by time and by bytes, always starting on a video keyframe.

use std::collections::VecDeque;

use super::{Packet, Track};

struct Entry {
    packet: Packet,
    /// When the packet starts on the session clock, in microseconds.
    at: i64,
}

pub struct Ring {
    entries: VecDeque<Entry>,
    bytes: usize,
    /// How much to keep, in microseconds, and the most memory to use.
    keep: i64,
    max_bytes: usize,
}

impl Ring {
    pub fn new(keep_us: i64, max_bytes: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            bytes: 0,
            keep: keep_us,
            max_bytes,
        }
    }

    /// Keeps a different length from the next packet on.
    pub fn set_limits(&mut self, keep_us: i64, max_bytes: usize) {
        self.keep = keep_us;
        self.max_bytes = max_bytes;
    }

    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    /// How much video the buffer holds, in microseconds.
    pub fn span(&self) -> i64 {
        let first = self.entries.front().map(|entry| entry.at);
        let last = self
            .entries
            .iter()
            .rev()
            .find(|entry| entry.packet.track == Track::Video)
            .map(|entry| entry.at);
        match (first, last) {
            (Some(first), Some(last)) => last - first,
            _ => 0,
        }
    }

    /// Adds a packet and drops whole groups of pictures from the front while
    /// the rest still covers the time kept, or while it is over its size.
    pub fn push(&mut self, packet: Packet, at: i64) {
        // The buffer starts on a keyframe: nothing is kept before the first.
        if self.entries.is_empty() && !(packet.track == Track::Video && packet.keyframe) {
            return;
        }
        let newest = if packet.track == Track::Video {
            Some(at)
        } else {
            None
        };
        self.bytes += packet.data.len();
        self.entries.push_back(Entry { packet, at });
        let newest = newest.or_else(|| {
            self.entries
                .iter()
                .rev()
                .find(|entry| entry.packet.track == Track::Video)
                .map(|entry| entry.at)
        });
        let Some(newest) = newest else {
            return;
        };
        // The second keyframe: dropping up to it starts on a keyframe.
        while let Some(next) = self
            .entries
            .iter()
            .skip(1)
            .position(|entry| entry.packet.track == Track::Video && entry.packet.keyframe)
            .map(|index| index + 1)
        {
            let long_enough = newest - self.entries[next].at >= self.keep;
            if !long_enough && self.bytes <= self.max_bytes {
                break;
            }
            for entry in self.entries.drain(..next) {
                self.bytes -= entry.packet.data.len();
            }
        }
        // A buffer that is still too big with one group of pictures left
        // (a huge keyframe interval) starts over.
        if self.bytes > self.max_bytes.saturating_mul(2) {
            self.clear();
        }
    }

    /// The packets of the last `length` microseconds of video: from the
    /// latest keyframe at least that far back, or the oldest one held.
    /// Audio from before that keyframe is left out.
    pub fn clip(&self, length: i64) -> Vec<Packet> {
        let Some(newest) = self
            .entries
            .iter()
            .rev()
            .find(|entry| entry.packet.track == Track::Video)
            .map(|entry| entry.at)
        else {
            return Vec::new();
        };
        let wanted = newest - length;
        let keyframes = || {
            self.entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| entry.packet.track == Track::Video && entry.packet.keyframe)
        };
        let start = keyframes()
            .rev()
            .find(|(_, entry)| entry.at <= wanted)
            .or_else(|| keyframes().next());
        let Some((index, first)) = start else {
            return Vec::new();
        };
        let start_at = first.at;
        self.entries
            .iter()
            .skip(index)
            .filter(|entry| entry.packet.track == Track::Video || entry.at >= start_at)
            .map(|entry| entry.packet.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn packet(track: Track, keyframe: bool, size: usize) -> Packet {
        Packet {
            track,
            pts: 0,
            dts: 0,
            keyframe,
            data: Arc::from(vec![0; size]),
        }
    }

    /// One video frame a second with a keyframe every `gop`, and an audio
    /// packet halfway between frames.
    fn fill(ring: &mut Ring, seconds: i64, gop: i64, size: usize) {
        for second in 0..seconds {
            ring.push(
                packet(Track::Video, second % gop == 0, size),
                second * 1_000_000,
            );
            ring.push(packet(Track::Audio, true, 1), second * 1_000_000 + 500_000);
        }
    }

    #[test]
    fn starts_on_a_keyframe_and_keeps_the_time_asked() {
        let mut ring = Ring::new(10_000_000, usize::MAX);
        ring.push(packet(Track::Audio, true, 1), 0);
        assert_eq!(ring.bytes(), 0);
        fill(&mut ring, 40, 4, 10);
        // Frames 0 to 39: the newest keyframe at least 10 s before 39 is 28.
        assert_eq!(ring.span(), 39_000_000 - 28_000_000);
        let first = ring.entries.front().unwrap();
        assert!(first.packet.keyframe && first.at == 28_000_000);
    }

    #[test]
    fn bytes_bound_the_buffer() {
        let mut ring = Ring::new(i64::MAX, 100);
        fill(&mut ring, 40, 2, 10);
        assert!(ring.bytes() <= 100 + 22);
        assert!(ring.entries.front().unwrap().packet.keyframe);
    }

    #[test]
    fn clips_cut_at_a_keyframe_and_drop_earlier_audio() {
        let mut ring = Ring::new(60_000_000, usize::MAX);
        fill(&mut ring, 40, 4, 10);
        // 5 s before frame 39 is 34: the clip starts at keyframe 32.
        let clip = ring.clip(5_000_000);
        assert_eq!(clip.len(), 8 * 2);
        assert!(clip[0].keyframe && clip[0].track == Track::Video);
        // Longer than the buffer: everything from the oldest keyframe.
        assert_eq!(ring.clip(100_000_000).len(), 80);
    }
}
