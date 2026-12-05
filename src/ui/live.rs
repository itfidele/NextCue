//! The live session: the answer front and centre, the transcript beside it.
use super::model::{media_time, AppModel, Kind, ModelEvent};
use super::theme::{field_label, hint, level_meter, palette, pill, source_color, Palette};
use crate::core::model::{AssistanceMode, CaptureMode, Session, SessionMode, SessionStatus, Source};
use crate::core::store::{export_filename, session_markdown, session_subtitles, SubtitleFormat};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::*;
use gpui_kit::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Details {
    Transcript,
    Context,
}

pub struct LiveView {
    model: Entity<AppModel>,
    ask: Entity<InputState>,
    offset: Entity<InputState>,
    context: Entity<TextareaState>,
    instructions: Entity<TextareaState>,
    details: Details,
    transcript_scroll: ScrollHandle,
    seen_lines: usize,
    loaded_for: Option<String>,
    confirm_end: bool,
    _subscriptions: Vec<Subscription>,
}

impl LiveView {
    pub fn new(model: Entity<AppModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let ask = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Ask anything, or press Enter to answer the last thing they said…")
        });
        let offset = cx.new(|cx| InputState::new(window, cx).placeholder("0"));
        let context = cx.new(|cx| TextareaState::new(window, cx).auto_grow(6, 18));
        let instructions = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 6));
        let subscriptions = vec![
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.subscribe_in(&ask, window, |this, state, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let question = state.read(cx).value().to_string();
                    state.update(cx, |state, cx| state.set_value("", window, cx));
                    this.model.update(cx, |model, cx| model.ask(question, cx));
                }
            }),
            cx.subscribe_in(&context, window, |this, state, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Blur) {
                    let text = state.read(cx).value().to_string();
                    this.save_field(cx, move |session| session.context = text);
                }
            }),
            cx.subscribe_in(&instructions, window, |this, state, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Blur) {
                    let text = state.read(cx).value().to_string();
                    this.save_field(cx, move |session| session.instructions = text);
                }
            }),
            cx.subscribe_in(&offset, window, |this, state, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    let value = state.read(cx).value().trim().to_string();
                    let seconds = parse_offset(&value);
                    this.save_field(cx, move |session| session.media_offset_seconds = seconds);
                }
            }),
        ];
        Self {
            model,
            ask,
            offset,
            context,
            instructions,
            details: Details::Transcript,
            transcript_scroll: ScrollHandle::new(),
            seen_lines: 0,
            loaded_for: None,
            confirm_end: false,
            _subscriptions: subscriptions,
        }
    }

    fn save_field(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Session) + 'static) {
        let Some(id) = self.model.read(cx).selected.clone() else {
            return;
        };
        self.model.update(cx, |model, cx| model.update_session(&id, cx, change));
    }

    fn sync_fields(&mut self, session: &Session, window: &mut Window, cx: &mut Context<Self>) {
        if self.loaded_for.as_deref() == Some(session.id.as_str()) {
            return;
        }
        self.loaded_for = Some(session.id.clone());
        self.seen_lines = 0;
        self.confirm_end = false;
        let context = session.context.clone();
        let instructions = session.instructions.clone();
        let offset = session
            .media_offset_seconds
            .map(|seconds| format!("{seconds}"))
            .unwrap_or_default();
        self.context.update(cx, |state, cx| state.set_value(context, window, cx));
        self.instructions.update(cx, |state, cx| state.set_value(instructions, window, cx));
        self.offset.update(cx, |state, cx| state.set_value(offset, window, cx));
    }

    fn export(&mut self, kind: Option<SubtitleFormat>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.model.read(cx).selected_session().cloned() else {
            return;
        };
        let contents = match kind {
            None => session_markdown(&session),
            Some(format) => session_subtitles(&session, format),
        };
        let contents = match contents {
            Ok(contents) => contents,
            Err(error) => {
                self.model.update(cx, |model, cx| model.notify_timed(error, true, cx));
                return;
            }
        };
        let extension = kind.map_or("md", SubtitleFormat::extension);
        let directory = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(std::env::temp_dir);
        let suggested = export_filename(&session.title, extension);
        let path = cx.prompt_for_new_path(&directory, Some(&suggested));
        let model = self.model.clone();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(mut path))) = path.await else {
                return;
            };
            if path.extension().is_none() {
                path.set_extension(extension);
            }
            let result = std::fs::write(&path, contents);
            model.update(cx, |model, cx| match result {
                Ok(()) => model.notify_timed(format!("Saved {}", path.display()), false, cx),
                Err(error) => model.notify_timed(format!("Cannot save the export: {error}"), true, cx),
            });
        })
        .detach();
    }

    fn header(&mut self, session: &Session, palette: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let listening = model.is_listening_to(&session.id);
        let busy = model.audio_busy;
        let elapsed = model.elapsed_label();
        let auto = model.auto_answers(session);
        let capture = model.settings.capture();
        let levels = model.levels.clone();
        let speaking = model.speaking.clone();
        let ended = session.status == SessionStatus::Ended;
        let mode = session.mode;
        let mut meters = div().flex().items_center().gap(px(14.));
        if listening {
            let sources: Vec<Source> = if mode == SessionMode::Video {
                vec![Source::System]
            } else {
                match capture {
                    CaptureMode::Both => vec![Source::System, Source::Microphone],
                    CaptureMode::System => vec![Source::System],
                    CaptureMode::Microphone => vec![Source::Microphone],
                }
            };
            for source in sources {
                let color = source_color(source, palette);
                let active = speaking.get(&source).copied().unwrap_or(false);
                meters = meters.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(level_meter(levels.get(&source).copied().unwrap_or(0.0), color, palette))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(if active { color } else { palette.muted })
                                .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                                .child(source.speaker_label(mode)),
                        ),
                );
            }
        }
        let status = if listening {
            pill(
                format!("Listening {}", elapsed.unwrap_or_default()),
                palette.success,
                palette,
            )
        } else if ended {
            pill("Ended", palette.faint, palette)
        } else {
            pill("Paused", palette.muted, palette)
        };
        let auto_toggle = mode.answers_questions().then(|| {
            Button::new("auto-toggle")
                .small()
                .ghost()
                .icon(if auto { IconName::Zap } else { IconName::Pause })
                .label(if auto { "Auto-answer on" } else { "Auto-answer off" })
                .tooltip("Suggest an answer as soon as a question ends")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.model.update(cx, |model, cx| {
                        let enabled = !model.settings.auto_answer;
                        model.update_settings(cx, |settings| settings.auto_answer = enabled);
                        if let Some(id) = model.selected.clone() {
                            model.update_session(&id, cx, |session| {
                                if enabled && session.assistance_mode == Some(AssistanceMode::Manual) {
                                    session.assistance_mode = Some(AssistanceMode::Answers);
                                }
                            });
                        }
                    })
                }))
        });
        let confirm_end = self.confirm_end;
        div()
            .flex()
            .items_center()
            .gap(px(14.))
            .px(px(24.))
            .pb(px(14.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .flex_1()
                    .min_w(px(0.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::BOLD)
                                    .truncate()
                                    .child(session.display_title()),
                            )
                            .child(status),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .text_size(px(12.))
                            .text_color(palette.muted)
                            .child(format!(
                                "{}{}{}",
                                session.mode.label(),
                                if session.company.is_empty() { String::new() } else { format!(" · {}", session.company) },
                                if session.role.is_empty() { String::new() } else { format!(" · {}", session.role) }
                            ))
                            .child(meters),
                    ),
            )
            .children(auto_toggle)
            .child(
                Button::new("overlay")
                    .small()
                    .icon(IconName::PictureInPicture2)
                    .tooltip("Floating overlay")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.model.update(cx, |_, cx| cx.emit(ModelEvent::ToggleOverlay))
                    })),
            )
            .child(
                Button::new("export")
                    .small()
                    .icon(IconName::Download)
                    .tooltip("Export as Markdown")
                    .on_click(cx.listener(|this, _, window, cx| this.export(None, window, cx))),
            )
            .when(!ended, |this| {
                this.child(
                    Button::new("end")
                        .small()
                        .when(confirm_end, |button| button.danger())
                        .label(if confirm_end { "Confirm end" } else { "End" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.confirm_end {
                                this.confirm_end = false;
                                if let Some(id) = this.model.read(cx).selected.clone() {
                                    this.model.update(cx, |model, cx| model.end_session(&id, cx));
                                }
                            } else {
                                this.confirm_end = true;
                                cx.notify();
                            }
                        })),
                )
            })
            .when(!ended, |this| {
                this.child(
                    Button::new("listen")
                        .when(!listening, |button| button.primary())
                        .when(listening, |button| button.danger())
                        .loading(busy)
                        .icon(if listening { IconName::SquareStop } else { IconName::Mic })
                        .label(if listening {
                            "Stop"
                        } else if mode == SessionMode::Video {
                            "Capture audio"
                        } else {
                            "Start listening"
                        })
                        .tooltip("⌘L")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.model.update(cx, |model, cx| model.toggle_listening(cx))
                        })),
                )
            })
    }

    fn answer_panel(&mut self, session: &Session, palette: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let generating = model
            .generation
            .as_ref()
            .filter(|generation| generation.session_id == session.id)
            .map(|generation| {
                (
                    generation.question.clone(),
                    generation.kind,
                    generation.first_token,
                    generation.auto,
                    generation.started.elapsed(),
                )
            });
        let showing_notes = model.showing_notes;
        let notes_capable = matches!(session.mode, SessionMode::Meeting | SessionMode::Video)
            || session.assistance() == AssistanceMode::Notes;
        let answer_index = model.answer_index;
        let answer_count = session.answers.len();
        let latest = model.latest_answer().cloned();
        let insight = model.insight.clone();
        let stream = model.stream_view.clone();
        let listening = model.is_listening_to(&session.id);
        let provider = model.provider_label();
        let auto = model.auto_answers(session);
        let ended = session.status == SessionStatus::Ended;

        let tabs = notes_capable.then(|| {
            let tab = |id: &'static str, label: &'static str, active: bool| {
                div()
                    .id(id)
                    .px(px(12.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .text_size(px(12.5))
                    .cursor_pointer()
                    .when(active, |this| {
                        this.bg(palette.accent_soft)
                            .text_color(palette.accent_text)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!active, |this| this.text_color(palette.muted))
                    .child(label)
            };
            div()
                .flex()
                .gap(px(4.))
                .child(tab("tab-answer", "Answers", !showing_notes).on_click(cx.listener(|this, _, _, cx| {
                    this.model.update(cx, |model, cx| {
                        model.showing_notes = false;
                        cx.notify();
                    })
                })))
                .child(
                    tab(
                        "tab-notes",
                        if session.mode == SessionMode::Video { "Video notes" } else { "Notes" },
                        showing_notes,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.model.update(cx, |model, cx| {
                            model.showing_notes = true;
                            cx.notify();
                        })
                    })),
                )
        });

        let body: AnyElement = if let Some((question, kind, first, auto_question, elapsed)) = generating.clone()
            .filter(|(_, kind, ..)| (*kind == Kind::Summary) == showing_notes)
        {
            let status = match first {
                None => format!("Thinking… {:.1}s", elapsed.as_secs_f32()),
                Some(first) => format!("First word in {:.2}s", first.as_secs_f32()),
            };
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .when(kind == Kind::Answer, |this| {
                    this.child(question_block(&question, auto_question, palette))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(px(12.))
                        .text_color(palette.accent_text)
                        .child(Spinner::new().small().color(palette.accent))
                        .child(status),
                )
                .child(
                    TextView::new(&stream)
                        .stream_fade(true)
                        .text_size(px(16.))
                        .line_height(px(25.)),
                )
                .into_any_element()
        } else if showing_notes {
            match session.summary.clone() {
                Some(summary) if !summary.trim().is_empty() => div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        TextView::markdown(ElementId::Name(format!("notes-{}", session.id).into()), summary)
                            .selectable(true)
                            .text_size(px(15.))
                            .line_height(px(23.)),
                    )
                    .into_any_element(),
                _ => empty_state(
                    IconName::NotebookPen,
                    "No notes yet",
                    if listening {
                        "Notes refresh about once a minute while new speech arrives."
                    } else {
                        "Capture some speech, then create notes."
                    },
                    palette,
                )
                .into_any_element(),
            }
        } else if let Some(answer) = latest {
            let index = answer_index.unwrap_or(answer_count.saturating_sub(1));
            let meta = match (answer.first_token_ms, answer.duration_ms) {
                (Some(first), Some(total)) => format!(
                    "First word {:.2}s · done {:.1}s · {}",
                    first as f32 / 1000.0,
                    total as f32 / 1000.0,
                    answer.model
                ),
                (_, Some(total)) => format!("{:.1}s · {}", total as f32 / 1000.0, answer.model),
                _ => answer.model.clone(),
            };
            let text = answer.text.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(question_block(&answer.question, false, palette))
                .child(
                    TextView::markdown(ElementId::Name(format!("answer-{}", answer.id).into()), answer.text.clone())
                        .selectable(true)
                        .text_size(px(16.))
                        .line_height(px(25.)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .pt(px(4.))
                        .child(div().flex_1().text_size(px(11.5)).text_color(palette.faint).child(meta))
                        .child(
                            Button::new("answer-prev")
                                .xsmall()
                                .ghost()
                                .icon(IconName::ChevronLeft)
                                .disabled(index == 0)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.model.update(cx, |model, cx| {
                                        model.answer_index = Some(index.saturating_sub(1));
                                        cx.notify();
                                    })
                                })),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(palette.muted)
                                .child(format!("{}/{}", index + 1, answer_count)),
                        )
                        .child(
                            Button::new("answer-next")
                                .xsmall()
                                .ghost()
                                .icon(IconName::ChevronRight)
                                .disabled(index + 1 >= answer_count)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.model.update(cx, |model, cx| {
                                        let next = index + 1;
                                        model.answer_index = (next + 1 < answer_count).then_some(next);
                                        cx.notify();
                                    })
                                })),
                        )
                        .child(
                            Button::new("answer-copy")
                                .xsmall()
                                .ghost()
                                .icon(IconName::Copy)
                                .tooltip("Copy")
                                .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))),
                        )
                        .child(
                            Button::new("answer-again")
                                .xsmall()
                                .ghost()
                                .icon(IconName::RefreshCw)
                                .tooltip("Answer again")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.model.update(cx, |model, cx| model.regenerate(cx))
                                })),
                        ),
                )
                .into_any_element()
        } else {
            let (title, detail) = if session.mode == SessionMode::Video {
                ("Captions appear as the video plays", "Start capturing, then create study notes or export subtitles.")
            } else if listening && auto {
                ("Listening for questions", "An answer starts the moment a question ends.")
            } else if listening {
                ("Listening", "Auto-answer is off. Press Enter in the box below to answer the last thing said.")
            } else {
                ("Ready when you are", "Start listening, or type a question below.")
            };
            empty_state(IconName::Sparkles, title, detail, palette).into_any_element()
        };

        let generating_now = generating.is_some();
        let notes_action = (showing_notes && !generating_now && !session.transcript.is_empty()).then(|| {
            Button::new("make-notes")
                .small()
                .icon(IconName::WandSparkles)
                .label(if session.summary.is_some() { "Refresh notes" } else { "Create notes" })
                .on_click(cx.listener(|this, _, _, cx| this.model.update(cx, |model, cx| model.summarize(cx))))
        });

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .bg(palette.panel)
            .border_1()
            .border_color(palette.border)
            .rounded(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(20.))
                    .pt(px(14.))
                    .pb(px(10.))
                    .children(tabs)
                    .when(!notes_capable, |this| {
                        this.child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child("Suggested answer"))
                    })
                    .child(div().flex_1())
                    .children(notes_action)
                    .child(div().text_size(px(11.5)).text_color(palette.faint).child(provider)),
            )
            .children(insight.map(|text| {
                div()
                    .mx(px(20.))
                    .mb(px(6.))
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(10.))
                    .bg(palette.accent_soft)
                    .text_size(px(12.))
                    .text_color(palette.accent_text)
                    .child(text)
            }))
            .child(
                div()
                    .id("answer-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .px(px(22.))
                    .pb(px(16.))
                    .child(body),
            )
            .when(!ended && session.mode != SessionMode::Video, |this| {
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .p(px(12.))
                        .border_t_1()
                        .border_color(palette.border)
                        .child(div().flex_1().child(Input::new(&self.ask).prefix(div().text_color(palette.faint).child(IconName::MessageSquare))))
                        .child(if generating_now {
                            Button::new("stop-answer")
                                .icon(IconName::Square)
                                .label("Stop")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.model.update(cx, |model, cx| model.cancel_generation(cx))
                                }))
                        } else {
                            Button::new("ask")
                                .primary()
                                .icon(IconName::SendHorizontal)
                                .label("Answer")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let question = this.ask.read(cx).value().to_string();
                                    this.ask.update(cx, |state, cx| state.set_value("", window, cx));
                                    this.model.update(cx, |model, cx| model.ask(question, cx));
                                }))
                        }),
                )
            })
    }

    fn details_panel(&mut self, session: &Session, palette: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let partials = model.partials.clone();
        let listening = model.is_listening_to(&session.id);
        let details = self.details;
        let lines = session.transcript.len();
        if lines != self.seen_lines {
            self.seen_lines = lines;
            self.transcript_scroll.scroll_to_bottom();
        }
        let tab = |id: &'static str, label: String, active: bool| {
            div()
                .id(id)
                .px(px(10.))
                .py(px(5.))
                .rounded(px(8.))
                .text_size(px(12.5))
                .cursor_pointer()
                .when(active, |this| this.bg(palette.panel_raised).text_color(palette.text).font_weight(FontWeight::SEMIBOLD))
                .when(!active, |this| this.text_color(palette.muted))
                .child(label)
        };
        let header = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(14.))
            .pt(px(12.))
            .pb(px(8.))
            .child(tab("details-transcript", format!("Transcript · {lines}"), details == Details::Transcript).on_click(
                cx.listener(|this, _, _, cx| {
                    this.details = Details::Transcript;
                    cx.notify();
                }),
            ))
            .child(tab("details-context", "Background".into(), details == Details::Context).on_click(cx.listener(
                |this, _, _, cx| {
                    this.details = Details::Context;
                    cx.notify();
                },
            )));
        let body: AnyElement = match details {
            Details::Transcript => {
                let mut list = div().flex().flex_col().gap(px(10.)).px(px(16.)).pb(px(16.));
                if session.transcript.is_empty() && partials.is_empty() {
                    list = list.child(hint(
                        if listening {
                            "Speech appears here a moment after each sentence."
                        } else {
                            "Spoken and typed questions appear here."
                        },
                        palette,
                    ));
                }
                let mut previous: Option<Source> = None;
                for entry in session.transcript.iter().rev().take(300).rev() {
                    let color = source_color(entry.source, palette);
                    let show_label = previous != Some(entry.source);
                    previous = Some(entry.source);
                    let label = match (session.mode, entry.start_ms, session.media_started_at) {
                        (SessionMode::Video, Some(start), Some(origin)) => media_time(session, start, origin),
                        _ => entry.source.speaker_label(session.mode).to_string(),
                    };
                    list = list.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .when(show_label || session.mode == SessionMode::Video, |this| {
                                this.child(
                                    div()
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(color)
                                        .child(label),
                                )
                            })
                            .child(div().text_size(px(13.5)).line_height(px(20.)).child(entry.text.clone())),
                    );
                }
                for source in [Source::System, Source::Microphone] {
                    if let Some(text) = partials.get(&source) {
                        list = list.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(source_color(source, palette))
                                        .child(format!("{} · live", source.speaker_label(session.mode))),
                                )
                                .child(
                                    div()
                                        .text_size(px(13.5))
                                        .line_height(px(20.))
                                        .italic()
                                        .text_color(palette.muted)
                                        .child(format!("{text}…")),
                                ),
                        );
                    }
                }
                div()
                    .id("transcript-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .track_scroll(&self.transcript_scroll)
                    .child(list)
                    .into_any_element()
            }
            Details::Context => div()
                .id("context-scroll")
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .px(px(16.))
                        .pb(px(16.))
                        .child(field_label("Background (resume, job description, agenda)", palette))
                        .child(Textarea::new(&self.context))
                        .child(field_label("Answer preferences", palette))
                        .child(Textarea::new(&self.instructions))
                        .child(hint("Changes apply to the next answer.", palette)),
                )
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .w(px(360.))
            .flex_shrink_0()
            .h_full()
            .bg(palette.panel)
            .border_1()
            .border_color(palette.border)
            .rounded(px(16.))
            .child(header)
            .child(body)
    }

    fn video_panel(&mut self, session: &Session, palette: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let latest = session
            .transcript
            .iter()
            .rev()
            .find(|entry| entry.source != Source::Typed)
            .map(|entry| entry.text.clone());
        let partial = self.model.read(cx).partials.get(&Source::System).cloned();
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .bg(palette.panel)
            .border_1()
            .border_color(palette.border)
            .rounded(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_color(palette.accent_text).child(IconName::Captions))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(13.)).child("Live caption")),
            )
            .child(
                div()
                    .min_h(px(48.))
                    .text_size(px(17.))
                    .line_height(px(25.))
                    .when_some(partial.clone(), |this, text| this.italic().text_color(palette.muted).child(format!("{text}…")))
                    .when(partial.is_none(), |this| {
                        this.child(latest.unwrap_or_else(|| "Captions appear here while the video plays.".into()))
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .w(px(150.))
                            .child(field_label("Video started at (s)", palette))
                            .child(Input::new(&self.offset).small()),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("export-srt")
                            .small()
                            .icon(IconName::Download)
                            .label("SRT")
                            .on_click(cx.listener(|this, _, window, cx| this.export(Some(SubtitleFormat::Srt), window, cx))),
                    )
                    .child(
                        Button::new("export-vtt")
                            .small()
                            .icon(IconName::Download)
                            .label("WebVTT")
                            .on_click(cx.listener(|this, _, window, cx| this.export(Some(SubtitleFormat::Vtt), window, cx))),
                    ),
            )
            .child(hint(
                "Subtitle timing assumes continuous playback at normal speed.",
                palette,
            ))
    }
}

