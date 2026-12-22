#![cfg_attr(not(windows), allow(dead_code))]

use std::collections::VecDeque;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EchoMode {
    Cancelled,
    Gated,
    Open,
}

pub fn echo_mode(cancels: bool, headphones: bool) -> EchoMode {
    match (cancels, headphones) {
        (true, _) => EchoMode::Cancelled,
        (false, true) => EchoMode::Open,
        (false, false) => EchoMode::Gated,
    }
}

pub fn gate(chunk: &mut [i16], mode: EchoMode, agent_speaking: bool) {
    if mode == EchoMode::Gated && agent_speaking {
        chunk.fill(0);
    }
}

pub const RATE: u32 = 24_000;
pub const CHUNK: usize = RATE as usize / 50;

pub struct Resampler {
    from: u32,
    to: u32,
    filled: u32,
    acc: f32,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        Self {
            from: from.max(1),
            to,
            filled: 0,
            acc: 0.0,
        }
    }

    pub fn push(&mut self, sample: f32, out: &mut Vec<i16>) {
        let mut left = self.to;
        while left > 0 {
            let take = left.min(self.from - self.filled);
            self.acc += sample * take as f32;
            self.filled += take;
            left -= take;
            if self.filled == self.from {
                let v = (self.acc / self.from as f32).clamp(-1.0, 1.0);
                out.push((v * i16::MAX as f32) as i16);
                self.filled = 0;
                self.acc = 0.0;
            }
        }
    }
}

pub fn frames(buf: &mut Vec<i16>, mut chunk: impl FnMut(&mut [i16])) {
    let whole = buf.len() / CHUNK * CHUNK;
    buf[..whole]
        .as_chunks_mut::<CHUNK>()
        .0
        .iter_mut()
        .for_each(|c| chunk(c));
    buf.drain(..whole);
}

pub fn level(pcm: &[i16]) -> f32 {
    let sum: f32 = pcm.iter().map(|&s| (s as f32 / i16::MAX as f32).powi(2)).sum();
    (sum / pcm.len().max(1) as f32).sqrt().min(1.0)
}

pub struct Gate(AtomicU64);

const TAIL: u64 = 250;
const CLEAR_TAIL: u64 = 100;

pub static GATE: Gate = Gate::new();

pub fn now() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

impl Gate {
    pub const fn new() -> Self {
        Self(AtomicU64::new(0))
    }
    pub fn playing(&self, now: u64) {
        self.0.store(now + TAIL, Ordering::SeqCst);
    }
    pub fn cleared(&self, now: u64) {
        self.0.fetch_min(now + CLEAR_TAIL, Ordering::SeqCst);
    }
    pub fn closed(&self, now: u64) -> bool {
        now < self.0.load(Ordering::SeqCst)
    }
}

#[derive(Default)]
pub struct Queue(VecDeque<i16>);

