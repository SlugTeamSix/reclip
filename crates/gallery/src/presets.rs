//! Keep encoding choices out of the timeline until the user needs them.
use gpui::{Context, CursorStyle, Div, Role, Toggled, div, prelude::*, px, rgb};
use reclip_media::{Estimate, ExportOptions, OptionalEncoders, Quality};

use crate::{Gallery, Panel, theme::*, timeline::file_size};

pub(super) enum Encoders {
    Unknown,
    Checking,
    Ready(OptionalEncoders),
}

fn label(quality: Quality, detail: bool) -> &'static str {
    match quality {
        Quality::Source => "Source",
        Quality::Compact => "Compact",
        Quality::Fit10 if detail => "10 MB detail",
        Quality::Fit20 if detail => "20 MB detail",
        Quality::Fit10 => "10 MB limit",
        Quality::Fit20 => "20 MB limit",
        Quality::Hevc => "HEVC",
        Quality::Av1 => "AV1",
    }
}

pub(super) fn size_label(estimate: Estimate) -> String {
    let size = file_size(estimate.bytes);
    if estimate.direct_copy {
        size
    } else {
        format!("~{size}")
    }
}

fn with_trim_hint(
    text: String,
    options: ExportOptions,
    source: &reclip_media::Info,
    estimate: Estimate,
) -> String {
    match options.hd_trim_limit(source, estimate) {
        Some((seconds, width, height)) => {
            format!("{text}\nTrim to {seconds} s or less for {width} × {height}.")
        }
        None => text,
    }
}

pub(super) fn size_hint(
    options: ExportOptions,
    source: &reclip_media::Info,
    estimate: Estimate,
) -> String {
    let summary = size_comparison(estimate, source.bytes, options.remove_audio);
    with_trim_hint(summary, options, source, estimate)
}

fn size_comparison(estimate: Estimate, original: u64, remove_audio: bool) -> String {
    let mode = if estimate.direct_copy {
        "Original file"
    } else if remove_audio {
        "Silent export"
    } else {
        "Estimated output"
    };
    let Estimate {
        width,
        height,
        fps,
        bytes,
        ..
    } = estimate;
    let summary = format!("{mode} · {width} × {height} at {fps:.1} fps");
    if estimate.direct_copy || original == 0 || bytes == 0 {
        return summary;
    }
    // Compare with the whole file, including the effect of any trim.
    let percent = u128::from(original.abs_diff(bytes)) * 100 / u128::from(original);
    let size = file_size(original);
    if percent == 0 {
        format!("{summary}\nAbout the same size as the {size} original")
    } else {
        let change = if bytes < original {
            "smaller"
        } else {
            "larger"
        };
        format!("{summary}\nAbout {percent}% {change} than the {size} original")
    }
}

