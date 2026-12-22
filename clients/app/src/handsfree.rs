use std::collections::VecDeque;

const MARGIN_DB: f64 = 12.0;
const MIN_DB: f64 = -45.0;
const START_MS: f64 = 90.0;
const PAUSE_MS: f64 = 900.0;
const BEFORE_MS: f64 = 400.0;
const LONGEST_MS: f64 = 30_000.0;

pub struct HandsFree {
    room_db: f64,
    speaking: bool,
    voiced_ms: f64,
    silent_ms: f64,
    length_ms: f64,
    before: VecDeque<Vec<u8>>,
    before_ms: f64,
}

#[derive(Debug, Default, PartialEq)]
pub struct Out {
    pub audio: Vec<Vec<u8>>,
    pub end: bool,
}

fn level(pcm: &[u8]) -> f64 {
    let (pairs, _) = pcm.as_chunks::<2>();
    let sum: f64 = pairs.iter().map(|b| f64::from(i16::from_le_bytes(*b)).powi(2)).sum();
    let mean = sum / pairs.len().max(1) as f64;
    if mean <= 0.0 {
        -120.0
    } else {
        20.0 * (mean.sqrt() / 32768.0).log10()
    }
}

impl HandsFree {
    pub fn new() -> Self {
        Self {
            room_db: -60.0,
            speaking: false,
            voiced_ms: 0.0,
            silent_ms: 0.0,
            length_ms: 0.0,
            before: VecDeque::new(),
            before_ms: 0.0,
        }
    }

    pub fn hear(&mut self, pcm: Vec<u8>) -> Out {
        let ms = |bytes: usize| bytes as f64 / 2.0 / f64::from(opendive_voice::RATE) * 1000.0;
        let (now, db) = (ms(pcm.len()), level(&pcm));
        let voiced = db > MIN_DB.max(self.room_db + MARGIN_DB);
        if !self.speaking {
            self.voiced_ms = if voiced { self.voiced_ms + now } else { 0.0 };
            if !voiced {
                self.room_db = self.room_db * 0.95 + db.max(-90.0) * 0.05;
            }
            self.before.push_back(pcm);
            self.before_ms += now;
            while self.before_ms > BEFORE_MS && self.before.len() > 1 {
                self.before_ms -= self.before.pop_front().map_or(0.0, |p| ms(p.len()));
            }
            if self.voiced_ms < START_MS {
                return Out::default();
            }
            (self.speaking, self.silent_ms, self.length_ms, self.before_ms) = (true, 0.0, 0.0, 0.0);
            return Out {
                audio: self.before.drain(..).collect(),
                end: false,
            };
        }
        self.silent_ms = if voiced { 0.0 } else { self.silent_ms + now };
        self.length_ms += now;
        let too_long = self.length_ms >= LONGEST_MS;
        if too_long {
            self.room_db = db;
        }
        let end = too_long || self.silent_ms >= PAUSE_MS;
        if end {
            (self.speaking, self.voiced_ms) = (false, 0.0);
        }
        Out { audio: vec![pcm], end }
    }
}

impl Default for HandsFree {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sound(amplitude: i16) -> Vec<u8> {
        (0..opendive_voice::RATE as usize / 20)
            .flat_map(|i| (if i % 2 == 0 { amplitude } else { -amplitude }).to_le_bytes())
            .collect()
    }

    #[test]
    fn a_pause_ends_what_was_said_and_silence_is_never_sent() {
        let mut h = HandsFree::new();
        for _ in 0..100 {
            assert_eq!(h.hear(sound(20)), Out::default());
        }
        let first: Vec<Out> = (0..4).map(|_| h.hear(sound(6000))).collect();
        assert!(first[0].audio.is_empty(), "one loud moment is a knock");
        assert_eq!(
            first.iter().map(|o| o.audio.len()).sum::<usize>(),
            10,
            "with 400 ms from before"
        );
        let ends = |h: &mut HandsFree, n: usize| (0..n).filter(|_| h.hear(sound(20)).end).count();
        assert_eq!(ends(&mut h, 10), 0, "half a second is a pause for thought");
        h.hear(sound(6000));
        assert_eq!(ends(&mut h, 40), 1);
        assert_eq!(h.hear(sound(20)), Out::default());
    }

    #[test]
    fn steady_noise_becomes_part_of_the_room() {
        let mut h = HandsFree::new();
        let ends = (0..2000).filter(|_| h.hear(sound(2000)).end).count();
        assert_eq!(ends, 1);
    }
}
