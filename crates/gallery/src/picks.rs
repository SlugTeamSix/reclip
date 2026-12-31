//! Choose several clips to star, copy or delete together. Picks follow file
//! identities and never include a clip that the current filters hide.
use crate::{Gallery, theme::*, timeline::file_size};
use gpui::{ClickEvent, Context, Div, Role, Toggled, Window, prelude::*, px, rgb, rgba};
use reclip_core::library::Clip;
use std::{collections::HashMap, path::PathBuf};

type Files = HashMap<PathBuf, Clip>;

/// Where a Shift range starts, how far it reached and what was picked before.
struct Range {
    from: Clip,
    to: Clip,
    before: Files,
}

#[derive(Default)]
pub(super) struct Picks {
    files: Files,
    range: Option<Range>,
}

impl Picks {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn contains(&self, clip: &Clip) -> bool {
        self.files.get(&clip.path) == Some(clip)
    }

    fn bytes(&self) -> u64 {
        self.files.values().map(|clip| clip.bytes).sum()
    }

    fn insert(&mut self, clip: &Clip) {
        self.files.insert(clip.path.clone(), clip.clone());
    }

    fn start(&mut self, clip: &Clip) {
        self.range = Some(Range {
            from: clip.clone(),
            to: clip.clone(),
            before: self.files.clone(),
        });
    }

    fn toggle(&mut self, clip: &Clip) {
        if self.contains(clip) {
            self.files.remove(&clip.path);
        } else {
            self.insert(clip);
        }
        self.start(clip);
    }

    /// Pick everything between the start of the range and this clip. Picking a
    /// nearer clip next shrinks the range but keeps the earlier picks.
    fn extend<'a>(&mut self, shown: impl Iterator<Item = &'a Clip> + Clone, target: &Clip) {
        let find = |clip: &Clip| shown.clone().position(|c| c == clip);
        let Some(to) = find(target) else {
            return;
        };
        let Some((range, from)) = self
            .range
            .as_mut()
            .and_then(|range| find(&range.from).map(|from| (range, from)))
        else {
            self.insert(target);
            self.start(target);
            return;
        };
        range.to = target.clone();
        self.files = range.before.clone();
        for clip in shown.skip(from.min(to)).take(from.abs_diff(to) + 1) {
            self.files.insert(clip.path.clone(), clip.clone());
        }
    }

    fn all<'a>(&mut self, shown: impl Iterator<Item = &'a Clip>) {
        self.files = shown.map(|c| (c.path.clone(), c.clone())).collect();
        self.range = None;
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Forget clips that are gone, replaced or filtered out.
    pub fn retain<'a>(&mut self, shown: impl Iterator<Item = &'a Clip>) {
        if self.files.is_empty() {
            self.range = None;
            return;
        }
        let kept = shown.filter(|clip| self.contains(clip));
        let kept: Files = kept.map(|c| (c.path.clone(), c.clone())).collect();
        if kept.len() != self.files.len() {
            self.files = kept;
            self.range = None;
        }
    }

    pub fn renamed(&mut self, old: &Clip, new: &Clip) {
        if self.contains(old) {
            self.files.remove(&old.path);
            self.insert(new);
            self.range = None;
        }
    }
}

impl Gallery {
    /// In the order they appear on screen.
    pub(super) fn picked(&self) -> Vec<Clip> {
        let picked = self.clips.iter().filter(|clip| self.picks.contains(clip));
        picked.cloned().collect()
    }

    /// Ctrl and Shift work like they do in Explorer. Once something is picked,
    /// plain clicks keep picking instead of opening clips.
    pub(super) fn click_clip(
        &mut self,
        clip: &Clip,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mods = event.modifiers();
        if mods.shift || mods.control || !self.picks.is_empty() {
            self.pick(clip, mods.shift, window, cx);
        } else {
            self.open_clip(clip, cx);
            window.focus(&self.focus, cx);
        }
    }

