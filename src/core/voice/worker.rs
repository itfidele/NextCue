//! Whisper inference on one thread.
//!
//! Finished utterances are always decoded first and in order. Live-caption
//! snapshots are best effort: only the newest one per source is kept, and one
//! that a finished utterance has overtaken is skipped. The model is unloaded
//! after a few idle minutes so a paused app returns its memory.
use super::segmenter::RATE;
use crate::core::events::{CoreEvent, EventSink, UtteranceSegment};
use crate::core::model::Source;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc, Arc, Condvar, Mutex,
};
use std::thread;
use std::time::{Duration, Instant};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState};

const MAX_FINALS: usize = 8;
pub const IDLE_UNLOAD: Duration = Duration::from_secs(180);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    Final,
    Partial,
}

#[derive(Debug)]
pub struct Job {
    pub kind: JobKind,
    pub epoch: u64,
    pub session_id: String,
    pub language: String,
    pub prompt: Arc<str>,
    pub source: Source,
    pub utterance: u64,
    pub samples: Vec<f32>,
    pub start_ms: u64,
    pub duration_ms: u64,
}

#[derive(Default)]
struct QueueState {
    finals: VecDeque<Job>,
    partials: Vec<Job>,
    finalized: HashMap<Source, u64>,
    busy: bool,
    active: bool,
    closed: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Pushed {
    Queued,
    Ignored,
    DroppedOldest,
}

pub enum Next {
    Job(Job),
    Idle,
    Closed,
}

#[derive(Default)]
pub struct Queue {
    state: Mutex<QueueState>,
    changed: Condvar,
}

impl Queue {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, QueueState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Mark capture active so the worker stays loaded. False once the worker has exited.
    pub fn activate(&self) -> bool {
        let mut state = self.lock();
        if state.closed {
            return false;
        }
        state.active = true;
        true
    }

    pub fn deactivate(&self) {
        let mut state = self.lock();
        state.active = false;
        state.partials.clear();
        self.changed.notify_all();
    }

    pub fn close(&self) {
        let mut state = self.lock();
        state.closed = true;
        state.finals.clear();
        state.partials.clear();
        self.changed.notify_all();
    }

    pub fn push(&self, job: Job) -> Pushed {
        let mut state = self.lock();
        if state.closed {
            return Pushed::Ignored;
        }
        let result = match job.kind {
            JobKind::Final => {
                let done = state.finalized.entry(job.source).or_insert(0);
                *done = (*done).max(job.utterance);
                state
                    .partials
                    .retain(|partial| partial.source != job.source || partial.utterance > job.utterance);
                state.finals.push_back(job);
                if state.finals.len() > MAX_FINALS {
                    state.finals.pop_front();
                    Pushed::DroppedOldest
                } else {
                    Pushed::Queued
                }
            }
            JobKind::Partial => {
                if state
                    .finalized
                    .get(&job.source)
                    .is_some_and(|&done| done >= job.utterance)
                {
                    return Pushed::Ignored;
                }
                state.partials.retain(|partial| partial.source != job.source);
                state.partials.push(job);
                Pushed::Queued
            }
        };
        self.changed.notify_all();
        result
    }

    pub fn is_stale(&self, source: Source, utterance: u64) -> bool {
        self.lock()
            .finalized
            .get(&source)
            .is_some_and(|&done| done >= utterance)
    }

    pub fn next(&self, idle: Duration) -> Next {
        let deadline = Instant::now() + idle;
        let mut state = self.lock();
        loop {
            if state.closed {
                return Next::Closed;
            }
            if let Some(job) = state.finals.pop_front() {
                state.busy = true;
                return Next::Job(job);
            }
            if !state.partials.is_empty() {
                // Captions for the other side of the call matter most for answering.
                let index = state
                    .partials
                    .iter()
                    .position(|partial| partial.source == Source::System)
                    .unwrap_or(0);
                let job = state.partials.remove(index);
                state.busy = true;
                return Next::Job(job);
            }
            let now = Instant::now();
            if now >= deadline {
                return Next::Idle;
            }
            state = self
                .changed
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|error| error.into_inner())
                .0;
        }
    }

    pub fn done(&self) {
        self.lock().busy = false;
        self.changed.notify_all();
    }

    /// Close the queue if no capture needs the model. Returns true when closed.
    pub fn close_if_idle(&self) -> bool {
        let mut state = self.lock();
        if !state.active && state.finals.is_empty() && state.partials.is_empty() && !state.busy {
            state.closed = true;
            self.changed.notify_all();
            return true;
        }
        state.closed
    }

