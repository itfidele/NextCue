//! Turns a continuous 16 kHz stream into utterances.
//!
//! Voice-activity detection runs on 32 ms frames. An utterance starts after two
//! speech frames (with 320 ms of pre-roll so the first syllable is kept), emits a
//! partial snapshot about once a second while the person is talking, and ends
//! after ~480 ms of silence. A fixed volume threshold (the previous design) either
//! missed quiet speakers or treated background noise as speech; Silero does not.
use std::collections::VecDeque;
use std::path::Path;
use whisper_rs::{WhisperVadContext, WhisperVadContextParams};

pub const RATE: usize = 16_000;
pub const FRAME: usize = 512;
const FRAME_MS: u64 = (FRAME as u64 * 1_000) / RATE as u64; // 32 ms
const PREROLL_FRAMES: usize = 10;
const START_FRAMES: usize = 2;
const END_SILENCE_FRAMES: usize = 15;
const KEEP_TAIL_FRAMES: usize = 6;
const MIN_SPEECH_FRAMES: usize = 8;
const MAX_UTTERANCE: usize = RATE * 15;
const PARTIAL_EVERY: usize = RATE * 9 / 10;
const MIN_PARTIAL: usize = RATE * 8 / 10;
/// Silero receives a little history so its recurrent state settles on each call.
const VAD_CONTEXT_FRAMES: usize = 8;
/// Digital silence is classified without running the network at all.
const SILENCE_RMS: f32 = 0.0015;

/// Classifies whole 512-sample frames as speech or not.
pub trait SpeechDetector: Send {
    fn classify(&mut self, frames: &[f32]) -> Vec<bool>;
    fn name(&self) -> &'static str;
}

fn rms(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    (frame.iter().map(|value| value * value).sum::<f32>() / frame.len() as f32).sqrt()
}

/// Adaptive volume detector, used when the Silero model is unavailable.
pub struct EnergyDetector {
    noise: f32,
    speaking: bool,
}

impl Default for EnergyDetector {
    fn default() -> Self {
        Self {
            noise: 0.002,
            speaking: false,
        }
    }
}

impl SpeechDetector for EnergyDetector {
    fn classify(&mut self, frames: &[f32]) -> Vec<bool> {
        frames
            .chunks_exact(FRAME)
            .map(|frame| {
                let level = rms(frame);
                let threshold = (self.noise * 3.0).max(0.006);
                self.speaking = if self.speaking {
                    level > threshold * 0.7
                } else {
                    level > threshold
                };
                if !self.speaking {
                    self.noise = (self.noise * 0.95 + level * 0.05).clamp(0.0005, 0.05);
                }
                self.speaking
            })
            .collect()
    }

    fn name(&self) -> &'static str {
        "energy"
    }
}

/// Silero VAD through whisper.cpp. whisper.cpp resets the network state on every
/// call, so each call includes a short window of history.
pub struct SileroDetector {
    context: WhisperVadContext,
    history: Vec<f32>,
    speaking: bool,
    fallback: EnergyDetector,
}

// The context is created, used and dropped by the single listening thread that owns it.
unsafe impl Send for SileroDetector {}

impl SileroDetector {
    pub fn new(model: &Path) -> Result<Self, String> {
        let mut params = WhisperVadContextParams::new();
        params.set_n_threads(1);
        params.set_use_gpu(false);
        let path = model.to_str().ok_or("Invalid voice-activity model path.")?;
        let context = WhisperVadContext::new(path, params)
            .map_err(|error| format!("Cannot load voice-activity detection: {error}"))?;
        Ok(Self {
            context,
            history: Vec::with_capacity(VAD_CONTEXT_FRAMES * FRAME),
            speaking: false,
            fallback: EnergyDetector::default(),
        })
    }
}

