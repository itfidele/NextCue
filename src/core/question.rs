//! Decides when the other side asked something worth answering.
//!
//! People pause mid-question ("So… tell me about a time when… you disagreed with
//! a manager"). Voice detection ends an utterance at each pause, so the tracker
//! joins utterances that follow within a short gap: a lead-in statement becomes
//! context for the question after it, and a continuation that arrives while an
//! answer is being written replaces that answer with one for the whole question.
use crate::core::model::SessionMode;

/// Utterances closer than this belong to one turn.
const TURN_GAP_MS: u64 = 2_500;
const MAX_CONTEXT_CHARS: usize = 400;

const OPENERS: &[&str] = &[
    "what", "why", "how", "when", "where", "which", "who", "whom", "whose", "do you", "did you",
    "does", "have you", "has", "had you", "can you", "could you", "would you", "will you",
    "are you", "were you", "is there", "is it", "are there", "should", "shall", "may i",
    "describe", "explain", "tell me", "tell us", "walk me", "walk us", "talk me", "give me",
    "give us", "share", "imagine", "suppose", "say you",
];

const PROMPTS: &[&str] = &[
    "tell me about", "tell us about", "walk me through", "walk us through", "take me through",
    "talk me through", "talk about", "give me an example", "give us an example", "an example of",
    "how about", "what about", "i'd like to hear", "i would like to hear", "i'd love to hear",
    "let's talk about", "can you", "could you", "would you", "elaborate", "your experience with",
    "your thoughts on", "your approach to", "how would you", "how do you", "what would you",
    "what is your", "what's your", "why did you", "why do you", "describe a time", "explain how",
    "explain why", "explain what",
];

