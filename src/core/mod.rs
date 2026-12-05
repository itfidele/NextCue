//! Everything below the UI: audio, transcription, answer providers, and storage.
//! Services run on a small Tokio runtime and report to the UI through [`events`].
pub mod anthropic;
pub mod browser;
pub mod chatgpt;
pub mod claude;
pub mod context;
pub mod events;
pub mod jev;
pub mod meeting;
pub mod model;
pub mod ollama;
pub mod question;
pub mod store;
pub mod voice;

use anthropic::AnthropicService;
use browser::{BrowserHost, BrowserService};
use chatgpt::ChatgptService;
use claude::ClaudeService;
use events::{CoreEvent, EventSink};
use jev::JevService;
use model::AnswerProvider;
use ollama::{ChatRequest, ChatResult, OllamaService};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use store::Store;
use voice::VoiceService;

/// Matches the identifier NextCue 0.1 used, so existing data and saved credentials carry over.
pub const APP_IDENTIFIER: &str = "com.nextcue.desktop";

pub fn data_directory() -> Result<PathBuf, String> {
    match std::env::var_os("NEXTCUE_DATA_DIR") {
        Some(path) if !path.is_empty() => {
            let path = PathBuf::from(path);
            if !path.is_absolute() {
                return Err("NEXTCUE_DATA_DIR must be an absolute path.".into());
            }
            Ok(path)
        }
        _ => dirs::data_dir()
            .map(|directory| directory.join(APP_IDENTIFIER))
            .ok_or_else(|| "Cannot find the application data folder.".to_string()),
    }
}

pub struct Core {
    runtime: tokio::runtime::Runtime,
    pub data_dir: PathBuf,
    pub store: Store,
    pub ollama: OllamaService,
    pub chatgpt: ChatgptService,
    pub claude: ClaudeService,
    pub anthropic: AnthropicService,
    pub jev: JevService,
    pub voice: Arc<VoiceService>,
    pub browser: BrowserService,
    pub sink: EventSink,
    meeting_detection: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
}

impl Core {
    pub fn new() -> Result<(Arc<Self>, async_channel::Receiver<CoreEvent>), String> {
        let data_dir = data_directory()?;
        std::fs::create_dir_all(&data_dir)
            .map_err(|error| format!("Cannot create the data folder: {error}"))?;
        // Two workers are plenty: the work is network I/O and process supervision.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("nextcue-io")
            .enable_all()
            .build()
            .map_err(|error| format!("Cannot start background services: {error}"))?;
        let (sink, receiver) = EventSink::channel();
        let core = Self {
            store: Store::new(data_dir.clone()),
            ollama: OllamaService::new()?,
            chatgpt: ChatgptService::new(data_dir.clone(), APP_IDENTIFIER.to_string())?,
            claude: ClaudeService::new(data_dir.join("claude-workspace")),
            anthropic: AnthropicService::new(APP_IDENTIFIER)?,
            jev: JevService::new(APP_IDENTIFIER)?,
            voice: Arc::new(VoiceService::new(data_dir.join("models"), sink.clone())),
            browser: BrowserService::new(data_dir.clone()),
            sink,
            meeting_detection: Arc::new(AtomicBool::new(false)),
            stopped: Arc::new(AtomicBool::new(false)),
            data_dir,
            runtime,
        };
        Ok((Arc::new(core), receiver))
    }

    pub fn handle(&self) -> tokio::runtime::Handle {
        self.runtime.handle().clone()
    }

    /// Run a future on the service runtime. The handle can be awaited from the UI executor.
    pub fn spawn<F>(&self, future: F) -> tokio::task::JoinHandle<F::Output>
    where
        F: std::future::Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.runtime.spawn(future)
    }

    /// Run blocking work (audio device setup, file hashing) off the UI thread.
    pub fn spawn_blocking<F, R>(&self, work: F) -> tokio::task::JoinHandle<R>
    where
        F: FnOnce() -> R + Send + 'static,
        R: Send + 'static,
    {
        self.runtime.spawn_blocking(work)
    }

    /// Stream an answer from the chosen provider; tokens arrive as [`CoreEvent::Token`].
    pub async fn chat(
        self: Arc<Self>,
        provider: AnswerProvider,
        ollama_url: String,
        request: ChatRequest,
    ) -> Result<ChatResult, String> {
        context::validate_request(&request)?;
        let sink = self.sink.clone();
        let on_token = move |event: ollama::TokenEvent| {
            sink.send(CoreEvent::Token {
                request_id: event.request_id,
                token: event.token,
            })
        };
        match provider {
            AnswerProvider::Local => self.ollama.chat(&ollama_url, request, on_token).await,
            AnswerProvider::Chatgpt => self.chatgpt.chat(request, on_token).await,
            AnswerProvider::Claude => self.claude.chat(request, on_token).await,
            AnswerProvider::Anthropic => self.anthropic.chat(request, on_token).await,
        }
    }

    /// A provider may change while a response runs, so cancel by ID everywhere.
    pub fn cancel_chat(&self, request_id: &str) {
        let _ = self.ollama.cancel(request_id);
        let _ = self.chatgpt.cancel(request_id);
        let _ = self.claude.cancel(request_id);
        let _ = self.anthropic.cancel(request_id);
    }

    /// Meeting detection is opt-in; while it is off, nothing is polled or served.
    pub fn set_meeting_detection(self: &Arc<Self>, enabled: bool) {
        let was = self.meeting_detection.swap(enabled, Ordering::AcqRel);
        if enabled {
            let enabled_flag = self.meeting_detection.clone();
            let sink = self.sink.clone();
            self.browser.initialize(BrowserHost {
                runtime: self.handle(),
                keychain_service: APP_IDENTIFIER.to_string(),
                enabled: Arc::new(move || enabled_flag.load(Ordering::Acquire)),
                on_hint: Arc::new(move |hint| sink.send(CoreEvent::MeetingHint(hint))),
            });
        }
        if enabled && !was {
            let flag = self.meeting_detection.clone();
            let stopped = self.stopped.clone();
            let sink = self.sink.clone();
            self.runtime.spawn(async move {
                let mut detector = meeting::MeetingDetector::new();
                let mut interval = tokio::time::interval(std::time::Duration::from_secs(8));
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                while flag.load(Ordering::Acquire) && !stopped.load(Ordering::Acquire) {
                    interval.tick().await;
                    let enabled = flag.load(Ordering::Acquire);
                    if let Some(hint) = detector.poll(enabled).await {
                        // Disabling detection during a bounded OS query takes effect first.
                        if flag.load(Ordering::Acquire) {
                            sink.send(CoreEvent::MeetingHint(hint));
                        }
                    }
                }
            });
        }
    }

    pub fn shutdown(&self) {
        self.stopped.store(true, Ordering::Release);
        self.meeting_detection.store(false, Ordering::Release);
        self.ollama.shutdown();
        self.chatgpt.shutdown();
        self.claude.shutdown();
        self.anthropic.shutdown();
        self.browser.shutdown();
        self.voice.shutdown();
    }
}
