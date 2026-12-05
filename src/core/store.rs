//! Local persistence: `settings.json` plus one file per session under `sessions/`.
//!
//! NextCue 0.1 rewrote one `state.json` (every session) after each transcript
//! line. Now only the session that changed is written, atomically, and the 0.1
//! file is migrated once and kept as `state.json.migrated`.
use crate::core::model::{
    validate_session, validate_settings, Session, Settings, MAX_CONTEXT_BYTES, MAX_SESSIONS,
};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const MAX_LEGACY_STATE_BYTES: usize = 12 * 1024 * 1024;
const MAX_SESSION_FILE_BYTES: usize = 4 * 1024 * 1024;
const MAX_SETTINGS_BYTES: usize = 256 * 1024;

pub struct Loaded {
    pub settings: Settings,
    pub sessions: Vec<Session>,
    /// Files that could not be read; they are left untouched on disk.
    pub warnings: Vec<String>,
}

#[derive(Clone)]
pub struct Store {
    directory: PathBuf,
}

impl Store {
    pub fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    fn sessions_dir(&self) -> PathBuf {
        self.directory.join("sessions")
    }

    fn session_path(&self, id: &str) -> PathBuf {
        // Hashing keeps any legacy ID safe as a file name.
        let digest = format!("{:x}", Sha256::digest(id.as_bytes()));
        self.sessions_dir().join(format!("{}.json", &digest[..32]))
    }

    pub fn load(&self) -> Loaded {
        let mut warnings = Vec::new();
        let settings_file = self.directory.join("settings.json");
        let legacy_file = self.directory.join("state.json");
        if !settings_file.exists() && legacy_file.exists() {
            match self.migrate(&legacy_file) {
                Ok(()) => {}
                Err(error) => {
                    warnings.push(error);
                    let mut settings = Settings::default();
                    settings.migrate();
                    return Loaded {
                        settings,
                        sessions: Vec::new(),
                        warnings,
                    };
                }
            }
        }
        let mut settings = match read_bounded(&settings_file, MAX_SETTINGS_BYTES) {
            Ok(bytes) => match serde_json::from_slice::<Settings>(&bytes) {
                Ok(settings) => settings,
                Err(error) => {
                    warnings.push(format!(
                        "Settings could not be read and defaults are in use. The file is preserved at {}. {error}",
                        settings_file.display()
                    ));
                    Settings::default()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Settings::default(),
            Err(error) => {
                warnings.push(format!("Cannot read settings: {error}"));
                Settings::default()
            }
        };
        settings.migrate();
        if validate_settings(&settings).is_err() {
            let defaults = Settings::default();
            settings.ollama_url = defaults.ollama_url;
        }
        let mut sessions = Vec::new();
        if let Ok(entries) = fs::read_dir(self.sessions_dir()) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                    continue;
                }
                let parsed = read_bounded(&path, MAX_SESSION_FILE_BYTES)
                    .map_err(|error| error.to_string())
                    .and_then(|bytes| {
                        serde_json::from_slice::<Session>(&bytes).map_err(|error| error.to_string())
                    })
                    .and_then(|session| validate_session(&session).map(|_| session));
                match parsed {
                    Ok(session) if self.session_path(&session.id) == path => sessions.push(session),
                    Ok(_) => warnings.push(format!("Skipped a misplaced session file: {}", path.display())),
                    Err(error) => warnings.push(format!(
                        "A saved session could not be read and was left unchanged at {}. {error}",
                        path.display()
                    )),
                }
            }
        }
        sessions.sort_by_key(|session| std::cmp::Reverse(session.created_at));
        sessions.truncate(MAX_SESSIONS);
        Loaded {
            settings,
            sessions,
            warnings,
        }
    }

    fn migrate(&self, legacy: &Path) -> Result<(), String> {
        let bytes = read_bounded(legacy, MAX_LEGACY_STATE_BYTES)
            .map_err(|error| format!("Cannot read saved sessions at {}: {error}", legacy.display()))?;
        let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|error| {
            format!(
                "Saved sessions could not be read. Your file is preserved at {}. {error}",
                legacy.display()
            )
        })?;
        let mut settings: Settings = serde_json::from_value(value["settings"].clone())
            .map_err(|error| format!("Saved settings could not be read: {error}"))?;
        settings.migrate();
        let sessions: Vec<Session> = serde_json::from_value(
            value
                .get("sessions")
                .cloned()
                .unwrap_or(serde_json::Value::Array(Vec::new())),
        )
        .map_err(|error| {
            format!(
                "Saved sessions could not be read. Your file is preserved at {}. {error}",
                legacy.display()
            )
        })?;
        for session in &sessions {
            validate_session(session)?;
            self.save_session(session)?;
        }
        self.save_settings(&settings)?;
        fs::rename(legacy, self.directory.join("state.json.migrated"))
            .map_err(|error| format!("Cannot finish migrating saved sessions: {error}"))?;
        Ok(())
    }

    pub fn save_settings(&self, settings: &Settings) -> Result<(), String> {
        validate_settings(settings)?;
        let bytes = serde_json::to_vec_pretty(settings).map_err(|error| error.to_string())?;
        write_atomic(&self.directory, &self.directory.join("settings.json"), &bytes)
    }

    pub fn save_session(&self, session: &Session) -> Result<(), String> {
        validate_session(session)?;
        let bytes = serde_json::to_vec(session).map_err(|error| error.to_string())?;
        if bytes.len() > MAX_SESSION_FILE_BYTES {
            return Err("This session exceeds 4 MB. Export it, then start a new session.".into());
        }
        write_atomic(&self.sessions_dir(), &self.session_path(&session.id), &bytes)
    }

    pub fn delete_session(&self, id: &str) -> Result<(), String> {
        match fs::remove_file(self.session_path(id)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("Cannot delete this session: {error}")),
        }
    }
}