fn normalize(text: &str) -> String {
    text.to_lowercase()
        .replace(['\u{2019}', '`'], "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn looks_like_question(text: &str, mode: SessionMode) -> bool {
    let normalized = normalize(text);
    let words = normalized.split_whitespace().count();
    if words == 0 {
        return false;
    }
    if normalized.contains('?') {
        return words >= 2;
    }
    if words < 3 {
        return false;
    }
    let trimmed = normalized.trim_start_matches(|c: char| !c.is_alphanumeric());
    // "So, …", "Okay, and …", "Great. …" lead into many questions.
    let body = ["so ", "okay ", "ok ", "and ", "alright ", "great ", "right ", "now ", "well "]
        .iter()
        .fold(trimmed.to_string(), |text, filler| {
            text.strip_prefix(filler).map(str::to_string).unwrap_or(text)
        });
    let body = body.trim_start_matches(|c: char| !c.is_alphanumeric());
    if OPENERS
        .iter()
        .any(|opener| body.starts_with(opener) && body[opener.len()..].starts_with([' ', ',']))
    {
        return true;
    }
    if PROMPTS.iter().any(|prompt| normalized.contains(prompt)) {
        return true;
    }
    // In an interview, a longer turn addressed to the candidate is usually a prompt.
    matches!(mode, SessionMode::Interview | SessionMode::Practice)
        && words >= 8
        && (normalized.contains(" you ") || normalized.contains(" your ") || normalized.ends_with(" you"))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Ignore,
    /// Answer this question.
    Answer(String),
    /// Cancel the automatic answer in progress and answer this fuller question.
    Replace(String),
}

#[derive(Default)]
pub struct TurnTracker {
    context: String,
    context_end_ms: u64,
    question: Option<String>,
    question_end_ms: u64,
}

impl TurnTracker {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The user spoke: the other side's turn is over.
    pub fn user_spoke(&mut self) {
        self.reset();
    }

    /// Feed one finished utterance from the other side.
    pub fn on_utterance(&mut self, text: &str, start_ms: u64, end_ms: u64, mode: SessionMode) -> Decision {
        let text = text.trim();
        if text.is_empty() {
            return Decision::Ignore;
        }
        if let Some(question) = &self.question {
            // The question went on after a pause: answer the whole question instead.
            if start_ms.saturating_sub(self.question_end_ms) <= TURN_GAP_MS {
                let merged = format!("{question} {text}");
                self.question = Some(merged.clone());
                self.question_end_ms = end_ms;
                return Decision::Replace(merged);
            }
        }
        let lead_in = if !self.context.is_empty()
            && start_ms.saturating_sub(self.context_end_ms) <= TURN_GAP_MS
        {
            Some(self.context.clone())
        } else {
            None
        };
        let candidate = match &lead_in {
            Some(context) => format!("{context} {text}"),
            None => text.to_string(),
        };
        if looks_like_question(text, mode) || looks_like_question(&candidate, mode) {
            self.context.clear();
            self.question = Some(candidate.clone());
            self.question_end_ms = end_ms;
            return Decision::Answer(candidate);
        }
        // Keep the most recent statement as possible lead-in for a question.
        let mut context = candidate;
        if context.chars().count() > MAX_CONTEXT_CHARS {
            let skip = context.chars().count() - MAX_CONTEXT_CHARS;
            context = context.chars().skip(skip).collect();
        }
        self.context = context;
        self.context_end_ms = end_ms;
        self.question = None;
        Decision::Ignore
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INTERVIEW: SessionMode = SessionMode::Interview;

    #[test]
    fn recognizes_common_interview_prompts_without_question_marks() {
        for text in [
            "Tell me about yourself",
            "So walk me through your last project",
            "Okay, how would you design a rate limiter",
            "Describe a time you disagreed with your manager",
            "Give me an example of a hard bug you fixed",
            "I'd love to hear about your experience with Kubernetes",
            "Why do you want to work here",
            "Have you used Postgres in production",
            "Any questions for us?",
            "So your role at Stripe involved what exactly",
        ] {
            assert!(looks_like_question(text, INTERVIEW), "{text}");
        }
    }

    #[test]
    fn ignores_statements_and_fillers() {
        for text in ["Great, thanks.", "Okay.", "Mhm", "Let me share my screen", "We are a team of twelve engineers"] {
            assert!(!looks_like_question(text, INTERVIEW), "{text}");
        }
        assert!(!looks_like_question("Our team works mostly on payments and you would join it", SessionMode::Video));
    }

    #[test]
    fn a_lead_in_statement_becomes_context_for_the_question() {
        let mut tracker = TurnTracker::default();
        assert_eq!(tracker.on_utterance("I see you were at Shopify.", 0, 1_500, INTERVIEW), Decision::Ignore);
        assert_eq!(
            tracker.on_utterance("What did you build there?", 2_200, 3_400, INTERVIEW),
            Decision::Answer("I see you were at Shopify. What did you build there?".into())
        );
    }

    #[test]
    fn a_continuation_replaces_the_answer_in_progress() {
        let mut tracker = TurnTracker::default();
        assert_eq!(
            tracker.on_utterance("Tell me about a time when", 0, 1_200, INTERVIEW),
            Decision::Answer("Tell me about a time when".into())
        );
        assert_eq!(
            tracker.on_utterance("you had to push back on a deadline.", 1_900, 3_800, INTERVIEW),
            Decision::Replace("Tell me about a time when you had to push back on a deadline.".into())
        );
        // After a long pause the next utterance is a new turn.
        assert_eq!(
            tracker.on_utterance("Great answer.", 30_000, 31_000, INTERVIEW),
            Decision::Ignore
        );
    }

    #[test]
    fn the_user_speaking_ends_the_turn() {
        let mut tracker = TurnTracker::default();
        tracker.on_utterance("What languages do you use?", 0, 1_000, INTERVIEW);
        tracker.user_spoke();
        assert_eq!(
            tracker.on_utterance("Mostly Rust, I see.", 1_500, 2_500, INTERVIEW),
            Decision::Ignore
        );
    }
}
