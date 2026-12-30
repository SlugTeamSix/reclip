//! A compact sidebar and an expanded library over the same local MP4s.
use crate::{
    Gallery,
    sliders::Scrollbar,
    theme::*,
    timeline::{clock, file_size},
};
use gpui::{Context, Div, FontWeight, ObjectFit, img, prelude::*, px, rgb, rgba, uniform_list};
use reclip_core::library::Clip;

impl Gallery {
    pub(super) fn sidebar(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let folder = self.snapshot.settings.folder.display().to_string();
        column()
            .w(px(width))
            .flex_shrink_0()
            .h_full()
            .min_h(px(0.))
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(
                row()
                    .h(px(46.))
                    .px(px(15.))
                    .gap(px(8.))
                    .flex_shrink_0()
                    .child(title("Clips"))
                    .child(muted(self.clips.len().to_string()))
                    .child(spacer())
                    .child(
                        small("refresh-clips", "Refresh clips (F5)", Icon::Refresh)
                            .on_click(cx.listener(|app, _, _, cx| app.scan(cx))),
                    ),
            )
            .child(self.clip_list(false, cx))
            .child(rule())
            .child(
                control("folder", "Open clips folder (Ctrl+O)")
                    .h(px(48.))
                    .rounded(px(0.))
                    .px(px(17.))
                    .justify_start()
                    .gap(px(10.))
                    .hover(|s| s.bg(rgb(HOVER)))
                    .tooltip(hint(format!("{folder}  (Ctrl+O)")))
                    .child(icon(Icon::Folder, 17.).text_color(rgb(MUTED)))
                    .child("Clips folder")
                    .child(spacer())
                    .child(icon(Icon::Reveal, 15.).text_color(rgb(MUTED)))
                    .on_click(cx.listener(|app, _, _, cx| app.open_folder(None, cx))),
            )
    }

