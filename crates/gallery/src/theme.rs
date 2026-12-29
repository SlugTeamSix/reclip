//! Shared palette, controls and vector glyphs. No files are loaded at runtime.
use gpui::{
    Background, Context, Div, ElementId, FontWeight, Role, SharedString, Stateful, Svg, Window,
    div, linear_color_stop, linear_gradient, prelude::*, px, rgb, rgba, svg,
};

pub const CANVAS: u32 = 0x18171f;
pub const PANEL: u32 = 0x272532;
pub const WELL: u32 = 0x1c1a25;
pub const HOVER: u32 = 0x393646;
pub const BORDER: u32 = 0x423e51;
pub const VIOLET: u32 = 0x8051f0;
pub const ACCENT: u32 = 0xb9a3ff;
pub const TINT: u32 = 0x40325e;
pub const TEXT: u32 = 0xf8f7ff;
pub const MUTED: u32 = 0xb9b5c8;
pub const GOOD: u32 = 0x61e2b5;
pub const ALERT: u32 = 0xffca83;

pub fn gradient(angle: f32, from: u32, to: u32) -> Background {
    linear_gradient(
        angle,
        linear_color_stop(rgba(from), 0.0),
        linear_color_stop(rgba(to), 1.0),
    )
}

pub fn row() -> Div {
    div().flex().items_center()
}

pub fn column() -> Div {
    div().flex().flex_col()
}

pub fn title(value: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(value.into())
}

pub fn muted(value: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(13.))
        .text_color(rgb(MUTED))
        .child(value.into())
}

pub fn spacer() -> Div {
    div().flex_1()
}

pub fn dot(color: u32) -> Div {
    div()
        .flex_shrink_0()
        .size(px(8.))
        .rounded_full()
        .bg(rgb(color))
}

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(rgb(WELL))
            .text_color(rgb(TEXT))
            .text_size(px(12.))
            .max_w(px(340.))
            .line_height(px(18.))
            .rounded(px(9.))
            .shadow_md()
            .px(px(10.))
            .py(px(6.))
            .border_1()
            .border_color(rgb(BORDER))
            .child(self.0.clone())
    }
}

pub fn hint(
    value: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut gpui::App) -> gpui::AnyView {
    let value = value.into();
    move |_, cx| cx.new(|_| Tip(value.clone())).into()
}

pub type Button = Stateful<Div>;

pub fn clip_id(action: &'static str, path: &std::path::Path) -> ElementId {
    (ElementId::Path(path.into()), action).into()
}

pub fn control(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    row()
        .id(id)
        .tab_index(0)
        .role(Role::Button)
        .aria_label(label)
        .justify_center()
        .flex_shrink_0()
        .cursor_pointer()
        .whitespace_nowrap()
        .font_weight(FontWeight::SEMIBOLD)
        .gap(px(7.))
        .rounded_full()
        .focus_visible(|s| s.border_1().border_color(rgb(ACCENT)))
        .active(|s| s.opacity(0.75))
}

pub fn action(id: impl Into<ElementId>, label: impl Into<SharedString>, primary: bool) -> Button {
    control(id, label)
        .h(px(36.))
        .px(px(15.))
        .when(primary, |b| {
            b.bg(rgb(VIOLET))
                .text_color(rgb(0xffffff))
                .hover(|s| s.bg(rgb(0x9066ff)))
        })
        .when(!primary, |b| {
            b.bg(rgb(HOVER)).hover(|s| s.bg(rgb(0x49455a)))
        })
}

pub fn small(id: impl Into<ElementId>, label: impl Into<SharedString>, glyph: Icon) -> Button {
    let label = label.into();
    control(id, label.clone())
        .size(px(34.))
        .text_color(rgb(MUTED))
        .hover(|s| s.bg(rgb(HOVER)).text_color(rgb(TEXT)))
        .tooltip(hint(label))
        .child(icon(glyph, 18.).text_color(rgb(0xd2cde1)))
}

pub fn segment(id: impl Into<ElementId>, label: impl Into<SharedString>, active: bool) -> Button {
    control(id, label)
        .flex_1()
        .h(px(34.))
        .rounded(px(9.))
        .when(active, |b| b.bg(rgb(TINT)).text_color(rgb(0xd8caff)))
        .when(!active, |b| {
            b.text_color(rgb(MUTED))
                .hover(|s| s.bg(rgb(HOVER)).text_color(rgb(TEXT)))
        })
}

#[derive(Clone, Copy)]
pub enum Icon {
    Logo,
    Down,
    Close,
    Download,
    Folder,
    #[cfg(windows)]
    CopyFile,
    Reveal,
    Settings,
    Save,
    Refresh,
    Add,
    Check,
    Window,
    Cut,
    Play,
    Pause,
    Next,
    Previous,
    Loop,
    Reset,
    Mute,
    Volume,
    Alert,
    Stop,
    Gamepad,
    Film,
    Clock,
    Info,
}

