//! The main window: navigation rail, the current page, and notices.
use super::home::HomeView;
use super::library::LibraryView;
use super::live::LiveView;
use super::model::{AppModel, ModelEvent, Page};
use super::settings::SettingsView;
use super::theme::{palette, Palette};
use super::{CloseWindow, ToggleListening};
use crate::core::model::AssistanceMode;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::Sizable;
use gpui_kit::*;
use gpui_kit::prelude::*;

pub struct Workspace {
    model: Entity<AppModel>,
    home: Entity<HomeView>,
    live: Entity<LiveView>,
    library: Entity<LibraryView>,
    settings: Entity<SettingsView>,
    focus: FocusHandle,
    _observer: Subscription,
}

impl Workspace {
    pub fn new(model: Entity<AppModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let observer = cx.observe(&model, |_, _, cx| cx.notify());
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            home: cx.new(|cx| HomeView::new(model.clone(), window, cx)),
            live: cx.new(|cx| LiveView::new(model.clone(), window, cx)),
            library: cx.new(|cx| LibraryView::new(model.clone(), window, cx)),
            settings: cx.new(|cx| SettingsView::new(model.clone(), window, cx)),
            model,
            focus,
            _observer: observer,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn rail_button(
        &self,
        id: &'static str,
        icon: IconName,
        label: &'static str,
        active: bool,
        palette: &Palette,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(id)
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .w(px(64.))
            .py(px(8.))
            .rounded(px(10.))
            .cursor_pointer()
            .text_color(if active { palette.accent_text } else { palette.muted })
            .when(active, |this| this.bg(palette.accent_soft))
            .hover(|style| style.text_color(palette.text))
            .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
            .child(div().text_size(px(18.)).child(icon))
            .child(div().text_size(px(10.5)).font_weight(FontWeight::MEDIUM).child(label))
    }

    fn sidebar(&self, palette: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let (page, listening, has_session, overlay_open) = {
            let model = self.model.read(cx);
            (model.page, model.listening, model.selected.is_some(), model.overlay_open)
        };
        let live_active = page == Page::Live;
        div()
            .flex()
            .flex_col()
            .items_center()
            .w(px(80.))
            .h_full()
            .flex_shrink_0()
            .pt(px(48.))
            .pb(px(14.))
            .gap(px(6.))
            .bg(palette.sidebar)
            .border_r_1()
            .border_color(palette.border)
            .child(
                div()
                    .size(px(34.))
                    .mb(px(10.))
                    .rounded(px(10.))
                    .bg(palette.accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(white())
                    .text_size(px(17.))
                    .child(IconName::Sparkles),
            )
            .child(self.rail_button(
                "rail-home",
                IconName::House,
                "Home",
                matches!(page, Page::Home | Page::NewSession(_)),
                palette,
                |this, _, cx| this.model.update(cx, |model, cx| model.navigate(Page::Home, cx)),
                cx,
            ))
            .when(has_session, |this| {
                this.child(self.rail_button(
                    "rail-live",
                    if listening { IconName::AudioLines } else { IconName::MessageSquare },
                    "Live",
                    live_active,
                    palette,
                    |this, _, cx| this.model.update(cx, |model, cx| model.navigate(Page::Live, cx)),
                    cx,
                ))
            })
            .child(self.rail_button(
                "rail-library",
                IconName::Library,
                "Library",
                page == Page::Library,
                palette,
                |this, _, cx| this.model.update(cx, |model, cx| model.navigate(Page::Library, cx)),
                cx,
            ))
            .child(div().flex_1())
            .child(self.rail_button(
                "rail-overlay",
                IconName::PictureInPicture2,
                "Overlay",
                overlay_open,
                palette,
                |this, _, cx| this.model.update(cx, |_, cx| cx.emit(ModelEvent::ToggleOverlay)),
                cx,
            ))
            .child(self.rail_button(
                "rail-settings",
                IconName::Settings,
                "Settings",
                page == Page::Settings,
                palette,
                |this, _, cx| this.model.update(cx, |model, cx| model.navigate(Page::Settings, cx)),
                cx,
            ))
    }

    fn meeting_banner(&self, palette: &Palette, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let hint = self.model.read(cx).meeting_hint.clone()?;
        Some(
            div()
                .mx(px(24.))
                .mt(px(4.))
                .mb(px(4.))
                .p(px(14.))
                .rounded(px(12.))
                .bg(palette.accent_soft)
                .border_1()
                .border_color(palette.accent)
                .flex()
                .items_center()
                .gap(px(14.))
                .child(div().text_size(px(18.)).text_color(palette.accent_text).child(IconName::Users))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .gap(px(2.))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(13.5))
                                .child(format!("{} detected", hint.app)),
                        )
                        .child(div().text_size(px(12.)).text_color(palette.muted).child(hint.detail)),
                )
                .child(
                    Button::new("hint-notes")
                        .small()
                        .label("Take notes")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.model.update(cx, |model, cx| model.start_background(AssistanceMode::Notes, cx))
                        })),
                )
                .child(
                    Button::new("hint-answers")
                        .small()
                        .primary()
                        .label("Answer questions")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.model.update(cx, |model, cx| model.start_background(AssistanceMode::Answers, cx))
                        })),
                )
                .child(
                    Button::new("hint-dismiss")
                        .small()
                        .ghost()
                        .icon(IconName::X)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.model.update(cx, |model, cx| {
                                model.meeting_hint = None;
                                cx.notify();
                            })
                        })),
                ),
        )
    }

    fn notices(&self, palette: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let notices = self.model.read(cx).notices.clone();
        let mut stack = div()
            .absolute()
            .bottom(px(20.))
            .right(px(20.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .w(px(380.));
        for notice in notices {
            let id = notice.id;
            let color = if notice.error { palette.danger } else { palette.accent };
            stack = stack.child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(10.))
                    .p(px(12.))
                    .rounded(px(12.))
                    .bg(palette.panel_raised)
                    .border_1()
                    .border_color(palette.border)
                    .shadow_lg()
                    .child(div().mt(px(5.)).size(px(8.)).rounded(px(99.)).bg(color).flex_shrink_0())
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.5))
                            .line_height(px(18.))
                            .text_color(palette.text)
                            .child(notice.text.clone()),
                    )
                    .child(
                        div()
                            .id(ElementId::Integer(id))
                            .cursor_pointer()
                            .text_color(palette.faint)
                            .hover(|style| style.text_color(palette.text))
                            .text_size(px(13.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.model.update(cx, |model, cx| model.dismiss(id, cx))
                            }))
                            .child(IconName::X),
                    ),
            );
        }
        stack
    }
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(cx);
        let page = self.model.read(cx).page;
        let has_session = self.model.read(cx).selected.is_some();
        let content: AnyElement = match page {
            Page::Home | Page::NewSession(_) => self.home.clone().into_any_element(),
            Page::Live if has_session => self.live.clone().into_any_element(),
            Page::Live => self.home.clone().into_any_element(),
            Page::Library => self.library.clone().into_any_element(),
            Page::Settings => self.settings.clone().into_any_element(),
        };
        let banner = self.meeting_banner(&palette, cx);
        div()
            .key_context("Workspace")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &ToggleListening, _, cx| {
                this.model.update(cx, |model, cx| model.toggle_listening(cx))
            }))
            .on_action(cx.listener(|_, _: &CloseWindow, window, _| window.remove_window()))
            .size_full()
            .relative()
            .flex()
            .bg(palette.bg)
            .text_color(palette.text)
            .text_size(px(14.))
            .child(self.sidebar(&palette, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .child(
                        // Window drag strip under the transparent title bar.
                        div()
                            .id("drag-strip")
                            .h(px(28.))
                            .flex_shrink_0()
                            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()),
                    )
                    .children(banner)
                    .child(div().flex_1().min_h(px(0.)).child(content)),
            )
            .child(self.notices(&palette, cx))
    }
}
