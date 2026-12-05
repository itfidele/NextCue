//! Native capture and offline Whisper inference. Only `setup` accesses the network.
//!
//! Pipeline: capture callbacks → [`capture::Feed`] (16 kHz mono) → one listening
//! thread running a [`segmenter::Segmenter`] per source → [`worker`] (Whisper on
//! the GPU where available) → [`CoreEvent`]s for the UI.
pub mod capture;
pub mod models;
pub mod segmenter;
mod worker;

use crate::core::events::{CoreEvent, EventSink};
use crate::core::model::Source;
use capture::{now_ms, Capture, Feed};
use cpal::traits::{DeviceTrait, HostTrait};
use models::{whisper_file, ModelFile, SpeechModel, LEGACY_BASE, SILERO_VAD};
use segmenter::{EnergyDetector, Segment, Segmenter, SileroDetector, SpeechDetector};
use sha2::{Digest, Sha256};
use std::collections::{HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc, Arc, Mutex,
};
use std::thread;
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use worker::{Job, JobKind, Pushed, Queue};

#[derive(Clone, Debug)]
pub struct VoiceStatus {
    pub ready: bool,
    pub error: Option<String>,
    /// Running on the 0.1 full-precision model; a smaller, faster one is available.
    pub legacy: bool,
    pub vad: bool,
    pub model: ModelFile,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceSpec {
    pub source: Source,
    /// "default", "input:<index>:<name>", or "system" for macOS system audio.
    pub device: String,
}

#[derive(Clone, Debug)]
pub struct StartListening {
    pub session_id: String,
    pub language: String,
    pub model: SpeechModel,
    pub sources: Vec<SourceSpec>,
    pub live_captions: bool,
    /// Names and terms that bias recognition (role, company, technologies).
    pub prompt: String,
}

struct CaptureSession {
    stop: mpsc::Sender<()>,
    done: mpsc::Receiver<Result<(), String>>,
    thread: thread::JoinHandle<()>,
}

struct WorkerHandle {
    queue: Arc<Queue>,
    model: PathBuf,
    thread: thread::JoinHandle<()>,
}

pub struct VoiceService {
    model_dir: PathBuf,
    sink: EventSink,
    epoch: Arc<AtomicU64>,
    operation: Mutex<()>,
    capture: Mutex<Option<CaptureSession>>,
    worker: Mutex<Option<WorkerHandle>>,
    current_queue: Mutex<Option<Arc<Queue>>>,
    setup_running: AtomicBool,
    verified: Mutex<HashSet<&'static str>>,
}

struct ResetFlag<'a>(&'a AtomicBool);
impl Drop for ResetFlag<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl VoiceService {
    pub fn new(model_dir: PathBuf, sink: EventSink) -> Self {
        Self {
            model_dir,
            sink,
            epoch: Arc::new(AtomicU64::new(0)),
            operation: Mutex::new(()),
            capture: Mutex::new(None),
            worker: Mutex::new(None),
            current_queue: Mutex::new(None),
            setup_running: AtomicBool::new(false),
            verified: Mutex::new(HashSet::new()),
        }
    }

    fn check(&self, file: ModelFile) -> Result<PathBuf, String> {
        let path = self.model_dir.join(file.file);
        let metadata = std::fs::metadata(&path).map_err(|_| "missing".to_string())?;
        if metadata.len() != file.bytes {
            return Err("The local voice model is incomplete. Run transcription setup again.".into());
        }
        // Verify once per launch, then trust the file while its size matches.
        let mut verified = self.verified.lock().unwrap_or_else(|error| error.into_inner());
        if !verified.contains(file.file) {
            verify_file(&path, file.sha256)?;
            verified.insert(file.file);
        }
        Ok(path)
    }

    fn whisper_path(&self, model: SpeechModel, language: &str) -> Result<(PathBuf, bool), String> {
        let file = whisper_file(model, language);
        match self.check(file) {
            Ok(path) => Ok((path, false)),
            Err(error) => {
                // The 0.1 model is multilingual, so it serves any language for "Fast".
                if model == SpeechModel::Fast {
                    if let Ok(path) = self.check(LEGACY_BASE) {
                        return Ok((path, true));
                    }
                }
                if error == "missing" {
                    Err(format!(
                        "Set up transcription to download {} once ({} MB).",
                        file.description,
                        file.megabytes()
                    ))
                } else {
                    Err(error)
                }
            }
        }
    }

