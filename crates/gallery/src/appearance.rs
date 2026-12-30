//! Choose the primary color. The sliders keep their own hue and saturation,
//! since gray and black have none to read back from the saved color.
use gpui::{
    Context, Div, Entity, Hsla, Role, Window, div, linear_color_stop, linear_gradient, prelude::*,
    px, relative, rgb,
};
use reclip_core::{Color, Command};

use crate::{
    Gallery, Panel,
    sliders::Track,
    text_input::{InputEvent, TextInput},
    theme::*,
};

const SWATCHES: [(&str, Color); 9] = [
    ("White", Color::WHITE),
    ("Blue", Color::new(0x5b9dff)),
    ("Teal", Color::new(0x3ecfc0)),
    ("Green", Color::new(0x5fd17a)),
    ("Yellow", Color::new(0xf5cf4c)),
    ("Orange", Color::new(0xff9447)),
    ("Red", Color::new(0xff6b6b)),
    ("Pink", Color::new(0xff80bd)),
    ("Purple", Color::new(0xa98bff)),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Hue,
    Saturation,
    Brightness,
}

impl Channel {
    pub fn label(self) -> (&'static str, &'static str) {
        match self {
            Self::Hue => ("hue", "Hue"),
            Self::Saturation => ("saturation", "Saturation"),
            Self::Brightness => ("brightness", "Brightness"),
        }
    }
}

/// Hue, saturation and brightness, each from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Hsb([f32; 3]);

impl Hsb {
    fn channel(self, channel: Channel) -> f32 {
        self.0[channel as usize]
    }

    fn with(mut self, channel: Channel, value: f32) -> Self {
        self.0[channel as usize] = value.clamp(0., 1.);
        self
    }

    /// White, gray and black look the same in every hue. Someone who moves
    /// that slider wants a color.
    fn dragged(mut self, channel: Channel, value: f32) -> Self {
        if channel == Channel::Hue {
            let [_, saturation, brightness] = &mut self.0;
            if *saturation < 0.05 {
                *saturation = 0.6;
            }
            if *brightness < 0.05 {
                *brightness = 1.;
            }
        }
        self.with(channel, value)
    }

    fn color(self) -> Color {
        let [hue, saturation, brightness] = self.0;
        let part = |offset: f32| {
            let k = (offset + hue * 6.) % 6.;
            let level = brightness * (1. - saturation * k.min(4. - k).clamp(0., 1.));
            (level * 255.).round() as u32
        };
        Color::new((part(5.) << 16) | (part(3.) << 8) | part(1.))
    }
}

impl From<Color> for Hsb {
    fn from(color: Color) -> Self {
        let [_, r, g, b] = color.rgb().to_be_bytes().map(|b| f32::from(b) / 255.);
        let max = r.max(g).max(b);
        let range = max - r.min(g).min(b);
        let hue = if range == 0. {
            0.
        } else if max == r {
            ((g - b) / range).rem_euclid(6.)
        } else if max == g {
            (b - r) / range + 2.
        } else {
            (r - g) / range + 4.
        };
        Self([hue / 6., if max == 0. { 0. } else { range / max }, max])
    }
}

pub struct Appearance {
    pub input: Entity<TextInput>,
    mixed: Hsb,
    /// Not saved yet, such as while a slider moves.
    pending: Option<Color>,
}

impl Gallery {
    pub fn color_field(window: &mut Window, cx: &mut Context<Self>) -> Appearance {
        let input = cx.new(|cx| TextInput::new("#RRGGBB", cx));
        cx.subscribe_in(&input, window, |app, _, event, w, cx| {
            if app.panel != Some(Panel::Appearance) {
                return;
            }
            match event {
                InputEvent::Changed => {
                    // Setting the text from a slider or swatch ends here too.
                    // Wait for Enter with three digits, since more can follow.
                    let text = app.appearance.input.read(cx).text().trim();
                    if text.trim_start_matches('#').len() == 6
                        && let Ok(color) = text.parse::<Color>()
                        && color != app.color()
                    {
                        app.appearance.mixed = color.into();
                        app.save_color(color, cx);
                    }
                    cx.notify();
                }
                InputEvent::Cancel => app.change_panel(None, w, cx),
                InputEvent::Submit => match app.appearance.input.read(cx).text().parse() {
                    Ok(color) => app.pick_color(color, cx),
                    Err(_) => app.reset_color(cx),
                },
            }
        })
        .detach();
        Appearance {
            input,
            mixed: Color::WHITE.into(),
            pending: None,
        }
    }

    fn color(&self) -> Color {
        self.appearance
            .pending
            .unwrap_or(self.snapshot.settings.accent)
    }