pub fn icon(glyph: Icon, size: f32) -> Svg {
    // Each icon shares a 24-unit grid, keeping strokes readable at small sizes.
    macro_rules! stroke {
        ($shape:literal) => {
            concat!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="black" stroke-width="1.9" stroke-linejoin="round" stroke-linecap="round">"#,
                $shape, "</svg>"
            )
        }
    }
    use Icon::*;
    let shape = match glyph {
        Logo => stroke!(
            r#"<path d="M3 10h18v8.5a2.5 2.5 0 0 1-2.5 2.5h-13A2.5 2.5 0 0 1 3 18.5Z M3 10 2.3 6.7A1.5 1.5 0 0 1 3.5 5l15-3a1.4 1.4 0 0 1 1.7 1.2L21 6 3 10m3-5.5 3 4M12 3l3 4M10 13.5l4 2-4 2Z"/>"#
        ),
        Down => stroke!(r#"<path d="m6 9 6 6 6-6"/>"#),
        Close => stroke!(r#"<path d="m6 6 12 12M6 18 18 6"/>"#),
        Download => stroke!(r#"<path d="M12 3v12m-5-5 5 5 5-5M3 16v3q0 2 2 2h14q2 0 2-2v-3"/>"#),
        Folder => stroke!(
            r#"<path d="M2.5 18.5v-13q0-2 2-2h5l2.5 3h7.5q2 0 2 2v10q0 2-2 2h-15q-2 0-2-2ZM3 10h18"/>"#
        ),
        #[cfg(windows)]
        CopyFile => stroke!(
            r#"<rect x="8" y="8" width="13" height="13" rx="2.5"/><path d="M4 15H3.5Q2.5 15 2.5 13.5V5Q2.5 2.5 5 2.5h8.5Q15 2.5 15 4v.5"/>"#
        ),
        Reveal => {
            stroke!(r#"<path d="M12 4H6Q3 4 3 7v11q0 3 3 3h11q3 0 3-3v-6M14 3h7v7M10 14 21 3"/>"#)
        }
        Settings => stroke!(
            r#"<path d="m10 2-.7 2.6-2.1 1.2L4.6 5 2.4 8.7 4.2 11v2l-1.8 2.3L4.6 19l2.6-.8 2.1 1.2L10 22h4l.7-2.6 2.1-1.2 2.6.8 2.2-3.7-1.8-2.3v-2l1.8-2.3L19.4 5l-2.6.8-2.1-1.2L14 2Z"/><circle cx="12" cy="12" r="3.4"/>"#
        ),
        Save => stroke!(
            r#"<circle cx="12" cy="12" r="9.5"/><circle cx="12" cy="12" r="4" fill="black" stroke="none"/>"#
        ),
        Refresh => stroke!(
            r#"<path d="M21 4v6h-6M3 20v-6h6M4 9a8.5 8.5 0 0 1 16.7 1M20 15a8.5 8.5 0 0 1-16.7-1"/>"#
        ),
        Add => stroke!(r#"<path d="M12 5v14M5 12h14"/>"#),
        Check => stroke!(r#"<path d="m4 13 5 5L20 6"/>"#),
        Window => stroke!(
            r#"<rect x="2" y="3" width="20" height="14" rx="2.5"/><path d="M8 21h8m-4-4v4"/>"#
        ),
        Cut => stroke!(
            r#"<circle cx="6" cy="6" r="3.25"/><circle cx="6" cy="18" r="3.25"/><path d="M8.5 8.3 21 21M8.5 15.7 21 3"/>"#
        ),
        Play => {
            stroke!(r#"<path fill="black" d="M6 4q0-1 1-.5l13 8q1 .5 0 1l-13 8q-1 .5-1-.5Z"/>"#)
        }
        Pause => stroke!(r#"<path stroke-width="4" d="M8 5v14M16 5v14"/>"#),
        Next => stroke!(r#"<path d="M19 5v14M5 5v14l10-7Z" fill="black"/>"#),
        Previous => stroke!(r#"<path d="M5 5v14M19 5v14L9 12Z" fill="black"/>"#),
        Loop => {
            stroke!(r#"<path d="M3 11V9q0-4 4-4h13m-4-3 4 3-4 3m5 5v2q0 4-4 4H4m4 3-4-3 4-3"/>"#)
        }
        Reset => stroke!(r#"<path d="M3 4v6h6M3.5 9A9 9 0 1 1 5 18"/>"#),
        Mute => stroke!(r#"<path d="M2 9h4l6-5v16l-6-5H2Zm14 0 6 6m0-6-6 6"/>"#),
        Volume => stroke!(r#"<path d="M2 9h4l6-5v16l-6-5H2Zm14-1q3 4 0 8m3-11q5 7 0 14"/>"#),
        Alert => stroke!(r#"<circle cx="12" cy="12" r="9.5"/><path d="M12 7v6m0 3v.5"/>"#),
        Stop => stroke!(r#"<rect x="5" y="5" width="14" height="14" rx="2" fill="black"/>"#),
        Gamepad => stroke!(
            r#"<path d="M8 5h8q4 0 5 6l1 5c.5 4-2.5 5-5 2l-2.5-2.5h-5L7 18c-2.5 3-5.5 2-5-2l1-5q1-6 5-6Z M6 10.5h4m-2-2v4m7-1v.1M17 9v.1"/>"#
        ),
        Film => stroke!(
            r#"<rect x="2" y="3" width="20" height="18" rx="3"/><path d="M7 3v18M17 3v18M2 9h5m10 0h5M2 15h5m10 0h5M7 12h10"/>"#
        ),
        Info => stroke!(r#"<circle cx="12" cy="12" r="9.5"/><path d="M12 11v6m0-10v.4"/>"#),
        Clock => stroke!(r#"<circle cx="12" cy="12" r="9.5"/><path d="M12 6v6l4 2"/>"#),
    };
    // GPUI's SVG renderer requires an explicit tint on the glyph itself.
    svg()
        .data(shape.as_bytes())
        .size(px(size))
        .flex_shrink_0()
        .text_color(rgb(TEXT))
}