    fn vad_path(&self) -> Option<PathBuf> {
        self.check(SILERO_VAD).ok()
    }

    /// Hashes model files on first use; call off the UI thread.
    pub fn status(&self, model: SpeechModel, language: &str) -> VoiceStatus {
        let file = whisper_file(model, language);
        match self.whisper_path(model, language) {
            Ok((_, legacy)) => VoiceStatus {
                ready: true,
                error: None,
                legacy,
                vad: self.vad_path().is_some(),
                model: file,
            },
            Err(error) => VoiceStatus {
                ready: false,
                error: Some(error),
                legacy: false,
                vad: self.vad_path().is_some(),
                model: file,
            },
        }
    }

    fn progress(&self, progress: u8, status: impl Into<String>) {
        self.sink.send(CoreEvent::VoiceProgress {
            progress,
            status: status.into(),
        });
    }

    /// Download the chosen Whisper model and the voice-activity model.
    pub async fn setup(&self, model: SpeechModel, language: &str) -> Result<(), String> {
        if self
            .setup_running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err("Transcription setup is already running.".into());
        }
        let _reset = ResetFlag(&self.setup_running);
        let file = whisper_file(model, language);
        tokio::fs::create_dir_all(&self.model_dir)
            .await
            .map_err(|error| format!("Cannot create the voice model folder: {error}"))?;
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(1_800))
            .build()
            .map_err(|error| error.to_string())?;
        if self.check(SILERO_VAD).is_err() {
            self.progress(1, "Downloading voice detection (1 MB)");
            self.download(&client, SILERO_VAD, 0, 2).await?;
        }
        if self.check(file).is_err() {
            let label = format!("Downloading {} ({} MB)", file.description, file.megabytes());
            self.progress(2, label.clone());
            self.download(&client, file, 2, 97).await?;
            // The first load also compiles GPU shaders (~20 s once); later loads take ~60 ms.
            self.progress(98, "Preparing the GPU for transcription (first time only)");
            let path = self.model_dir.join(file.file);
            tokio::task::spawn_blocking(move || worker::load_context(&path).map(|_| ()))
                .await
                .map_err(|error| error.to_string())??;
        }
        self.progress(100, "Local transcription is ready");
        Ok(())
    }

    async fn download(
        &self,
        client: &reqwest::Client,
        file: ModelFile,
        from: u8,
        to: u8,
    ) -> Result<(), String> {
        let mut last_error = String::new();
        // Hugging Face occasionally serves an error page; one retry covers it.
        for _ in 0..2 {
            match self.download_once(client, file, from, to).await {
                Ok(()) => {
                    self.verified
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .insert(file.file);
                    return Ok(());
                }
                Err(error) => last_error = error,
            }
        }
        Err(last_error)
    }

    async fn download_once(
        &self,
        client: &reqwest::Client,
        file: ModelFile,
        from: u8,
        to: u8,
    ) -> Result<(), String> {
        let temporary = self.model_dir.join(format!("{}.download", file.file));
        let result = async {
            let mut response = client
                .get(file.url)
                .send()
                .await
                .map_err(|error| format!("Model download failed: {error}"))?
                .error_for_status()
                .map_err(|error| format!("Model download failed: {error}"))?;
            let mut output = tokio::fs::File::create(&temporary)
                .await
                .map_err(|error| error.to_string())?;
            let mut digest = Sha256::new();
            let mut bytes = 0_u64;
            let mut last = from;
            let label = format!("Downloading {} ({} MB)", file.description, file.megabytes());
            while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
                bytes += chunk.len() as u64;
                if bytes > file.bytes {
                    return Err("The model download exceeded its expected size.".to_string());
                }
                digest.update(&chunk);
                output.write_all(&chunk).await.map_err(|error| error.to_string())?;
                let percent = from + ((bytes * u64::from(to - from)) / file.bytes) as u8;
                if percent != last {
                    self.progress(percent, label.clone());
                    last = percent;
                }
            }
            output.flush().await.map_err(|error| error.to_string())?;
            output.sync_all().await.map_err(|error| error.to_string())?;
            drop(output);
            if bytes != file.bytes || format!("{:x}", digest.finalize()) != file.sha256 {
                return Err("The model failed its integrity check. Run setup again.".to_string());
            }
            tokio::fs::rename(&temporary, self.model_dir.join(file.file))
                .await
                .map_err(|error| error.to_string())
        }
        .await;
        if result.is_err() {
            let _ = tokio::fs::remove_file(&temporary).await;
        }
        result
    }

    pub fn list_devices(&self) -> Result<Vec<InputDevice>, String> {
        let host = cpal::default_host();
        let default_name = host.default_input_device().and_then(|device| device.name().ok());
        let mut inputs = vec![InputDevice {
            id: "default".into(),
            name: default_name
                .as_ref()
                .map(|name| format!("Default · {name}"))
                .unwrap_or_else(|| "Default microphone".into()),
            is_default: true,
        }];
        for (index, device) in host
            .input_devices()
            .map_err(|error| error.to_string())?
            .enumerate()
        {
            if let Ok(name) = device.name() {
                inputs.push(InputDevice {
                    // CPAL has no portable hardware IDs. The index disambiguates
                    // identical names; the name is re-checked when reopening.
                    id: format!("input:{index}:{name}"),
                    is_default: false,
                    name,
                });
            }
        }
        Ok(inputs)
    }

    pub fn start(&self, request: StartListening) -> Result<(), String> {
        validate_request(&request)?;
        let _operation = self.operation.lock().map_err(|error| error.to_string())?;
        let (model, _) = self.whisper_path(request.model, &request.language)?;
        // Cancel earlier inference before releasing an earlier capture session.
        let epoch = self.epoch.fetch_add(1, Ordering::AcqRel) + 1;
        self.stop_capture(Instant::now() + Duration::from_secs(15))?;
        let queue = self.ensure_worker(model)?;
        *self.current_queue.lock().map_err(|error| error.to_string())? = Some(queue.clone());
        let vad = self.vad_path();
        let (stop_tx, stop_rx) = mpsc::channel();
        let (started_tx, started_rx) = mpsc::sync_channel(1);
        let (done_tx, done_rx) = mpsc::channel();
        let current = self.epoch.clone();
        let sink = self.sink.clone();
        let session_id = request.session_id.clone();
        let handle = thread::Builder::new()
            .name("nextcue-listen".into())
            .spawn(move || {
                let result = listen(
                    request,
                    epoch,
                    current.clone(),
                    queue,
                    sink.clone(),
                    vad,
                    stop_rx,
                    started_tx,
                );
                if current.load(Ordering::Acquire) == epoch {
                    if let Err(error) = &result {
                        sink.send(CoreEvent::VoiceError {
                            session_id: session_id.clone(),
                            error: error.clone(),
                        });
                    }
                    sink.send(CoreEvent::VoiceStatus {
                        session_id,
                        listening: false,
                    });
                }
                let _ = done_tx.send(result);
            })
            .map_err(|error| format!("Cannot start audio capture: {error}"))?;
        match started_rx.recv_timeout(Duration::from_secs(15)) {
            Ok(Ok(())) => {
                *self.capture.lock().map_err(|error| error.to_string())? = Some(CaptureSession {
                    stop: stop_tx,
                    done: done_rx,
                    thread: handle,
                });
                Ok(())
            }
            Ok(Err(error)) => {
                let _ = handle.join();
                Err(error)
            }
            Err(_) => {
                let _ = self
                    .epoch
                    .compare_exchange(epoch, epoch + 1, Ordering::AcqRel, Ordering::Acquire);
                let _ = stop_tx.send(());
                // Do not block on a stalled native permission prompt.
                drop(handle);
                Err("Audio capture did not start. Check microphone and screen-recording permission, then try again.".into())
            }
        }
    }

    fn ensure_worker(&self, model: PathBuf) -> Result<Arc<Queue>, String> {
        let mut worker = self.worker.lock().map_err(|error| error.to_string())?;
        if let Some(existing) = worker.as_ref() {
            if existing.model == model && !existing.thread.is_finished() && existing.queue.activate() {
                return Ok(existing.queue.clone());
            }
            existing.queue.close();
        }
        let queue = Queue::new();
        queue.activate();
        let thread = worker::spawn(model.clone(), queue.clone(), self.epoch.clone(), self.sink.clone())?;
        *worker = Some(WorkerHandle {
            queue: queue.clone(),
            model,
            thread,
        });
        Ok(queue)
    }

    /// Stop capture, then wait until the last sentence has been transcribed.
    pub fn stop(&self) -> Result<(), String> {
        let _operation = self.operation.lock().map_err(|error| error.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(45);
        let result = self.stop_capture(deadline);
        let queue = self.current_queue.lock().map_err(|error| error.to_string())?.take();
        if let Some(queue) = queue {
            let finished = queue.wait_idle(deadline);
            queue.deactivate();
            if !finished {
                self.epoch.fetch_add(1, Ordering::AcqRel);
                return Err("Local transcription took too long to finish.".into());
            }
        }
        result
    }

    /// App exit: cancel queued inference immediately.
    pub fn shutdown(&self) {
        self.epoch.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut capture) = self.capture.lock() {
            if let Some(capture) = capture.take() {
                let _ = capture.stop.send(());
            }
        }
        if let Ok(worker) = self.worker.lock() {
            if let Some(worker) = worker.as_ref() {
                worker.queue.close();
            }
        }
    }

    fn stop_capture(&self, deadline: Instant) -> Result<(), String> {
        let capture = self.capture.lock().map_err(|error| error.to_string())?.take();
        if let Some(capture) = capture {
            let _ = capture.stop.send(());
            match capture
                .done
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(result) => {
                    capture
                        .thread
                        .join()
                        .map_err(|_| "Audio capture stopped unexpectedly.".to_string())?;
                    result?;
                }
                Err(_) => return Err("Audio capture took too long to stop. Restart listening.".into()),
            }
        }
        Ok(())
    }
}