impl SpeechDetector for SileroDetector {
    fn classify(&mut self, frames: &[f32]) -> Vec<bool> {
        let count = frames.len() / FRAME;
        let mut input = Vec::with_capacity(self.history.len() + frames.len());
        input.extend_from_slice(&self.history);
        input.extend_from_slice(&frames[..count * FRAME]);
        let keep = input.len().min(VAD_CONTEXT_FRAMES * FRAME);
        self.history = input[input.len() - keep..].to_vec();
        if frames.chunks_exact(FRAME).all(|frame| rms(frame) < SILENCE_RMS) {
            self.speaking = false;
            // Keep the fallback's noise estimate current for a possible later failure.
            let _ = self.fallback.classify(frames);
            return vec![false; count];
        }
        if self.context.detect_speech(&input).is_err() {
            return self.fallback.classify(frames);
        }
        let probabilities = self.context.probabilities();
        if probabilities.len() < count {
            return self.fallback.classify(frames);
        }
        probabilities[probabilities.len() - count..]
            .iter()
            .map(|&probability| {
                self.speaking = if self.speaking {
                    probability >= 0.35
                } else {
                    probability >= 0.5
                };
                self.speaking
            })
            .collect()
    }

    fn name(&self) -> &'static str {
        "silero"
    }
}

#[derive(Debug, PartialEq)]
pub enum Segment {
    SpeechStarted,
    /// A growing snapshot of the current utterance, for live captions.
    Partial {
        utterance: u64,
        samples: Vec<f32>,
        start_ms: u64,
    },
    /// A finished utterance. `duration_ms` excludes the padding added for Whisper.
    Final {
        utterance: u64,
        samples: Vec<f32>,
        start_ms: u64,
        duration_ms: u64,
    },
    SpeechEnded,
}

pub struct Segmenter {
    detector: Box<dyn SpeechDetector>,
    partials: bool,
    pending: Vec<f32>,
    pending_start_ms: u64,
    preroll: VecDeque<f32>,
    speaking: bool,
    start_run: usize,
    utterance: Vec<f32>,
    utterance_start_ms: u64,
    speech_frames: usize,
    trailing_silence: usize,
    since_partial: usize,
    utterance_id: u64,
}

impl Segmenter {
    pub fn new(detector: Box<dyn SpeechDetector>, partials: bool) -> Self {
        Self {
            detector,
            partials,
            pending: Vec::with_capacity(FRAME * 8),
            pending_start_ms: 0,
            preroll: VecDeque::with_capacity(PREROLL_FRAMES * FRAME),
            speaking: false,
            start_run: 0,
            utterance: Vec::with_capacity(RATE * 4),
            utterance_start_ms: 0,
            speech_frames: 0,
            trailing_silence: 0,
            since_partial: 0,
            utterance_id: 0,
        }
    }