fn write_atomic(directory: &Path, target: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::create_dir_all(directory).map_err(|error| format!("Cannot create storage: {error}"))?;
    let temporary = directory.join(format!(".save-{}.tmp", Uuid::new_v4()));
    let result = (|| {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temporary)
            .map_err(|error| format!("Cannot save: {error}"))?;
        file.write_all(bytes)
            .map_err(|error| format!("Cannot save: {error}"))?;
        file.sync_all()
            .map_err(|error| format!("Cannot flush saved data: {error}"))?;
        drop(file);
        fs::rename(&temporary, target).map_err(|error| format!("Cannot finish saving: {error}"))
    })();
    let _ = fs::remove_file(&temporary);
    result
}

pub fn read_bounded(path: &Path, maximum: usize) -> std::io::Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Choose a regular text file.",
        ));
    }
    let mut bytes = Vec::new();
    file.take(maximum as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > maximum {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "File exceeds its size limit.",
        ));
    }
    Ok(bytes)
}

/// Read a resume or job description for a session's background.
pub fn import_context(path: &Path) -> Result<(String, String), String> {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !["txt", "md", "json"].contains(&extension.as_str()) {
        return Err("Import a .txt, .md, or .json document.".into());
    }
    let bytes = read_bounded(path, MAX_CONTEXT_BYTES)
        .map_err(|error| format!("Cannot import this document: {error}"))?;
    let text = String::from_utf8(bytes).map_err(|_| "The document must contain UTF-8 text.")?;
    let text = text.trim_start_matches('\u{feff}').to_string();
    if extension == "json" {
        serde_json::from_str::<serde_json::Value>(&text)
            .map_err(|_| "The document contains invalid JSON.")?;
    }
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    Ok((name, text))
}

