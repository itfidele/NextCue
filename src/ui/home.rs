//! Home: pick a workflow, check readiness, reopen recent sessions; and the new-session form.
use super::model::{AppModel, Page};
use super::theme::{card, field_label, hint, palette, pill, section_title, segmented, Palette};
use crate::core::model::{Session, SessionMode, SessionStatus};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::Sizable;
use gpui_kit::*;

pub struct HomeView {
    model: Entity<AppModel>,
    title: Entity<InputState>,
    company: Entity<InputState>,
    role: Entity<InputState>,
    context: Entity<TextareaState>,
    instructions: Entity<TextareaState>,
    mode: SessionMode,
    imported: Option<String>,
    form_for: Option<SessionMode>,
    _observer: Subscription,
}

fn mode_details(mode: SessionMode) -> (IconName, &'static str, &'static str) {
    match mode {
        SessionMode::Interview => (
            IconName::Briefcase,
            "Live interview",
            "Hears the interviewer and suggests answers as each question ends.",
        ),
        SessionMode::Practice => (
            IconName::GraduationCap,
            "Practice",
            "Rehearse questions out loud and get feedback-ready suggestions.",
        ),
        SessionMode::Meeting => (
            IconName::Users,
            "Meeting",
            "Live notes, decisions, and answers to questions put to you.",
        ),
        SessionMode::Video => (
            IconName::Captions,
            "Video",
            "Captions, study notes, and SRT/WebVTT subtitles from any video.",
        ),
    }
}