impl Drop for VoiceService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn verify_file(path: &Path, expected: &str) -> Result<(), String> {
    let mut file = std::fs::File::open(path)
        .map_err(|error| format!("Cannot read the local voice model: {error}"))?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0_u8; 1024 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|error| format!("Cannot read the local voice model: {error}"))?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    if format!("{:x}", hash.finalize()) != expected {
        return Err("The local voice model is damaged. Run transcription setup again.".into());
    }
    Ok(())
}

pub fn validate_request(request: &StartListening) -> Result<(), String> {
    if request.session_id.is_empty() || request.session_id.len() > 128 {
        return Err("Choose a session before listening.".into());
    }
    if request.language.is_empty()
        || request.language.len() > 32
        || !request
            .language
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err("Choose a supported transcription language.".into());
    }
    if request.sources.is_empty() || request.sources.len() > 2 {
        return Err("Choose what NextCue should listen to.".into());
    }
    if request.sources.len() == 2 && request.sources[0].source == request.sources[1].source {
        return Err("Choose two different audio sources.".into());
    }
    if request.prompt.len() > 600 {
        return Err("The session vocabulary is too long.".into());
    }
    for spec in &request.sources {
        if spec.device.len() > 512 {
            return Err("Choose a valid audio input.".into());
        }
        match spec.source {
            Source::Typed => return Err("Typed text is not an audio source.".into()),
            Source::System if spec.device.trim().is_empty() || spec.device == "default" => {
                return Err(if cfg!(target_os = "macos") {
                    "Choose the audio NextCue should hear from the call in Settings.".into()
                } else {
                    "Route call audio to a loopback or virtual input, then choose it under Their audio in Settings.".into()
                });
            }
            Source::Microphone if capture::is_mac_system(&spec.device) => {
                return Err("Choose a microphone for your voice.".into());
            }
            _ => {}
        }
    }
    Ok(())
}