    /// Wait until every finished utterance has been decoded.
    pub fn wait_idle(&self, deadline: Instant) -> bool {
        let mut state = self.lock();
        loop {
            if state.closed || (state.finals.is_empty() && !state.busy) {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            state = self
                .changed
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|error| error.into_inner())
                .0;
        }
    }
}

pub fn load_context(path: &Path) -> Result<WhisperContext, String> {
    // whisper.cpp otherwise prints every recognized token to stderr.
    whisper_rs::install_logging_hooks();
    let path = path.to_str().ok_or("Invalid model path")?;
    let gpu = cfg!(target_os = "macos");
    let mut params = WhisperContextParameters::default();
    params.use_gpu(gpu);
    params.flash_attn(gpu);
    match WhisperContext::new_with_params(path, params) {
        Ok(context) => Ok(context),
        Err(_) if gpu => {
            let mut cpu = WhisperContextParameters::default();
            cpu.use_gpu(false);
            WhisperContext::new_with_params(path, cpu)
                .map_err(|error| format!("Cannot load the local voice model: {error}"))
        }
        Err(error) => Err(format!("Cannot load the local voice model: {error}")),
    }
}

pub fn spawn(
    model: PathBuf,
    queue: Arc<Queue>,
    current: Arc<AtomicU64>,
    sink: EventSink,
) -> Result<thread::JoinHandle<()>, String> {
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let handle = thread::Builder::new()
        .name("nextcue-whisper".into())
        .spawn(move || run(&model, queue, current, sink, ready_tx))
        .map_err(|error| format!("Cannot start local transcription: {error}"))?;
    ready_rx
        .recv_timeout(Duration::from_secs(60))
        .map_err(|_| "The local voice model took too long to load.".to_string())??;
    Ok(handle)
}

fn run(
    model: &Path,
    queue: Arc<Queue>,
    current: Arc<AtomicU64>,
    sink: EventSink,
    ready: mpsc::SyncSender<Result<(), String>>,
) {
    let context = match load_context(model) {
        Ok(context) => context,
        Err(error) => {
            queue.close();
            let _ = ready.send(Err(error));
            return;
        }
    };
    let mut state = match context.create_state() {
        Ok(state) => state,
        Err(error) => {
            queue.close();
            let _ = ready.send(Err(format!("Cannot prepare local transcription: {error}")));
            return;
        }
    };
    let _ = ready.send(Ok(()));
    loop {
        match queue.next(IDLE_UNLOAD) {
            Next::Job(job) => {
                process(&mut state, job, &queue, &current, &sink);
                queue.done();
            }
            Next::Idle => {
                if queue.close_if_idle() {
                    break;
                }
            }
            Next::Closed => break,
        }
    }
    // `state` and `context` drop here, releasing the model's memory.
}

