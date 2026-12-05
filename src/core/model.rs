//! Typed application data. JSON field names match NextCue 0.1 so saved sessions
//! and settings load unchanged.
use crate::core::ollama::{local_url, DEFAULT_MODEL, DEFAULT_URL};
use crate::core::voice::models::SpeechModel;
use serde::{Deserialize, Deserializer, Serialize};

pub const MAX_CONTEXT_BYTES: usize = 100_000;
pub const MAX_INSTRUCTIONS_BYTES: usize = 20_000;
pub const MAX_SESSIONS: usize = 300;
pub const MAX_TRANSCRIPT_ENTRIES: usize = 5_000;
pub const MAX_ANSWERS: usize = 1_000;
pub const MAX_ANSWER_BYTES: usize = 200_000;
pub const MAX_QUESTION_BYTES: usize = 16_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SessionMode {
    #[default]
    Interview,
    Practice,
    Meeting,
    Video,
}

impl SessionMode {
    pub const ALL: [Self; 4] = [Self::Interview, Self::Practice, Self::Meeting, Self::Video];

    pub fn label(self) -> &'static str {
        match self {
            Self::Interview => "Interview",
            Self::Practice => "Practice",
            Self::Meeting => "Meeting",
            Self::Video => "Video",
        }
    }

    pub fn answers_questions(self) -> bool {
        matches!(self, Self::Interview | Self::Practice | Self::Meeting)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionStatus {
    #[default]
    Ready,
    Active,
    Ended,
}

/// Who an entry came from. `System` is the other side of a call (their audio);
/// `Microphone` is the user.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    #[default]
    Microphone,
    System,
    Typed,
}