    /// Show the saved color again, such as when the panel opens.
    pub fn reset_color(&mut self, cx: &mut Context<Self>) {
        let color = self.color();
        self.appearance.mixed = color.into();
        self.write_color(color, cx);
        set_primary(color);
    }

    fn write_color(&mut self, color: Color, cx: &mut Context<Self>) {
        self.appearance
            .input
            .update(cx, |input, cx| input.set_text(color.to_string(), cx));
    }

    /// The recorder owns the settings. Keep showing the new color meanwhile.
    pub fn confirm_color(&mut self, saved: Color) {
        if self.appearance.pending == Some(saved) {
            self.appearance.pending = None;
        }
        set_primary(self.appearance.pending.unwrap_or(saved));
    }

    fn save_color(&mut self, color: Color, cx: &mut Context<Self>) {
        self.appearance.pending = (color != self.snapshot.settings.accent).then_some(color);
        set_primary(color);
        self.send(Command::SetAccent(color), cx);
        cx.notify();
    }

    fn pick_color(&mut self, color: Color, cx: &mut Context<Self>) {
        self.appearance.mixed = color.into();
        self.save_color(color, cx);
        self.write_color(color, cx);
    }

    /// Follow a slider without writing the settings for every step.
    pub fn drag_color(&mut self, channel: Channel, value: f32) {
        self.appearance.mixed = self.appearance.mixed.dragged(channel, value);
        let color = self.appearance.mixed.color();
        self.appearance.pending = Some(color);
        set_primary(color);
    }

    pub fn commit_color(&mut self, cx: &mut Context<Self>) {
        let color = self.appearance.mixed.color();
        self.save_color(color, cx);
        self.write_color(color, cx);
    }

    pub fn nudge_color(&mut self, channel: Channel, step: i32, cx: &mut Context<Self>) {
        let value = self.appearance.mixed.channel(channel) + step as f32 / 100.;
        self.drag_color(channel, value);
        self.commit_color(cx);
    }