impl HomeView {
    pub fn new(model: Entity<AppModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let observer = cx.observe(&model, |_, _, cx| cx.notify());
        Self {
            title: cx.new(|cx| InputState::new(window, cx).placeholder("e.g. Senior backend engineer — round 2")),
            company: cx.new(|cx| InputState::new(window, cx).placeholder("Company or team")),
            role: cx.new(|cx| InputState::new(window, cx).placeholder("Role or objective")),
            context: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(6, 14)
                    .placeholder("Paste your resume, the job description, an agenda, or notes. Answers only use facts you give here.")
            }),
            instructions: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(2, 5)
                    .placeholder("Optional answer style, e.g. “Keep it casual; mention Rust when relevant.”")
            }),
            mode: SessionMode::Interview,
            imported: None,
            form_for: None,
            model,
            _observer: observer,
        }
    }

    fn reset_form(&mut self, mode: SessionMode, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = mode;
        self.imported = None;
        self.form_for = Some(mode);
        for input in [&self.title, &self.company, &self.role] {
            input.update(cx, |state, cx| state.set_value("", window, cx));
        }
        for area in [&self.context, &self.instructions] {
            area.update(cx, |state, cx| state.set_value("", window, cx));
        }
        self.title.update(cx, |state, cx| state.focus(window, cx));
    }

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        let core = self.model.read(cx).core.clone();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let result = core
                .spawn_blocking(move || crate::core::store::import_context(&path))
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result);
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok((name, text)) => {
                    let current = this.context.read(cx).value().to_string();
                    let combined = if current.trim().is_empty() {
                        text
                    } else {
                        format!("{current}\n\n{text}")
                    };
                    if combined.len() > crate::core::model::MAX_CONTEXT_BYTES {
                        this.model.update(cx, |model, cx| {
                            model.notify_timed("That document makes the background longer than 100 KB.", true, cx)
                        });
                        return;
                    }
                    this.context.update(cx, |state, cx| state.set_value(combined, window, cx));
                    this.imported = Some(name);
                    cx.notify();
                }
                Err(error) => this.model.update(cx, |model, cx| model.notify_timed(error, true, cx)),
            });
        })
        .detach();
    }

    fn create(&mut self, listen: bool, cx: &mut Context<Self>) {
        let mut session = Session::new(String::new(), self.mode, 0);
        session.title = self.title.read(cx).value().trim().to_string();
        session.company = self.company.read(cx).value().trim().to_string();
        session.role = self.role.read(cx).value().trim().to_string();
        session.context = self.context.read(cx).value().to_string();
        session.instructions = self.instructions.read(cx).value().to_string();
        if session.title.is_empty() {
            session.title = match (session.role.is_empty(), session.company.is_empty()) {
                (false, false) => format!("{} · {}", session.role, session.company),
                (false, true) => session.role.clone(),
                (true, false) => session.company.clone(),
                (true, true) => String::new(),
            };
        }
        if let Err(error) = crate::core::model::validate_session(&Session {
            id: "draft".into(),
            ..session.clone()
        }) {
            self.model.update(cx, |model, cx| model.notify_timed(error, true, cx));
            return;
        }
        self.form_for = None;
        self.model.update(cx, |model, cx| {
            let id = model.create_session(session, cx);
            if listen && !id.is_empty() {
                model.start_listening(&id, cx);
            }
        });
    }

    fn readiness(&self, palette: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let ai = model.provider_ready();
        let voice = model.voice.clone();
        let label = model.provider_label();
        let row = |icon: IconName, title: String, detail: String, ok: bool, action: Option<AnyElement>| {
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .size(px(32.))
                        .rounded(px(9.))
                        .bg(palette.panel_raised)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(if ok { palette.success } else { palette.warning })
                        .child(icon),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.))
                        .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).child(title))
                        .child(hint(detail, palette)),
                )
                .children(action)
        };
        let ai_row = row(
            IconName::Bot,
            label,
            match &ai {
                Ok(()) => "Ready to answer".to_string(),
                Err(error) => error.clone(),
            },
            ai.is_ok(),
            ai.is_err().then(|| {
                Button::new("fix-ai")
                    .small()
                    .label("Settings")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.model.update(cx, |model, cx| model.navigate(Page::Settings, cx))
                    }))
                    .into_any_element()
            }),
        );
        let voice_ready = voice.as_ref().is_some_and(|status| status.ready);
        let voice_row = row(
            IconName::AudioLines,
            "Local transcription".into(),
            match &voice {
                Some(status) if status.ready && status.legacy => {
                    "Ready · a faster 57 MB model is available in Settings".into()
                }
                Some(status) if status.ready => format!(
                    "Ready · {} · runs on this device",
                    status.model.description
                ),
                Some(status) => status.error.clone().unwrap_or_default(),
                None => "Checking…".into(),
            },
            voice_ready,
            (!voice_ready && voice.is_some()).then(|| {
                Button::new("setup-voice")
                    .small()
                    .primary()
                    .label("Set up")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.model.update(cx, |model, cx| model.setup_voice(cx))
                    }))
                    .into_any_element()
            }),
        );
        card(palette)
            .child(section_title("Ready check", palette))
            .child(ai_row)
            .child(voice_row)
    }

    fn render_home(&mut self, palette: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let mut modes = div().flex().flex_wrap().gap(px(14.));
        for mode in SessionMode::ALL {
            let (icon, title, description) = mode_details(mode);
            modes = modes.child(
                div()
                    .id(ElementId::Name(format!("mode-{}", mode.label()).into()))
                    .w(px(232.))
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .p(px(18.))
                    .rounded(px(14.))
                    .bg(palette.panel)
                    .border_1()
                    .border_color(palette.border)
                    .cursor_pointer()
                    .hover(|style| style.border_color(palette.accent).bg(palette.panel_raised))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.reset_form(mode, window, cx);
                        this.model.update(cx, |model, cx| model.navigate(Page::NewSession(mode), cx));
                    }))
                    .child(
                        div()
                            .size(px(36.))
                            .rounded(px(10.))
                            .bg(palette.accent_soft)
                            .text_color(palette.accent_text)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(17.))
                            .child(icon),
                    )
                    .child(div().text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(hint(description, palette)),
            );
        }
        let model = self.model.read(cx);
        let recent: Vec<Session> = model.sessions.iter().take(6).cloned().collect();
        let mut recent_list = card(palette).child(section_title("Recent sessions", palette));
        if recent.is_empty() {
            recent_list = recent_list.child(hint("Sessions you start appear here, saved on this device.", palette));
        }
        for session in recent {
            let id = session.id.clone();
            let status = match session.status {
                SessionStatus::Ready => ("Ready", palette.muted),
                SessionStatus::Active => ("Active", palette.success),
                SessionStatus::Ended => ("Ended", palette.faint),
            };
            recent_list = recent_list.child(
                div()
                    .id(ElementId::Name(format!("recent-{id}").into()))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(10.))
                    .cursor_pointer()
                    .hover(|style| style.bg(palette.panel_raised))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.model.update(cx, |model, cx| model.open_session(&id, cx))
                    }))
                    .child(div().text_color(palette.muted).child(mode_details(session.mode).0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .child(div().text_size(px(13.5)).truncate().child(session.display_title()))
                            .child(hint(
                                format!(
                                    "{} · {} answers · {} lines",
                                    session.mode.label(),
                                    session.answers.len(),
                                    session.transcript.len()
                                ),
                                palette,
                            )),
                    )
                    .child(pill(status.0, status.1, palette)),
            );
        }
        div()
            .id("home-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(24.))
                    .px(px(40.))
                    .pt(px(20.))
                    .pb(px(40.))
                    .max_w(px(1040.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(28.))
                                    .font_weight(FontWeight::BOLD)
                                    .child("What are we working on?"),
                            )
                            .child(hint(
                                "NextCue listens, transcribes on your device, and has an answer ready the moment a question ends.",
                                palette,
                            )),
                    )
                    .child(modes)
                    .child(
                        div()
                            .flex()
                            .gap(px(16.))
                            .items_start()
                            .child(div().flex_1().child(recent_list))
                            .child(div().w(px(380.)).child(self.readiness(palette, cx))),
                    ),
            )
    }

    fn render_form(&mut self, palette: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = self.mode;
        let (_, title, description) = mode_details(mode);
        let listen_label = if mode == SessionMode::Video {
            "Start & capture audio"
        } else {
            "Start & listen"
        };
        let _ = window;
        let mode_options: Vec<(SessionMode, &'static str)> =
            SessionMode::ALL.iter().map(|mode| (*mode, mode.label())).collect();
        let entity = cx.entity();
        div()
            .id("form-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    .px(px(40.))
                    .pt(px(20.))
                    .pb(px(40.))
                    .max_w(px(860.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                Button::new("form-back")
                                    .ghost()
                                    .small()
                                    .icon(IconName::ChevronLeft)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.form_for = None;
                                        this.model.update(cx, |model, cx| model.navigate(Page::Home, cx))
                                    })),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(div().text_size(px(22.)).font_weight(FontWeight::BOLD).child(format!("New {}", title.to_lowercase())))
                                    .child(hint(description, palette)),
                            ),
                    )
                    .child(segmented("form-mode", &mode_options, mode, palette, move |value, _, cx| {
                        entity.update(cx, |this, cx| {
                            this.mode = value;
                            cx.notify();
                        });
                    }))
                    .child(
                        card(palette)
                            .child(div().flex().flex_col().gap(px(6.)).child(field_label("Title", palette)).child(Input::new(&self.title)))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(12.))
                                    .child(div().flex_1().flex().flex_col().gap(px(6.)).child(field_label("Company", palette)).child(Input::new(&self.company)))
                                    .child(div().flex_1().flex().flex_col().gap(px(6.)).child(field_label("Role / objective", palette)).child(Input::new(&self.role))),
                            ),
                    )
                    .child(
                        card(palette)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.))
                                            .child(section_title("Background", palette))
                                            .child(hint("Answers are grounded only in what you provide. Nothing is invented.", palette)),
                                    )
                                    .child(
                                        Button::new("import-context")
                                            .small()
                                            .icon(IconName::Upload)
                                            .label("Import .txt / .md")
                                            .on_click(cx.listener(|this, _, window, cx| this.import(window, cx))),
                                    ),
                            )
                            .children(self.imported.clone().map(|name| pill(format!("Imported {name}"), palette.success, palette)))
                            .child(Textarea::new(&self.context))
                            .child(field_label("Answer preferences", palette))
                            .child(Textarea::new(&self.instructions)),
                    )
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(10.))
                            .child(
                                Button::new("form-create")
                                    .label("Create session")
                                    .on_click(cx.listener(|this, _, _, cx| this.create(false, cx))),
                            )
                            .child(
                                Button::new("form-create-listen")
                                    .primary()
                                    .icon(IconName::Mic)
                                    .label(listen_label)
                                    .on_click(cx.listener(|this, _, _, cx| this.create(true, cx))),
                            ),
                    ),
            )
    }
}

impl Render for HomeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let page = self.model.read(cx).page;
        match page {
            Page::NewSession(mode) => {
                if self.form_for != Some(mode) {
                    self.reset_form(mode, window, cx);
                }
                self.render_form(&palette, window, cx).into_any_element()
            }
            _ => self.render_home(&palette, cx).into_any_element(),
        }
    }
}
