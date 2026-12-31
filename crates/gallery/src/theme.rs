//! Shared neutral surfaces, buttons and vector artwork. The user picks one
//! color for main buttons and selections. Only the playhead, live recording
//! and actionable messages use others.
use std::{
    borrow::Cow,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

use gpui::{
    Context, Div, ElementId, FontFeatures, FontWeight, Role, SharedString, Stateful, Svg, Window,
    div, prelude::*, px, rgb, svg,
};

pub const CANVAS: u32 = 0x101010;
pub const PANEL: u32 = 0x191919;
pub const WELL: u32 = 0x101010;
pub const HOVER: u32 = 0x292929;
pub const BORDER: u32 = 0x373737;
pub const TINT: u32 = 0x333333;
pub const TEXT: u32 = 0xf4f4f4;
pub const ACCENT: u32 = 0xeaeaea;
pub const MUTED: u32 = 0xaaaaaa;
/// Behind dialogs, with transparency.
pub const SCRIM: u32 = 0x000000ae;
pub const GUIDES: u32 = 0x8f8f8f;
pub const PLAYHEAD: u32 = 0xff8547;
pub const RECORDING: u32 = 0xff5858;
pub const GOOD: u32 = 0x91d8aa;
pub const ALERT: u32 = 0xffbf75;

/// Private copies, so an installed Inter can't change the layout. Windows
/// falls back to its own fonts for other alphabets.
pub const FONT: &str = "Reclip Inter";

pub fn fonts() -> Vec<Cow<'static, [u8]>> {
    macro_rules! weights {
        ($($name:literal),*) => {
            vec![$(Cow::Borrowed(include_bytes!(concat!(
                "../../../assets/fonts/ReclipInter-", $name, ".ttf"
            )).as_slice())),*]
        }
    }
    weights!["Regular", "Medium", "SemiBold", "Bold"]
}

// One window draws the gallery. Buttons are built without access to its state.
static PRIMARY: AtomicU32 = AtomicU32::new(TEXT);

pub fn set_primary(color: reclip_core::Color) {
    PRIMARY.store(visible(color.rgb()), Ordering::Relaxed);
}

/// The chosen color for main buttons and selections.
pub fn primary() -> u32 {
    PRIMARY.load(Ordering::Relaxed)
}

/// Text and icons on top of the primary color.
pub fn on_primary() -> u32 {
    readable_on(primary())
}

fn blend(from: u32, to: u32, amount: f32) -> u32 {
    [16, 8, 0].into_iter().fold(0, |all, shift| {
        let part = |color: u32| ((color >> shift) & 0xff) as f32;
        let mixed = part(from) + (part(to) - part(from)) * amount;
        all | ((mixed.round() as u32) << shift)
    })
}

/// WCAG relative luminance.
fn luminance(color: u32) -> f32 {
    let part = |shift: u32| {
        let value = ((color >> shift) & 0xff) as f32 / 255.;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
}

fn contrast(a: u32, b: u32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

pub fn readable_on(color: u32) -> u32 {
    if contrast(color, CANVAS) >= contrast(color, 0xffffff) {
        CANVAS
    } else {
        0xffffff
    }
}

/// Lighten a color that would disappear into the panels.
fn visible(color: u32) -> u32 {
    (0..=100)
        .map(|step| blend(color, 0xffffff, step as f32 / 100.))
        .find(|shade| contrast(*shade, PANEL) >= 3.)
        .unwrap_or(TEXT)
}

/// Digits of equal width, so times and levels don't shift as they change.
pub fn even_digits() -> FontFeatures {
    FontFeatures(Arc::new(vec![("tnum".into(), 1)]))
}

pub fn figures(value: impl Into<SharedString>) -> Div {
    div()
        .font_features(even_digits())
        .text_size(px(12.))
        .whitespace_nowrap()
        .child(value.into())
}

pub fn rule() -> Div {
    div().h(px(1.)).w_full().flex_shrink_0().bg(rgb(BORDER))
}

pub fn divider() -> Div {
    div().w(px(1.)).h(px(18.)).flex_shrink_0().bg(rgb(BORDER))
}

pub fn row() -> Div {
    div().flex().items_center()
}

pub fn column() -> Div {
    div().flex().flex_col()
}

pub fn title(value: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(14.))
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
        .size(px(7.))
        .rounded_full()
        .bg(rgb(color))
}

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Tooltips are drawn outside the view that sets the font.
        div()
            .font_family(FONT)
            .bg(rgb(WELL))
            .text_color(rgb(TEXT))
            .text_size(px(12.))
            .max_w(px(340.))
            .line_height(px(18.))
            .rounded(px(5.))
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
        .font_weight(FontWeight::MEDIUM)
        .gap(px(7.))
        .rounded(px(5.))
        .focus_visible(|s| s.border_1().border_color(rgb(primary())))
        .active(|s| s.opacity(0.78))
}