pub fn export_filename(title: &str, extension: &str) -> String {
    let name: String = title
        .chars()
        .take(80)
        .map(|c| {
            if c.is_ascii_alphanumeric() || ['-', '_'].contains(&c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    let name = name.trim_matches('-');
    format!(
        "{}.{extension}",
        if name.is_empty() { "nextcue-session" } else { name }
    )
}

pub fn session_markdown(session: &Session) -> Result<String, String> {
    validate_session(session)?;
    let clean = |text: &str| text.replace(['\r', '\n'], " ");
    let title = clean(&session.title);
    let duration = session.duration as u64;
    let mut output = format!(
        "# {}\n\n- Date: {}\n- Mode: {}\n- Company: {}\n- Role: {}\n- Duration: {}m {}s\n\n",
        if title.is_empty() {
            "Interview session"
        } else {
            &title
        },
        utc_date(session.created_at),
        session.mode.label(),
        clean(&session.company),
        clean(&session.role),
        duration / 60,
        duration % 60
    );
    if let Some(summary) = session.summary.as_deref().filter(|s| !s.is_empty()) {
        let heading = match session.mode {
            crate::core::model::SessionMode::Video => "Video notes",
            crate::core::model::SessionMode::Meeting => "Meeting notes",
            _ => "Session recap",
        };
        output.push_str(&format!("## {heading}\n\n{summary}\n\n"));
    }
    output.push_str("## Transcript\n\n");
    for entry in &session.transcript {
        output.push_str(&format!(
            "**{} · {}**\n\n{}\n\n",
            utc_date(entry.time),
            entry.source.speaker_label(session.mode),
            entry.text
        ));
    }
    if session.transcript.is_empty() {
        output.push_str("_No transcript recorded._\n\n");
    }
    output.push_str("## Suggested answers\n\n");
    for answer in &session.answers {
        output.push_str(&format!(
            "### {}\n\n{}\n\n_Model: {}_\n\n",
            clean(&answer.question),
            answer.text,
            answer.model
        ));
    }
    if session.answers.is_empty() {
        output.push_str("_No answers generated._\n");
    }
    Ok(output)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubtitleFormat {
    Srt,
    Vtt,
}

impl SubtitleFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Srt => "srt",
            Self::Vtt => "vtt",
        }
    }
}

/// Export actual recognition intervals only. Older untimed transcript records
/// remain readable, but cannot establish reliable subtitle cue durations.
pub fn session_subtitles(session: &Session, format: SubtitleFormat) -> Result<String, String> {
    validate_session(session)?;
    let mut entries: Vec<_> = session
        .transcript
        .iter()
        .filter(|entry| {
            entry.source != crate::core::model::Source::Typed
                && entry.start_ms.is_some()
                && entry.end_ms.is_some()
                && !entry.text.trim().is_empty()
        })
        .collect();
    entries.sort_by_key(|entry| entry.start_ms);
    let first = entries
        .first()
        .ok_or("No timed speech is available. Start listening to capture subtitles first.")?;
    let origin = session
        .media_started_at
        .unwrap_or_else(|| first.start_ms.unwrap_or_default()) as f64;
    let offset = session.media_offset_seconds.unwrap_or_default() * 1000.0;
    let mut output = if format == SubtitleFormat::Vtt {
        "WEBVTT\n\n".to_owned()
    } else {
        String::new()
    };
    let mut count = 0;
    for entry in entries {
        let raw_start = entry.start_ms.unwrap_or_default() as f64 - origin + offset;
        let raw_end = entry.end_ms.unwrap_or_default() as f64 - origin + offset;
        // A cue wholly before the selected timeline cannot be displayed.
        if raw_end <= 0.0 {
            continue;
        }
        let start = raw_start.max(0.0).round() as u64;
        let end = (raw_end.max(0.0).round() as u64).max(start + 1);
        let text = subtitle_text(&entry.text);
        if text.is_empty() {
            continue;
        }
        count += 1;
        output.push_str(&format!(
            "{count}\n{} --> {}\n{text}\n\n",
            subtitle_timestamp(start, format),
            subtitle_timestamp(end, format)
        ));
    }
    if count == 0 {
        return Err("No timed speech falls within the subtitle timeline.".into());
    }
    Ok(output)
}

fn subtitle_timestamp(milliseconds: u64, format: SubtitleFormat) -> String {
    let separator = if format == SubtitleFormat::Srt { ',' } else { '.' };
    format!(
        "{:02}:{:02}:{:02}{separator}{:03}",
        milliseconds / 3_600_000,
        milliseconds / 60_000 % 60,
        milliseconds / 1000 % 60,
        milliseconds % 1000
    )
}

fn subtitle_text(text: &str) -> String {
    // Collapse payload line breaks so speech cannot inject extra cue blocks;
    // escape markup so spoken angle brackets remain visible to subtitle players.
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|character| !character.is_control())
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn utc_date(timestamp_ms: u64) -> String {
    // Civil-date conversion from epoch days, keeping exports independent of machine locale.
    let seconds = timestamp_ms / 1000;
    let z = (seconds / 86400) as i64 + 719468;
    let era = z / 146097;
    let day = z - era * 146097;
    let year_of_era = (day - day / 1460 + day / 36524 - day / 146096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let date = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = month_index + if month_index < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }
    format!(
        "{year:04}-{month:02}-{date:02} {:02}:{:02}:{:02} UTC",
        seconds % 86400 / 3600,
        seconds % 3600 / 60,
        seconds % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::{Answer, SessionMode, Source, TranscriptEntry};
    use serde_json::json;

    fn temp() -> PathBuf {
        let path = std::env::temp_dir().join(format!("nextcue-store-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn entry(text: &str, source: Source, start: Option<u64>, end: Option<u64>) -> TranscriptEntry {
        TranscriptEntry {
            id: Uuid::new_v4().to_string(),
            text: text.into(),
            time: start.unwrap_or(1_700_000_000_000),
            source,
            start_ms: start,
            end_ms: end,
        }
    }

    #[test]
    fn version_one_state_migrates_once_and_keeps_a_backup() {
        let directory = temp();
        fs::write(
            directory.join("state.json"),
            serde_json::to_vec(&json!({
                "settings": {"model": "qwen2.5:7b-instruct", "ollamaUrl": "http://127.0.0.1:11434", "language": "en",
                    "autoAnswer": true, "audioSource": "microphone", "inputDevice": ""},
                "sessions": [
                    {"id": "one", "title": "First", "company": "", "role": "", "mode": "Interview", "createdAt": 1.0,
                     "status": "ready", "duration": 0, "context": "", "instructions": "", "transcript": [], "answers": []},
                    {"id": "two/../x", "title": "Second", "company": "", "role": "", "mode": "Meeting", "createdAt": 2,
                     "status": "ended", "duration": 0, "context": "", "instructions": "", "transcript": [], "answers": []}
                ]
            }))
            .unwrap(),
        )
        .unwrap();
        let store = Store::new(directory.clone());
        let loaded = store.load();
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        assert_eq!(loaded.settings.model, "qwen2.5:7b-instruct");
        assert_eq!(loaded.sessions.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["two/../x", "one"]);
        assert!(directory.join("state.json.migrated").exists());
        assert!(!directory.join("state.json").exists());
        // A second launch reads the new layout.
        assert_eq!(Store::new(directory.clone()).load().sessions.len(), 2);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn only_the_changed_session_is_rewritten_and_corrupt_files_are_preserved() {
        let directory = temp();
        let store = Store::new(directory.clone());
        let mut first = Session::new("a".into(), SessionMode::Interview, 10);
        let second = Session::new("b".into(), SessionMode::Meeting, 20);
        store.save_session(&first).unwrap();
        store.save_session(&second).unwrap();
        let second_path = store.session_path("b");
        let before = fs::metadata(&second_path).unwrap().modified().unwrap();
        first.title = "Updated".into();
        store.save_session(&first).unwrap();
        assert_eq!(fs::metadata(&second_path).unwrap().modified().unwrap(), before);
        fs::write(store.sessions_dir().join("broken.json"), b"{").unwrap();
        let loaded = store.load();
        assert_eq!(loaded.sessions.len(), 2);
        assert_eq!(loaded.sessions[1].title, "Updated");
        assert_eq!(loaded.warnings.len(), 1);
        assert!(store.sessions_dir().join("broken.json").exists());
        store.delete_session("a").unwrap();
        store.delete_session("a").unwrap();
        assert_eq!(store.load().sessions.len(), 1);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn unreadable_legacy_state_is_preserved_and_defaults_are_used() {
        let directory = temp();
        fs::write(directory.join("state.json"), b"broken").unwrap();
        let loaded = Store::new(directory.clone()).load();
        assert!(loaded.sessions.is_empty());
        assert_eq!(loaded.warnings.len(), 1);
        assert_eq!(fs::read(directory.join("state.json")).unwrap(), b"broken");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn markdown_export_contains_speakers_answers_and_utc_date() {
        let mut session = Session::new("id".into(), SessionMode::Interview, 1_733_400_000_000);
        session.title = "Backend\nRole".into();
        session.transcript.push(entry("Tell me about yourself?", Source::System, None, None));
        session.answers.push(Answer {
            id: "a".into(),
            question: "Tell me about yourself?".into(),
            text: "- I build Rust tools".into(),
            time: 1,
            model: "qwen".into(),
            duration_ms: None,
            first_token_ms: Some(640),
        });
        let markdown = session_markdown(&session).unwrap();
        assert!(markdown.starts_with("# Backend Role"));
        assert!(markdown.contains("2024-12-05"));
        assert!(markdown.contains("· Interviewer**"));
        assert!(markdown.contains("- I build Rust tools"));
    }

    #[test]
    fn subtitle_exports_sort_real_speech_apply_playhead_offset_and_escape_payloads() {
        let mut session = Session::new("v".into(), SessionMode::Video, 1);
        session.media_started_at = Some(10_000);
        session.media_offset_seconds = Some(5.0);
        session.transcript = vec![
            entry("second <b>", Source::System, Some(13_000), Some(14_500)),
            entry("typed", Source::Typed, Some(10_500), Some(11_000)),
            entry("first\nline", Source::System, Some(11_000), Some(12_000)),
            entry("untimed", Source::System, None, None),
        ];
        let srt = session_subtitles(&session, SubtitleFormat::Srt).unwrap();
        assert_eq!(
            srt,
            "1\n00:00:06,000 --> 00:00:07,000\nfirst line\n\n2\n00:00:08,000 --> 00:00:09,500\nsecond &lt;b&gt;\n\n"
        );
        let vtt = session_subtitles(&session, SubtitleFormat::Vtt).unwrap();
        assert!(vtt.starts_with("WEBVTT\n\n1\n00:00:06.000 --> 00:00:07.000"));
        session.transcript.retain(|entry| entry.start_ms.is_none());
        assert!(session_subtitles(&session, SubtitleFormat::Srt).is_err());
    }

    #[test]
    fn imports_accept_text_documents_only() {
        let directory = temp();
        let resume = directory.join("resume.md");
        fs::write(&resume, "\u{feff}# Resume").unwrap();
        assert_eq!(import_context(&resume).unwrap(), ("resume.md".into(), "# Resume".into()));
        let pdf = directory.join("resume.pdf");
        fs::write(&pdf, b"%PDF").unwrap();
        assert!(import_context(&pdf).is_err());
        let json = directory.join("bad.json");
        fs::write(&json, b"{").unwrap();
        assert!(import_context(&json).is_err());
        assert_eq!(export_filename("My session: 1", "md"), "My-session--1.md");
        assert_eq!(export_filename("///", "srt"), "nextcue-session.srt");
        fs::remove_dir_all(directory).unwrap();
    }
}
