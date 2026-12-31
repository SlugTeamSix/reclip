//! Choose the keys, mouse buttons and controller combinations that save a
//! replay. While one is being chosen the recorder lets go of its own keys, so
//! a shortcut that is already in use can still be pressed here.
use std::time::Duration;

use gpui::{
    Context, Div, KeyDownEvent, MouseButton, MouseDownEvent, NavigationDirection, Role, Task,
    Toggled, div, prelude::*, px, rgb,
};
use reclip_core::{
    Command, MAX_SHORTCUTS, Modifiers, MouseButton as Button, SAVE_LENGTHS, Shortcut, Trigger,
    pads::Pads,
};

use crate::{Gallery, theme::*};

type Pressed = Result<Trigger, &'static str>;

pub(super) struct Listening {
    /// The row being changed, or None for a new one.
    row: Option<usize>,
    /// Why the last press can't be used.
    problem: Option<&'static str>,
    // Stops reading controllers when dropped.
    _pads: Task<()>,
}

/// Buttons go down one after another. Take the most that were held together
/// once the first is let go.
#[derive(Default)]
struct Chord(u16);

impl Chord {
    fn update(&mut self, held: u16) -> Option<u16> {
        if held & self.0 == self.0 {
            self.0 = held;
            return None;
        }
        // Wait for the rest to come up before starting again.
        let chord = std::mem::replace(&mut self.0, 0);
        (chord != 0).then_some(chord)
    }
}

/// The number pad types ordinary digits, so ask Windows which key it was.
#[cfg(windows)]
fn numpad_digit() -> Option<String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
    // SAFETY: Reads the state that belongs to the current key message.
    (0..=9)
        .find(|digit| unsafe { GetKeyState(0x60 + digit) } < 0)
        .map(|digit| format!("Num {digit}"))
}

#[cfg(not(windows))]
fn numpad_digit() -> Option<String> {
    None
}

fn key_trigger(event: &KeyDownEvent) -> Pressed {
    let mods = event.keystroke.modifiers;
    if mods.platform {
        return Err("Windows keeps shortcuts with the Windows key.");
    }
    let name = numpad_digit().unwrap_or_else(|| event.keystroke.key.clone());
    Trigger::key(&name, held(&mods))
}

fn held(mods: &gpui::Modifiers) -> Modifiers {
    Modifiers {
        ctrl: mods.control,
        alt: mods.alt,
        shift: mods.shift,
    }
}

/// Put a pressed shortcut in its row, keeping that row's length.
fn replace(
    list: &[Shortcut],
    row: Option<usize>,
    trigger: Trigger,
    seconds: Option<u32>,
) -> Result<Vec<Shortcut>, &'static str> {
    let taken = |(index, entry): (usize, &Shortcut)| entry.trigger == trigger && Some(index) != row;
    if list.iter().enumerate().any(taken) {
        return Err("Another row already uses that shortcut.");
    }
    let mut list = list.to_vec();
    match row {
        Some(row) => {
            list.get_mut(row)
                .ok_or("That shortcut was removed.")?
                .trigger = trigger
        }
        None => list.push(Shortcut { trigger, seconds }),
    }
    Ok(list)
}

/// A second shortcut is most useful for a shorter clip.
fn new_length(list: &[Shortcut], replay: u32) -> Option<u32> {
    let whole = list.iter().any(|s| s.seconds.is_none());
    whole.then_some(if replay > 30 { 30 } else { 15 })
}