struct Live {
    spec: SourceSpec,
    feed: Arc<Feed>,
    capture: Option<Capture>,
    segmenter: Segmenter,
    warned_silent: bool,
}

/// Speech intervals of the other side, used to drop microphone echo.
#[derive(Default)]
struct EchoGuard {
    intervals: VecDeque<(u64, u64)>,
    since: Option<u64>,
}

impl EchoGuard {
    fn started(&mut self, at: u64) {
        self.since = Some(at);
    }

    fn ended(&mut self, at: u64) {
        if let Some(since) = self.since.take() {
            self.intervals.push_back((since, at));
            if self.intervals.len() > 32 {
                self.intervals.pop_front();
            }
        }
    }

    /// Fraction of `[start, end]` during which the other side was speaking.
    fn overlap(&self, start: u64, end: u64, now: u64) -> f32 {
        if end <= start {
            return 0.0;
        }
        let ongoing = self.since.map(|since| (since, now));
        let covered: u64 = self
            .intervals
            .iter()
            .copied()
            .chain(ongoing)
            .map(|(a, b)| b.min(end).saturating_sub(a.max(start)))
            .sum();
        (covered as f32 / (end - start) as f32).min(1.0)
    }
}

#[allow(clippy::too_many_arguments)]
fn listen(
    request: StartListening,
    epoch: u64,
    current: Arc<AtomicU64>,
    queue: Arc<Queue>,
    sink: EventSink,
    vad: Option<PathBuf>,
    stop: mpsc::Receiver<()>,
    started: mpsc::SyncSender<Result<(), String>>,
) -> Result<(), String> {
    let prompt: Arc<str> = Arc::from(request.prompt.as_str());
    let mut lives = Vec::new();
    let mut failures = Vec::new();
    let mut basic_detection = false;
    for spec in &request.sources {
        let feed = Arc::new(Feed::new(48_000));
        match capture::open(&spec.device, &feed) {
            Ok(capture) => {
                let detector: Box<dyn SpeechDetector> =
                    match vad.as_deref().map(SileroDetector::new) {
                        Some(Ok(detector)) => Box::new(detector),
                        _ => {
                            basic_detection = true;
                            Box::new(EnergyDetector::default())
                        }
                    };
                lives.push(Live {
                    spec: spec.clone(),
                    feed,
                    capture: Some(capture),
                    segmenter: Segmenter::new(detector, request.live_captions),
                    warned_silent: false,
                });
            }
            Err(error) => failures.push(error),
        }
    }
    if lives.is_empty() {
        let error = failures.join(" ");
        let _ = started.send(Err(error.clone()));
        return Err(error);
    }
    let cancelled =
        current.load(Ordering::Acquire) != epoch || stop.try_recv() != Err(mpsc::TryRecvError::Empty);
    if cancelled {
        for live in &mut lives {
            if let Some(capture) = live.capture.take() {
                let _ = capture.stop();
            }
        }
        let _ = started.send(Err("Audio startup was cancelled.".into()));
        return Ok(());
    }
    let _ = started.send(Ok(()));
    let session_id = request.session_id.clone();
    sink.send(CoreEvent::VoiceStatus {
        session_id: session_id.clone(),
        listening: true,
    });
    for failure in failures {
        sink.send(CoreEvent::VoiceError {
            session_id: session_id.clone(),
            error: format!("One audio source could not start: {failure}"),
        });
    }
    if basic_detection {
        sink.send(CoreEvent::VoiceNotice {
            session_id: session_id.clone(),
            message: "Using basic voice detection. Run transcription setup to add the Silero detector."
                .into(),
        });
    }
    let both = lives.len() == 2;
    let mut echo = EchoGuard::default();
    let mut last_level = Instant::now();
    let make_job = |kind, source, utterance, samples, start_ms, duration_ms| Job {
        kind,
        epoch,
        session_id: session_id.clone(),
        language: request.language.clone(),
        prompt: prompt.clone(),
        source,
        utterance,
        samples,
        start_ms,
        duration_ms,
    };
    let handle = |source: Source, segment: Segment, echo: &mut EchoGuard| match segment {
        Segment::SpeechStarted => {
            if source == Source::System {
                echo.started(now_ms());
            }
            sink.send(CoreEvent::Speech {
                session_id: session_id.clone(),
                source,
                speaking: true,
            });
        }
        Segment::SpeechEnded => {
            if source == Source::System {
                echo.ended(now_ms());
            }
            sink.send(CoreEvent::Speech {
                session_id: session_id.clone(),
                source,
                speaking: false,
            });
        }
        Segment::Partial {
            utterance,
            samples,
            start_ms,
        } => {
            let duration = (samples.len() as u64 * 1_000) / segmenter::RATE as u64;
            queue.push(make_job(JobKind::Partial, source, utterance, samples, start_ms, duration));
        }
        Segment::Final {
            utterance,
            samples,
            start_ms,
            duration_ms,
        } => {
            // Speakers leaking the other side into the microphone would otherwise be
            // transcribed twice, the second time as "You".
            if both
                && source == Source::Microphone
                && echo.overlap(start_ms, start_ms + duration_ms, now_ms()) >= 0.6
            {
                sink.send(CoreEvent::Partial {
                    session_id: session_id.clone(),
                    source,
                    text: String::new(),
                });
                return;
            }
            let job = make_job(JobKind::Final, source, utterance, samples, start_ms, duration_ms);
            if queue.push(job) == Pushed::DroppedOldest {
                sink.send(CoreEvent::VoiceError {
                    session_id: session_id.clone(),
                    error: "Transcription is falling behind, so a short segment was skipped. Try the Fast speech model.".into(),
                });
            }
        }
    };
    let mut result = Ok(());
    while let Err(mpsc::RecvTimeoutError::Timeout) = stop.recv_timeout(Duration::from_millis(50)) {
        if current.load(Ordering::Acquire) != epoch {
            break;
        }
        for live in &mut lives {
            if let Some((time, samples)) = live.feed.drain() {
                for segment in live.segmenter.push(&samples, time) {
                    handle(live.spec.source, segment, &mut echo);
                }
            }
        }
        if last_level.elapsed() >= Duration::from_millis(150) {
            last_level = Instant::now();
            for live in &lives {
                sink.send(CoreEvent::VoiceLevel {
                    session_id: session_id.clone(),
                    source: live.spec.source,
                    level: live.feed.take_level(),
                });
            }
        }
        let now = now_ms();
        let mut all_down = true;
        for live in &mut lives {
            let silent_for = now.saturating_sub(live.feed.last_packet.load(Ordering::Acquire));
            let failed = live.feed.failed.load(Ordering::Acquire);
            if !failed && silent_for < 15_000 {
                all_down = false;
            }
            if (failed || silent_for > 10_000) && !live.warned_silent {
                live.warned_silent = true;
                let message = match live.spec.source {
                    Source::System => "No audio is arriving from the call. Play some call audio; if it stays silent, check Screen & System Audio Recording permission or your loopback device.",
                    _ => "No audio is arriving from your microphone. Check the input device and microphone permission.",
                };
                sink.send(CoreEvent::VoiceError {
                    session_id: session_id.clone(),
                    error: message.into(),
                });
            }
        }
        if all_down && lives.iter().all(|live| live.warned_silent) {
            result = Err("Listening stopped because no audio is arriving.".into());
            break;
        }
    }
    // Streams are owned and torn down by this thread (CPAL streams are not Send everywhere).
    for live in &mut lives {
        if let Some(capture) = live.capture.take() {
            if let Err(error) = capture.stop() {
                result = result.and(Err(error));
            }
        }
    }
    if current.load(Ordering::Acquire) == epoch {
        for live in &mut lives {
            if let Some((time, samples)) = live.feed.drain() {
                for segment in live.segmenter.push(&samples, time) {
                    handle(live.spec.source, segment, &mut echo);
                }
            }
            for segment in live.segmenter.flush() {
                handle(live.spec.source, segment, &mut echo);
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(sources: Vec<SourceSpec>) -> StartListening {
        StartListening {
            session_id: "session".into(),
            language: "en".into(),
            model: SpeechModel::Fast,
            sources,
            live_captions: true,
            prompt: String::new(),
        }
    }

    #[test]
    fn requests_need_distinct_valid_sources() {
        let mic = SourceSpec {
            source: Source::Microphone,
            device: "default".into(),
        };
        let system = SourceSpec {
            source: Source::System,
            device: "input:3:BlackHole 2ch".into(),
        };
        assert!(validate_request(&request(vec![mic.clone(), system.clone()])).is_ok());
        assert!(validate_request(&request(vec![mic.clone(), mic.clone()])).is_err());
        assert!(validate_request(&request(vec![])).is_err());
        let unrouted = SourceSpec {
            source: Source::System,
            device: String::new(),
        };
        assert!(validate_request(&request(vec![unrouted])).is_err());
        let typed = SourceSpec {
            source: Source::Typed,
            device: "default".into(),
        };
        assert!(validate_request(&request(vec![typed])).is_err());
        let mut bad_language = request(vec![mic]);
        bad_language.language = "en; rm".into();
        assert!(validate_request(&bad_language).is_err());
    }

    #[test]
    fn microphone_echo_of_the_other_side_is_detected_by_overlap() {
        let mut guard = EchoGuard::default();
        guard.started(1_000);
        guard.ended(3_000);
        assert!(guard.overlap(1_200, 2_800, 4_000) > 0.99);
        assert!(guard.overlap(3_500, 4_500, 5_000) < 0.01);
        assert!((guard.overlap(2_000, 4_000, 5_000) - 0.5).abs() < 0.01);
        guard.started(6_000);
        // Ongoing speech counts up to "now".
        assert!(guard.overlap(6_000, 7_000, 7_000) > 0.99);
    }

    #[test]
    fn missing_and_damaged_models_are_not_ready() {
        let directory = std::env::temp_dir().join(format!("nextcue-voice-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let service = VoiceService::new(directory.clone(), EventSink::discard());
        let status = service.status(SpeechModel::Fast, "en");
        assert!(!status.ready);
        assert!(status.error.unwrap().contains("57 MB"));
        std::fs::write(directory.join(whisper_file(SpeechModel::Fast, "en").file), b"broken").unwrap();
        assert!(service.status(SpeechModel::Fast, "en").error.unwrap().contains("incomplete"));
        std::fs::remove_dir_all(directory).unwrap();
    }

    /// Run with NEXTCUE_TEST_MODELS=<dir containing ggml-base.en-q5_1.bin and the Silero model>
    /// and NEXTCUE_TEST_WAV=<16 kHz mono speech recording>.
    #[test]
    #[ignore]
    fn real_offline_pipeline_transcribes_a_recording() {
        let models = PathBuf::from(std::env::var("NEXTCUE_TEST_MODELS").unwrap());
        let mut reader = hound::WavReader::open(std::env::var("NEXTCUE_TEST_WAV").unwrap()).unwrap();
        assert_eq!(reader.spec().sample_rate, segmenter::RATE as u32);
        let samples: Vec<f32> = match reader.spec().sample_format {
            hound::SampleFormat::Float => reader.samples::<f32>().map(Result::unwrap).collect(),
            hound::SampleFormat::Int => reader
                .samples::<i16>()
                .map(|sample| sample.unwrap() as f32 / i16::MAX as f32)
                .collect(),
        };
        let detector = SileroDetector::new(&models.join(SILERO_VAD.file)).unwrap();
        let mut segmenter = Segmenter::new(Box::new(detector), true);
        let mut segments = Vec::new();
        for (index, chunk) in samples.chunks(800).enumerate() {
            segments.extend(segmenter.push(chunk, index as u64 * 50));
        }
        let mut tail = vec![0.0; segmenter::RATE];
        tail.truncate(segmenter::RATE);
        segments.extend(segmenter.push(&tail, samples.len() as u64 / 16));
        segments.extend(segmenter.flush());
        let finals: Vec<_> = segments
            .into_iter()
            .filter_map(|segment| match segment {
                Segment::Final {
                    utterance,
                    samples,
                    start_ms,
                    duration_ms,
                } => Some((utterance, samples, start_ms, duration_ms)),
                _ => None,
            })
            .collect();
        assert!(!finals.is_empty(), "Silero found no speech");
        let (sink, receiver) = EventSink::channel();
        let queue = Queue::new();
        queue.activate();
        let epoch = Arc::new(AtomicU64::new(1));
        let started = Instant::now();
        let handle = worker::spawn(
            models.join(whisper_file(SpeechModel::Fast, "en").file),
            queue.clone(),
            epoch,
            sink,
        )
        .unwrap();
        let loaded = started.elapsed();
        let count = finals.len();
        let decode_started = Instant::now();
        for (utterance, samples, start_ms, duration_ms) in finals {
            queue.push(Job {
                kind: JobKind::Final,
                epoch: 1,
                session_id: "s".into(),
                language: "en".into(),
                prompt: Arc::from(""),
                source: Source::System,
                utterance,
                samples,
                start_ms,
                duration_ms,
            });
        }
        assert!(queue.wait_idle(Instant::now() + Duration::from_secs(120)));
        let decoded = decode_started.elapsed();
        let mut text = String::new();
        while let Ok(event) = receiver.try_recv() {
            if let CoreEvent::Utterance { segments, .. } = event {
                for segment in segments {
                    text.push_str(&segment.text);
                    text.push(' ');
                }
            }
        }
        eprintln!("load {loaded:?}; {count} utterances decoded in {decoded:?}: {text}");
        assert!(text.split_whitespace().count() > 3, "{text}");
        queue.deactivate();
        queue.close();
        handle.join().unwrap();
    }
}