fn process(state: &mut WhisperState, job: Job, queue: &Queue, current: &AtomicU64, sink: &EventSink) {
    if current.load(Ordering::Acquire) != job.epoch {
        return;
    }
    match job.kind {
        JobKind::Partial => {
            if queue.is_stale(job.source, job.utterance) || !has_speech(&job.samples) {
                return;
            }
            let Ok(segments) = decode(state, &job, true, current) else {
                return;
            };
            let text = segments
                .iter()
                .map(|segment| segment.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            // A finished utterance may have overtaken this snapshot while it decoded.
            if text.is_empty()
                || queue.is_stale(job.source, job.utterance)
                || current.load(Ordering::Acquire) != job.epoch
            {
                return;
            }
            sink.send(CoreEvent::Partial {
                session_id: job.session_id,
                source: job.source,
                text,
            });
        }
        JobKind::Final => {
            let clear = || {
                sink.send(CoreEvent::Partial {
                    session_id: job.session_id.clone(),
                    source: job.source,
                    text: String::new(),
                })
            };
            if !has_speech(&job.samples) {
                clear();
                return;
            }
            let segments = match decode(state, &job, false, current) {
                Ok(segments) => segments,
                Err(error) => {
                    if current.load(Ordering::Acquire) == job.epoch {
                        sink.send(CoreEvent::VoiceError {
                            session_id: job.session_id.clone(),
                            error,
                        });
                    }
                    clear();
                    return;
                }
            };
            if current.load(Ordering::Acquire) != job.epoch {
                return;
            }
            let segments: Vec<UtteranceSegment> = segments
                .into_iter()
                .map(|segment| UtteranceSegment {
                    text: segment.text,
                    start_ms: job.start_ms + segment.start_ms,
                    end_ms: job.start_ms + segment.end_ms,
                })
                .collect();
            if !segments.is_empty() {
                sink.send(CoreEvent::Utterance {
                    session_id: job.session_id.clone(),
                    source: job.source,
                    segments,
                });
            }
            clear();
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct DecodedSegment {
    pub text: String,
    /// Millisecond offsets within the utterance.
    pub start_ms: u64,
    pub end_ms: u64,
}

fn threads() -> i32 {
    let cores = thread::available_parallelism().map_or(4, |count| count.get());
    // With the GPU doing the heavy lifting, extra CPU threads only add contention.
    let limit = if cfg!(target_os = "macos") { 4 } else { 8 };
    cores.min(limit) as i32
}

/// A shorter encoder window for short audio. Used for live captions only.
fn audio_context(samples: usize) -> i32 {
    let seconds = samples as f32 / RATE as f32;
    (((seconds / 30.0) * 1_500.0) as i32 + 128).clamp(384, 1_500)
}

fn decode(
    state: &mut WhisperState,
    job: &Job,
    partial: bool,
    current: &AtomicU64,
) -> Result<Vec<DecodedSegment>, String> {
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_n_threads(threads());
    params.set_language(if job.language == "auto" {
        None
    } else {
        Some(job.language.as_str())
    });
    params.set_translate(false);
    params.set_no_context(true);
    params.set_print_realtime(false);
    params.set_print_progress(false);
    params.set_print_timestamps(false);
    params.set_print_special(false);
    params.set_suppress_blank(true);
    params.set_suppress_nst(true);
    if !job.prompt.is_empty() {
        params.set_initial_prompt(&job.prompt);
    }
    if partial {
        params.set_single_segment(true);
        params.set_no_timestamps(true);
        params.set_temperature_inc(0.0);
        params.set_max_tokens(96);
        params.set_audio_ctx(audio_context(job.samples.len()));
    } else {
        params.set_no_timestamps(false);
        params.set_max_tokens(160);
    }
    // whisper-rs 0.15.1's closure wrapper erases its userdata type incorrectly.
    // Keep one concrete, stable context alive throughout this synchronous FFI call.
    let mut cancellation = Box::new(AbortContext {
        current: current as *const AtomicU64,
        epoch: job.epoch,
    });
    unsafe {
        params.set_abort_callback(Some(abort_inference));
        params.set_abort_callback_user_data((&mut *cancellation as *mut AbortContext).cast());
    }
    state
        .full(params, &job.samples)
        .map_err(|error| format!("Local transcription failed: {error}"))?;
    drop(cancellation);
    let mut segments = Vec::new();
    for segment in state.as_iter() {
        if segment.no_speech_probability() >= 0.6 {
            continue;
        }
        let Ok(words) = segment.to_str_lossy() else {
            continue;
        };
        let Some(text) = clean_text(&words) else {
            continue;
        };
        if partial {
            segments.push(DecodedSegment {
                text,
                start_ms: 0,
                end_ms: job.duration_ms.max(1),
            });
        } else if let Some(timed) = timed_segment(
            text,
            segment.start_timestamp(),
            segment.end_timestamp(),
            job.duration_ms,
        ) {
            segments.push(timed);
        }
    }
    Ok(segments)
}

/// Whisper emits tags such as "[BLANK_AUDIO]" or "(music)" for non-speech.
pub fn clean_text(text: &str) -> Option<String> {
    let text = text.trim();
    let tagged = (text.starts_with('[') && text.ends_with(']'))
        || (text.starts_with('(') && text.ends_with(')'))
        || (text.starts_with('*') && text.ends_with('*'));
    let content = text.trim_matches(|c: char| {
        c.is_whitespace() || matches!(c, '[' | ']' | '(' | ')' | '*' | '♪' | '-' | '.')
    });
    if text.is_empty() || tagged || content.is_empty() {
        return None;
    }
    Some(text.to_string())
}

pub fn timed_segment(
    text: String,
    start_centiseconds: i64,
    end_centiseconds: i64,
    duration_ms: u64,
) -> Option<DecodedSegment> {
    // Whisper timestamps use 10 ms units. Clamp to captured PCM, excluding the
    // padding added to help the model recognize a short final utterance.
    let offset = |centiseconds: i64| (centiseconds.max(0) as u64).saturating_mul(10).min(duration_ms);
    let start_ms = offset(start_centiseconds);
    let mut end_ms = offset(end_centiseconds);
    if end_ms <= start_ms {
        // A segment that ends inside padding still holds real words.
        end_ms = duration_ms.max(start_ms + 1);
        if end_ms <= start_ms {
            return None;
        }
    }
    Some(DecodedSegment {
        text,
        start_ms,
        end_ms,
    })
}

pub fn has_speech(samples: &[f32]) -> bool {
    if samples.is_empty() {
        return false;
    }
    let energy = samples.iter().map(|x| x * x).sum::<f32>() / samples.len() as f32;
    let voiced = samples.iter().filter(|x| x.abs() > 0.008).count();
    energy.sqrt() > 0.002 && voiced > RATE / 50
}

struct AbortContext {
    current: *const AtomicU64,
    epoch: u64,
}

unsafe extern "C" fn abort_inference(pointer: *mut std::ffi::c_void) -> bool {
    if pointer.is_null() {
        return true;
    }
    // `decode` keeps this Box and the worker's epoch counter alive until whisper returns.
    let context = unsafe { &*pointer.cast::<AbortContext>() };
    let current = unsafe { &*context.current };
    current.load(Ordering::Acquire) != context.epoch
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(kind: JobKind, source: Source, utterance: u64) -> Job {
        Job {
            kind,
            epoch: 1,
            session_id: "s".into(),
            language: "en".into(),
            prompt: Arc::from(""),
            source,
            utterance,
            samples: vec![0.0; 16],
            start_ms: 0,
            duration_ms: 1,
        }
    }

    #[test]
    fn finals_come_first_and_only_the_newest_partial_per_source_is_kept() {
        let queue = Queue::new();
        assert!(queue.activate());
        assert_eq!(queue.push(job(JobKind::Partial, Source::Microphone, 1)), Pushed::Queued);
        assert_eq!(queue.push(job(JobKind::Partial, Source::System, 3)), Pushed::Queued);
        assert_eq!(queue.push(job(JobKind::Partial, Source::System, 4)), Pushed::Queued);
        assert_eq!(queue.push(job(JobKind::Final, Source::Microphone, 1)), Pushed::Queued);
        let Next::Job(first) = queue.next(Duration::ZERO) else { panic!() };
        assert_eq!((first.kind, first.source), (JobKind::Final, Source::Microphone));
        queue.done();
        // The microphone partial for utterance 1 was overtaken by its final.
        let Next::Job(second) = queue.next(Duration::ZERO) else { panic!() };
        assert_eq!((second.kind, second.source, second.utterance), (JobKind::Partial, Source::System, 4));
        queue.done();
        assert!(matches!(queue.next(Duration::ZERO), Next::Idle));
        assert_eq!(queue.push(job(JobKind::Partial, Source::Microphone, 1)), Pushed::Ignored);
        assert!(queue.is_stale(Source::Microphone, 1));
        assert!(!queue.is_stale(Source::Microphone, 2));
    }

    #[test]
    fn the_queue_is_bounded_and_idles_out_only_without_capture() {
        let queue = Queue::new();
        assert!(queue.activate());
        for utterance in 0..MAX_FINALS as u64 {
            assert_eq!(queue.push(job(JobKind::Final, Source::System, utterance)), Pushed::Queued);
        }
        assert_eq!(queue.push(job(JobKind::Final, Source::System, 99)), Pushed::DroppedOldest);
        while let Next::Job(_) = queue.next(Duration::ZERO) {
            queue.done();
        }
        assert!(!queue.close_if_idle(), "capture is still active");
        queue.deactivate();
        assert!(queue.close_if_idle());
        assert!(!queue.activate(), "a closed queue needs a new worker");
        assert!(matches!(queue.next(Duration::ZERO), Next::Closed));
    }

    #[test]
    fn waiting_for_idle_times_out_while_work_is_pending() {
        let queue = Queue::new();
        queue.activate();
        queue.push(job(JobKind::Final, Source::System, 1));
        assert!(!queue.wait_idle(Instant::now() + Duration::from_millis(20)));
        let Next::Job(_) = queue.next(Duration::ZERO) else { panic!() };
        queue.done();
        assert!(queue.wait_idle(Instant::now()));
    }

    #[test]
    fn tags_and_blank_markers_are_not_transcripts() {
        for text in ["[BLANK_AUDIO]", "(music)", "*laughs*", " ♪ ", "...", ""] {
            assert_eq!(clean_text(text), None, "{text:?}");
        }
        assert_eq!(clean_text(" Tell me about yourself. ").as_deref(), Some("Tell me about yourself."));
    }

    #[test]
    fn segment_timing_is_clamped_to_real_audio() {
        let segment = timed_segment("Hello".into(), 50, 900, 1_200).unwrap();
        assert_eq!((segment.start_ms, segment.end_ms), (500, 1_200));
        let padded = timed_segment("Hi".into(), 120, 150, 800).unwrap();
        assert_eq!((padded.start_ms, padded.end_ms), (800, 801));
    }
}