    // Measure and decode just the rows on screen. Both views share the same
    // cache so expanding the library reuses the sidebar's thumbnails.
    pub(super) fn clip_list(&self, expanded: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let id = if expanded { "files" } else { "clip-list" };
        let scroll = if expanded {
            &self.library.scroll
        } else {
            &self.sidebar.scroll
        };
        uniform_list(
            id,
            self.clips.len(),
            cx.processor(move |app, range: std::ops::Range<usize>, _, cx| {
                let visible = if expanded {
                    &mut app.library.rows
                } else {
                    &mut app.sidebar.rows
                };
                // GPUI measures a single item before laying out the real viewport.
                if (range.len() > 1 || app.clips.len() == 1) && range != *visible {
                    *visible = range.clone();
                    app.request_previews(cx);
                }
                range
                    .filter_map(|i| {
                        app.clips
                            .get(i)
                            .map(|clip| app.clip_row(clip, expanded, cx))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(scroll)
        .with_decoration(Scrollbar::new(scroll, cx))
        .flex_1()
        .w_full()
    }

    fn clip_row(&self, clip: &Clip, expanded: bool, cx: &mut Context<Self>) -> Button {
        let path = clip.path.clone();
        let target = path.clone();
        let selected = self.editor.as_ref().is_some_and(|e| &e.clip == clip);
        let image = self.previews.card(clip);
        let (name, stamp) = caption(&clip.name);
        let details = if expanded {
            stamp.map_or_else(
                || file_size(clip.bytes),
                |s| format!("{s}   ·   {}", file_size(clip.bytes)),
            )
        } else {
            stamp.unwrap_or_else(|| file_size(clip.bytes))
        };
        let thumb = row()
            .relative()
            .flex_shrink_0()
            .w(px(92.))
            .h(px(52.))
            .justify_center()
            .rounded(px(3.))
            .bg(rgb(WELL))
            .overflow_hidden()
            .when(image.is_none(), |r| {
                r.child(icon(Icon::Film, 18.).text_color(rgb(MUTED)))
            })
            .when_some(image, |r, (frame, duration)| {
                r.child(
                    img(frame)
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .rounded(px(3.)),
                )
                .child(
                    mono(clock(duration))
                        .absolute()
                        .right(px(3.))
                        .bottom(px(3.))
                        .bg(rgba(0x000000cd))
                        .px(px(3.))
                        .text_size(px(10.))
                        .line_height(px(14.))
                        .rounded(px(2.))
                        .text_color(rgb(TEXT)),
                )
            });
        let id = if expanded { "clip" } else { "side-clip" };
        let entry = control(clip_id(id, &path), clip.name.clone())
            .h_full()
            .flex_1()
            .min_w(px(0.))
            .px(px(13.))
            .gap(px(12.))
            .rounded(px(0.))
            .tooltip(hint(format!(
                "{}.mp4   ·   {}",
                clip.name,
                file_size(clip.bytes)
            )))
            .child(thumb)
            .child(
                column()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(3.))
                    .child(title(name.to_owned()).text_size(px(13.)).truncate())
                    .child(
                        muted(details)
                            .text_size(px(12.))
                            .font_weight(FontWeight::NORMAL)
                            .truncate(),
                    ),
            )
            .on_click(cx.listener(move |app, _, w, cx| {
                app.select_path(&target, cx);
                if expanded {
                    app.change_panel(None, w, cx);
                } else {
                    w.focus(&app.focus, cx);
                }
            }));
        let r = row()
            .id(clip_id(
                if expanded { "file-row" } else { "side-row" },
                &path,
            ))
            .h(px(72.))
            .w_full()
            .border_l_2()
            .border_color(if selected {
                rgb(TEXT)
            } else {
                rgba(0x00000000)
            })
            .when(selected, |r| r.bg(rgb(TINT)))
            .when(!selected, |r| r.hover(|s| s.bg(rgb(HOVER))))
            .child(entry);
        if expanded {
            #[cfg(windows)]
            let r = {
                let file = path.clone();
                r.child(
                    small(
                        clip_id("copy", &path),
                        "Copy the original MP4 with all audio tracks",
                        Icon::CopyFile,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| app.copy_file(file.clone(), cx))),
                )
            };
            r.child(
                small(
                    clip_id("reveal-file", &path),
                    "Show in folder",
                    Icon::Reveal,
                )
                .on_click(
                    cx.listener(move |app, _, _, cx| app.open_folder(Some(path.clone()), cx)),
                ),
            )
            .child(self.delete_button(clip, true, cx).mr(px(10.)))
        } else {
            r
        }
    }
}

/// Reclip filenames begin with local recording time. Preserve arbitrary MP4
/// names exactly, including names whose first characters are multibyte UTF-8.
pub(super) fn caption(name: &str) -> (&str, Option<String>) {
    let Some((prefix, game)) = name.split_at_checked(20) else {
        return (name, None);
    };
    let valid = prefix.bytes().enumerate().all(|(i, byte)| match i {
        4 | 7 | 13 | 16 => byte == b'-',
        10 | 19 => byte == b' ',
        _ => byte.is_ascii_digit(),
    });
    if !valid
        || game.is_empty()
        || !("01"..="31").contains(&&prefix[8..10])
        || &prefix[11..13] > "23"
        || &prefix[14..16] > "59"
        || &prefix[17..19] > "59"
    {
        return (name, None);
    }
    let month = match &prefix[5..7] {
        "01" => "Jan",
        "02" => "Feb",
        "03" => "Mar",
        "04" => "Apr",
        "05" => "May",
        "06" => "Jun",
        "07" => "Jul",
        "08" => "Aug",
        "09" => "Sep",
        "10" => "Oct",
        "11" => "Nov",
        "12" => "Dec",
        _ => return (name, None),
    };
    let day = prefix[8..10].trim_start_matches('0');
    let time = prefix[11..19].replace('-', ":");
    (game, Some(format!("{month} {day}  ·  {time}")))
}

#[cfg(test)]
mod tests {
    use super::caption;

    #[test]
    fn captions_recognize_recordings_and_keep_imported_names() {
        assert_eq!(
            caption("2026-12-29 19-08-33 Rocket League (1)"),
            ("Rocket League (1)", Some("Dec 29  ·  19:08:33".into()))
        );
        for name in [
            "🎮🎲漢字☀️遊戲.mp4",
            "Any old game name with spaces",
            "2026-13-07 12-34-56 invalid date",
            "2026-06-00 12-00-00 imported name",
            "2026-06-14 25-34-56 imported name",
            "test",
        ] {
            assert_eq!(caption(name), (name, None));
        }
    }
}
