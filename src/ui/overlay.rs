//! The floating overlay: a compact always-on-top card that never takes keyboard
//! focus from the call. Shows the detected question and the streaming answer.
use super::model::{AppModel, Kind, ModelEvent};
use super::theme::{level_meter, palette, source_color};
use crate::core::model::{SessionMode, Source};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::TextView;
use gpui_kit::component::Sizable;
use gpui_kit::*;
use gpui_kit::prelude::*;

pub struct Overlay {
    model: Entity<AppModel>,
    _observer: Subscription,
}

impl Overlay {
    pub fn new(model: Entity<AppModel>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let observer = cx.observe(&model, |_, _, cx| cx.notify());
        Self {
            model,
            _observer: observer,
        }
    }
}

impl Render for Overlay {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let model = self.model.read(cx);
        let session = model.selected_session().cloned();
        let listening = model.listening;
        let busy = model.audio_busy;
        let generation = model.generation.as_ref().map(|generation| {
            (generation.question.clone(), generation.kind, generation.first_token, generation.started.elapsed())
        });
        let latest = model.latest_answer().cloned();
        let stream = model.stream_view.clone();
        let partial = model
            .partials
            .get(&Source::System)
            .or_else(|| model.partials.get(&Source::Microphone))
            .cloned();
        let level = model.levels.get(&Source::System).copied().unwrap_or(0.0);
        let mode = session.as_ref().map_or(SessionMode::Interview, |session| session.mode);
        let mut background = palette.bg;
        background.a = 0.94;

        let body: AnyElement = match (&generation, &latest) {
            (Some((question, kind, first, elapsed)), _) => div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .when(*kind == Kind::Answer, |this| {
                    this.child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(palette.them)
                            .child(question.clone()),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(11.))
                        .text_color(palette.accent_text)
                        .child(Spinner::new().xsmall().color(palette.accent))
                        .child(match first {
                            None => format!("Thinking… {:.1}s", elapsed.as_secs_f32()),
                            Some(first) => format!("First word in {:.2}s", first.as_secs_f32()),
                        }),
                )
                .child(TextView::new(&stream).stream_fade(true).text_size(px(15.)).line_height(px(23.)))
                .into_any_element(),
            (None, Some(answer)) => div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(palette.them)
                        .child(answer.question.clone()),
                )
                .child(
                    TextView::markdown(ElementId::Name(format!("overlay-{}", answer.id).into()), answer.text.clone())
                        .text_size(px(15.))
                        .line_height(px(23.)),
                )
                .into_any_element(),
            (None, None) => div()
                .pt(px(24.))
                .text_center()
                .text_size(px(13.))
                .text_color(palette.muted)
                .child(if session.is_none() {
                    "Open a session in NextCue to start."
                } else if listening {
                    "Listening. An answer appears here the moment a question ends."
                } else {
                    "Press the microphone to start listening."
                })
                .into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(background)
            .border_1()
            .border_color(palette.border)
            .rounded(px(16.))
            .overflow_hidden()
            .text_color(palette.text)
            .child(
                // Drag anywhere on the header to move the card.
                div()
                    .id("overlay-header")
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(9.))
                    .border_b_1()
                    .border_color(palette.border)
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
                    .child(
                        div()
                            .size(px(8.))
                            .rounded(px(99.))
                            .bg(if listening { palette.success } else { palette.faint }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(session.as_ref().map(|session| session.display_title()).unwrap_or_else(|| "NextCue".into())),
                    )
                    .when(listening, |this| this.child(level_meter(level, source_color(Source::System, &palette), &palette)))
                    .child(
                        Button::new("overlay-listen")
                            .xsmall()
                            .ghost()
                            .loading(busy)
                            .icon(if listening { IconName::SquareStop } else { IconName::Mic })
                            .tooltip(if listening { "Stop listening" } else { "Start listening" })
                            .on_click(cx.listener(|this, _, _, cx| this.model.update(cx, |model, cx| model.toggle_listening(cx)))),
                    )
                    .child(
                        Button::new("overlay-open")
                            .xsmall()
                            .ghost()
                            .icon(IconName::Maximize2)
                            .tooltip("Open NextCue")
                            .on_click(cx.listener(|this, _, _, cx| this.model.update(cx, |_, cx| cx.emit(ModelEvent::ShowMain)))),
                    )
                    .child(
                        Button::new("overlay-close")
                            .xsmall()
                            .ghost()
                            .icon(IconName::X)
                            .tooltip("Close overlay")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.model.update(cx, |_, cx| cx.emit(ModelEvent::SetOverlay(false)))
                            })),
                    ),
            )
            .child(
                div()
                    .id("overlay-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .px(px(14.))
                    .py(px(12.))
                    .child(body),
            )
            .when_some(partial, |this, text| {
                this.child(
                    div()
                        .px(px(14.))
                        .py(px(8.))
                        .border_t_1()
                        .border_color(palette.border)
                        .text_size(px(11.5))
                        .italic()
                        .text_color(palette.muted)
                        .truncate()
                        .child(format!("{}: {text}…", Source::System.speaker_label(mode))),
                )
            })
    }
}