impl Gallery {
    pub(super) fn check_encoders(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.encoders, Encoders::Unknown) {
            return;
        }
        self.encoders = Encoders::Checking;
        let probe = cx
            .background_executor()
            .spawn(async { reclip_media::optional_encoders() });
        cx.spawn(async move |view, cx| {
            let encoders = probe.await;
            let _ = view.update(cx, |app, cx| {
                app.encoders = Encoders::Ready(encoders);
                if app.panel == Some(Panel::Export) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // Only offer a second row when the current selection really can trade
    // frame rate for resolution. Reuse the renderer's estimate for both rows.
    fn offers_detail(&self, quality: Quality) -> bool {
        let Some(editor) = &self.editor else {
            return false;
        };
        let Some(info) = editor.info.as_ref() else {
            return false;
        };
        ExportOptions {
            quality,
            ..self.export_options
        }
        .detail_variant(info, editor.trim.start, editor.trim.end)
        .is_some()
    }

    fn detail_selected(&self) -> bool {
        self.export_options.prefer_detail && self.offers_detail(self.export_options.quality)
    }

    pub(super) fn preset_button(&self, compact: bool, cx: &mut Context<Self>) -> Button {
        let name = label(self.export_options.quality, self.detail_selected());
        let silent = self.export_options.remove_audio;
        let state = if silent { ", remove audio" } else { "" };
        action("presets", format!("Export preset, {name}{state}"), false)
            .aria_expanded(self.panel == Some(Panel::Export))
            .w(px(if compact { 141. } else { 154. }))
            .h(px(34.))
            .justify_between()
            .child(
                row()
                    .gap(px(6.))
                    .when(silent, |r| r.child(icon(Icon::Mute, 15.)))
                    .child(name),
            )
            .child(icon(Icon::Down, 15.).text_color(rgb(MUTED)))
            .on_click(
                cx.listener(|app, _, window, cx| app.change_panel(Some(Panel::Export), window, cx)),
            )
    }

    fn preset_row(&self, quality: Quality, detail: bool, cx: &mut Context<Self>) -> Button {
        let name = label(quality, detail);
        let selected = self.export_options.quality == quality && self.detail_selected() == detail;
        let button = control(("preset", quality as usize * 2 + usize::from(detail)), name)
            .aria_selected(selected)
            .h(px(37.))
            .px(px(10.))
            .w_full()
            .child(
                div()
                    .size(px(16.))
                    .when(selected, |c| c.child(icon(Icon::Check, 15.))),
            )
            .child(div().w(px(96.)).child(name))
            .child(spacer());
        let disabled = |button: Button, reason: &'static str, tip: String| {
            button
                .tab_stop(false)
                .cursor(CursorStyle::Arrow)
                .text_color(rgb(MUTED))
                .tooltip(hint(tip))
                .child(muted(reason))
        };
        let encoding = match quality {
            Quality::Hevc | Quality::Av1 => {
                let Encoders::Ready(list) = &self.encoders else {
                    return disabled(button, "Checking…", "Looking for local codecs".into());
                };
                let status = if quality == Quality::Hevc {
                    &list.hevc
                } else {
                    &list.av1
                };
                if let Err(reason) = status {
                    return disabled(button, "Unavailable", reason.clone());
                }
                "Smaller MP4. Check that your friend can play this format."
            }
            Quality::Source => "Keep the original video dimensions",
            Quality::Compact => "Up to 720p at 30 fps for a smaller MP4",
            Quality::Fit10 | Quality::Fit20 if detail => {
                "Keep more detail for text and menus at 30 fps within this limit."
            }
            Quality::Fit10 | Quality::Fit20 => "Keep the finished file within this limit.",
        };
        let Some((info, trim)) = self
            .editor
            .as_ref()
            .and_then(|editor| Some((editor.info.as_ref()?, editor.trim)))
        else {
            return disabled(button, "Unavailable", "Select a playable clip".into());
        };
        let options = ExportOptions {
            quality,
            prefer_detail: detail,
            ..self.export_options
        };
        let Some(estimate) = options.estimate(info, trim.start, trim.end) else {
            return disabled(
                button,
                "Trim shorter",
                "Shorten the selection to fit this limit.".into(),
            );
        };
        let detail = format!("{}p · {:.0} fps", estimate.height, estimate.fps);
        let size = size_label(estimate);
        let encoding = if estimate.direct_copy {
            "The full clip fits. Copy the original file unchanged."
        } else {
            encoding
        };
        button
            .aria_label(format!("{name}, {detail}, {size}"))
            .tooltip(hint(with_trim_hint(
                encoding.to_owned(),
                options,
                info,
                estimate,
            )))
            .when(selected, |b| b.bg(rgb(HOVER)))
            .hover(|s| s.bg(rgb(TINT)))
            .child(muted(detail).text_size(px(12.)))
            .child(row().justify_end().w(px(77.)).child(size))
            .on_click(cx.listener(move |app, _, window, cx| {
                app.export_options = options;
                app.change_panel(None, window, cx);
            }))
    }

    // Only imported clips can contain several tracks. A byte-for-byte copy
    // preserves even the ones the player didn't select for preview.
    pub(super) fn track_notice(
        &self,
        count: u32,
        estimate: Option<Estimate>,
        cx: &mut Context<Self>,
    ) -> Div {
        let silent = self.export_options.remove_audio;
        let (message, toggle) = if silent {
            (
                format!("This clip has {count} audio tracks. Exports will be silent."),
                "Keep audio",
            )
        } else {
            let message = match estimate {
                Some(plan) if plan.direct_copy => format!(
                    "This copy keeps {count} audio tracks. You may only hear one in preview."
                ),
                Some(_) => format!(
                    "Exports use audio track 1 of {count}. The preview may play another track."
                ),
                None => format!("This clip contains {count} audio tracks."),
            };
            (message, "Remove all audio")
        };
        row()
            .h(px(36.))
            .gap(px(8.))
            .border_b_1()
            .border_color(rgb(BORDER))
            .text_size(px(12.))
            .child(
                icon(if silent { Icon::Mute } else { Icon::Alert }, 15.)
                    .text_color(rgb(if silent { MUTED } else { ALERT })),
            )
            .child(div().flex_1().min_w(px(0.)).truncate().child(message))
            .child(
                action("toggle-tracks", toggle, false)
                    .h(px(26.))
                    .px(px(9.))
                    .child(toggle)
                    .tooltip(hint(
                        "Applies to future exports until changed or the gallery closes.",
                    ))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.export_options.remove_audio = !app.export_options.remove_audio;
                        cx.notify();
                    })),
            )
    }