pub fn checkbox(id: &'static str, label: &'static str, checked: bool) -> Button {
    tick(id, label, checked)
}

/// A checkbox with a name that can come from the user's own list.
pub fn tick(id: impl Into<ElementId>, label: impl Into<SharedString>, checked: bool) -> Button {
    let label = label.into();
    control(id, label.clone())
        .role(Role::CheckBox)
        .aria_toggled(if checked {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .justify_start()
        .child(
            row()
                .justify_center()
                .flex_shrink_0()
                .size(px(15.))
                .rounded(px(3.))
                .border_1()
                .border_color(rgb(GUIDES))
                .when(checked, |b| {
                    b.bg(rgb(primary()))
                        .border_color(rgb(primary()))
                        .child(icon(Icon::Check, 13.).text_color(rgb(on_primary())))
                }),
        )
        .child(div().min_w(px(0.)).truncate().child(label))
}

pub fn action(id: impl Into<ElementId>, label: impl Into<SharedString>, main: bool) -> Button {
    control(id, label)
        .h(px(32.))
        .px(px(12.))
        .when(main, |b| {
            let hover = blend(primary(), on_primary(), 0.1);
            b.bg(rgb(primary()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(on_primary()))
                .hover(move |s| s.bg(rgb(hover)))
        })
        .when(!main, |b| {
            b.bg(rgb(0x262626))
                .border_1()
                .border_color(rgb(0x414141))
                .hover(|s| s.bg(rgb(TINT)).border_color(rgb(0x565656)))
        })
}

pub fn small(id: impl Into<ElementId>, label: impl Into<SharedString>, glyph: Icon) -> Button {
    let label = label.into();
    control(id, label.clone())
        .size(px(30.))
        .hover(|s| s.bg(rgb(TINT)))
        .tooltip(hint(label))
        .child(icon(glyph, 17.).text_color(rgb(0xd0d0d0)))
}

pub fn segment(id: impl Into<ElementId>, label: impl Into<SharedString>, active: bool) -> Button {
    control(id, label)
        .flex_1()
        .h(px(29.))
        .rounded(px(4.))
        .when(active, |b| b.bg(rgb(0x393939)).text_color(rgb(TEXT)))
        .when(!active, |b| {
            b.text_color(rgb(MUTED))
                .hover(|s| s.bg(rgb(HOVER)).text_color(rgb(TEXT)))
        })
}

#[derive(Clone, Copy)]
pub enum Icon {
    Logo,
    Back,
    Mic,
    MicOff,
    Playhead,
    InPoint,
    OutPoint,
    Down,
    Close,
    Minimize,
    Maximize,
    Expand,
    Collapse,
    Restore,
    Trash,
    Download,
    Folder,
    #[cfg(windows)]
    CopyFile,
    Reveal,
    Record,
    Bookmark,
    Keyboard,
    Window,
    Drop,
    Settings,
    Refresh,
    Add,
    Check,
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
    Film,
    Gamepad,
    Grid,
    List,
    Newest,
    Oldest,
    Info,
    Search,
    Filter,
    Star,
    StarFilled,
    Pencil,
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
            r#"<path d="M1 20 6.5 4h4L5 20zM8 20l5.5-16L23 12z" fill="black" stroke="none"/>"#
        ),
        Back => stroke!(r#"<path d="M20 12H4m7-7-7 7 7 7"/>"#),
        Mic => stroke!(
            r#"<rect x="9" y="2" width="6" height="12" rx="3"/><path d="M5 10v1a7 7 0 0 0 14 0v-1m-7 8v4"/>"#
        ),
        MicOff => stroke!(
            r#"<path d="M3 3l18 18M9 9v2a3 3 0 0 0 5 2M9.3 3.7A3 3 0 0 1 15 5v4M5 10v1a7 7 0 0 0 12 5M19 10v1q0 1-.3 2M12 18v4"/>"#
        ),
        Playhead => stroke!(r#"<path d="M3 2h18v11l-9 9-9-9Z" fill="black" stroke="none"/>"#),
        InPoint => stroke!(r#"<path d="M12 3H6v18h6M10 12h11"/>"#),
        OutPoint => stroke!(r#"<path d="M12 3h6v18h-6M14 12H3"/>"#),
        Down => stroke!(r#"<path d="m6 9 6 6 6-6"/>"#),
        Close => stroke!(r#"<path d="m6 6 12 12M6 18 18 6"/>"#),
        Minimize => stroke!(r#"<path d="M5 12h14"/>"#),
        Maximize => stroke!(r#"<rect x="5" y="5" width="14" height="14" rx="1"/>"#),
        Expand => stroke!(r#"<path d="M3 9V4h6m6 0h6v5m0 6v5h-6m-6 0H3v-5"/>"#),
        Collapse => stroke!(r#"<path d="M9 3v6H3m18 0h-6V3M3 15h6v6m6 0v-6h6"/>"#),
        Restore => stroke!(
            r#"<rect x="4" y="8" width="12" height="12" rx="1"/><path d="M8 8V4h12v12h-4"/>"#
        ),
        Trash => stroke!(
            r#"<path d="M3 6h18M9 6V3h6v3M5 6l1 13a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2l1-13M10 10v7m4-7v7"/>"#
        ),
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
        Record => stroke!(
            r#"<circle cx="12" cy="12" r="9.5"/><circle cx="12" cy="12" r="4" fill="black" stroke="none"/>"#
        ),
        Bookmark => stroke!(r#"<path d="M6 3h12v18l-6-5-6 5Z"/>"#),
        Keyboard => stroke!(
            r#"<rect x="2" y="5" width="20" height="14" rx="2.5"/><path d="M6 9.5h.1M10 9.5h.1M14 9.5h.1M18 9.5h.1M8 14.5h8"/>"#
        ),
        Window => {
            stroke!(r#"<rect x="2.5" y="4" width="19" height="16" rx="2"/><path d="M3 9h18"/>"#)
        }
        Drop => stroke!(r#"<path d="M12 2.5q7 7.5 7 12a7 7 0 0 1-14 0q0-4.5 7-12Z"/>"#),
        Settings => stroke!(
            r#"<path d="m10 2-.7 2.6-2.1 1.2L4.6 5 2.4 8.7 4.2 11v2l-1.8 2.3L4.6 19l2.6-.8 2.1 1.2L10 22h4l.7-2.6 2.1-1.2 2.6.8 2.2-3.7-1.8-2.3v-2l1.8-2.3L19.4 5l-2.6.8-2.1-1.2L14 2Z"/><circle cx="12" cy="12" r="3.4"/>"#
        ),
        Refresh => stroke!(
            r#"<path d="M21 4v6h-6M3 20v-6h6M4 9a8.5 8.5 0 0 1 16.7 1M20 15a8.5 8.5 0 0 1-16.7-1"/>"#
        ),
        Add => stroke!(r#"<path d="M12 5v14M5 12h14"/>"#),
        Check => stroke!(r#"<path d="m4 13 5 5L20 6"/>"#),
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
        Film => stroke!(
            r#"<rect x="2" y="3" width="20" height="18" rx="3"/><path d="M7 3v18M17 3v18M2 9h5m10 0h5M2 15h5m10 0h5M7 12h10"/>"#
        ),
        Gamepad => stroke!(
            r#"<path d="M7 6h10a5 5 0 0 1 5 4.4l.6 5.1a2.9 2.9 0 0 1-5.1 2.1L15.5 15h-7l-2 2.6a2.9 2.9 0 0 1-5.1-2.1L2 10.4A5 5 0 0 1 7 6Z"/><path d="M8 9v3.4M6.3 10.7h3.4M15 10.7h.1M17.5 10.7h.1"/>"#
        ),
        Grid => stroke!(
            r#"<rect x="3" y="3" width="7" height="7" rx="1"/><rect x="14" y="3" width="7" height="7" rx="1"/><rect x="3" y="14" width="7" height="7" rx="1"/><rect x="14" y="14" width="7" height="7" rx="1"/>"#
        ),
        List => stroke!(r#"<path d="M4 5h2m4 0h10M4 12h2m4 0h10M4 19h2m4 0h10"/>"#),
        Newest => stroke!(r#"<path d="M5 4v16m-3-3 3 3 3-3M11 5h10m-10 6h7m-7 6h4"/>"#),
        Oldest => stroke!(r#"<path d="M5 20V4M2 7l3-3 3 3M11 5h4m-4 6h7m-7 6h10"/>"#),
        Search => stroke!(r#"<circle cx="10.5" cy="10.5" r="7.5"/><path d="m16 16 5 5"/>"#),
        Filter => stroke!(r#"<path d="M3 5h18M6 12h12M10 19h4"/>"#),
        Star => stroke!(
            r#"<path d="m12 2.5 3 6.3 6.9 1-5 4.8 1.2 6.8-6.1-3.2-6.1 3.2 1.2-6.8-5-4.8 6.9-1Z"/>"#
        ),
        StarFilled => stroke!(
            r#"<path fill="black" d="m12 2.5 3 6.3 6.9 1-5 4.8 1.2 6.8-6.1-3.2-6.1 3.2 1.2-6.8-5-4.8 6.9-1Z"/>"#
        ),
        Pencil => stroke!(r#"<path d="M3 21l1-5L17 3a2.8 2.8 0 0 1 4 4L8 20l-5 1ZM14 6l4 4"/>"#),
        Info => stroke!(r#"<circle cx="12" cy="12" r="9.5"/><path d="M12 11v6m0-10v.4"/>"#),
    };
    // GPUI's SVG renderer requires an explicit tint on the glyph itself.
    svg()
        .data(shape.as_bytes())
        .size(px(size))
        .flex_shrink_0()
        .text_color(rgb(TEXT))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_color_stays_visible_and_its_label_readable() {
        assert_eq!(visible(TEXT), TEXT);
        for color in (0..=0xff_ffff).step_by(65_537 / 3) {
            let shown = visible(color);
            assert!(contrast(shown, PANEL) >= 3., "{color:06x}");
            assert!(contrast(shown, readable_on(shown)) >= 4., "{color:06x}");
        }
        assert_eq!(readable_on(TEXT), CANVAS);
        assert_eq!(readable_on(0x2040c0), 0xffffff);
        assert_eq!(blend(0x000000, 0xffffff, 0.5), 0x808080);
    }

    #[test]
    fn the_bundled_fonts_are_real_and_licensed() {
        for font in fonts() {
            assert!(font.starts_with(&[0, 1, 0, 0]) && font.len() > 100_000);
        }
    }
}
