//! Application state and behavior shared by every window.
use crate::core::browser::BrowserConnection;
use crate::core::chatgpt::ChatgptStatus;
use crate::core::claude::ClaudeStatus;
use crate::core::events::CoreEvent;
use crate::core::meeting::MeetingHint;
use crate::core::model::{
    validate_settings, Answer, AnswerProvider, AssistanceMode, CaptureMode, MeetingAction, Session,
    SessionMode, SessionStatus, Settings, Source, TranscriptEntry, MAX_ANSWERS,
    MAX_TRANSCRIPT_ENTRIES,
};
use crate::core::ollama::{ChatRequest, ChatResult};
use crate::core::question::{Decision, TurnTracker};
use crate::core::store::Loaded;
use crate::core::voice::models::SpeechModel;
use crate::core::voice::{InputDevice, SourceSpec, StartListening, VoiceStatus};
use crate::core::Core;
use crate::platform::hotkeys::{HotkeyAction, HotkeyStatus};
use crate::platform::tray::TrayAction;
use gpui_kit::component::text::TextViewState;
use gpui_kit::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64)
}

pub fn uid() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Home,
    NewSession(SessionMode),
    Live,
    Library,
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Answer,
    Summary,
}

pub struct Generation {
    pub id: String,
    pub session_id: String,
    pub question: String,
    pub kind: Kind,
    pub auto: bool,
    pub started: Instant,
    pub first_token: Option<Duration>,
    pub text: String,
    _task: Task<()>,
}

#[derive(Clone)]
pub struct Notice {
    pub id: u64,
    pub text: SharedString,
    pub error: bool,
}

#[derive(Clone, Default)]
pub struct OllamaInfo {
    pub checked: bool,
    pub running: bool,
    pub models: Vec<String>,
    pub error: Option<String>,
}

/// Window-level requests handled by the window manager.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelEvent {
    ShowMain,
    Hide,
    ToggleVisibility,
    SetOverlay(bool),
    ToggleOverlay,
    Quit,
}

pub struct AppModel {
    pub core: Arc<Core>,
    pub settings: Settings,
    pub sessions: Vec<Session>,
    pub selected: Option<String>,
    pub page: Page,

    pub ollama: OllamaInfo,
    pub voice: Option<VoiceStatus>,
    pub voice_progress: Option<(u8, String)>,
    pub setup_running: bool,
    pub chatgpt: Option<ChatgptStatus>,
    pub chatgpt_busy: bool,
    pub claude: Option<ClaudeStatus>,
    pub anthropic_configured: bool,
    pub jev_configured: bool,
    pub devices: Vec<InputDevice>,
    pub hotkeys: HotkeyStatus,
    pub tray_available: bool,
    pub browser: Option<BrowserConnection>,

    pub listening: bool,
    pub listening_session: Option<String>,
    pub audio_busy: bool,
    pub listen_started: Option<Instant>,
    pub partials: HashMap<Source, String>,
    pub speaking: HashMap<Source, bool>,
    pub levels: HashMap<Source, f32>,
    pub detector_basic: bool,
    tracker: TurnTracker,

    pub generation: Option<Generation>,
    pub stream_view: Entity<TextViewState>,
    pub answer_index: Option<usize>,
    pub showing_notes: bool,
    pub insight: Option<String>,
    notes_watermark: HashMap<String, usize>,

    dirty_sessions: HashSet<String>,
    settings_dirty: bool,
    save_task: Option<Task<()>>,

    pub notices: Vec<Notice>,
    next_notice: u64,
    pub meeting_hint: Option<MeetingHint>,
    pub overlay_open: bool,
    _timers: Vec<Task<()>>,
}

impl EventEmitter<ModelEvent> for AppModel {}