fn parse_offset(value: &str) -> Option<f64> {
    if value.is_empty() {
        return None;
    }
    let parts: Vec<&str> = value.split(':').collect();
    let mut seconds = 0.0;
    for part in parts {
        seconds = seconds * 60.0 + part.trim().parse::<f64>().ok()?;
    }
    (seconds.is_finite() && (0.0..=359_999.0).contains(&seconds)).then_some(seconds)
}

fn question_block(question: &str, auto: bool, palette: &Palette) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .pl(px(12.))
        .border_l_2()
        .border_color(palette.them)
        .child(
            div()
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.them)
                .child(if auto { "Detected question" } else { "Question" }),
        )
        .child(
            div()
                .text_size(px(14.))
                .line_height(px(21.))
                .text_color(palette.muted)
                .child(question.to_string()),
        )
}

fn empty_state(icon: IconName, title: &'static str, detail: &'static str, palette: &Palette) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.))
        .pt(px(72.))
        .child(
            div()
                .size(px(48.))
                .rounded(px(14.))
                .bg(palette.accent_soft)
                .text_color(palette.accent_text)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(22.))
                .child(icon),
        )
        .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(title))
        .child(div().max_w(px(360.)).text_center().child(hint(detail, palette)))
}

impl Render for LiveView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let Some(session) = self.model.read(cx).selected_session().cloned() else {
            return div().into_any_element();
        };
        self.sync_fields(&session, window, cx);
        let video = session.mode == SessionMode::Video;
        let header = self.header(&session, &palette, cx);
        let answer = self.answer_panel(&session, &palette, cx);
        let details = self.details_panel(&session, &palette, cx);
        let video_panel = video.then(|| self.video_panel(&session, &palette, cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .gap(px(14.))
                    .px(px(24.))
                    .pb(px(20.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(14.))
                            .flex_1()
                            .min_w(px(0.))
                            .children(video_panel)
                            .child(answer),
                    )
                    .child(details),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::parse_offset;

    #[test]
    fn video_offsets_accept_seconds_and_clock_times() {
        assert_eq!(parse_offset("90"), Some(90.0));
        assert_eq!(parse_offset("1:30"), Some(90.0));
        assert_eq!(parse_offset("1:00:05"), Some(3_605.0));
        assert_eq!(parse_offset(""), None);
        assert_eq!(parse_offset("abc"), None);
        assert_eq!(parse_offset("-5"), None);
    }
}
