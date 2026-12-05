//! Settings: AI provider, listening, shortcuts, background behavior, appearance.
use super::model::AppModel;
use super::theme::{self, card, hint, palette, pill, section_title, segmented, setting_row, Palette};
use crate::core::anthropic;
use crate::core::model::{AnswerProvider, CaptureMode, MeetingAction, ThemePreference};
use crate::core::voice::models::SpeechModel;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::select::{Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, IndexPath, Sizable};
use gpui_kit::*;
use gpui_kit::prelude::*;

const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("auto", "Detect automatically"),
    ("es", "Spanish"),
    ("fr", "French"),
    ("de", "German"),
    ("pt", "Portuguese"),
    ("it", "Italian"),
    ("nl", "Dutch"),
    ("pl", "Polish"),
    ("tr", "Turkish"),
    ("ru", "Russian"),
    ("uk", "Ukrainian"),
    ("ar", "Arabic"),
    ("hi", "Hindi"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("zh", "Chinese"),
    ("vi", "Vietnamese"),
    ("id", "Indonesian"),
    ("sv", "Swedish"),
    ("sw", "Swahili"),
];

#[derive(Clone, PartialEq)]
pub struct Choice {
    value: String,
    label: SharedString,
}

impl SelectItem for Choice {
    type Value = String;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }
}

/// A select whose items follow live data (installed models, audio devices).
struct Dropdown {
    state: Entity<SelectState<Vec<Choice>>>,
    items: Vec<(String, String)>,
    selected: Option<String>,
}

impl Dropdown {
    fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            state: cx.new(|cx| SelectState::new(Vec::new(), None, window, cx)),
            items: Vec::new(),
            selected: None,
        }
    }

    /// Update items only when they change; setting them every frame would loop renders.
    fn sync(&mut self, items: Vec<(String, String)>, selected: &str, window: &mut Window, cx: &mut App) {
        let selected = Some(selected.to_string());
        if items == self.items && selected == self.selected {
            return;
        }
        let index = items.iter().position(|(value, _)| Some(value) == selected.as_ref());
        let choices: Vec<Choice> = items
            .iter()
            .map(|(value, label)| Choice {
                value: value.clone(),
                label: label.clone().into(),
            })
            .collect();
        self.state.update(cx, |state, cx| {
            state.set_items(choices, window, cx);
            if let Some(index) = index {
                state.set_selected_index(Some(IndexPath::new(index)), window, cx);
            }
        });
        self.items = items;
        self.selected = selected;
    }
}

pub struct SettingsView {
    model: Entity<AppModel>,
    ollama_model: Dropdown,
    ollama_url: Entity<InputState>,
    chatgpt_model: Dropdown,
    anthropic_model: Dropdown,
    anthropic_key: Entity<InputState>,
    jev_key: Entity<InputState>,
    language: Dropdown,
    microphone: Dropdown,
    system_audio: Dropdown,
    meeting_action: Dropdown,
    answer_shortcut: Entity<InputState>,
    visibility_shortcut: Entity<InputState>,
    meeting_shortcut: Entity<InputState>,
    shortcuts_loaded: bool,
    _subscriptions: Vec<Subscription>,
}