impl Queue {
    pub fn push(&mut self, pcm: &[i16]) {
        self.0.extend(pcm);
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn fill(&mut self, out: &mut [i16]) -> bool {
        let had = !self.0.is_empty();
        out.fill_with(|| self.0.pop_front().unwrap_or(0));
        had
    }
    pub fn duration(&self) -> Duration {
        Duration::from_secs_f64(self.len() as f64 / RATE as f64)
    }
}

pub fn parse_wav(wav: &[u8]) -> Option<(u32, Vec<i16>)> {
    if wav.get(..4)? != b"RIFF" || wav.get(8..12)? != b"WAVE" {
        return None;
    }
    let (mut at, mut rate, mut channels) = (12, 0, 0);
    while let Some(head) = wav.get(at..at + 8) {
        let size = u32::from_le_bytes(head[4..].try_into().ok()?) as usize;
        let body = &wav[at + 8..wav.len().min((at + 8).saturating_add(size))];
        match &head[..4] {
            b"fmt " => {
                let u16_at = |i: usize| body.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
                if (u16_at(0)?, u16_at(14)?) != (1, 16) {
                    return None;
                }
                channels = u16_at(2)? as usize;
                rate = u32::from_le_bytes(body.get(4..8)?.try_into().ok()?);
            }
            b"data" if channels > 0 => {
                let pcm = body
                    .chunks_exact(2 * channels)
                    .map(|f| i16::from_le_bytes([f[0], f[1]]));
                return Some((rate, pcm.collect()));
            }
            _ => {}
        }
        at = at.saturating_add(8 + size + size % 2);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resample(from: u32, to: u32, n: u32) -> Vec<i16> {
        let mut r = Resampler::new(from, to);
        let mut out = Vec::new();
        (0..n).for_each(|_| r.push(0.5, &mut out));
        out
    }

    #[test]
    fn resamples_down_and_up_without_drift_or_level_change() {
        for (from, to) in [(48_000, RATE), (44_100, RATE), (16_000, RATE), (22_050, RATE)] {
            let out = resample(from, to, from);
            assert_eq!(out.len(), to as usize, "{from}");
            assert!(out.iter().all(|s| (*s - 16383).abs() <= 1), "{from}");
        }
    }

    #[test]
    fn frames_are_whole_chunks_and_keep_the_rest() {
        let mut buf: Vec<i16> = (0..CHUNK as i16 * 2 + 7).collect();
        let mut seen = Vec::new();
        frames(&mut buf, |c| seen.push((c.len(), c[0])));
        assert_eq!(seen, [(CHUNK, 0), (CHUNK, CHUNK as i16)]);
        assert_eq!(buf.len(), 7);
    }

    #[test]
    fn level_of_silence_and_full_scale() {
        assert_eq!(level(&[0; 8]), 0.0);
        assert_eq!(level(&[]), 0.0);
        assert!((level(&[i16::MAX, -i16::MAX]) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn queue_plays_in_order_pads_with_silence_and_clears_at_once() {
        let mut q = Queue::default();
        q.push(&[1, 2, 3]);
        let mut out = [9; 2];
        assert!(q.fill(&mut out));
        assert_eq!(out, [1, 2]);
        assert!(q.fill(&mut out));
        assert_eq!(out, [3, 0]);
        assert!(!q.fill(&mut out));
        assert_eq!(out, [0, 0]);
        q.push(&[4; 100]);
        q.clear();
        assert!(!q.fill(&mut out));
    }

    #[test]
    fn gate_covers_playback_and_a_tail() {
        let g = Gate::new();
        assert!(!g.closed(1));
        g.playing(1000);
        assert!(g.closed(1000 + TAIL - 1));
        assert!(!g.closed(1000 + TAIL));
        g.cleared(1000);
        assert!(!g.closed(1000 + CLEAR_TAIL));
        g.cleared(5000);
        assert!(!g.closed(5000), "a clear while quiet keeps the mic open");
    }

    #[test]
    fn only_a_gated_mic_goes_silent_while_the_agent_speaks() {
        use EchoMode::*;
        for (cancels, headphones, mode) in [
            (true, false, Cancelled),
            (true, true, Cancelled),
            (false, true, Open),
            (false, false, Gated),
        ] {
            assert_eq!(echo_mode(cancels, headphones), mode);
            for speaking in [false, true] {
                let mut chunk = [7; 4];
                gate(&mut chunk, mode, speaking);
                let silent = mode == Gated && speaking;
                assert_eq!(chunk, [if silent { 0 } else { 7 }; 4], "{mode:?} {speaking}");
            }
        }
    }

    #[test]
    fn reads_wav_and_rejects_junk() {
        let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
        wav.extend(16_000u32.to_le_bytes());
        wav.extend([0, 0, 0, 0, 2, 0, 16, 0]);
        wav.extend(b"data\x04\0\0\0\x01\0\x02\0");
        assert_eq!(parse_wav(&wav), Some((16_000, vec![1, 2])));
        assert_eq!(parse_wav(b"nope"), None);
        assert_eq!(parse_wav(&wav[..30]), None);
    }
}
