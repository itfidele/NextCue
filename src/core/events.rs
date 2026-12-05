//! Events flowing from background services (audio, inference, network) to the UI.
use crate::core::meeting::MeetingHint;
use crate::core::model::Source;

#[derive(Clone, Debug, PartialEq)]
pub struct UtteranceSegment {
    pub text: String,
    /// Wall-clock capture time in milliseconds since the Unix epoch.
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Clone, Debug)]
pub enum CoreEvent {
    /// A finished utterance (one or more timed Whisper segments).
    Utterance {
        session_id: String,
        source: Source,
        segments: Vec<UtteranceSegment>,
    },
    /// Live caption for speech in progress. Empty text clears the caption.
    Partial {
        session_id: String,
        source: Source,
        text: String,
    },
    /// Voice activity changed for a source.
    Speech {
        session_id: String,
        source: Source,
        speaking: bool,
    },
    VoiceError {
        session_id: String,
        error: String,
    },
    VoiceNotice {
        session_id: String,
        message: String,
    },
    VoiceStatus {
        session_id: String,
        listening: bool,
    },
    VoiceLevel {
        session_id: String,
        source: Source,
        level: f32,
    },
    VoiceProgress {
        progress: u8,
        status: String,
    },
    Token {
        request_id: String,
        token: String,
    },
    MeetingHint(MeetingHint),
}

/// Unbounded, thread-safe sender. Sending never blocks an audio or network thread.
#[derive(Clone)]
pub struct EventSink(async_channel::Sender<CoreEvent>);

impl EventSink {
    pub fn channel() -> (Self, async_channel::Receiver<CoreEvent>) {
        let (sender, receiver) = async_channel::unbounded();
        (Self(sender), receiver)
    }

    pub fn send(&self, event: CoreEvent) {
        let _ = self.0.try_send(event);
    }

    #[cfg(test)]
    pub fn discard() -> Self {
        let (sender, _) = async_channel::unbounded();
        Self(sender)
    }
}