impl Gallery {
    pub(super) fn listen(&mut self, row: Option<usize>, cx: &mut Context<Self>) {
        let (send, chords) = async_channel::bounded(1);
        let timer = cx.background_executor().clone();
        let reader = cx.background_executor().spawn(async move {
            let mut pads = Pads::default();
            let mut held: [Chord; 4] = Default::default();
            // A button that is already down belongs to something else.
            let mut idle = false;
            loop {
                timer.timer(Duration::from_millis(16)).await;
                let now = pads.held();
                if !idle {
                    idle = now == [0; 4];
                    continue;
                }
                for (pad, buttons) in held.iter_mut().zip(now) {
                    if let Some(chord) = pad.update(buttons) {
                        idle = false;
                        if send.send(chord).await.is_err() {
                            return;
                        }
                    }
                }
            }
        });
        let pads = cx.spawn(async move |view, cx| {
            let _reader = reader;
            while let Ok(chord) = chords.recv().await {
                if view
                    .update(cx, |app, cx| app.hear(Trigger::pad(chord), cx))
                    .is_err()
                {
                    return;
                }
            }
        });
        self.listening = Some(Listening {
            row,
            problem: None,
            _pads: pads,
        });
        self.send(Command::EditShortcuts(true), cx);
        cx.notify();
    }

    pub(super) fn stop_listening(&mut self, cx: &mut Context<Self>) {
        if self.listening.take().is_some() {
            self.send(Command::EditShortcuts(false), cx);
            cx.notify();
        }
    }