    pub fn detector_name(&self) -> &'static str {
        self.detector.name()
    }

    pub fn is_speaking(&self) -> bool {
        self.speaking
    }

    /// Add resampled audio whose first sample was captured at `first_time_ms`.
    pub fn push(&mut self, samples: &[f32], first_time_ms: u64) -> Vec<Segment> {
        if samples.is_empty() {
            return Vec::new();
        }
        let pending_ms = (self.pending.len() as u64 * 1_000) / RATE as u64;
        let expected = self.pending_start_ms + pending_ms;
        // Re-anchor after a capture gap or on the first packet; small jitter is ignored.
        if self.pending.is_empty() && self.pending_start_ms == 0
            || first_time_ms.abs_diff(expected) > 300
        {
            self.pending_start_ms = first_time_ms.saturating_sub(pending_ms);
        }
        self.pending.extend(samples.iter().map(|value| {
            if value.is_finite() {
                value.clamp(-1.0, 1.0)
            } else {
                0.0
            }
        }));
        // Classifying two frames per call halves detector overhead with no added latency
        // that matters (the listener drains every 50 ms).
        if self.pending.len() < FRAME * 2 {
            return Vec::new();
        }
        self.process_frames()
    }

    fn process_frames(&mut self) -> Vec<Segment> {
        let frames = self.pending.len() / FRAME;
        if frames == 0 {
            return Vec::new();
        }
        let consumed = frames * FRAME;
        let flags = self.detector.classify(&self.pending[..consumed]);
        let mut output = Vec::new();
        let batch: Vec<f32> = self.pending.drain(..consumed).collect();
        for (index, frame) in batch.chunks_exact(FRAME).enumerate() {
            let time = self.pending_start_ms;
            self.pending_start_ms += FRAME_MS;
            self.step(frame, flags.get(index).copied().unwrap_or(false), time, &mut output);
        }
        output
    }

    fn step(&mut self, frame: &[f32], speech: bool, time: u64, output: &mut Vec<Segment>) {
        if !self.speaking {
            if self.preroll.len() >= PREROLL_FRAMES * FRAME {
                self.preroll.drain(..FRAME);
            }
            self.preroll.extend(frame.iter().copied());
            self.start_run = if speech { self.start_run + 1 } else { 0 };
            if self.start_run >= START_FRAMES {
                let preroll_frames = (self.preroll.len() / FRAME) as u64;
                self.speaking = true;
                self.utterance.clear();
                self.utterance.extend(self.preroll.drain(..));
                self.utterance_start_ms = time.saturating_sub((preroll_frames - 1) * FRAME_MS);
                self.speech_frames = self.start_run;
                self.trailing_silence = 0;
                self.since_partial = 0;
                self.start_run = 0;
                self.utterance_id += 1;
                output.push(Segment::SpeechStarted);
            }
            return;
        }
        self.utterance.extend_from_slice(frame);
        self.since_partial += FRAME;
        if speech {
            self.speech_frames += 1;
            self.trailing_silence = 0;
        } else {
            self.trailing_silence += 1;
        }
        if self.trailing_silence >= END_SILENCE_FRAMES {
            self.finish(true, output);
            output.push(Segment::SpeechEnded);
        } else if self.utterance.len() >= MAX_UTTERANCE {
            // Long monologue: deliver what we have and keep listening without a gap.
            self.finish(false, output);
            self.speaking = true;
            self.utterance_id += 1;
            self.utterance_start_ms = time + FRAME_MS;
            self.speech_frames = 0;
            self.trailing_silence = 0;
            self.since_partial = 0;
        } else if self.partials
            && self.since_partial >= PARTIAL_EVERY
            && self.utterance.len() >= MIN_PARTIAL
            && self.trailing_silence < 4
        {
            self.since_partial = 0;
            output.push(Segment::Partial {
                utterance: self.utterance_id,
                samples: self.utterance.clone(),
                start_ms: self.utterance_start_ms,
            });
        }
    }

    fn finish(&mut self, trim: bool, output: &mut Vec<Segment>) {
        if trim && self.trailing_silence > KEEP_TAIL_FRAMES {
            let cut = (self.trailing_silence - KEEP_TAIL_FRAMES) * FRAME;
            let keep = self.utterance.len().saturating_sub(cut);
            self.utterance.truncate(keep);
        }
        let mut samples = std::mem::take(&mut self.utterance);
        self.speaking = false;
        if self.speech_frames >= MIN_SPEECH_FRAMES && !samples.is_empty() {
            let duration_ms = (samples.len() as u64 * 1_000).div_ceil(RATE as u64);
            // Whisper recognizes a short final word better with at least one second of PCM.
            if samples.len() < RATE {
                samples.resize(RATE, 0.0);
            }
            output.push(Segment::Final {
                utterance: self.utterance_id,
                samples,
                start_ms: self.utterance_start_ms,
                duration_ms,
            });
        }
        self.speech_frames = 0;
        self.trailing_silence = 0;
        self.since_partial = 0;
    }

    /// Deliver any utterance in progress, for example when listening stops.
    pub fn flush(&mut self) -> Vec<Segment> {
        let mut output = Vec::new();
        if !self.pending.is_empty() {
            let padding = (FRAME - self.pending.len() % FRAME) % FRAME;
            self.pending.extend(std::iter::repeat_n(0.0, padding));
            output.extend(self.process_frames());
        }
        if self.speaking {
            self.finish(true, &mut output);
            output.push(Segment::SpeechEnded);
        }
        self.preroll.clear();
        self.start_run = 0;
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Speech is any frame whose first sample is non-zero, so tests control timing exactly.
    struct ScriptedDetector;
    impl SpeechDetector for ScriptedDetector {
        fn classify(&mut self, frames: &[f32]) -> Vec<bool> {
            frames.chunks_exact(FRAME).map(|frame| frame[0] != 0.0).collect()
        }
        fn name(&self) -> &'static str {
            "scripted"
        }
    }

    fn frames(value: f32, count: usize) -> Vec<f32> {
        vec![value; FRAME * count]
    }

    fn feed(segmenter: &mut Segmenter, samples: &[f32], start_ms: u64) -> Vec<Segment> {
        let mut output = Vec::new();
        for (index, chunk) in samples.chunks(800).enumerate() {
            output.extend(segmenter.push(chunk, start_ms + index as u64 * 50));
        }
        output
    }

    fn finals(segments: &[Segment]) -> Vec<(u64, usize, u64)> {
        segments
            .iter()
            .filter_map(|segment| match segment {
                Segment::Final {
                    start_ms,
                    samples,
                    duration_ms,
                    ..
                } => Some((*start_ms, samples.len(), *duration_ms)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn an_utterance_ends_after_half_a_second_of_silence_and_keeps_preroll() {
        let mut segmenter = Segmenter::new(Box::new(ScriptedDetector), false);
        let mut audio = frames(0.0, 20);
        audio.extend(frames(0.2, 40)); // 1.28 s of speech
        audio.extend(frames(0.0, 16)); // 512 ms of silence
        let output = feed(&mut segmenter, &audio, 1_000);
        assert_eq!(output.first(), Some(&Segment::SpeechStarted));
        assert_eq!(output.last(), Some(&Segment::SpeechEnded));
        let finals = finals(&output);
        assert_eq!(finals.len(), 1);
        let (start, _, duration) = finals[0];
        // Speech began at frame 20 (1640 ms); 320 ms of pre-roll is kept.
        assert!((1_250..=1_400).contains(&start), "start {start}");
        // 40 speech frames + up to 9 pre-roll frames + 6 retained silent frames.
        assert!((1_400..=1_800).contains(&duration), "duration {duration}");
        assert!(!segmenter.is_speaking());
    }

    #[test]
    fn short_noise_bursts_and_silence_never_produce_utterances() {
        let mut segmenter = Segmenter::new(Box::new(ScriptedDetector), true);
        let mut audio = frames(0.0, 30);
        audio.extend(frames(0.3, 3));
        audio.extend(frames(0.0, 30));
        let output = feed(&mut segmenter, &audio, 0);
        assert!(finals(&output).is_empty());
        assert!(segmenter.flush().is_empty() || finals(&segmenter.flush()).is_empty());
    }

    #[test]
    fn partials_arrive_while_speaking_and_long_monologues_are_split() {
        let mut segmenter = Segmenter::new(Box::new(ScriptedDetector), true);
        let audio = frames(0.2, (RATE * 17) / FRAME);
        let output = feed(&mut segmenter, &audio, 0);
        let partials = output
            .iter()
            .filter(|segment| matches!(segment, Segment::Partial { .. }))
            .count();
        assert!(partials >= 10, "partials {partials}");
        // 17 s of continuous speech crosses the 15 s cap once.
        assert_eq!(finals(&output).len(), 1);
        let rest = segmenter.flush();
        assert_eq!(finals(&rest).len(), 1);
        assert_eq!(rest.last(), Some(&Segment::SpeechEnded));
    }

    #[test]
    fn short_final_words_are_padded_to_one_second_but_report_real_duration() {
        let mut segmenter = Segmenter::new(Box::new(ScriptedDetector), false);
        let mut audio = frames(0.2, 10);
        audio.extend(frames(0.0, 16));
        let output = feed(&mut segmenter, &audio, 0);
        let finals = finals(&output);
        assert_eq!(finals.len(), 1);
        assert_eq!(finals[0].1, RATE);
        assert!(finals[0].2 < 1_000);
    }

    #[test]
    fn energy_detector_adapts_to_background_noise() {
        let mut detector = EnergyDetector::default();
        let noise: Vec<f32> = (0..FRAME * 40)
            .map(|index| if index % 2 == 0 { 0.004 } else { -0.004 })
            .collect();
        assert!(detector.classify(&noise).iter().all(|speech| !speech));
        let speech: Vec<f32> = (0..FRAME * 4)
            .map(|index| if index % 2 == 0 { 0.1 } else { -0.1 })
            .collect();
        assert!(detector.classify(&speech).iter().all(|speech| *speech));
    }
}
