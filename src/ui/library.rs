//! Saved sessions: search, reopen, export, delete.
use super::model::AppModel;
use super::theme::{hint, palette, pill, Palette};
use crate::core::model::{Session, SessionStatus};
use crate::core::store::{export_filename, session_markdown, utc_date};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::Sizable;
use gpui_kit::*;
use gpui_kit::prelude::*;

pub struct LibraryView {
    model: Entity<AppModel>,
    search: Entity<InputState>,
    query: String,
    confirm_delete: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl LibraryView {
    pub fn new(model: Entity<AppModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search titles, companies, transcripts…"));
        let subscriptions = vec![
            cx.observe(&model, |_, _, cx| cx.notify()),
            cx.subscribe_in(&search, window, |this, state, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.query = state.read(cx).value().trim().to_lowercase();
                    cx.notify();
                }
            }),
        ];
        Self {
            model,
            search,
            query: String::new(),
            confirm_delete: None,
            _subscriptions: subscriptions,
        }
    }

    fn matches(&self, session: &Session) -> bool {
        if self.query.is_empty() {
            return true;
        }
        let query = &self.query;
        [&session.title, &session.company, &session.role]
            .iter()
            .any(|field| field.to_lowercase().contains(query))
            || session.mode.label().to_lowercase().contains(query)
            || session
                .transcript
                .iter()
                .any(|entry| entry.text.to_lowercase().contains(query))
    }

    fn export(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.model.read(cx).session(id).cloned() else {
            return;
        };
        let contents = match session_markdown(&session) {
            Ok(contents) => contents,
            Err(error) => {
                self.model.update(cx, |model, cx| model.notify_timed(error, true, cx));
                return;
            }
        };
        let directory = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(std::env::temp_dir);
        let path = cx.prompt_for_new_path(&directory, Some(&export_filename(&session.title, "md")));
        let model = self.model.clone();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(mut path))) = path.await else {
                return;
            };
            if path.extension().is_none() {
                path.set_extension("md");
            }
            let result = std::fs::write(&path, contents);
            model.update(cx, |model, cx| match result {
                Ok(()) => model.notify_timed(format!("Saved {}", path.display()), false, cx),
                Err(error) => model.notify_timed(format!("Cannot save the export: {error}"), true, cx),
            });
        })
        .detach();
    }

    fn row(&self, session: &Session, palette: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let id = session.id.clone();
        let (status, color) = match session.status {
            SessionStatus::Ready => ("Ready", palette.muted),
            SessionStatus::Active => ("Active", palette.success),
            SessionStatus::Ended => ("Ended", palette.faint),
        };
        let confirming = self.confirm_delete.as_deref() == Some(id.as_str());
        let open_id = id.clone();
        let export_id = id.clone();
        let delete_id = id.clone();
        let minutes = (session.duration / 60.0).round() as u64;
        div()
            .id(ElementId::Name(format!("library-{id}").into()))
            .flex()
            .items_center()
            .gap(px(14.))
            .px(px(16.))
            .py(px(12.))
            .rounded(px(12.))
            .bg(palette.panel)
            .border_1()
            .border_color(palette.border)
            .hover(|style| style.border_color(palette.accent))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.model.update(cx, |model, cx| model.open_session(&open_id, cx))
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .flex_1()
                    .min_w(px(0.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).truncate().child(session.display_title()))
                            .child(pill(status, color, palette)),
                    )
                    .child(hint(
                        format!(
                            "{} · {} · {} answers · {} transcript lines{}",
                            session.mode.label(),
                            utc_date(session.created_at).split(' ').next().unwrap_or_default(),
                            session.answers.len(),
                            session.transcript.len(),
                            if minutes > 0 { format!(" · {minutes} min") } else { String::new() }
                        ),
                        palette,
                    )),
            )
            .child(
                Button::new(ElementId::Name(format!("export-{id}").into()))
                    .small()
                    .ghost()
                    .icon(IconName::Download)
                    .tooltip("Export Markdown")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.export(&export_id, window, cx)
                    })),
            )
            .child(
                Button::new(ElementId::Name(format!("delete-{id}").into()))
                    .small()
                    .when(confirming, |button| button.danger().label("Delete"))
                    .when(!confirming, |button| button.ghost())
                    .icon(IconName::Trash)
                    .tooltip("Delete session")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if this.confirm_delete.as_deref() == Some(delete_id.as_str()) {
                            this.confirm_delete = None;
                            this.model.update(cx, |model, cx| model.delete_session(&delete_id, cx));
                        } else {
                            this.confirm_delete = Some(delete_id.clone());
                            cx.notify();
                        }
                    })),
            )
    }
}

impl Render for LibraryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let sessions: Vec<Session> = self
            .model
            .read(cx)
            .sessions
            .iter()
            .filter(|session| self.matches(session))
            .cloned()
            .collect();
        let total = self.model.read(cx).sessions.len();
        let mut list = div().flex().flex_col().gap(px(8.));
        if sessions.is_empty() {
            list = list.child(hint(
                if total == 0 {
                    "No sessions yet. Start one from Home."
                } else {
                    "No sessions match your search."
                },
                &palette,
            ));
        }
        for session in &sessions {
            list = list.child(self.row(session, &palette, cx));
        }
        div()
            .id("library-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(18.))
                    .px(px(40.))
                    .pt(px(20.))
                    .pb(px(40.))
                    .max_w(px(960.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(div().text_size(px(26.)).font_weight(FontWeight::BOLD).child("Library"))
                            .child(hint(
                                format!("{total} sessions saved on this device. Audio is never stored."),
                                &palette,
                            )),
                    )
                    .child(Input::new(&self.search).prefix(div().text_color(palette.faint).child(IconName::Search)))
                    .child(list),
            )
    }
}