impl SettingsView {
    pub fn new(model: Entity<AppModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let ollama_model = Dropdown::new(window, cx);
        let chatgpt_model = Dropdown::new(window, cx);
        let anthropic_model = Dropdown::new(window, cx);
        let language = Dropdown::new(window, cx);
        let microphone = Dropdown::new(window, cx);
        let system_audio = Dropdown::new(window, cx);
        let meeting_action = Dropdown::new(window, cx);
        let url = model.read(cx).settings.ollama_url.clone();
        let ollama_url = cx.new(|cx| InputState::new(window, cx).default_value(url));
        let anthropic_key = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("sk-ant-…"));
        let jev_key = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Jev API key"));
        let shortcut = |cx: &mut Context<Self>, window: &mut Window| cx.new(|cx| InputState::new(window, cx));
        let answer_shortcut = shortcut(cx, window);
        let visibility_shortcut = shortcut(cx, window);
        let meeting_shortcut = shortcut(cx, window);
        let subscriptions = vec![
            cx.observe(&model, |_, _, cx| cx.notify()),
            Self::on_select(&ollama_model, window, cx, |model, value, cx| {
                model.update_settings(cx, |settings| settings.model = value)
            }),
            Self::on_select(&chatgpt_model, window, cx, |model, value, cx| {
                model.update_settings(cx, |settings| settings.chatgpt_model = value)
            }),
            Self::on_select(&anthropic_model, window, cx, |model, value, cx| {
                model.update_settings(cx, |settings| settings.anthropic_model = value)
            }),
            Self::on_select(&language, window, cx, |model, value, cx| {
                model.update_settings(cx, |settings| settings.language = value)
            }),
            Self::on_select(&microphone, window, cx, |model, value, cx| {
                model.update_settings(cx, |settings| settings.input_device = value)
            }),
            Self::on_select(&system_audio, window, cx, |model, value, cx| {
                model.update_settings(cx, |settings| settings.system_device = value)
            }),
            Self::on_select(&meeting_action, window, cx, |model, value, cx| {
                let action = match value.as_str() {
                    "prompt" => MeetingAction::Prompt,
                    "listen-notes" => MeetingAction::ListenNotes,
                    "listen-answer" => MeetingAction::ListenAnswer,
                    _ => MeetingAction::None,
                };
                model.update_settings(cx, |settings| settings.meeting_action = action)
            }),
        ];
        Self {
            model,
            ollama_model,
            ollama_url,
            chatgpt_model,
            anthropic_model,
            anthropic_key,
            jev_key,
            language,
            microphone,
            system_audio,
            meeting_action,
            answer_shortcut,
            visibility_shortcut,
            meeting_shortcut,
            shortcuts_loaded: false,
            _subscriptions: subscriptions,
        }
    }

    fn on_select(
        dropdown: &Dropdown,
        window: &mut Window,
        cx: &mut Context<Self>,
        apply: impl Fn(&mut AppModel, String, &mut Context<AppModel>) + 'static,
    ) -> Subscription {
        cx.subscribe_in(&dropdown.state, window, move |this, _, event: &SelectEvent<Vec<Choice>>, _, cx| {
            let SelectEvent::Confirm(Some(value)) = event else {
                return;
            };
            let value = value.clone();
            this.model.update(cx, |model, cx| apply(model, value, cx));
        })
    }

    fn sync_dropdowns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.read(cx);
        let settings = model.settings.clone();
        let mut models: Vec<(String, String)> =
            model.ollama.models.iter().map(|name| (name.clone(), name.clone())).collect();
        if !models.iter().any(|(name, _)| *name == settings.model) {
            models.insert(0, (settings.model.clone(), format!("{} (not installed)", settings.model)));
        }
        let chatgpt: Vec<(String, String)> = model
            .chatgpt
            .as_ref()
            .map(|status| {
                status
                    .models
                    .iter()
                    .map(|model| (model.slug.clone(), model.display_name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let mut claude_models: Vec<(String, String)> = anthropic::MODELS
            .iter()
            .map(|(id, label)| (id.to_string(), label.to_string()))
            .collect();
        if !claude_models.iter().any(|(id, _)| *id == settings.anthropic_model) {
            claude_models.push((settings.anthropic_model.clone(), settings.anthropic_model.clone()));
        }
        let devices: Vec<(String, String)> = model
            .devices
            .iter()
            .map(|device| (device.id.clone(), device.name.clone()))
            .collect();
        let mut system_devices: Vec<(String, String)> = vec![(String::new(), "Not set".into())];
        system_devices.extend(devices.iter().filter(|(id, _)| id != "default").cloned());
        let languages: Vec<(String, String)> = LANGUAGES
            .iter()
            .map(|(code, name)| (code.to_string(), name.to_string()))
            .collect();
        let actions = vec![
            ("none".to_string(), "Do nothing".to_string()),
            ("prompt".into(), "Ask me what to do".into()),
            ("listen-notes".into(), "Start listening and take notes".into()),
            ("listen-answer".into(), "Start listening and answer questions".into()),
        ];
        let action = match settings.meeting_action {
            MeetingAction::None => "none",
            MeetingAction::Prompt => "prompt",
            MeetingAction::ListenNotes => "listen-notes",
            MeetingAction::ListenAnswer => "listen-answer",
        };
        self.ollama_model.sync(models, &settings.model, window, cx);
        self.chatgpt_model.sync(chatgpt, &settings.chatgpt_model, window, cx);
        self.anthropic_model.sync(claude_models, &settings.anthropic_model, window, cx);
        self.language.sync(languages, &settings.language, window, cx);
        self.microphone.sync(devices, &settings.input_device, window, cx);
        self.system_audio.sync(system_devices, &settings.system_device, window, cx);
        self.meeting_action.sync(actions, action, window, cx);
        if !self.shortcuts_loaded {
            self.shortcuts_loaded = true;
            for (input, value) in [
                (&self.answer_shortcut, settings.answer_shortcut.clone()),
                (&self.visibility_shortcut, settings.visibility_shortcut.clone()),
                (&self.meeting_shortcut, settings.meeting_shortcut.clone()),
            ] {
                input.update(cx, |state, cx| state.set_value(value, window, cx));
            }
        }
    }

    fn ai_section(&mut self, palette: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let settings = model.settings.clone();
        let provider = settings.answer_provider;
        let ready = model.provider_ready();
        let entity = self.model.clone();
        let options = [
            (AnswerProvider::Local, "Ollama · local"),
            (AnswerProvider::Anthropic, "Claude API"),
            (AnswerProvider::Chatgpt, "ChatGPT"),
            (AnswerProvider::Claude, "Claude Code"),
        ];
        let status = match &ready {
            Ok(()) => pill("Ready", palette.success, palette),
            Err(_) => pill("Needs attention", palette.warning, palette),
        };
        let detail: AnyElement = match provider {
            AnswerProvider::Local => {
                let ollama = model.ollama.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(setting_row(
                        "Ollama",
                        if ollama.running {
                            format!("Running with {} installed models. Answers never leave this computer.", ollama.models.len())
                        } else {
                            ollama.error.clone().unwrap_or_else(|| "Not running.".into())
                        },
                        div()
                            .flex()
                            .gap(px(8.))
                            .when(!ollama.running, |this| {
                                this.child(Button::new("start-ollama").small().primary().label("Start Ollama").on_click(
                                    cx.listener(|this, _, _, cx| this.model.update(cx, |model, cx| model.start_ollama(cx))),
                                ))
                            })
                            .child(Button::new("refresh-ollama").small().icon(IconName::RefreshCw).on_click(cx.listener(
                                |this, _, _, cx| this.model.update(cx, |model, cx| model.refresh_ollama(cx)),
                            ))),
                        palette,
                    ))
                    .child(setting_row(
                        "Model",
                        "A 3–4B model (default qwen2.5:3b-instruct) answers fastest and uses about 2 GB of memory.",
                        div().w(px(260.)).child(Select::new(&self.ollama_model.state).small()),
                        palette,
                    ))
                    .child(setting_row(
                        "Ollama address",
                        "Loopback only, for privacy.",
                        div().w(px(260.)).flex().gap(px(6.)).child(div().flex_1().child(Input::new(&self.ollama_url).small())).child(
                            Button::new("save-url").small().label("Save").on_click(cx.listener(|this, _, _, cx| {
                                let url = this.ollama_url.read(cx).value().trim().to_string();
                                this.model.update(cx, |model, cx| {
                                    model.update_settings(cx, |settings| settings.ollama_url = url);
                                    model.refresh_ollama(cx);
                                })
                            })),
                        ),
                        palette,
                    ))
                    .into_any_element()
            }
            AnswerProvider::Anthropic => {
                let configured = model.anthropic_configured;
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(setting_row(
                        "API key",
                        if configured {
                            "Saved in your system keychain. Questions and session background are sent to Anthropic."
                        } else {
                            "Streams straight from Anthropic: the fastest first word. The key stays in your keychain."
                        },
                        div()
                            .flex()
                            .gap(px(6.))
                            .w(px(320.))
                            .child(div().flex_1().child(Input::new(&self.anthropic_key).small()))
                            .child(Button::new("save-anthropic").small().primary().label("Save").on_click(cx.listener(
                                |this, _, window, cx| {
                                    let key = this.anthropic_key.read(cx).value().to_string();
                                    let result = this.model.read(cx).core.anthropic.save_key(&key);
                                    this.anthropic_key.update(cx, |state, cx| state.set_value("", window, cx));
                                    this.model.update(cx, |model, cx| match result {
                                        Ok(()) => {
                                            model.anthropic_configured = true;
                                            model.notify_timed("Claude API key saved.", false, cx);
                                        }
                                        Err(error) => model.notify_timed(error, true, cx),
                                    });
                                },
                            )))
                            .when(configured, |this| {
                                this.child(Button::new("remove-anthropic").small().ghost().icon(IconName::Trash).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        let result = this.model.read(cx).core.anthropic.delete_key();
                                        this.model.update(cx, |model, cx| {
                                            model.anthropic_configured = false;
                                            if let Err(error) = result {
                                                model.notify_timed(error, true, cx);
                                            }
                                            cx.notify();
                                        });
                                    }),
                                ))
                            }),
                        palette,
                    ))
                    .child(setting_row(
                        "Model",
                        "Haiku is the quickest for live answers.",
                        div().w(px(260.)).child(Select::new(&self.anthropic_model.state).small()),
                        palette,
                    ))
                    .into_any_element()
            }
            AnswerProvider::Chatgpt => {
                let status = model.chatgpt.clone();
                let connected = status.as_ref().is_some_and(|status| status.connected);
                let busy = model.chatgpt_busy;
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(setting_row(
                        "ChatGPT account",
                        match &status {
                            Some(status) if status.connected => format!(
                                "Connected{}{}",
                                status.email.as_ref().map(|email| format!(" as {email}")).unwrap_or_default(),
                                if status.plan_usage { "" } else { " · plan usage is not enabled" }
                            ),
                            Some(status) => status.error.clone().unwrap_or_else(|| "Not connected.".into()),
                            None => "Checking…".into(),
                        },
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(if connected {
                                Button::new("chatgpt-signout").small().label("Sign out").on_click(cx.listener(|this, _, _, cx| {
                                    let core = this.model.read(cx).core.clone();
                                    let task = core.spawn({
                                        let core = core.clone();
                                        async move { core.chatgpt.sign_out().await }
                                    });
                                    this.model.update(cx, |model, cx| {
                                        model.chatgpt_busy = true;
                                        cx.spawn(async move |model, cx| {
                                            let result = task.await.map_err(|error| error.to_string()).and_then(|r| r);
                                            let _ = model.update(cx, |model, cx| {
                                                model.chatgpt_busy = false;
                                                match result {
                                                    Ok(status) => model.chatgpt = Some(status),
                                                    Err(error) => model.notify_timed(error, true, cx),
                                                }
                                                cx.notify();
                                            });
                                        })
                                        .detach();
                                    });
                                }))
                            } else {
                                Button::new("chatgpt-connect").small().primary().loading(busy).label("Connect").on_click(cx.listener(
                                    |this, _, _, cx| {
                                        let core = this.model.read(cx).core.clone();
                                        let task = core.spawn({
                                            let core = core.clone();
                                            async move { core.chatgpt.sign_in(None).await }
                                        });
                                        this.model.update(cx, |model, cx| {
                                            model.chatgpt_busy = true;
                                            model.notify_timed("Finish signing in to ChatGPT in your browser.", false, cx);
                                            cx.spawn(async move |model, cx| {
                                                let result = task.await.map_err(|error| error.to_string()).and_then(|r| r);
                                                let _ = model.update(cx, |model, cx| {
                                                    model.chatgpt_busy = false;
                                                    match result {
                                                        Ok(status) => model.chatgpt = Some(status),
                                                        Err(error) => model.notify_timed(error, true, cx),
                                                    }
                                                    cx.notify();
                                                });
                                            })
                                            .detach();
                                        });
                                    },
                                ))
                            })
                            .child(Button::new("chatgpt-refresh").small().icon(IconName::RefreshCw).tooltip("Refresh models").on_click(
                                cx.listener(|this, _, _, cx| {
                                    let core = this.model.read(cx).core.clone();
                                    let task = core.spawn({
                                        let core = core.clone();
                                        async move { core.chatgpt.status(true).await }
                                    });
                                    this.model.update(cx, |_, cx| {
                                        cx.spawn(async move |model, cx| {
                                            if let Ok(status) = task.await {
                                                let _ = model.update(cx, |model, cx| {
                                                    model.chatgpt = Some(status);
                                                    cx.notify();
                                                });
                                            }
                                        })
                                        .detach();
                                    });
                                }),
                            )),
                        palette,
                    ))
                    .when(connected, |this| {
                        this.child(setting_row(
                            "Model",
                            "NextCue asks for the least reasoning the model allows, so the first word arrives fast.",
                            div().w(px(260.)).child(Select::new(&self.chatgpt_model.state).small()),
                            palette,
                        ))
                    })
                    .child(hint(
                        "Uses your ChatGPT plan through OpenAI sign-in. Plan terms and usage limits apply.",
                        palette,
                    ))
                    .into_any_element()
            }
            AnswerProvider::Claude => {
                let status = model.claude.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(setting_row(
                        "Claude Code",
                        match &status {
                            Some(status) if status.connected && status.subscription => format!(
                                "Signed in{}. Each answer starts Claude Code, so the Claude API option is faster.",
                                status.email.as_ref().map(|email| format!(" as {email}")).unwrap_or_default()
                            ),
                            Some(status) => status.detail.clone().unwrap_or_else(|| "Not connected.".into()),
                            None => "Checking…".into(),
                        },
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(Button::new("claude-guide").small().icon(IconName::ExternalLink).label("Setup guide").on_click(
                                |_, _, cx| cx.open_url("https://code.claude.com/docs/en/setup"),
                            ))
                            .child(Button::new("claude-check").small().icon(IconName::RefreshCw).on_click(cx.listener(
                                |this, _, _, cx| this.model.update(cx, |model, cx| model.refresh_status(cx)),
                            ))),
                        palette,
                    ))
                    .into_any_element()
            }
        };
        card(palette)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_title("Your AI", palette))
                    .child(status),
            )
            .child(segmented("provider", &options, provider, palette, move |value, _, cx| {
                entity.update(cx, |model, cx| {
                    model.update_settings(cx, |settings| settings.answer_provider = value);
                    model.refresh_status(cx);
                })
            }))
            .child(detail)
            .children(ready.err().map(|error| hint(error, palette)))
    }

    fn listening_section(&mut self, palette: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let settings = model.settings.clone();
        let voice = model.voice.clone();
        let progress = model.voice_progress.clone();
        let setup_running = model.setup_running;
        let entity = self.model.clone();
        let entity_capture = self.model.clone();
        let mac = cfg!(target_os = "macos");
        let ready = voice.as_ref().is_some_and(|status| status.ready);
        let legacy = voice.as_ref().is_some_and(|status| status.legacy);
        let status_text = match &voice {
            Some(status) if status.ready => format!(
                "{}{} · runs on this device{}",
                status.model.description,
                if legacy { " (0.1 model in use)" } else { "" },
                if cfg!(target_os = "macos") { " with the GPU" } else { "" }
            ),
            Some(status) => status.error.clone().unwrap_or_default(),
            None => "Checking…".into(),
        };
        let progress_bar = progress.map(|(percent, label)| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(hint(format!("{label} · {percent}%"), palette))
                .child(
                    div()
                        .h(px(6.))
                        .w_full()
                        .rounded(px(99.))
                        .bg(palette.panel_raised)
                        .child(
                            div()
                                .h_full()
                                .w(relative(percent as f32 / 100.0))
                                .rounded(px(99.))
                                .bg(palette.accent),
                        ),
                )
        });
        let toggles = [
            (
                "auto-answer",
                "Answer questions automatically",
                "Start an answer the moment a question ends. A follow-on sentence replaces it with a fuller answer.",
                settings.auto_answer,
                0,
            ),
            (
                "live-captions",
                "Live captions",
                "Show words while people speak. Turn off to save power on older computers.",
                settings.live_captions,
                1,
            ),
        ];
        let mut section = card(palette)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_title("Listening & transcription", palette))
                    .child(if ready {
                        pill("Ready", palette.success, palette)
                    } else {
                        pill("Setup needed", palette.warning, palette)
                    }),
            )
            .child(setting_row(
                "Speech model",
                status_text,
                div()
                    .flex()
                    .gap(px(8.))
                    .child(segmented(
                        "speech-model",
                        &[(SpeechModel::Fast, "Fast · 57 MB"), (SpeechModel::Accurate, "Accurate · 181 MB")],
                        settings.speech_model,
                        palette,
                        move |value, _, cx| entity.update(cx, |model, cx| model.update_settings(cx, |settings| settings.speech_model = value)),
                    ))
                    .when(!ready || legacy, |this| {
                        this.child(
                            Button::new("setup-voice")
                                .small()
                                .primary()
                                .loading(setup_running)
                                .label(if legacy { "Upgrade" } else { "Set up" })
                                .on_click(cx.listener(|this, _, _, cx| this.model.update(cx, |model, cx| model.setup_voice(cx)))),
                        )
                    }),
                palette,
            ))
            .children(progress_bar)
            .child(setting_row(
                "Language",
                "English uses English-only models, which are faster and more accurate.",
                div().w(px(220.)).child(Select::new(&self.language.state).small()),
                palette,
            ))
            .child(setting_row(
                "Listen to",
                "Hearing both sides labels who spoke, and only their questions trigger answers. Headphones avoid echo.",
                segmented(
                    "capture-mode",
                    &[
                        (CaptureMode::Both, "Both sides"),
                        (CaptureMode::System, "Their audio"),
                        (CaptureMode::Microphone, "My mic"),
                    ],
                    settings.capture(),
                    palette,
                    move |value, _, cx| {
                        entity_capture.update(cx, |model, cx| model.update_settings(cx, |settings| settings.capture_mode = Some(value)))
                    },
                ),
                palette,
            ))
            .child(setting_row(
                "Your microphone",
                "Used for your side of the conversation.",
                div().w(px(260.)).child(Select::new(&self.microphone.state).small()),
                palette,
            ))
            .child(setting_row(
                "Their audio",
                if mac {
                    "macOS system audio (needs Screen & System Audio Recording permission the first time)."
                } else {
                    "Choose a loopback or virtual input (for example VB-Cable or a PulseAudio monitor) carrying the call."
                },
                if mac {
                    div().child(pill("Mac system audio", palette.them, palette)).into_any_element()
                } else {
                    div().w(px(260.)).child(Select::new(&self.system_audio.state).small()).into_any_element()
                },
                palette,
            ));
        for (id, title, description, checked, index) in toggles {
            section = section.child(setting_row(
                title,
                description,
                Switch::new(id).checked(checked).on_click(cx.listener(move |this, value: &bool, _, cx| {
                    let value = *value;
                    this.model.update(cx, |model, cx| {
                        model.update_settings(cx, |settings| {
                            if index == 0 {
                                settings.auto_answer = value
                            } else {
                                settings.live_captions = value
                            }
                        })
                    })
                })),
                palette,
            ));
        }
        section
    }

    fn shortcuts_section(&mut self, palette: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.model.read(cx).hotkeys.clone();
        let row = |label: &'static str, description: &'static str, input: &Entity<InputState>, available: bool| {
            setting_row(
                label,
                description,
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().w(px(240.)).child(Input::new(input).small()))
                    .child(if available {
                        pill("Active", palette.success, palette)
                    } else {
                        pill("Unavailable", palette.warning, palette)
                    }),
                palette,
            )
        };
        card(palette)
            .child(section_title("Shortcuts", palette))
            .child(row("Show answer overlay", "Toggles the floating answer card from any app.", &self.answer_shortcut, status.answer))
            .child(row("Hide / show NextCue", "Ctrl/⌘+Shift+H always works as a backup.", &self.visibility_shortcut, status.visibility))
            .child(row("Meeting trigger", "Runs your meeting action below.", &self.meeting_shortcut, status.meeting))
            .child(
                div().flex().justify_end().child(
                    Button::new("save-shortcuts").small().primary().label("Save shortcuts").on_click(cx.listener(|this, _, _, cx| {
                        let answer = this.answer_shortcut.read(cx).value().trim().to_string();
                        let visibility = this.visibility_shortcut.read(cx).value().trim().to_string();
                        let meeting = this.meeting_shortcut.read(cx).value().trim().to_string();
                        let result = super::configure_hotkeys(&answer, &visibility, &meeting);
                        this.model.update(cx, |model, cx| match result {
                            Ok(status) => {
                                model.hotkeys = status;
                                model.update_settings(cx, |settings| {
                                    settings.answer_shortcut = answer;
                                    settings.visibility_shortcut = visibility;
                                    settings.meeting_shortcut = meeting;
                                });
                                model.notify_timed("Shortcuts saved.", false, cx);
                            }
                            Err(error) => model.notify_timed(error, true, cx),
                        });
                    })),
                ),
            )
    }

    fn background_section(&mut self, palette: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let settings = model.settings.clone();
        let tray = model.tray_available;
        let browser = model.browser.clone();
        let jev_configured = model.jev_configured;
        let toggle = |id: &'static str, checked: bool, disabled: bool, apply: fn(&mut crate::core::model::Settings, bool), cx: &mut Context<Self>| {
            Switch::new(id)
                .checked(checked)
                .disabled(disabled)
                .on_click(cx.listener(move |this, value: &bool, _, cx| {
                    let value = *value;
                    this.model.update(cx, |model, cx| model.update_settings(cx, |settings| apply(settings, value)))
                }))
        };
        card(palette)
            .child(section_title("Background & meetings", palette))
            .child(setting_row(
                "Keep running in the menu bar",
                if tray {
                    "Closing the window keeps NextCue available from the tray."
                } else {
                    "The system tray is unavailable here, so closing the window quits."
                },
                toggle("run-background", settings.run_in_background, !tray, |s, v| s.run_in_background = v, cx),
                palette,
            ))
            .child(setting_row(
                "Start hidden",
                "Open quietly in the tray at login.",
                toggle("start-hidden", settings.start_hidden, !tray, |s, v| s.start_hidden = v, cx),
                palette,
            ))
            .child(setting_row(
                "Meeting hints",
                "Notice when Zoom, Teams, or a browser meeting page opens. Never starts listening on its own unless you choose an action.",
                toggle("meeting-detection", settings.meeting_detection, false, |s, v| s.meeting_detection = v, cx),
                palette,
            ))
            .child(setting_row(
                "When a meeting starts",
                "Also used by the meeting shortcut and tray menu.",
                div().w(px(300.)).child(Select::new(&self.meeting_action.state).small()),
                palette,
            ))
            .when(settings.meeting_detection, |this| {
                this.child(setting_row(
                    "Browser companion",
                    match &browser {
                        Some(connection) if connection.available => format!(
                            "Pair the extension with port {} and code {}",
                            connection.port.unwrap_or_default(),
                            connection.token.clone().unwrap_or_default()
                        ),
                        Some(connection) => connection.detail.clone().unwrap_or_default(),
                        None => "Optional: detects Meet and other browser meetings.".into(),
                    },
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(Button::new("browser-code").small().label("Show pairing code").on_click(cx.listener(|this, _, _, cx| {
                            let core = this.model.read(cx).core.clone();
                            let task = core.spawn({
                                let core = core.clone();
                                async move { core.browser.get_connection().await }
                            });
                            this.model.update(cx, |_, cx| {
                                cx.spawn(async move |model, cx| {
                                    if let Ok(connection) = task.await {
                                        let _ = model.update(cx, |model, cx| {
                                            model.browser = Some(connection);
                                            cx.notify();
                                        });
                                    }
                                })
                                .detach();
                            });
                        })))
                        .child(Button::new("browser-folder").small().icon(IconName::ExternalLink).label("Extension files").on_click(
                            |_, _, cx| {
                                if let Some(folder) = companion_folder() {
                                    cx.open_url(&format!("file://{}", folder.display()));
                                }
                            },
                        )),
                    palette,
                ))
            })
            .child(setting_row(
                "Jev context hints",
                if jev_configured {
                    "Checks context alongside each answer (sent to TypeSafe). Never delays the answer."
                } else {
                    "Optional. Add a Jev API key to enable."
                },
                div()
                    .flex()
                    .gap(px(8.))
                    .items_center()
                    .when(!jev_configured, |this| {
                        this.child(div().w(px(200.)).child(Input::new(&self.jev_key).small())).child(
                            Button::new("save-jev").small().label("Save").on_click(cx.listener(|this, _, window, cx| {
                                let key = this.jev_key.read(cx).value().to_string();
                                let result = this.model.read(cx).core.jev.save_key(key);
                                this.jev_key.update(cx, |state, cx| state.set_value("", window, cx));
                                this.model.update(cx, |model, cx| match result {
                                    Ok(_) => {
                                        model.jev_configured = true;
                                        cx.notify();
                                    }
                                    Err(error) => model.notify_timed(error, true, cx),
                                });
                            })),
                        )
                    })
                    .when(jev_configured, |this| {
                        this.child(toggle("jev", settings.jev_enabled, false, |s, v| s.jev_enabled = v, cx)).child(
                            Button::new("remove-jev").small().ghost().icon(IconName::Trash).on_click(cx.listener(|this, _, _, cx| {
                                let _ = this.model.read(cx).core.jev.delete_key();
                                this.model.update(cx, |model, cx| {
                                    model.jev_configured = false;
                                    model.update_settings(cx, |settings| settings.jev_enabled = false);
                                });
                            })),
                        )
                    }),
                palette,
            ))
    }

    fn appearance_section(&mut self, palette: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let theme_preference = model.settings.theme;
        let data_dir = model.core.data_dir.clone();
        let entity = self.model.clone();
        card(palette)
            .child(section_title("Appearance & privacy", palette))
            .child(setting_row(
                "Theme",
                "Dark is easiest on the eyes during calls.",
                segmented(
                    "theme",
                    &[
                        (ThemePreference::Dark, "Dark"),
                        (ThemePreference::Light, "Light"),
                        (ThemePreference::System, "System"),
                    ],
                    theme_preference,
                    palette,
                    move |value, window, cx| {
                        entity.update(cx, |model, cx| model.update_settings(cx, |settings| settings.theme = value));
                        theme::apply(value, Some(window), cx);
                    },
                ),
                palette,
            ))
            .child(setting_row(
                "Your data",
                format!(
                    "Sessions are plain JSON files in {}. Audio is processed in memory and never saved.",
                    data_dir.display()
                ),
                Button::new("open-data").small().icon(IconName::ExternalLink).label("Open folder").on_click(move |_, _, cx| {
                    cx.open_url(&format!("file://{}", data_dir.display()))
                }),
                palette,
            ))
    }
}

fn companion_folder() -> Option<std::path::PathBuf> {
    let executable = std::env::current_exe().ok()?;
    let parent = executable.parent()?;
    [
        parent.join("../Resources/browser-companion"),
        parent.join("browser-companion"),
        parent.join("../../browser-extension"),
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("browser-extension"),
    ]
    .into_iter()
    .find(|path| path.join("manifest.json").is_file())
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        self.sync_dropdowns(window, cx);
        let ai = self.ai_section(&palette, cx);
        let listening = self.listening_section(&palette, cx);
        let shortcuts = self.shortcuts_section(&palette, cx);
        let background = self.background_section(&palette, cx);
        let appearance = self.appearance_section(&palette, cx);
        div()
            .id("settings-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(18.))
                    .px(px(40.))
                    .pt(px(20.))
                    .pb(px(48.))
                    .max_w(px(920.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(div().text_size(px(26.)).font_weight(FontWeight::BOLD).child("Settings"))
                            .child(hint("Everything is saved automatically.", &palette)),
                    )
                    .child(ai)
                    .child(listening)
                    .child(shortcuts)
                    .child(background)
                    .child(appearance),
            )
    }
}