    /// Take every key while listening, including the ones the gallery uses.
    pub(super) fn hear_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if self.listening.is_none() {
            return false;
        }
        if event.keystroke.key == "escape" {
            self.stop_listening(cx);
        } else if !event.is_held {
            self.hear(key_trigger(event), cx);
        }
        true
    }

    pub(super) fn hear_button(
        &mut self,
        event: &MouseDownEvent,
        _: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let button = match event.button {
            MouseButton::Middle => Button::Middle,
            MouseButton::Navigate(NavigationDirection::Back) => Button::Back,
            MouseButton::Navigate(NavigationDirection::Forward) => Button::Forward,
            _ => return,
        };
        if self.listening.is_some() {
            self.hear(Ok(Trigger::Mouse(button, held(&event.modifiers))), cx);
            cx.stop_propagation();
        }
    }

    fn hear(&mut self, pressed: Pressed, cx: &mut Context<Self>) {
        let Some(listening) = &mut self.listening else {
            return;
        };
        let settings = &self.snapshot.settings;
        let list = &settings.shortcuts;
        let length = new_length(list, settings.buffer_seconds);
        match pressed.and_then(|trigger| replace(list, listening.row, trigger, length)) {
            Ok(list) => {
                self.send(Command::SetShortcuts(list), cx);
                self.stop_listening(cx);
            }
            Err(problem) => {
                listening.problem = Some(problem);
                cx.notify();
            }
        }
    }

    fn shortcut_row(&self, index: usize, entry: Option<Shortcut>, cx: &mut Context<Self>) -> Div {
        let row_id = entry.map(|_| index);
        let listening = self.listening.as_ref().is_some_and(|l| l.row == row_id);
        let name = entry.map(|e| e.trigger.to_string()).unwrap_or_default();
        let busy = entry.is_some_and(|e| self.snapshot.busy_shortcuts.contains(&e.trigger));
        let label = if listening {
            "Press a shortcut…".to_owned()
        } else {
            name.clone()
        };
        let key = action(("shortcut", index), format!("Change {name}"), false)
            .w(px(176.))
            .when(listening, |b| b.border_color(rgb(primary())))
            .when(busy, |b| b.text_color(rgb(ALERT)))
            .child(div().truncate().child(label))
            .tooltip(hint(if busy {
                format!("Another program is using {name}")
            } else {
                format!("{name}. Click, then press a new shortcut.")
            }))
            .on_click(cx.listener(move |app, _, _, cx| {
                if listening {
                    app.stop_listening(cx);
                } else {
                    app.listen(row_id, cx);
                }
            }));
        let Some(entry) = entry else {
            return row().h(px(34.)).gap(px(12.)).child(key).child(
                muted("Keyboard, middle or side mouse button, or two controller buttons")
                    .text_size(px(12.))
                    .truncate(),
            );
        };
        let mut lengths: Vec<Option<u32>> = SAVE_LENGTHS.map(Some).into();
        if entry.seconds.is_some() && !lengths.contains(&entry.seconds) {
            lengths.push(entry.seconds);
            lengths.sort();
        }
        lengths.push(None);
        let replay = self.snapshot.settings.buffer_seconds;
        let choices = row()
            .id(("lengths", index))
            .flex_1()
            .role(Role::RadioGroup)
            .aria_label(format!("Clip length for {name}"))
            .bg(rgb(WELL))
            .rounded(px(6.))
            .p(px(3.))
            .gap(px(2.))
            .children(lengths.into_iter().enumerate().map(|(at, seconds)| {
                let selected = entry.seconds == seconds;
                let label = seconds.map_or("Full".into(), |s| format!("{s} s"));
                let long = seconds.is_some_and(|s| s >= replay);
                segment(
                    (gpui::ElementId::from(("length", index)), at.to_string()),
                    label.clone(),
                    selected,
                )
                .h(px(26.))
                .role(Role::RadioButton)
                .aria_toggled(if selected {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .when(long && !selected, |b| b.opacity(0.5))
                .child(label)
                .tooltip(hint(match seconds {
                    None => format!("Save the whole replay, up to {replay} seconds"),
                    Some(_) if long => {
                        format!("Your replay keeps {replay} seconds, so this saves all of it")
                    }
                    Some(s) => format!("Save about the last {s} seconds"),
                }))
                .on_click(cx.listener(move |app, _, _, cx| {
                    let mut list = app.snapshot.settings.shortcuts.clone();
                    if let Some(changed) = list.iter_mut().find(|s| s.trigger == entry.trigger) {
                        changed.seconds = seconds;
                        app.send(Command::SetShortcuts(list), cx);
                    }
                }))
            }));
        row()
            .h(px(34.))
            .gap(px(10.))
            .child(key)
            .child(choices)
            .child(
                small(
                    ("remove-shortcut", index),
                    format!("Remove {name}"),
                    Icon::Close,
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.stop_listening(cx);
                    let mut list = app.snapshot.settings.shortcuts.clone();
                    list.retain(|s| s.trigger != entry.trigger);
                    app.send(Command::SetShortcuts(list), cx);
                })),
            )
    }

    fn save_shortcuts(&self, cx: &mut Context<Self>) -> Div {
        let list = &self.snapshot.settings.shortcuts;
        let busy = &self.snapshot.busy_shortcuts;
        let adding = self.listening.as_ref().is_some_and(|l| l.row.is_none());
        let (note, alert) = if let Some(listening) = &self.listening {
            match listening.problem {
                Some(problem) => (problem.to_owned(), true),
                None => (
                    "Press a key, a mouse button or a controller combo. Esc cancels.".into(),
                    false,
                ),
            }
        } else if let Some(trigger) = busy.first() {
            (
                format!("{trigger} is in use by another program. Choose a different shortcut."),
                true,
            )
        } else if list.is_empty() {
            (
                "Without a shortcut, use Save replay in the gallery or tray.".into(),
                false,
            )
        } else {
            (
                "Active only during capture. Mouse and controller buttons still reach the game."
                    .into(),
                false,
            )
        };
        let mut rows = column().gap(px(6.)).children(
            list.iter()
                .enumerate()
                .map(|(index, entry)| self.shortcut_row(index, Some(*entry), cx)),
        );
        if adding {
            rows = rows.child(self.shortcut_row(list.len(), None, cx));
        }
        column()
            .flex_shrink_0()
            .gap(px(8.))
            .child(
                row()
                    .h(px(28.))
                    .child(title("Save replay"))
                    .child(spacer())
                    .when(list.len() < MAX_SHORTCUTS && !adding, |r| {
                        r.child(
                            action("add-shortcut", "Add shortcut", false)
                                .h(px(28.))
                                .child(icon(Icon::Add, 14.))
                                .child("Add shortcut")
                                .on_click(cx.listener(|app, _, _, cx| app.listen(None, cx))),
                        )
                    }),
            )
            .child(rows)
            .child(
                muted(note)
                    .text_size(px(12.))
                    .when(alert, |t| t.text_color(rgb(ALERT))),
            )
    }

    pub(super) fn shortcuts(&self, compact: bool, cx: &mut Context<Self>) -> crate::theme::Button {
        let group = |name: &'static str, items: &[(&'static str, &'static str)]| {
            column()
                .min_w(px(0.))
                .flex_1()
                .gap(px(if compact { 5. } else { 13. }))
                .child(title(name).mb(px(3.)))
                .children(items.iter().map(|&(label, binding)| {
                    row()
                        .gap(px(5.))
                        .child(muted(label))
                        .child(spacer())
                        .child(figures(binding))
                }))
        };
        column()
            .id("shortcuts")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .gap(px(if compact { 12. } else { 21. }))
            .px(px(24.))
            .py(px(if compact { 12. } else { 21. }))
            .child(self.save_shortcuts(cx))
            .child(rule())
            .child(
                row()
                    .flex_shrink_0()
                    .items_start()
                    .gap(px(38.))
                    .child(group(
                        "Playback & trim",
                        &[
                            ("Play or pause", "Space"),
                            ("Fullscreen", "F / F11 / Esc"),
                            ("Step a frame", "← / →"),
                            ("Move a second", "Shift + ← / →"),
                            ("Mark start or end", "I / O"),
                            ("Go to an edge", "Home / End"),
                            ("Loop selection", "L"),
                            ("Mute preview", "M"),
                            ("Reset selection", "R"),
                            ("Undo or redo", "Ctrl+Z / Ctrl+Y"),
                        ],
                    ))
                    .child(group(
                        "Files & navigation",
                        &[
                            ("Export MP4", "Ctrl+E"),
                            #[cfg(windows)]
                            ("Export and copy", "Ctrl+Shift+E"),
                            ("Find clips", "Ctrl+F"),
                            ("Select clips", "Ctrl / Shift + click"),
                            ("Select all", "Ctrl+A"),
                            #[cfg(windows)]
                            ("Copy clips", "Ctrl+C"),
                            ("Favorite", "Ctrl+D"),
                            ("Rename clip", "F2"),
                            ("Delete permanently", "Delete"),
                            ("Back to clips", "Ctrl+L"),
                            ("Clips folder", "Ctrl+O"),
                            ("Refresh list", "F5"),
                            ("Settings", "Ctrl+,"),
                            ("Shortcuts", "F1"),
                            ("Close panel or player", "Esc"),
                        ],
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(text: &str, seconds: Option<u32>) -> Shortcut {
        Shortcut {
            trigger: text.parse().unwrap(),
            seconds,
        }
    }

    #[test]
    fn a_new_shortcut_keeps_the_others_and_refuses_repeats() {
        let list = [entry("F8", None), entry("Alt+F10", Some(30))];
        let f9 = "F9".parse().unwrap();
        let changed = replace(&list, Some(1), f9, None).unwrap();
        assert_eq!(changed, [list[0], entry("F9", Some(30))]);
        assert_eq!(replace(&list, None, f9, Some(15)).unwrap().len(), 3);
        assert!(replace(&list, Some(1), Trigger::F8, None).is_err());
        assert!(replace(&list, None, Trigger::F8, None).is_err());
        // Pressing the same one again changes nothing.
        assert_eq!(replace(&list, Some(0), Trigger::F8, None).unwrap(), list);
        assert!(replace(&list, Some(7), f9, None).is_err());
        assert_eq!(new_length(&[], 120), None);
        assert_eq!(new_length(&list, 120), Some(30));
        assert_eq!(new_length(&list, 30), Some(15));
    }

    #[test]
    fn a_controller_combo_is_read_when_the_first_button_comes_up() {
        let mut chord = Chord::default();
        let steps = [0, 0x20, 0x220, 0x220];
        assert!(steps.iter().all(|&held| chord.update(held).is_none()));
        assert_eq!(chord.update(0x200), Some(0x220));
        assert_eq!(chord.update(0), None);
        assert_eq!(chord.update(0x1000), None);
        assert_eq!(chord.update(0), Some(0x1000));
    }
}