    pub(super) fn pick(
        &mut self,
        clip: &Clip,
        range: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A save can reorder or replace a clip between paint and click.
        let Some(index) = self.clips.iter().position(|c| c == clip) else {
            return;
        };
        if range {
            self.picks.extend(self.clips.iter(), clip);
        } else {
            self.picks.toggle(clip);
        }
        self.browse.cursor = Some(index);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Shift with the arrow keys. Start over if the cursor moved on its own.
    pub(super) fn pick_to(&mut self, cursor: Option<usize>, index: usize) {
        if let Some(from) = cursor.and_then(|i| self.clips.get(i))
            && self.picks.range.as_ref().is_none_or(|r| r.to != *from)
        {
            self.picks.start(from);
        }
        if let Some(target) = self.clips.get(index) {
            self.picks.extend(self.clips.iter(), target);
        }
    }

    pub(super) fn pick_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picks.all(self.clips.iter());
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn clear_picks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picks.clear();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn all_starred(&self) -> bool {
        let mut picked = self.clips.iter().filter(|clip| self.picks.contains(clip));
        picked.all(|clip| self.starred(clip))
    }

    /// Star them all, or remove the stars if every one already has it.
    pub(super) fn star_picks(&mut self, cx: &mut Context<Self>) {
        let star = !self.all_starred();
        let mut changed = self.picked();
        changed.retain(|clip| self.starred(clip) != star);
        self.set_favorites(changed, star, cx);
    }

    /// The box in the corner of a clip. It appears on hover, then stays while
    /// anything is picked.
    pub(super) fn pick_box(
        &self,
        clip: &Clip,
        group: &'static str,
        cx: &mut Context<Self>,
    ) -> Button {
        let picked = self.picks.contains(clip);
        let label = if picked {
            "Deselect clip (Ctrl+click)"
        } else {
            "Select clip (Ctrl+click)"
        };
        let target = clip.clone();
        control(clip_id("pick", &clip.path), label)
            .role(Role::CheckBox)
            .aria_toggled(if picked {
                Toggled::True
            } else {
                Toggled::False
            })
            .absolute()
            .size(px(28.))
            .bg(rgba(0x101010e8))
            .hover(|s| s.bg(rgb(TINT)))
            .tooltip(hint(label))
            .when(self.picks.is_empty(), |b| {
                b.invisible().group_hover(group, |s| s.visible())
            })
            .child(
                row()
                    .justify_center()
                    .size(px(16.))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(rgb(if picked { primary() } else { 0xd0d0d0 }))
                    .when(picked, |b| {
                        b.bg(rgb(primary()))
                            .child(icon(Icon::Check, 14.).text_color(rgb(on_primary())))
                    }),
            )
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |app, event: &ClickEvent, w, cx| {
                app.pick(&target, event.modifiers().shift, w, cx)
            }))
    }

    /// Takes the place of the search and view controls while clips are picked.
    pub(super) fn picks_bar(&self, wide: bool, cx: &mut Context<Self>) -> Div {
        let count = self.picks.len();
        let starred = self.all_starred();
        let star = if starred {
            "Remove from favorites"
        } else {
            "Add to favorites"
        };
        let tool = |id, label: &'static str, tip: &'static str, glyph| {
            action(id, tip, false)
                .gap(px(7.))
                .tooltip(hint(tip))
                .child(icon(glyph, 16.))
                .when(wide, |b| b.child(label))
        };
        let bar = row()
            .flex_1()
            .min_w(px(0.))
            .gap(px(9.))
            .child(
                small("clear-picks", "Clear selection (Esc)", Icon::Close)
                    .on_click(cx.listener(|app, _, w, cx| app.clear_picks(w, cx))),
            )
            .child(
                title(format!("{count} selected"))
                    .text_size(px(18.))
                    .whitespace_nowrap(),
            )
            .child(muted(file_size(self.picks.bytes())).whitespace_nowrap())
            .when(count < self.clips.len(), |b| {
                b.child(
                    control("pick-all", "Select all (Ctrl+A)")
                        .h(px(32.))
                        .px(px(8.))
                        .hover(|s| s.bg(rgb(HOVER)))
                        .tooltip(hint("Select every clip shown here (Ctrl+A)"))
                        .child("Select all")
                        .on_click(cx.listener(|app, _, w, cx| app.pick_all(w, cx))),
                )
            })
            .child(spacer())
            .child(
                tool(
                    "star-picks",
                    if starred { "Unfavorite" } else { "Favorite" },
                    if starred {
                        "Remove from favorites (Ctrl+D)"
                    } else {
                        "Add to favorites (Ctrl+D)"
                    },
                    if starred {
                        Icon::StarFilled
                    } else {
                        Icon::Star
                    },
                )
                .aria_label(star)
                .on_click(cx.listener(|app, _, _, cx| app.star_picks(cx))),
            );
        #[cfg(windows)]
        let bar = bar.child(
            tool(
                "copy-picks",
                "Copy files",
                "Copy the original MP4s with all audio tracks (Ctrl+C)",
                Icon::CopyFile,
            )
            .on_click(cx.listener(|app, _, _, cx| {
                let files = app.picked().into_iter().map(|clip| clip.path).collect();
                app.copy_files(files, cx)
            })),
        );
        bar.child(
            tool(
                "delete-picks",
                "Delete",
                "Permanently delete (Delete)",
                Icon::Trash,
            )
            .on_click(cx.listener(|app, _, w, cx| app.ask_delete(app.picked(), w, cx))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn clips(count: u64) -> Vec<Clip> {
        let clip = |i: u64| Clip {
            path: format!("{i}.mp4").into(),
            name: i.to_string(),
            bytes: 10 + i,
            modified: SystemTime::UNIX_EPOCH,
            identity: None,
        };
        (0..count).map(clip).collect()
    }

    fn numbers(picks: &Picks) -> Vec<u64> {
        let mut found: Vec<_> = picks.files.values().map(|c| c.bytes - 10).collect();
        found.sort_unstable();
        found
    }

    #[test]
    fn a_range_can_shrink_without_losing_earlier_picks() {
        let list = clips(10);
        let mut picks = Picks::default();
        picks.toggle(&list[8]);
        picks.toggle(&list[3]);
        picks.extend(list.iter(), &list[6]);
        assert_eq!(numbers(&picks), [3, 4, 5, 6, 8]);
        picks.extend(list.iter(), &list[4]);
        assert_eq!(numbers(&picks), [3, 4, 8]);
        // It can also turn around and pass its start.
        picks.extend(list.iter(), &list[1]);
        assert_eq!(numbers(&picks), [1, 2, 3, 8]);
        assert_eq!(picks.bytes(), 11 + 12 + 13 + 18);
        picks.toggle(&list[2]);
        assert_eq!(numbers(&picks), [1, 3, 8]);
    }

    #[test]
    fn a_range_without_a_start_picks_one_clip() {
        let list = clips(5);
        let mut picks = Picks::default();
        picks.extend(list.iter(), &list[2]);
        assert_eq!(numbers(&picks), [2]);
        picks.extend(list.iter(), &list[4]);
        assert_eq!(numbers(&picks), [2, 3, 4]);
        // The start was filtered out, so the range begins again.
        picks.range.as_mut().unwrap().from = clips(9)[8].clone();
        picks.extend(list.iter(), &list[0]);
        assert_eq!(numbers(&picks), [0, 2, 3, 4]);
    }

    #[test]
    fn hidden_and_replaced_clips_are_never_picked() {
        let mut list = clips(6);
        let mut picks = Picks::default();
        picks.all(list.iter());
        assert_eq!(picks.len(), 6);
        // Another file took over the name of the first clip.
        list[0].bytes += 100;
        assert!(!picks.contains(&list[0]));
        picks.retain(list[..4].iter());
        assert_eq!(numbers(&picks), [1, 2, 3]);
        let mut renamed = list[1].clone();
        renamed.path = "new.mp4".into();
        picks.renamed(&list[1], &renamed);
        assert!(picks.contains(&renamed) && !picks.contains(&list[1]));
        picks.clear();
        assert!(picks.is_empty());
        picks.renamed(&list[2], &renamed);
        assert!(picks.is_empty());
    }
}