impl Source {
    pub fn speaker_label(self, mode: SessionMode) -> &'static str {
        match (self, mode) {
            (Self::System, SessionMode::Interview | SessionMode::Practice) => "Interviewer",
            (Self::System, SessionMode::Video) => "Video",
            (Self::System, SessionMode::Meeting) => "Others",
            (Self::Microphone, _) => "You",
            (Self::Typed, _) => "Typed",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssistanceMode {
    #[default]
    Manual,
    Notes,
    Answers,
    Subtitles,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnswerProvider {
    #[default]
    Local,
    Chatgpt,
    Claude,
    Anthropic,
}

impl AnswerProvider {
    pub fn label(self) -> &'static str {
        match self {
            Self::Local => "Ollama (local)",
            Self::Chatgpt => "ChatGPT account",
            Self::Claude => "Claude account (Claude Code)",
            Self::Anthropic => "Claude API (fastest)",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MeetingAction {
    #[default]
    None,
    Prompt,
    ListenNotes,
    ListenAnswer,
}

/// Which audio NextCue listens to during a live session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaptureMode {
    /// Their audio (system/loopback) and the user's microphone, labelled separately.
    #[default]
    Both,
    System,
    Microphone,
}

impl CaptureMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Both => "Their audio + my mic",
            Self::System => "Their audio only",
            Self::Microphone => "My mic only",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    #[default]
    Dark,
    Light,
    System,
}

fn lenient_u64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    number_to_u64(&value).ok_or_else(|| serde::de::Error::custom("expected a non-negative number"))
}

fn lenient_opt_u64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u64>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    match value {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => number_to_u64(&value)
            .map(Some)
            .ok_or_else(|| serde::de::Error::custom("expected a non-negative number")),
    }
}

fn number_to_u64(value: &serde_json::Value) -> Option<u64> {
    value.as_u64().or_else(|| {
        value
            .as_f64()
            .filter(|number| number.is_finite() && *number >= 0.0 && *number <= 9.007_199_254_740_991e15)
            .map(|number| number.round() as u64)
    })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptEntry {
    pub id: String,
    pub text: String,
    #[serde(deserialize_with = "lenient_u64")]
    pub time: u64,
    pub source: Source,
    #[serde(default, deserialize_with = "lenient_opt_u64", skip_serializing_if = "Option::is_none")]
    pub start_ms: Option<u64>,
    #[serde(default, deserialize_with = "lenient_opt_u64", skip_serializing_if = "Option::is_none")]
    pub end_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    pub id: String,
    pub question: String,
    pub text: String,
    #[serde(deserialize_with = "lenient_u64")]
    pub time: u64,
    pub model: String,
    #[serde(default, deserialize_with = "lenient_opt_u64", skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Time from the request to the first streamed word.
    #[serde(default, deserialize_with = "lenient_opt_u64", skip_serializing_if = "Option::is_none")]
    pub first_token_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub company: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub mode: SessionMode,
    #[serde(deserialize_with = "lenient_u64")]
    pub created_at: u64,
    #[serde(default)]
    pub status: SessionStatus,
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub context: String,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub transcript: Vec<TranscriptEntry>,
    #[serde(default)]
    pub answers: Vec<Answer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assistance_mode: Option<AssistanceMode>,
    #[serde(default, deserialize_with = "lenient_opt_u64", skip_serializing_if = "Option::is_none")]
    pub media_started_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_offset_seconds: Option<f64>,
}

impl Session {
    pub fn new(id: String, mode: SessionMode, now_ms: u64) -> Self {
        Self {
            id,
            title: String::new(),
            company: String::new(),
            role: String::new(),
            mode,
            created_at: now_ms,
            status: SessionStatus::Ready,
            duration: 0.0,
            context: String::new(),
            instructions: String::new(),
            transcript: Vec::new(),
            answers: Vec::new(),
            summary: None,
            assistance_mode: None,
            media_started_at: None,
            media_offset_seconds: None,
        }
    }

    pub fn display_title(&self) -> String {
        if self.title.trim().is_empty() {
            format!("Untitled {}", self.mode.label().to_lowercase())
        } else {
            self.title.trim().to_string()
        }
    }

    pub fn assistance(&self) -> AssistanceMode {
        self.assistance_mode.unwrap_or(match self.mode {
            SessionMode::Video => AssistanceMode::Subtitles,
            _ => AssistanceMode::Manual,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub model: String,
    pub ollama_url: String,
    pub language: String,
    pub auto_answer: bool,
    /// NextCue 0.1 single-source preference, read only to migrate to `capture_mode`.
    #[serde(skip_serializing)]
    pub audio_source: Option<String>,
    pub capture_mode: Option<CaptureMode>,
    pub input_device: String,
    /// Loopback/virtual input carrying the call on Windows and Linux. macOS uses "system".
    pub system_device: String,
    pub click_through: bool,
    pub answer_shortcut: String,
    pub visibility_shortcut: String,
    pub meeting_shortcut: String,
    pub answer_provider: AnswerProvider,
    pub chatgpt_model: String,
    pub anthropic_model: String,
    pub jev_enabled: bool,
    pub run_in_background: bool,
    pub start_hidden: bool,
    pub meeting_detection: bool,
    pub meeting_action: MeetingAction,
    pub speech_model: SpeechModel,
    pub live_captions: bool,
    pub theme: ThemePreference,
}

pub const DEFAULT_ANSWER_SHORTCUT: &str = "CommandOrControl+Shift+Space";
pub const DEFAULT_VISIBILITY_SHORTCUT: &str = "CommandOrControl+Shift+H";
pub const DEFAULT_MEETING_SHORTCUT: &str = "CommandOrControl+Shift+M";
pub const DEFAULT_ANTHROPIC_MODEL: &str = "claude-haiku-5-5";

impl Default for Settings {
    fn default() -> Self {
        Self {
            model: DEFAULT_MODEL.into(),
            ollama_url: DEFAULT_URL.into(),
            language: "en".into(),
            auto_answer: true,
            audio_source: None,
            // Resolved by `migrate`, which distinguishes 0.1 settings from new installs.
            capture_mode: None,
            input_device: "default".into(),
            system_device: if cfg!(target_os = "macos") {
                "system".into()
            } else {
                String::new()
            },
            click_through: false,
            answer_shortcut: DEFAULT_ANSWER_SHORTCUT.into(),
            visibility_shortcut: DEFAULT_VISIBILITY_SHORTCUT.into(),
            meeting_shortcut: DEFAULT_MEETING_SHORTCUT.into(),
            answer_provider: AnswerProvider::Local,
            chatgpt_model: String::new(),
            anthropic_model: DEFAULT_ANTHROPIC_MODEL.into(),
            jev_enabled: false,
            run_in_background: true,
            start_hidden: false,
            meeting_detection: false,
            meeting_action: MeetingAction::None,
            speech_model: SpeechModel::Fast,
            live_captions: true,
            theme: ThemePreference::Dark,
        }
    }
}

impl Settings {
    /// Resolve NextCue 0.1 fields after loading.
    pub fn migrate(&mut self) {
        if self.capture_mode.is_none() {
            self.capture_mode = Some(match self.audio_source.as_deref() {
                Some("system") => CaptureMode::System,
                Some(_) => CaptureMode::Microphone,
                None => CaptureMode::Both,
            });
        }
        // 0.1 stored a loopback device in `inputDevice` when audioSource was "system".
        if self.audio_source.as_deref() == Some("system") && self.system_device.is_empty() {
            self.system_device = if cfg!(target_os = "macos") {
                "system".into()
            } else {
                std::mem::replace(&mut self.input_device, "default".into())
            };
        }
        if self.input_device.is_empty() || self.input_device == "system" {
            self.input_device = "default".into();
        }
        if cfg!(target_os = "macos") && self.system_device.is_empty() {
            self.system_device = "system".into();
        }
        if self.anthropic_model.trim().is_empty() {
            self.anthropic_model = DEFAULT_ANTHROPIC_MODEL.into();
        }
        for (field, default) in [
            (&mut self.answer_shortcut, DEFAULT_ANSWER_SHORTCUT),
            (&mut self.visibility_shortcut, DEFAULT_VISIBILITY_SHORTCUT),
            (&mut self.meeting_shortcut, DEFAULT_MEETING_SHORTCUT),
        ] {
            if field.trim().is_empty() {
                *field = default.into();
            }
        }
        self.audio_source = None;
    }

    pub fn capture(&self) -> CaptureMode {
        self.capture_mode.unwrap_or_default()
    }
}

fn check_text(name: &str, value: &str, maximum: usize, required: bool) -> Result<(), String> {
    if value.len() > maximum || (required && value.trim().is_empty()) {
        return Err(format!("{name} is invalid or exceeds its size limit."));
    }
    Ok(())
}

pub fn validate_settings(settings: &Settings) -> Result<(), String> {
    check_text("Model", &settings.model, 256, true)?;
    local_url(&settings.ollama_url)?;
    check_text("Language", &settings.language, 32, true)?;
    check_text("Input device", &settings.input_device, 512, false)?;
    check_text("System audio device", &settings.system_device, 512, false)?;
    check_text("ChatGPT model", &settings.chatgpt_model, 256, false)?;
    check_text("Claude API model", &settings.anthropic_model, 128, false)?;
    for (name, value) in [
        ("Answer shortcut", &settings.answer_shortcut),
        ("Visibility shortcut", &settings.visibility_shortcut),
        ("Meeting shortcut", &settings.meeting_shortcut),
    ] {
        check_text(name, value, 128, true)?;
    }
    Ok(())
}

pub fn validate_session(session: &Session) -> Result<(), String> {
    check_text("Session ID", &session.id, 128, true)?;
    check_text("Title", &session.title, 256, false)?;
    check_text("Company", &session.company, 256, false)?;
    check_text("Role", &session.role, 256, false)?;
    check_text("Background", &session.context, MAX_CONTEXT_BYTES, false)?;
    check_text("Answer preferences", &session.instructions, MAX_INSTRUCTIONS_BYTES, false)?;
    if !session.duration.is_finite() || session.duration < 0.0 {
        return Err("Session duration is out of range.".into());
    }
    if session
        .media_offset_seconds
        .is_some_and(|offset| !offset.is_finite() || !(0.0..=359_999.0).contains(&offset))
    {
        return Err("Video start position must be less than 100 hours.".into());
    }
    if session.transcript.len() > MAX_TRANSCRIPT_ENTRIES {
        return Err("This session's transcript exceeds 5,000 entries. Start a new session.".into());
    }
    for entry in &session.transcript {
        check_text("Transcript entry ID", &entry.id, 128, true)?;
        check_text("Transcript text", &entry.text, MAX_QUESTION_BYTES, false)?;
        match (entry.start_ms, entry.end_ms) {
            (None, None) => {}
            (Some(start), Some(end)) if end > start => {}
            _ => return Err("Transcript end must be after its start.".into()),
        }
    }
    if session.answers.len() > MAX_ANSWERS {
        return Err("This session has more than 1,000 answers. Start a new session.".into());
    }
    for answer in &session.answers {
        check_text("Answer ID", &answer.id, 128, true)?;
        check_text("Question", &answer.question, MAX_QUESTION_BYTES, false)?;
        check_text("Answer", &answer.text, MAX_ANSWER_BYTES, false)?;
        check_text("Answer model", &answer.model, 256, false)?;
    }
    if let Some(summary) = &session.summary {
        check_text("Summary", summary, MAX_ANSWER_BYTES, false)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn version_one_sessions_load_with_float_times_and_missing_fields() {
        let session: Session = serde_json::from_value(json!({
            "id": "abc", "title": "Backend", "company": "", "role": "Engineer",
            "mode": "Interview", "createdAt": 1733400000000.0_f64, "status": "active",
            "duration": 0, "context": "", "instructions": "",
            "transcript": [{"id": "t1", "text": "Hi", "time": 1733400000123_u64, "source": "system"}],
            "answers": [{"id": "a1", "question": "Q", "text": "A", "time": 1733400000999.0_f64, "model": "m", "durationMs": 812}],
            "unknownField": true
        }))
        .unwrap();
        assert_eq!(session.created_at, 1_733_400_000_000);
        assert_eq!(session.transcript[0].source, Source::System);
        assert_eq!(session.answers[0].duration_ms, Some(812));
        assert!(validate_session(&session).is_ok());
        let saved = serde_json::to_value(&session).unwrap();
        assert_eq!(saved["createdAt"], json!(1_733_400_000_000_u64));
        assert!(saved.get("summary").is_none());
    }

    #[test]
    fn legacy_audio_source_migrates_to_capture_mode() {
        let mut system: Settings = serde_json::from_value(json!({
            "model": "qwen2.5:7b-instruct", "ollamaUrl": "http://127.0.0.1:11434",
            "language": "en", "autoAnswer": true, "audioSource": "system", "inputDevice": "input:2:BlackHole"
        }))
        .unwrap();
        system.migrate();
        assert_eq!(system.capture(), CaptureMode::System);
        assert!(!serde_json::to_value(&system).unwrap().as_object().unwrap().contains_key("audioSource"));
        let mut mic: Settings =
            serde_json::from_value(json!({"audioSource": "microphone", "inputDevice": ""})).unwrap();
        mic.migrate();
        assert_eq!(mic.capture(), CaptureMode::Microphone);
        assert_eq!(mic.input_device, "default");
        let mut fresh = Settings::default();
        fresh.migrate();
        assert_eq!(fresh.capture(), CaptureMode::Both);
        assert!(validate_settings(&fresh).is_ok());
    }

    #[test]
    fn remote_ollama_endpoints_and_oversized_fields_are_rejected() {
        let settings = Settings {
            ollama_url: "https://example.com".into(),
            ..Settings::default()
        };
        assert!(validate_settings(&settings).is_err());
        let mut session = Session::new("id".into(), SessionMode::Meeting, 1);
        session.context = "x".repeat(MAX_CONTEXT_BYTES + 1);
        assert!(validate_session(&session).is_err());
        session.context.clear();
        session.transcript.push(TranscriptEntry {
            id: "t".into(),
            text: "bad timing".into(),
            time: 1,
            source: Source::System,
            start_ms: Some(10),
            end_ms: Some(5),
        });
        assert!(validate_session(&session).is_err());
    }
}
