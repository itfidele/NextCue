//! Pinned, hash-verified speech models. Only setup downloads them.
use serde::{Deserialize, Serialize};

/// Speed/accuracy choice for local transcription.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpeechModel {
    /// Whisper Base, 5-bit quantized: ~57 MB, fastest.
    #[default]
    Fast,
    /// Whisper Small, 5-bit quantized: ~181 MB, better with accents and jargon.
    Accurate,
}

impl SpeechModel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Fast => "Fast",
            Self::Accurate => "Accurate",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelFile {
    pub file: &'static str,
    pub url: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
    pub description: &'static str,
}

impl ModelFile {
    pub fn megabytes(&self) -> u64 {
        self.bytes.div_ceil(1024 * 1024)
    }
}

const BASE_EN_Q5: ModelFile = ModelFile {
    file: "ggml-base.en-q5_1.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base.en-q5_1.bin",
    bytes: 59_721_011,
    sha256: "4baf70dd0d7c4247ba2b81fafd9c01005ac77c2f9ef064e00dcf195d0e2fdd2f",
    description: "Whisper Base English (5-bit)",
};
const BASE_Q5: ModelFile = ModelFile {
    file: "ggml-base-q5_1.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base-q5_1.bin",
    bytes: 59_707_625,
    sha256: "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
    description: "Whisper Base multilingual (5-bit)",
};
const SMALL_EN_Q5: ModelFile = ModelFile {
    file: "ggml-small.en-q5_1.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small.en-q5_1.bin",
    bytes: 190_098_681,
    sha256: "bfdff4894dcb76bbf647d56263ea2a96645423f1669176f4844a1bf8e478ad30",
    description: "Whisper Small English (5-bit)",
};
const SMALL_Q5: ModelFile = ModelFile {
    file: "ggml-small-q5_1.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small-q5_1.bin",
    bytes: 190_085_487,
    sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
    description: "Whisper Small multilingual (5-bit)",
};

/// The full-precision model downloaded by NextCue 0.1. It is still accepted for the
/// Fast choice so existing installs keep working until the smaller model is fetched.
pub const LEGACY_BASE: ModelFile = ModelFile {
    file: "ggml-base.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base.bin",
    bytes: 147_951_465,
    sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
    description: "Whisper Base (full precision)",
};

/// Silero voice-activity detection, run by whisper.cpp: tells speech from noise in 32 ms frames.
pub const SILERO_VAD: ModelFile = ModelFile {
    file: "ggml-silero-v5.1.2.bin",
    url: "https://huggingface.co/ggml-org/whisper-vad/resolve/9ffd54a1e1ee413ddf265af9913beaf518d1639b/ggml-silero-v5.1.2.bin",
    bytes: 885_098,
    sha256: "29940d98d42b91fbd05ce489f3ecf7c72f0a42f027e4875919a28fb4c04ea2cf",
    description: "Silero voice activity detection",
};

/// English-only models are smaller-error and faster for English; any other
/// language (or automatic detection) needs a multilingual model.
pub fn whisper_file(model: SpeechModel, language: &str) -> ModelFile {
    let english = language.eq_ignore_ascii_case("en");
    match (model, english) {
        (SpeechModel::Fast, true) => BASE_EN_Q5,
        (SpeechModel::Fast, false) => BASE_Q5,
        (SpeechModel::Accurate, true) => SMALL_EN_Q5,
        (SpeechModel::Accurate, false) => SMALL_Q5,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_uses_english_models_and_other_languages_use_multilingual() {
        assert_eq!(whisper_file(SpeechModel::Fast, "en").file, "ggml-base.en-q5_1.bin");
        assert_eq!(whisper_file(SpeechModel::Fast, "auto").file, "ggml-base-q5_1.bin");
        assert_eq!(whisper_file(SpeechModel::Accurate, "fr").file, "ggml-small-q5_1.bin");
        assert_eq!(whisper_file(SpeechModel::Accurate, "EN").file, "ggml-small.en-q5_1.bin");
    }

    #[test]
    fn every_download_is_pinned_and_hashed() {
        for file in [BASE_EN_Q5, BASE_Q5, SMALL_EN_Q5, SMALL_Q5, LEGACY_BASE, SILERO_VAD] {
            assert!(file.url.starts_with("https://huggingface.co/"));
            assert!(file.url.ends_with(file.file));
            assert!(!file.url.contains("/main/"), "{} must pin a commit", file.file);
            assert_eq!(file.sha256.len(), 64);
            assert!(file.bytes > 0);
        }
        const { assert!(BASE_EN_Q5.bytes < LEGACY_BASE.bytes / 2) };
    }
}