    fn color_slider(&self, channel: Channel, cx: &mut Context<Self>) -> Div {
        let mixed = self.appearance.mixed;
        let value = mixed.channel(channel);
        // Each strip shows what its own slider would change.
        let steps = if channel == Channel::Hue { 6 } else { 1 };
        let at = |step: usize| -> Hsla {
            let value = step as f32 / steps as f32;
            let shown = match channel {
                Channel::Hue => Hsb([value, 1., 1.]),
                Channel::Saturation | Channel::Brightness => mixed.with(channel, value),
            };
            rgb(shown.color().rgb()).into()
        };
        let strip = row().absolute().inset_0().children((0..steps).map(|step| {
            div()
                .flex_1()
                .h_full()
                .when(step == 0, |s| s.rounded_l(px(5.)))
                .when(step + 1 == steps, |s| s.rounded_r(px(5.)))
                .bg(linear_gradient(
                    90.,
                    linear_color_stop(at(step), 0.),
                    linear_color_stop(at(step + 1), 1.),
                ))
        }));
        let track = self
            .track(Track::Color(channel), cx)
            .flex_1()
            .min_w(px(0.))
            .h(px(28.))
            .px(px(10.))
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(100.)
            .aria_numeric_value(f64::from(value) * 100.)
            .on_key_down(
                cx.listener(move |app, event: &gpui::KeyDownEvent, window, cx| {
                    let step = match event.keystroke.key.as_str() {
                        "left" | "down" => -1,
                        "right" | "up" => 1,
                        _ => return,
                    };
                    app.nudge_color(channel, step, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }),
            )
            .child(
                div().relative().w_full().h(px(10.)).child(strip).child(
                    div()
                        .absolute()
                        .left(relative(value))
                        .ml(px(-8.))
                        .top(px(-3.))
                        .size(px(16.))
                        .rounded_full()
                        .border_2()
                        .border_color(rgb(TEXT))
                        .bg(rgb(match channel {
                            Channel::Hue => Hsb([value, 1., 1.]).color().rgb(),
                            _ => mixed.color().rgb(),
                        }))
                        .shadow_sm(),
                ),
            );
        row()
            .gap(px(6.))
            .child(muted(channel.label().1).w(px(76.)).flex_shrink_0())
            .child(track)
    }

    pub fn appearance_panel(&self, compact: bool, cx: &mut Context<Self>) -> Button {
        let color = self.color();
        let gap = if compact { 14. } else { 20. };
        let swatches = SWATCHES.map(|(name, swatch)| {
            let selected = swatch == color;
            control(name, name)
                .role(Role::RadioButton)
                .aria_toggled(if selected {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .size(px(34.))
                .rounded_full()
                .border_2()
                .border_color(rgb(if selected { TEXT } else { PANEL }))
                .hover(|s| s.border_color(rgb(if selected { TEXT } else { GUIDES })))
                .tooltip(hint(name))
                .child(
                    row()
                        .justify_center()
                        .size(px(24.))
                        .rounded_full()
                        .bg(rgb(swatch.rgb()))
                        .when(selected, |r| {
                            r.child(
                                icon(Icon::Check, 14.).text_color(rgb(readable_on(swatch.rgb()))),
                            )
                        }),
                )
                .on_click(cx.listener(move |app, _, _, cx| app.pick_color(swatch, cx)))
        });
        let typed = self.appearance.input.read(cx).text().parse::<Color>();
        let field = row()
            .id("color-code")
            .w(px(118.))
            .h(px(34.))
            .px(px(10.))
            .rounded(px(5.))
            .border_1()
            .border_color(rgb(if typed.is_ok() { BORDER } else { ALERT }))
            .bg(rgb(WELL))
            .child(self.appearance.input.clone());
        let sample = row()
            .gap(px(14.))
            .px(px(16.))
            .py(px(14.))
            .rounded(px(6.))
            .bg(rgb(WELL))
            .child(
                row()
                    .h(px(32.))
                    .px(px(12.))
                    .gap(px(7.))
                    .rounded(px(5.))
                    .bg(rgb(primary()))
                    .text_color(rgb(on_primary()))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(icon(Icon::Download, 16.).text_color(rgb(on_primary())))
                    .child("Export MP4"),
            )
            .child(
                row()
                    .gap(px(7.))
                    .child(
                        row()
                            .justify_center()
                            .size(px(15.))
                            .rounded(px(3.))
                            .bg(rgb(primary()))
                            .child(icon(Icon::Check, 13.).text_color(rgb(on_primary()))),
                    )
                    .child("Selected option"),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .h(px(4.))
                    .rounded_full()
                    .bg(rgb(BORDER))
                    .child(
                        div()
                            .h_full()
                            .w(relative(0.6))
                            .rounded_full()
                            .bg(rgb(primary())),
                    ),
            );
        column()
            .id("appearance")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .px(px(24.))
            .py(px(gap))
            .gap(px(gap))
            .child(
                column()
                    .flex_shrink_0()
                    .gap(px(4.))
                    .child(title("Primary color"))
                    .child(muted(
                        "Used for main buttons, checkboxes, sliders and whatever is selected.",
                    )),
            )
            .child(
                row()
                    .id("swatches")
                    .role(Role::RadioGroup)
                    .aria_label("Primary color")
                    .flex_shrink_0()
                    .ml(px(-5.))
                    .gap(px(8.))
                    .children(swatches),
            )
            .child(rule())
            .child(
                column()
                    .flex_shrink_0()
                    .gap(px(8.))
                    .child(
                        row()
                            .gap(px(10.))
                            .child(title("Your own"))
                            .child(spacer())
                            .when(typed.is_err(), |r| {
                                r.child(
                                    muted("Enter a color such as #2F80ED.")
                                        .text_size(px(12.))
                                        .text_color(rgb(ALERT)),
                                )
                            })
                            .child(field),
                    )
                    .child(self.color_slider(Channel::Hue, cx))
                    .child(self.color_slider(Channel::Saturation, cx))
                    .child(self.color_slider(Channel::Brightness, cx)),
            )
            .child(rule())
            .child(
                column()
                    .flex_shrink_0()
                    .gap(px(8.))
                    .child(title("Preview"))
                    .child(sample)
                    .when(primary() != color.rgb(), |c| {
                        c.child(
                            muted(
                                "Shown a little lighter so it stands out from the dark background.",
                            )
                            .text_size(px(12.)),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_positions_survive_a_round_trip_through_every_swatch() {
        for (name, color) in SWATCHES {
            assert_eq!(Hsb::from(color).color(), color, "{name}");
        }
        for rgb in (0..0xff_ffff).step_by(4099) {
            assert_eq!(Hsb::from(Color::new(rgb)).color(), Color::new(rgb));
        }
        assert_eq!(Hsb([1., 1., 1.]).color(), Color::new(0xff0000));
        assert_eq!(Hsb([0.5, 1., 1.]).color(), Color::new(0x00ffff));
        let blue = Hsb::from(Color::WHITE).dragged(Channel::Hue, 0.6);
        assert_ne!(blue.color(), Color::WHITE);
        // Black keeps the hue that was chosen before.
        let dark = Hsb([0.6, 0.8, 0.9]).with(Channel::Brightness, 0.);
        assert_eq!(dark.color(), Color::new(0));
        assert_eq!(dark.with(Channel::Brightness, 0.9), Hsb([0.6, 0.8, 0.9]));
    }
}