    fn audio_option(&self, cx: &mut Context<Self>) -> Button {
        let remove = self.export_options.remove_audio;
        control("remove-audio", "Remove audio from exports")
            .aria_toggled(if remove {
                Toggled::True
            } else {
                Toggled::False
            })
            .h(px(34.))
            .px(px(10.))
            .justify_start()
            .hover(|s| s.bg(rgb(HOVER)))
            .tooltip(hint(
                "Remove all audio tracks from exported copies. Preview volume is independent.",
            ))
            .child(
                row()
                    .justify_center()
                    .size(px(15.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(rgb(GUIDES))
                    .when(remove, |b| {
                        b.bg(rgb(ACCENT))
                            .border_color(rgb(ACCENT))
                            .child(icon(Icon::Check, 13.).text_color(rgb(CANVAS)))
                    }),
            )
            .child("Remove audio from exports")
            .on_click(cx.listener(|app, _, _, cx| {
                app.export_options.remove_audio = !app.export_options.remove_audio;
                cx.notify();
            }))
    }

    pub(super) fn export_menu(&self, cx: &mut Context<Self>) -> Div {
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("close-presets")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_click(cx.listener(|app, _, window, cx| app.change_panel(None, window, cx))),
            )
            .child(
                column()
                    .id("export-menu")
                    .track_focus(&self.panel_focus)
                    .tab_group()
                    .role(Role::Dialog)
                    .aria_label("Export preset")
                    .absolute()
                    .right(px(15.))
                    .bottom(px(57.))
                    .occlude()
                    .w(px(345.))
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .rounded(px(8.))
                    .shadow_lg()
                    .p(px(6.))
                    .child(
                        row()
                            .pl(px(10.))
                            .h(px(36.))
                            .justify_between()
                            .child(title("Export preset"))
                            .child(
                                small("dismiss-presets", "Close (Esc)", Icon::Close)
                                    .tab_stop(false)
                                    .on_click(cx.listener(|app, _, window, cx| {
                                        app.change_panel(None, window, cx)
                                    })),
                            ),
                    )
                    .children(
                        [
                            Quality::Source,
                            Quality::Compact,
                            Quality::Fit10,
                            Quality::Fit20,
                        ]
                        .into_iter()
                        .flat_map(|q| {
                            let main = self.preset_row(q, false, cx);
                            let detail =
                                self.offers_detail(q).then(|| self.preset_row(q, true, cx));
                            std::iter::once(main).chain(detail)
                        }),
                    )
                    .child(rule().my(px(6.)))
                    .child(
                        div()
                            .px(px(10.))
                            .py(px(4.))
                            .child(title("Other codecs"))
                            .child(
                                muted("Slower to encode. Playback support varies.")
                                    .text_size(px(12.)),
                            ),
                    )
                    .child(self.preset_row(Quality::Hevc, false, cx))
                    .child(self.preset_row(Quality::Av1, false, cx))
                    .child(rule().my(px(5.)))
                    .child(self.audio_option(cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_hint_distinguishes_a_copy_from_savings_and_growth() {
        let mut estimate = Estimate {
            bytes: 10_000_000,
            width: 1280,
            height: 720,
            fps: 30.0,
            direct_copy: true,
        };
        assert_eq!(
            size_comparison(estimate, estimate.bytes, false),
            "Original file · 1280 × 720 at 30.0 fps"
        );
        estimate.direct_copy = false;
        let hint = size_comparison(estimate, 45_000_000, true);
        assert!(hint.starts_with("Silent export"));
        assert!(hint.contains("77% smaller than the 45.0 MB original"));
        assert!(size_comparison(estimate, 8_000_000, false).contains("25% larger"));
        assert!(size_comparison(estimate, 9_999_998, false).contains("same size"));
        assert!(size_comparison(estimate, u64::MAX, false).contains("99% smaller"));
        assert!(!size_comparison(estimate, 0, false).contains('%'));
    }
}