fn format_transcript(session: &Session, entries: &[TranscriptEntry]) -> String {
    entries
        .iter()
        .map(|entry| {
            let timestamp = match (session.mode, entry.start_ms, session.media_started_at) {
                (SessionMode::Video, Some(start), Some(origin)) => {
                    format!("[{}] ", media_time(session, start, origin))
                }
                _ => String::new(),
            };
            format!(
                "{timestamp}{}: {}",
                entry.source.speaker_label(session.mode),
                entry.text
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn media_time(session: &Session, start_ms: u64, origin_ms: u64) -> String {
    let offset = session.media_offset_seconds.unwrap_or_default();
    let seconds = (start_ms.saturating_sub(origin_ms) as f64 / 1000.0 + offset).max(0.0) as u64;
    if seconds >= 3600 {
        format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

/// Names and technical terms that help Whisper spell what the session is about.
pub fn vocabulary(session: &Session) -> String {
    let mut terms: Vec<String> = Vec::new();
    for field in [&session.title, &session.company, &session.role] {
        let field = field.trim();
        if !field.is_empty() {
            terms.push(field.to_string());
        }
    }
    let mut seen = HashSet::new();
    for word in session
        .context
        .split(|c: char| c.is_whitespace() || ",;:()[]{}\"'".contains(c))
    {
        let word = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '+' && c != '#');
        let technical = word.len() >= 2
            && word.len() <= 24
            && word.chars().skip(1).any(|c| c.is_uppercase() || c.is_ascii_digit())
            || (word.len() >= 3
                && word.chars().next().is_some_and(char::is_uppercase)
                && word.chars().all(|c| c.is_alphanumeric() || "+#.-".contains(c)));
        if technical && seen.insert(word.to_lowercase()) {
            terms.push(word.to_string());
        }
        if terms.len() >= 40 {
            break;
        }
    }
    let mut prompt = terms.join(", ");
    if prompt.len() > 400 {
        let mut cut = 400;
        while !prompt.is_char_boundary(cut) {
            cut -= 1;
        }
        prompt.truncate(cut);
    }
    prompt
}

impl AppModel {
    pub fn new(core: Arc<Core>, loaded: Loaded, cx: &mut Context<Self>) -> Self {
        let stream_view = cx.new(|cx| TextViewState::markdown("", cx).selectable(true));
        let mut model = Self {
            core,
            settings: loaded.settings,
            sessions: loaded.sessions,
            selected: None,
            page: Page::Home,
            ollama: OllamaInfo::default(),
            voice: None,
            voice_progress: None,
            setup_running: false,
            chatgpt: None,
            chatgpt_busy: false,
            claude: None,
            anthropic_configured: false,
            jev_configured: false,
            devices: Vec::new(),
            hotkeys: HotkeyStatus::default(),
            tray_available: false,
            browser: None,
            listening: false,
            listening_session: None,
            audio_busy: false,
            listen_started: None,
            partials: HashMap::new(),
            speaking: HashMap::new(),
            levels: HashMap::new(),
            detector_basic: false,
            tracker: TurnTracker::default(),
            generation: None,
            stream_view,
            answer_index: None,
            showing_notes: false,
            insight: None,
            notes_watermark: HashMap::new(),
            dirty_sessions: HashSet::new(),
            settings_dirty: false,
            save_task: None,
            notices: Vec::new(),
            next_notice: 0,
            meeting_hint: None,
            overlay_open: false,
            _timers: Vec::new(),
        };
        for warning in loaded.warnings {
            model.notify(warning, true);
        }
        // Meeting and video notes refresh about once a minute while listening.
        let notes = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(60)).await;
            if this.update(cx, |model, cx| model.refresh_notes(cx)).is_err() {
                break;
            }
        });
        // Keep the elapsed-time label current without rendering every frame.
        let clock = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let alive = this.update(cx, |model, cx| {
                if model.listening {
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
        });
        model._timers = vec![notes, clock];
        model.core.set_meeting_detection(model.settings.meeting_detection);
        model.refresh_status(cx);
        model
    }

    // ---- Lookup ----------------------------------------------------------------

    pub fn session(&self, id: &str) -> Option<&Session> {
        self.sessions.iter().find(|session| session.id == id)
    }

    pub fn selected_session(&self) -> Option<&Session> {
        self.selected.as_deref().and_then(|id| self.session(id))
    }

    pub fn is_listening_to(&self, id: &str) -> bool {
        self.listening && self.listening_session.as_deref() == Some(id)
    }

    pub fn auto_answers(&self, session: &Session) -> bool {
        self.settings.auto_answer
            && session.mode.answers_questions()
            && !matches!(session.assistance(), AssistanceMode::Notes | AssistanceMode::Subtitles)
    }

    pub fn provider_ready(&self) -> Result<(), String> {
        match self.settings.answer_provider {
            AnswerProvider::Local => {
                if !self.ollama.running {
                    return Err("Start Ollama in Settings, or choose another AI provider.".into());
                }
                if !self.ollama.models.contains(&self.settings.model) {
                    return Err(format!(
                        "Download the local model first: run `ollama pull {}`, or choose an installed model in Settings.",
                        self.settings.model
                    ));
                }
                Ok(())
            }
            AnswerProvider::Chatgpt => match &self.chatgpt {
                Some(status) if status.connected && status.plan_usage => {
                    if status.models.iter().any(|model| model.slug == self.settings.chatgpt_model) {
                        Ok(())
                    } else {
                        Err("Choose a ChatGPT model in Settings.".into())
                    }
                }
                _ => Err("Connect ChatGPT and enable plan usage in Settings.".into()),
            },
            AnswerProvider::Claude => match &self.claude {
                Some(status) if status.connected && status.subscription => Ok(()),
                _ => Err("Sign in to Claude Code with your Claude account, then check the connection in Settings.".into()),
            },
            AnswerProvider::Anthropic => {
                if self.anthropic_configured {
                    Ok(())
                } else {
                    Err("Add your Anthropic API key in Settings.".into())
                }
            }
        }
    }

    pub fn provider_label(&self) -> String {
        match self.settings.answer_provider {
            AnswerProvider::Local => format!("Ollama · {}", self.settings.model),
            AnswerProvider::Chatgpt => format!("ChatGPT · {}", self.settings.chatgpt_model),
            AnswerProvider::Claude => "Claude Code".into(),
            AnswerProvider::Anthropic => format!("Claude API · {}", self.settings.anthropic_model),
        }
    }

    // ---- Notices ------------------------------------------------------------------

    pub fn notify(&mut self, text: impl Into<String>, error: bool) {
        let text: String = text.into();
        if self.notices.iter().any(|notice| notice.text.as_ref() == text) {
            return;
        }
        self.next_notice += 1;
        self.notices.push(Notice {
            id: self.next_notice,
            text: text.into(),
            error,
        });
        if self.notices.len() > 4 {
            self.notices.remove(0);
        }
    }

    pub fn notify_timed(&mut self, text: impl Into<String>, error: bool, cx: &mut Context<Self>) {
        self.notify(text, error);
        let id = self.next_notice;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(7)).await;
            let _ = this.update(cx, |model, cx| model.dismiss(id, cx));
        })
        .detach();
        cx.notify();
    }

    pub fn dismiss(&mut self, id: u64, cx: &mut Context<Self>) {
        self.notices.retain(|notice| notice.id != id);
        cx.notify();
    }

    // ---- Navigation -----------------------------------------------------------

    pub fn navigate(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        if page == Page::Settings {
            self.refresh_status(cx);
        }
        cx.notify();
    }

    pub fn open_session(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.selected.as_deref() != Some(id) {
            if self.listening && self.listening_session.as_deref() != Some(id) {
                self.stop_listening(cx);
            }
            self.cancel_generation(cx);
            self.answer_index = None;
            self.insight = None;
            self.stream_view.update(cx, |view, cx| view.set_text("", cx));
        }
        self.selected = Some(id.to_string());
        self.showing_notes = self
            .session(id)
            .is_some_and(|session| session.mode == SessionMode::Video || session.assistance() == AssistanceMode::Notes);
        self.page = Page::Live;
        self.warm_model(cx);
        cx.notify();
    }

    // ---- Sessions ------------------------------------------------------------------

    pub fn create_session(&mut self, mut session: Session, cx: &mut Context<Self>) -> String {
        if self.sessions.len() >= crate::core::model::MAX_SESSIONS {
            self.notify_timed("You have 300 saved sessions. Delete or export older ones first.", true, cx);
            return String::new();
        }
        session.id = uid();
        session.created_at = now_ms();
        let id = session.id.clone();
        self.sessions.insert(0, session);
        self.mark_dirty(&id, cx);
        self.open_session(&id, cx);
        id
    }

    pub fn update_session(&mut self, id: &str, cx: &mut Context<Self>, change: impl FnOnce(&mut Session)) {
        if let Some(session) = self.sessions.iter_mut().find(|session| session.id == id) {
            change(session);
            self.mark_dirty(id, cx);
            cx.notify();
        }
    }

    pub fn delete_session(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.listening_session.as_deref() == Some(id) {
            self.stop_listening(cx);
        }
        if self.generation.as_ref().is_some_and(|generation| generation.session_id == id) {
            self.cancel_generation(cx);
        }
        self.sessions.retain(|session| session.id != id);
        self.dirty_sessions.remove(id);
        if self.selected.as_deref() == Some(id) {
            self.selected = None;
            if self.page == Page::Live {
                self.page = Page::Library;
            }
        }
        let store = self.core.store.clone();
        let id = id.to_string();
        let task = self.core.spawn_blocking(move || store.delete_session(&id));
        cx.spawn(async move |this, cx| {
            if let Ok(Err(error)) = task.await {
                let _ = this.update(cx, |model, cx| model.notify_timed(error, true, cx));
            }
        })
        .detach();
        cx.notify();
    }

    pub fn end_session(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.listening_session.as_deref() == Some(id) {
            self.stop_listening(cx);
        }
        self.update_session(id, cx, |session| session.status = SessionStatus::Ended);
    }

    // ---- Persistence ---------------------------------------------------------------

    fn mark_dirty(&mut self, id: &str, cx: &mut Context<Self>) {
        self.dirty_sessions.insert(id.to_string());
        self.schedule_save(cx);
    }

    pub fn update_settings(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Settings)) {
        let previous = self.settings.clone();
        change(&mut self.settings);
        if let Err(error) = validate_settings(&self.settings) {
            self.settings = previous;
            self.notify_timed(error, true, cx);
            return;
        }
        if previous.meeting_detection != self.settings.meeting_detection {
            self.core.set_meeting_detection(self.settings.meeting_detection);
        }
        if previous.speech_model != self.settings.speech_model || previous.language != self.settings.language {
            self.refresh_voice(cx);
        }
        if previous.answer_provider != self.settings.answer_provider || previous.model != self.settings.model {
            self.warm_model(cx);
        }
        self.settings_dirty = true;
        self.schedule_save(cx);
        cx.notify();
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        // One write per second at most, of only the sessions that changed.
        if self.save_task.is_some() {
            return;
        }
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let _ = this.update(cx, |model, cx| {
                model.save_task = None;
                model.flush_saves(false, cx);
            });
        }));
    }

    /// Write pending changes. `blocking` is used when quitting.
    pub fn flush_saves(&mut self, blocking: bool, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.dirty_sessions.drain().collect();
        let sessions: Vec<Session> = ids.iter().filter_map(|id| self.session(id).cloned()).collect();
        let settings = self.settings_dirty.then(|| self.settings.clone());
        self.settings_dirty = false;
        if sessions.is_empty() && settings.is_none() {
            return;
        }
        let store = self.core.store.clone();
        let write = move || -> Vec<String> {
            let mut errors = Vec::new();
            if let Some(settings) = settings {
                if let Err(error) = store.save_settings(&settings) {
                    errors.push(error);
                }
            }
            for session in sessions {
                if let Err(error) = store.save_session(&session) {
                    errors.push(error);
                }
            }
            errors
        };
        if blocking {
            for error in write() {
                eprintln!("NextCue could not save: {error}");
            }
            return;
        }
        let task = self.core.spawn_blocking(write);
        cx.spawn(async move |this, cx| {
            if let Ok(errors) = task.await {
                if let Some(error) = errors.into_iter().next() {
                    let _ = this.update(cx, |model, cx| {
                        model.notify_timed(format!("Changes could not be saved: {error}"), true, cx)
                    });
                }
            }
        })
        .detach();
    }

    // ---- Status ------------------------------------------------------------------------

    pub fn refresh_status(&mut self, cx: &mut Context<Self>) {
        self.refresh_ollama(cx);
        self.refresh_voice(cx);
        self.refresh_devices(cx);
        let core = self.core.clone();
        let task = self.core.spawn(async move {
            let claude = core.claude.status().await;
            let chatgpt = core.chatgpt.status(false).await;
            let anthropic = core.anthropic.configured().unwrap_or(false);
            let jev = core.jev.status().map(|status| status.configured).unwrap_or(false);
            (claude, chatgpt, anthropic, jev)
        });
        cx.spawn(async move |this, cx| {
            if let Ok((claude, chatgpt, anthropic, jev)) = task.await {
                let _ = this.update(cx, |model, cx| {
                    model.claude = Some(claude);
                    model.chatgpt = Some(chatgpt);
                    model.anthropic_configured = anthropic;
                    model.jev_configured = jev;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn refresh_ollama(&mut self, cx: &mut Context<Self>) {
        let core = self.core.clone();
        let url = self.settings.ollama_url.clone();
        let task = self.core.spawn(async move { core.ollama.status(&url).await });
        cx.spawn(async move |this, cx| {
            if let Ok(status) = task.await {
                let _ = this.update(cx, |model, cx| {
                    model.ollama = OllamaInfo {
                        checked: true,
                        running: status.ollama,
                        models: status.models.into_iter().map(|model| model.name).collect(),
                        error: status.error,
                    };
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn refresh_voice(&mut self, cx: &mut Context<Self>) {
        let voice = self.core.voice.clone();
        let model = self.settings.speech_model;
        let language = self.settings.language.clone();
        let task = self.core.spawn_blocking(move || voice.status(model, &language));
        cx.spawn(async move |this, cx| {
            if let Ok(status) = task.await {
                let _ = this.update(cx, |model, cx| {
                    model.voice = Some(status);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn refresh_devices(&mut self, cx: &mut Context<Self>) {
        let voice = self.core.voice.clone();
        let task = self.core.spawn_blocking(move || voice.list_devices());
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(devices)) = task.await {
                let _ = this.update(cx, |model, cx| {
                    model.devices = devices;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn start_ollama(&mut self, cx: &mut Context<Self>) {
        let core = self.core.clone();
        let url = self.settings.ollama_url.clone();
        let task = self.core.spawn(async move { core.ollama.start(&url).await });
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|error| error.to_string()).and_then(|result| result);
            let _ = this.update(cx, |model, cx| {
                match result {
                    Ok(()) => model.notify_timed("Ollama is running.", false, cx),
                    Err(error) => model.notify_timed(error, true, cx),
                }
                model.refresh_ollama(cx);
            });
        })
        .detach();
    }

    /// Load the local model before the first question so its load time is never on the critical path.
    pub fn warm_model(&mut self, cx: &mut Context<Self>) {
        if self.settings.answer_provider != AnswerProvider::Local || !self.ollama.running {
            return;
        }
        let core = self.core.clone();
        let url = self.settings.ollama_url.clone();
        let model = self.settings.model.clone();
        let _ = cx;
        drop(self.core.spawn(async move {
            let _ = core.ollama.warm(&url, &model).await;
        }));
    }

    pub fn setup_voice(&mut self, cx: &mut Context<Self>) {
        if self.setup_running {
            return;
        }
        self.setup_running = true;
        self.voice_progress = Some((0, "Preparing download".into()));
        let core = self.core.clone();
        let model = self.settings.speech_model;
        let language = self.settings.language.clone();
        let task = self.core.spawn(async move { core.voice.setup(model, &language).await });
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|error| error.to_string()).and_then(|result| result);
            let _ = this.update(cx, |model, cx| {
                model.setup_running = false;
                model.voice_progress = None;
                match result {
                    Ok(()) => model.notify_timed("Local transcription is ready.", false, cx),
                    Err(error) => model.notify_timed(error, true, cx),
                }
                model.refresh_voice(cx);
            });
        })
        .detach();
        cx.notify();
    }

    // ---- Listening ------------------------------------------------------------------

    pub fn toggle_listening(&mut self, cx: &mut Context<Self>) {
        if self.audio_busy {
            return;
        }
        if self.listening {
            self.stop_listening(cx);
        } else if let Some(id) = self.selected.clone() {
            self.start_listening(&id, cx);
        }
    }

    fn sources_for(&self, session: &Session) -> Result<(Vec<SourceSpec>, Option<String>), String> {
        let mac = cfg!(target_os = "macos");
        let system_device = if mac {
            "system".to_string()
        } else {
            self.settings.system_device.clone()
        };
        let system = SourceSpec {
            source: Source::System,
            device: system_device.clone(),
        };
        let mic = SourceSpec {
            source: Source::Microphone,
            device: self.settings.input_device.clone(),
        };
        let unrouted = !mac && system_device.trim().is_empty();
        if session.mode == SessionMode::Video {
            if unrouted {
                return Err("Route browser audio to a loopback or virtual input, then choose it under Their audio in Settings.".into());
            }
            return Ok((vec![system], None));
        }
        match self.settings.capture() {
            CaptureMode::Microphone => Ok((vec![mic], None)),
            CaptureMode::System if unrouted => Err(
                "Route call audio to a loopback or virtual input, then choose it under Their audio in Settings.".into(),
            ),
            CaptureMode::System => Ok((vec![system], None)),
            CaptureMode::Both if unrouted => Ok((
                vec![mic],
                Some("Listening to your microphone only. Choose a loopback input under Their audio in Settings to hear the call.".into()),
            )),
            CaptureMode::Both => Ok((vec![system, mic], None)),
        }
    }

    pub fn start_listening(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.audio_busy || self.is_listening_to(id) {
            return;
        }
        if !self.voice.as_ref().is_some_and(|status| status.ready) {
            self.notify_timed("Set up local transcription in Settings first.", true, cx);
            self.navigate(Page::Settings, cx);
            return;
        }
        let Some(session) = self.session(id).cloned() else {
            return;
        };
        let (sources, notice) = match self.sources_for(&session) {
            Ok(value) => value,
            Err(error) => {
                self.notify_timed(error, true, cx);
                return;
            }
        };
        if let Some(notice) = notice {
            self.notify_timed(notice, false, cx);
        }
        let request = StartListening {
            session_id: id.to_string(),
            language: self.settings.language.clone(),
            model: self.settings.speech_model,
            sources,
            live_captions: self.settings.live_captions,
            prompt: vocabulary(&session),
        };
        self.audio_busy = true;
        self.detector_basic = false;
        let voice = self.core.voice.clone();
        let previous = self.listening.then(|| self.listening_session.clone()).flatten();
        let task = self.core.spawn_blocking(move || voice.start(request));
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|error| error.to_string()).and_then(|result| result);
            let _ = this.update(cx, |model, cx| {
                model.audio_busy = false;
                if let Some(previous) = previous {
                    model.add_listening_time(&previous, cx);
                }
                match result {
                    Ok(()) => {
                        model.listening = true;
                        model.listening_session = Some(id.clone());
                        model.listen_started = Some(Instant::now());
                        model.partials.clear();
                        model.speaking.clear();
                        model.tracker.reset();
                        let started = now_ms();
                        model.update_session(&id, cx, |session| {
                            if session.status == SessionStatus::Ready {
                                session.status = SessionStatus::Active;
                            }
                            if session.mode == SessionMode::Video && session.media_started_at.is_none() {
                                session.media_started_at = Some(started);
                            }
                        });
                        model.warm_model(cx);
                        model.update_tray(cx);
                    }
                    Err(error) => {
                        model.listening = false;
                        model.notify_timed(error, true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn add_listening_time(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(started) = self.listen_started.take() {
            let seconds = started.elapsed().as_secs_f64();
            self.update_session(id, cx, |session| session.duration += seconds);
        }
    }

    pub fn stop_listening(&mut self, cx: &mut Context<Self>) {
        if !self.listening || self.audio_busy {
            return;
        }
        self.audio_busy = true;
        let voice = self.core.voice.clone();
        let task = self.core.spawn_blocking(move || voice.stop());
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|error| error.to_string()).and_then(|result| result);
            let _ = this.update(cx, |model, cx| {
                model.audio_busy = false;
                model.finish_listening(cx);
                if let Err(error) = result {
                    model.notify_timed(error, true, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_listening(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.listening_session.take() else {
            self.listening = false;
            return;
        };
        self.listening = false;
        self.partials.clear();
        self.speaking.clear();
        self.levels.clear();
        self.add_listening_time(&id, cx);
        self.update_tray(cx);
        // Video and meeting notes get a final refresh with everything captured.
        let notes = self
            .session(&id)
            .is_some_and(|session| session.mode == SessionMode::Video || session.assistance() == AssistanceMode::Notes);
        if notes && self.selected.as_deref() == Some(id.as_str()) && self.has_new_transcript(&id) {
            self.summarize(cx);
        }
        cx.notify();
    }

    fn has_new_transcript(&self, id: &str) -> bool {
        self.session(id).is_some_and(|session| {
            session.transcript.len() > self.notes_watermark.get(id).copied().unwrap_or(0)
        })
    }

    fn refresh_notes(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.listening_session.clone() else {
            return;
        };
        let notes = self.session(&id).is_some_and(|session| {
            session.assistance() == AssistanceMode::Notes || session.mode == SessionMode::Video
        });
        if notes
            && self.listening
            && self.generation.is_none()
            && self.selected.as_deref() == Some(id.as_str())
            && self.has_new_transcript(&id)
        {
            self.summarize(cx);
        }
    }

    // ---- Core events -------------------------------------------------------------

    pub fn handle_core_event(&mut self, event: CoreEvent, cx: &mut Context<Self>) {
        match event {
            CoreEvent::Token { request_id, token } => {
                if let Some(generation) = self.generation.as_mut().filter(|g| g.id == request_id) {
                    if generation.first_token.is_none() {
                        generation.first_token = Some(generation.started.elapsed());
                    }
                    generation.text.push_str(&token);
                    self.stream_view.update(cx, |view, cx| view.push_str(&token, cx));
                    cx.notify();
                }
            }
            CoreEvent::Utterance {
                session_id,
                source,
                segments,
            } => self.handle_utterance(session_id, source, segments, cx),
            CoreEvent::Partial {
                session_id,
                source,
                text,
            } => {
                if self.listening_session.as_deref() == Some(session_id.as_str()) {
                    if text.is_empty() {
                        self.partials.remove(&source);
                    } else {
                        self.partials.insert(source, text);
                    }
                    cx.notify();
                }
            }
            CoreEvent::Speech {
                session_id,
                source,
                speaking,
            } => {
                if self.listening_session.as_deref() == Some(session_id.as_str()) {
                    self.speaking.insert(source, speaking);
                    cx.notify();
                }
            }
            CoreEvent::VoiceLevel {
                session_id,
                source,
                level,
            } => {
                if self.listening_session.as_deref() == Some(session_id.as_str()) {
                    let previous = self.levels.insert(source, level).unwrap_or_default();
                    // Skip a redraw when the meter would not visibly change.
                    if (previous - level).abs() > 0.004 {
                        cx.notify();
                    }
                }
            }
            CoreEvent::VoiceStatus {
                session_id,
                listening,
            } => {
                if !listening
                    && self.listening_session.as_deref() == Some(session_id.as_str())
                    && !self.audio_busy
                {
                    self.finish_listening(cx);
                }
            }
            CoreEvent::VoiceError { session_id, error } => {
                if self.listening_session.as_deref() == Some(session_id.as_str())
                    || self.selected.as_deref() == Some(session_id.as_str())
                {
                    self.notify_timed(error, true, cx);
                }
            }
            CoreEvent::VoiceNotice { message, .. } => {
                self.detector_basic = true;
                self.notify_timed(message, false, cx);
            }
            CoreEvent::VoiceProgress { progress, status } => {
                self.voice_progress = Some((progress, status));
                cx.notify();
            }
            CoreEvent::MeetingHint(hint) => {
                if self.settings.meeting_detection && !self.listening {
                    self.apply_meeting_trigger(Some(hint), cx);
                }
            }
        }
    }

    fn handle_utterance(
        &mut self,
        session_id: String,
        source: Source,
        segments: Vec<crate::core::events::UtteranceSegment>,
        cx: &mut Context<Self>,
    ) {
        if self.listening_session.as_deref() != Some(session_id.as_str()) {
            return;
        }
        let Some(session) = self.session(&session_id) else {
            return;
        };
        if session.transcript.len() + segments.len() > MAX_TRANSCRIPT_ENTRIES {
            self.notify_timed("This session's transcript is full. Start a new session to keep listening.", true, cx);
            self.stop_listening(cx);
            return;
        }
        let mode = session.mode;
        let auto = self.auto_answers(session);
        let text = segments
            .iter()
            .map(|segment| segment.text.trim())
            .collect::<Vec<_>>()
            .join(" ");
        let start = segments.first().map_or(0, |segment| segment.start_ms);
        let end = segments.last().map_or(0, |segment| segment.end_ms);
        let entries: Vec<TranscriptEntry> = segments
            .into_iter()
            .map(|segment| TranscriptEntry {
                id: uid(),
                text: segment.text,
                time: segment.start_ms,
                source,
                start_ms: Some(segment.start_ms),
                end_ms: Some(segment.end_ms.max(segment.start_ms + 1)),
            })
            .collect();
        self.partials.remove(&source);
        self.update_session(&session_id, cx, |session| session.transcript.extend(entries));
        if !auto || self.selected.as_deref() != Some(session_id.as_str()) {
            return;
        }
        // Questions come from the other side of the call; with the microphone as the
        // only source (practicing aloud), they come from the microphone.
        let questions_from = if self.settings.capture() == CaptureMode::Microphone {
            Source::Microphone
        } else {
            Source::System
        };
        if source != questions_from {
            if source == Source::Microphone {
                self.tracker.user_spoke();
            }
            return;
        }
        match self.tracker.on_utterance(&text, start, end, mode) {
            Decision::Ignore => {}
            // A new or fuller question replaces any automatic answer in progress.
            Decision::Answer(question) | Decision::Replace(question) => {
                let manual_running = self
                    .generation
                    .as_ref()
                    .is_some_and(|generation| !generation.auto && generation.kind == Kind::Answer);
                if !manual_running {
                    self.generate(question, Kind::Answer, true, cx);
                }
            }
        }
    }

    // ---- Answers -------------------------------------------------------------------

    pub fn ask(&mut self, question: String, cx: &mut Context<Self>) {
        let question = question.trim().to_string();
        let question = if question.is_empty() {
            // Answer the latest thing the other side said.
            match self.selected_session().and_then(|session| {
                session
                    .transcript
                    .iter()
                    .rev()
                    .find(|entry| entry.source != Source::Typed)
                    .map(|entry| entry.text.clone())
            }) {
                Some(text) => text,
                None => return,
            }
        } else {
            question
        };
        self.generate(question, Kind::Answer, false, cx);
    }

    pub fn summarize(&mut self, cx: &mut Context<Self>) {
        self.generate(String::new(), Kind::Summary, false, cx);
    }

    pub fn regenerate(&mut self, cx: &mut Context<Self>) {
        let question = self
            .generation
            .as_ref()
            .map(|generation| generation.question.clone())
            .or_else(|| {
                let session = self.selected_session()?;
                let index = self.answer_index.unwrap_or(session.answers.len().checked_sub(1)?);
                session.answers.get(index).map(|answer| answer.question.clone())
            });
        if let Some(question) = question {
            self.generate(question, Kind::Answer, false, cx);
        }
    }

    pub fn cancel_generation(&mut self, cx: &mut Context<Self>) {
        if let Some(generation) = self.generation.take() {
            self.core.cancel_chat(&generation.id);
            cx.notify();
        }
    }

    fn generate(&mut self, question: String, kind: Kind, auto: bool, cx: &mut Context<Self>) {
        let Some(session) = self.selected_session().cloned() else {
            return;
        };
        if kind == Kind::Answer && session.mode == SessionMode::Video && session.assistance() == AssistanceMode::Subtitles && auto {
            return;
        }
        if session.status == SessionStatus::Ended && kind == Kind::Answer {
            self.notify_timed("This session has ended. Start a new session to continue.", true, cx);
            return;
        }
        if question.len() > crate::core::model::MAX_QUESTION_BYTES {
            self.notify_timed("Shorten the question before asking.", true, cx);
            return;
        }
        if let Err(error) = self.provider_ready() {
            if !auto || self.generation.is_none() {
                self.notify_timed(error, true, cx);
            }
            return;
        }
        if kind == Kind::Answer && session.answers.len() >= MAX_ANSWERS {
            self.notify_timed("This session has 1,000 answers. Start a new session.", true, cx);
            return;
        }
        // Cancel and replace: the newest question is the one that matters live.
        self.cancel_generation(cx);
        if kind == Kind::Answer && !auto {
            let duplicate = session.transcript.last().is_some_and(|entry| entry.text.trim() == question);
            if !duplicate {
                let entry = TranscriptEntry {
                    id: uid(),
                    text: question.clone(),
                    time: now_ms(),
                    source: Source::Typed,
                    start_ms: None,
                    end_ms: None,
                };
                self.update_session(&session.id, cx, |session| {
                    if session.transcript.len() < MAX_TRANSCRIPT_ENTRIES {
                        session.transcript.push(entry);
                    }
                    if session.status == SessionStatus::Ready {
                        session.status = SessionStatus::Active;
                    }
                });
            }
        }
        let session = self.session(&session.id).cloned().unwrap_or(session);
        let entries = if kind == Kind::Summary {
            &session.transcript[..]
        } else {
            &session.transcript[session.transcript.len().saturating_sub(24)..]
        };
        let transcript = format_transcript(&session, entries);
        if transcript.len() > 120_000 {
            self.notify_timed("This session is too long for one recap. Export it to review the full transcript.", true, cx);
            return;
        }
        let provider = self.settings.answer_provider;
        let notes_mode = session.assistance() == AssistanceMode::Notes && session.mode != SessionMode::Video;
        let request = ChatRequest {
            request_id: uid(),
            model: match provider {
                AnswerProvider::Local => self.settings.model.clone(),
                AnswerProvider::Chatgpt => self.settings.chatgpt_model.clone(),
                AnswerProvider::Claude => "default".into(),
                AnswerProvider::Anthropic => self.settings.anthropic_model.clone(),
            },
            question: if kind == Kind::Summary { String::new() } else { question.clone() },
            context: session.context.clone(),
            instructions: session.instructions.clone(),
            transcript,
            kind: Some(if kind == Kind::Summary { "summary" } else { "answer" }.into()),
            provider: Some(
                match provider {
                    AnswerProvider::Local => "local",
                    AnswerProvider::Chatgpt => "chatgpt",
                    AnswerProvider::Claude => "claude",
                    AnswerProvider::Anthropic => "anthropic",
                }
                .into(),
            ),
            session_mode: Some(
                if kind == Kind::Summary && notes_mode {
                    "Meeting"
                } else {
                    session.mode.label()
                }
                .into(),
            ),
            session_title: Some(session.title.clone()),
            role: Some(session.role.clone()),
            company: Some(session.company.clone()),
        };
        let id = request.request_id.clone();
        self.answer_index = None;
        self.showing_notes = kind == Kind::Summary;
        self.insight = None;
        self.stream_view.update(cx, |view, cx| view.set_text("", cx));
        // The optional Jev check runs alongside the answer instead of delaying it.
        if kind == Kind::Answer && self.settings.jev_enabled && self.jev_configured {
            let core = self.core.clone();
            let check = request.clone();
            let task = self.core.spawn(async move { core.jev.assess(check).await });
            let generation_id = id.clone();
            let meeting = session.mode == SessionMode::Meeting;
            cx.spawn(async move |this, cx| {
                let insight = match task.await {
                    Ok(Ok(assessment)) if assessment.confidence >= 0.7 && assessment.decision == "clarify" => {
                        Some("More context may help: ask a brief clarifying question if details are missing.")
                    }
                    Ok(Ok(assessment)) if assessment.confidence >= 0.7 && assessment.decision == "notes" && meeting => {
                        Some("This discussion may be worth capturing in meeting notes.")
                    }
                    Ok(Ok(assessment)) if assessment.confidence >= 0.8 && assessment.background_supported < 0.4 => {
                        Some("Your background may not support a personal example here. Add your own details.")
                    }
                    _ => None,
                };
                let _ = this.update(cx, |model, cx| {
                    if model.generation.as_ref().is_some_and(|g| g.id == generation_id)
                        || model.generation.is_none()
                    {
                        model.insight = insight.map(str::to_string);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        let core = self.core.clone();
        let url = self.settings.ollama_url.clone();
        let handle = self.core.spawn(core.clone().chat(provider, url, request));
        let generation_id = id.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = handle
                .await
                .map_err(|_| "Answer generation stopped unexpectedly.".to_string())
                .and_then(|result| result);
            let _ = this.update(cx, |model, cx| model.finish_generation(&generation_id, result, cx));
        });
        self.generation = Some(Generation {
            id,
            session_id: session.id.clone(),
            question,
            kind,
            auto,
            started: Instant::now(),
            first_token: None,
            text: String::new(),
            _task: task,
        });
        cx.notify();
    }

    fn finish_generation(&mut self, id: &str, result: Result<ChatResult, String>, cx: &mut Context<Self>) {
        if self.generation.as_ref().map(|generation| generation.id.as_str()) != Some(id) {
            return;
        }
        let generation = self.generation.take().expect("checked above");
        match result {
            Ok(result) => {
                let session_id = generation.session_id.clone();
                if generation.kind == Kind::Summary {
                    let count = self.session(&session_id).map_or(0, |session| session.transcript.len());
                    self.notes_watermark.insert(session_id.clone(), count);
                    self.update_session(&session_id, cx, |session| session.summary = Some(result.text));
                } else {
                    let answer = Answer {
                        id: generation.id.clone(),
                        question: generation.question.clone(),
                        text: result.text,
                        time: now_ms(),
                        model: result.model,
                        duration_ms: Some(result.duration_ms as u64),
                        first_token_ms: generation.first_token.map(|duration| duration.as_millis() as u64),
                    };
                    self.update_session(&session_id, cx, |session| session.answers.push(answer));
                }
            }
            Err(error) => {
                if !error.contains("cancelled") {
                    self.notify_timed(error, true, cx);
                }
            }
        }
        cx.notify();
    }

    // ---- Platform actions ------------------------------------------------------

    pub fn handle_tray(&mut self, action: TrayAction, cx: &mut Context<Self>) {
        match action {
            TrayAction::Show => cx.emit(ModelEvent::ShowMain),
            TrayAction::Hide => cx.emit(ModelEvent::Hide),
            TrayAction::Settings => {
                self.navigate(Page::Settings, cx);
                cx.emit(ModelEvent::ShowMain);
            }
            TrayAction::MeetingTrigger => self.apply_meeting_trigger(None, cx),
            TrayAction::Listen => self.start_background(AssistanceMode::Manual, cx),
            TrayAction::Notes => self.start_background(AssistanceMode::Notes, cx),
            TrayAction::Answers => self.start_background(AssistanceMode::Answers, cx),
            TrayAction::Pause => self.stop_listening(cx),
            TrayAction::Quit => cx.emit(ModelEvent::Quit),
        }
    }

    pub fn handle_hotkey(&mut self, action: HotkeyAction, cx: &mut Context<Self>) {
        match action {
            HotkeyAction::Answer => cx.emit(ModelEvent::ToggleOverlay),
            HotkeyAction::Visibility => cx.emit(ModelEvent::ToggleVisibility),
            HotkeyAction::Meeting => self.apply_meeting_trigger(None, cx),
        }
    }

    pub fn apply_meeting_trigger(&mut self, hint: Option<MeetingHint>, cx: &mut Context<Self>) {
        match self.settings.meeting_action {
            MeetingAction::None => {
                if hint.is_none() {
                    self.notify_timed("Choose a meeting action in Settings to use the meeting trigger.", false, cx);
                }
            }
            MeetingAction::Prompt => {
                self.meeting_hint = Some(hint.unwrap_or(MeetingHint {
                    app: "Meeting trigger".into(),
                    detail: "Choose how NextCue can help.".into(),
                    kind: "shortcut".into(),
                }));
                cx.emit(ModelEvent::ShowMain);
                cx.notify();
            }
            MeetingAction::ListenNotes => self.start_background(AssistanceMode::Notes, cx),
            MeetingAction::ListenAnswer => self.start_background(AssistanceMode::Answers, cx),
        }
    }

    /// Start listening from the tray, a shortcut, or a meeting action.
    pub fn start_background(&mut self, mut mode: AssistanceMode, cx: &mut Context<Self>) {
        self.meeting_hint = None;
        let current = self
            .selected_session()
            .filter(|session| session.status != SessionStatus::Ended)
            .map(|session| (session.id.clone(), session.mode));
        let id = match current {
            Some((id, session_mode)) if mode != AssistanceMode::Notes || matches!(session_mode, SessionMode::Meeting | SessionMode::Video) || self.listening => {
                // Tray answer/listen actions never enable automatic replies to video speech.
                if session_mode == SessionMode::Video && mode != AssistanceMode::Notes {
                    mode = AssistanceMode::Subtitles;
                }
                self.update_session(&id, cx, |session| session.assistance_mode = Some(mode));
                id
            }
            _ => {
                let mut session = Session::new(String::new(), SessionMode::Meeting, now_ms());
                session.title = format!("Meeting {}", crate::core::store::utc_date(now_ms()).split(' ').next().unwrap_or_default());
                session.assistance_mode = Some(mode);
                self.create_session(session, cx)
            }
        };
        if id.is_empty() {
            return;
        }
        self.open_session(&id, cx);
        self.showing_notes = mode == AssistanceMode::Notes;
        self.start_listening(&id, cx);
    }

    pub fn update_tray(&mut self, cx: &mut Context<Self>) {
        let _ = cx;
        let label = if !self.listening {
            "NextCue · Paused"
        } else {
            match self
                .listening_session
                .as_deref()
                .and_then(|id| self.session(id))
                .map(Session::assistance)
            {
                Some(AssistanceMode::Notes) => "NextCue · Listening · Notes",
                Some(AssistanceMode::Answers) => "NextCue · Listening · Question answers",
                Some(AssistanceMode::Subtitles) => "NextCue · Listening · Subtitles",
                _ => "NextCue · Listening",
            }
        };
        crate::ui::set_tray_status(label);
    }

    /// Record listening time and write everything before the process exits.
    pub fn prepare_quit(&mut self, cx: &mut Context<Self>) {
        self.cancel_generation(cx);
        if let Some(id) = self.listening_session.clone() {
            self.add_listening_time(&id, cx);
        }
        self.flush_saves(true, cx);
    }

    pub fn latest_answer(&self) -> Option<&Answer> {
        let session = self.selected_session()?;
        match self.answer_index {
            Some(index) => session.answers.get(index),
            None => session.answers.last(),
        }
    }

    pub fn elapsed_label(&self) -> Option<String> {
        let started = self.listen_started?;
        let seconds = started.elapsed().as_secs();
        Some(format!("{:02}:{:02}", seconds / 60, seconds % 60))
    }

    pub fn speech_model_label(&self) -> &'static str {
        match self.settings.speech_model {
            SpeechModel::Fast => "Fast",
            SpeechModel::Accurate => "Accurate",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{media_time, vocabulary};
    use crate::core::model::{Session, SessionMode};

    #[test]
    fn vocabulary_collects_names_and_technical_terms_once() {
        let mut session = Session::new("s".into(), SessionMode::Interview, 0);
        session.company = "Stripe".into();
        session.role = "Staff Engineer".into();
        session.context = "Built Kubernetes operators in Go; migrated PostgreSQL 14 to AWS. kubernetes again, and C++ tooling.".into();
        let prompt = vocabulary(&session);
        assert!(prompt.starts_with("Stripe, Staff Engineer"));
        assert!(prompt.contains("Kubernetes"));
        assert!(prompt.contains("PostgreSQL"));
        assert!(prompt.contains("AWS"));
        assert_eq!(prompt.matches("Kubernetes").count(), 1);
        assert!(prompt.len() <= 400);
    }

    #[test]
    fn media_time_applies_the_playhead_offset() {
        let mut session = Session::new("v".into(), SessionMode::Video, 0);
        session.media_offset_seconds = Some(60.0);
        assert_eq!(media_time(&session, 10_000, 5_000), "1:05");
        session.media_offset_seconds = Some(3_600.0);
        assert_eq!(media_time(&session, 5_000, 5_000), "1:00:00");
    }
}
