//! Audio settings and per-clip balance. Capture and preview changes have
//! separate lifetimes, so lowering a saved voice never changes future clips.
use gpui::{Context, Div, Role, div, prelude::*, px, relative, rgb, rgba};
use reclip_core::{Audio, AudioLevels, Command, RecordingMix, SaveFeedback, State};
use reclip_media::TrackMix;

use crate::{Gallery, Panel, sliders::Track, theme::*};

#[derive(Default)]
pub(super) struct AudioPanel {
    pub levels: AudioLevels,
    pub choosing: bool,
    preview: Option<RecordingMix>,
    // Repeated arrow keys may outrun the settings round trip. Calculate
    // each nudge from the last accepted local value until the recorder
    // publishes it. Intermediate snapshots may be coalesced.
    pub pending: Option<RecordingMix>,
    balance: TrackMix,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Knob {
    Game,
    Mic,
    Gate,
    ClipGame,
    ClipMic,
}

impl Knob {
    pub(super) fn label(self) -> (&'static str, &'static str) {
        match self {
            Self::Game => ("game-level", "Recorded game volume"),
            Self::Mic => ("mic-level", "Recorded microphone volume"),
            Self::Gate => ("threshold", "Gate threshold in decibels"),
            Self::ClipGame => ("clip-game", "Game audio for this clip"),
            Self::ClipMic => ("clip-mic", "Microphone audio for this clip"),
        }
    }
    pub(super) fn bounds(self) -> (f64, f64) {
        match self {
            Self::Game | Self::Mic => (0., RecordingMix::MAX_LEVEL as f64),
            Self::Gate => (RecordingMix::MIN_GATE as f64, RecordingMix::MAX_GATE as f64),
            Self::ClipGame | Self::ClipMic => (0., 100.),
        }
    }

    fn fraction(self, value: i32) -> f32 {
        let (min, max) = self.bounds();
        ((value as f64 - min) / (max - min)).clamp(0., 1.) as f32
    }

    fn value_at(self, fraction: f32) -> i32 {
        let (min, max) = self.bounds();
        (min + (max - min) * f64::from(fraction.clamp(0., 1.))).round() as i32
    }
}

fn reading(db: i8, live: bool) -> Div {
    let fraction = ((db as f32 + 72.) / 72.).clamp(0., 1.);
    let color = if db >= -2 {
        RECORDING
    } else if db >= -9 {
        ALERT
    } else {
        GOOD
    };
    row()
        .flex_1()
        .gap(px(12.))
        .child(
            div()
                .flex_1()
                .h(px(5.))
                .rounded_full()
                .bg(rgb(BORDER))
                .overflow_hidden()
                .when(live, |bar| {
                    bar.child(div().w(relative(fraction)).h_full().bg(rgb(color)))
                }),
        )
        .child(
            mono(if live && db > -96 {
                format!("{db} dB")
            } else {
                "— dB".into()
            })
            .w(px(54.))
            .text_right()
            .text_color(rgb(MUTED)),
        )
}

impl Gallery {
    fn knob_value(&self, knob: Knob) -> i32 {
        let mix = self
            .audio
            .preview
            .or(self.audio.pending)
            .unwrap_or(self.snapshot.settings.mix);
        match knob {
            Knob::Game => mix.game_level.into(),
            Knob::Mic => mix.mic_level.into(),
            Knob::Gate => mix.gate_db.unwrap_or(RecordingMix::DEFAULT_GATE).into(),
            Knob::ClipGame => self.audio.balance.game.into(),
            Knob::ClipMic => self.audio.balance.mic.into(),
        }
    }

    pub(super) fn drag_audio(&mut self, knob: Knob, fraction: f32) {
        let value = knob.value_at(fraction);
        let pending = || self.audio.pending.unwrap_or(self.snapshot.settings.mix);
        match knob {
            Knob::Game => self.audio.preview.get_or_insert_with(pending).game_level = value as u8,
            Knob::Mic => self.audio.preview.get_or_insert_with(pending).mic_level = value as u8,
            Knob::Gate => {
                self.audio.preview.get_or_insert_with(pending).gate_db = Some(value as i8)
            }
            Knob::ClipGame => self.audio.balance.game = value as u8,
            Knob::ClipMic => self.audio.balance.mic = value as u8,
        }
    }

    pub(super) fn nudge_audio(&mut self, knob: Knob, step: i32, cx: &mut Context<Self>) {
        self.drag_audio(knob, knob.fraction(self.knob_value(knob) + step));
        self.commit_audio(cx);
    }

    pub(super) fn commit_audio(&mut self, cx: &mut Context<Self>) {
        if let Some(value) = self.audio.preview.take()
            && value != self.audio.pending.unwrap_or(self.snapshot.settings.mix)
        {
            self.send(Command::SetMix(value), cx);
        }
    }

    fn audio_slider(
        &self,
        knob: Knob,
        name: &'static str,
        level: Option<(i8, bool)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let value = self.knob_value(knob);
        let text = if knob == Knob::Gate {
            format!("{value} dB")
        } else {
            format!("{value}%")
        };
        column()
            .flex_shrink_0()
            .child(
                row()
                    .gap(px(6.))
                    .child(div().w(px(112.)).child(name))
                    .child(
                        self.slider(Track::Audio(knob), knob.fraction(value), cx)
                            .flex_1()
                            .min_w(px(0.)),
                    )
                    .child(mono(text).w(px(54.)).text_right()),
            )
            .when_some(level, |c, (db, live)| {
                c.child(row().pl(px(128.)).pr(px(0.)).child(reading(db, live)))
            })
    }

    fn input_list(&self, cx: &mut Context<Self>) -> Button {
        let inputs = &self.snapshot.inputs;
        let chosen = &self.snapshot.settings.microphone_device;
        let entries = std::iter::once(None).chain(inputs.devices.iter().map(Some));
        column()
            .id("input-list")
            .flex_1()
            .min_h(px(0.))
            .px(px(24.))
            .py(px(16.))
            .gap(px(10.))
            .overflow_y_scroll()
            .child(
                row()
                    .gap(px(9.))
                    .flex_shrink_0()
                    .child(
                        small("input-back", "Back to audio", Icon::Back).on_click(cx.listener(
                            |app, _, _, cx| {
                                app.audio.choosing = false;
                                cx.notify();
                            },
                        )),
                    )
                    .child(title("Microphone input"))
                    .child(spacer())
                    .when(inputs.loading, |r| r.child(muted("Checking devices…")))
                    .child(
                        small(
                            "refresh-inputs",
                            "Refresh input devices (F5)",
                            Icon::Refresh,
                        )
                        .on_click(
                            cx.listener(|app, _, _, cx| app.send(Command::RefreshInputs, cx)),
                        ),
                    ),
            )
            .child(muted(
                "Changing input clears the microphone from the unsaved replay.",
            ))
            .child(rule())
            .when_some(inputs.error.clone(), |c, msg| {
                c.child(muted(msg).text_color(rgb(ALERT)))
            })
            .children(entries.enumerate().map(|(index, device)| {
                let name = device
                    .map_or("Windows default", |device| device.name.as_str())
                    .to_owned();
                let id = device.map(|d| &d.id);
                let active = chosen.as_ref().map(|d| &d.id) == id;
                let option = device.cloned();
                control(("input", index), name.clone())
                    .h(px(41.))
                    .justify_start()
                    .w_full()
                    .px(px(12.))
                    .when(active, |b| b.bg(rgb(TINT)))
                    .hover(|s| s.bg(rgb(HOVER)))
                    .child(div().flex_1().truncate().child(name.clone()))
                    .tooltip(hint(name))
                    .when(active, |b| b.child(icon(Icon::Check, 17.)))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if !active {
                            app.send(Command::SelectMicrophone(option.clone()), cx);
                        }
                        app.audio.choosing = false;
                        cx.notify();
                    }))
            }))
            .when(
                !inputs.loading && inputs.devices.is_empty() && inputs.error.is_none(),
                |c| {
                    c.child(muted(
                        "No active inputs found. Connect a microphone and press F5.",
                    ))
                },
            )
    }

    pub(super) fn audio_settings(&self, compact: bool, cx: &mut Context<Self>) -> Button {
        if self.audio.choosing {
            return self.input_list(cx);
        }
        let state = &self.snapshot;
        let settings = &state.settings;
        let mix = self
            .audio
            .preview
            .or(self.audio.pending)
            .unwrap_or(settings.mix);
        let device = settings.microphone_device.as_ref();
        let unavailable = !matches!(state.microphone, reclip_core::MicStatus::Live)
            && !state.testing_input
            && device.is_some_and(|mic| {
                !state.inputs.loading && !state.inputs.devices.iter().any(|m| m.id == mic.id)
            });
        let name = device
            .map_or("Windows default", |d| d.name.as_str())
            .to_string();
        let game_on =
            settings.audio != Audio::Off && matches!(state.state, State::Recording { .. });
        let live = settings.mic_enabled()
            && (state.testing_input || matches!(state.microphone, reclip_core::MicStatus::Live));
        let test = settings.mic_enabled() && matches!(state.state, State::Idle | State::Paused);
        let monitor_label = if state.testing_input {
            "Stop test"
        } else {
            "Test input"
        };
        let gate = mix.gate_db.is_some();
        let gap = if compact {
            8.
        } else if state.warning.is_some() {
            11.
        } else {
            14.
        };
        let measuring = if state.testing_input {
            "Listening for 30 seconds. Nothing is saved."
        } else if settings.audio == Audio::Off {
            "Switch audio on to record from your microphone."
        } else if unavailable {
            "Input unavailable. Reconnect it or choose another device."
        } else if state.inputs.test_error.is_some() {
            "Can't test this mic. Check the device and Windows microphone permissions."
        } else if matches!(state.microphone, reclip_core::MicStatus::Unavailable(_)) {
            "Mic unavailable. Check device access or select another input."
        } else if settings.mic_enabled() && mix.mic_level == 0 {
            "At 0%, no mic audio is saved. Use Mic off to clear the buffer."
        } else if game_on {
            "Input meters show sound before volume and noise filtering."
        } else {
            "Meters show input levels during recording or a microphone test."
        };
        let source = row()
            .flex_shrink_0()
            .gap(px(20.))
            .child(title("Audio source"))
            .child(self.audio_source(true, cx))
            .child(spacer())
            .child(self.mic_control(true, cx));
        let picker = action("mic-device", "Choose microphone", false)
            .flex_1()
            .flex_shrink(1.)
            .min_w(px(0.))
            .justify_start()
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .child(name.clone())
                    .when(unavailable, |s| s.text_color(rgb(ALERT))),
            )
            .tooltip(hint(name))
            .child(icon(Icon::Down, 16.))
            .on_click(cx.listener(|app, _, _, cx| {
                // Never monitor the previous input behind the picker.
                app.send(Command::TestInput(false), cx);
                app.audio.choosing = true;
                app.send(Command::RefreshInputs, cx);
                cx.notify();
            }));
        let devices = row()
            .flex_shrink_0()
            .gap(px(10.))
            .child(div().w(px(112.)).child("Microphone"))
            .child(picker)
            .when(test, |r| {
                r.child(
                    action("test-input", monitor_label, false)
                        .child(monitor_label)
                        .tooltip(hint(if state.testing_input {
                            "Stop the mic test now"
                        } else {
                            "Show mic levels for up to 30 seconds without saving any audio"
                        }))
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.send(Command::TestInput(!app.snapshot.testing_input), cx)
                        })),
                )
            });
        let volume = if settings.audio == Audio::System {
            "App volume"
        } else {
            "Game volume"
        };
        let levels = self.audio.levels;
        let suppression = checkbox("suppress-noise", "Noise suppression", mix.suppression)
            .on_click(cx.listener(move |app, _, _, cx| {
                app.send(
                    Command::SetMix(RecordingMix {
                        suppression: !mix.suppression,
                        ..mix
                    }),
                    cx,
                )
            }));
        let gate_toggle =
            checkbox("use-gate", "Noise gate", gate).on_click(cx.listener(move |app, _, _, cx| {
                let gate_db = (!gate).then_some(RecordingMix::DEFAULT_GATE);
                app.send(Command::SetMix(RecordingMix { gate_db, ..mix }), cx)
            }));
        let tracks = checkbox(
            "save-stems",
            "Keep separate audio tracks",
            mix.separate_tracks,
        )
        .on_click(cx.listener(move |app, _, _, cx| {
            let separate_tracks = !mix.separate_tracks;
            app.send(
                Command::SetMix(RecordingMix {
                    separate_tracks,
                    ..mix
                }),
                cx,
            )
        }));
        let help = |text: &'static str| muted(text).text_size(px(12.));
        let option = || column().flex_shrink_0().gap(px(6.));
        let gate_help = if gate {
            "Raise the threshold to block more sound. Lower it if quiet words disappear."
        } else {
            "Mute the microphone between phrases when the input falls below a threshold."
        };
        let track_help =
            "Save the mix plus game and mic tracks for editing. Adds about 0.9 MB per 30 seconds.";
        column()
            .id("audio-controls")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .gap(px(gap))
            .px(px(24.))
            .py(px(if compact { 10. } else { 18. }))
            .child(source)
            .when_some(state.warning.as_ref(), |c, message| {
                c.child(
                    muted(message.clone())
                        .text_color(rgb(ALERT))
                        .text_size(px(12.))
                        .flex_shrink_0()
                        .truncate()
                        .id("audio-warning")
                        .tooltip(hint(message.clone())),
                )
            })
            .child(devices)
            .child(
                help(measuring)
                    .flex_shrink_0()
                    .id("input-status")
                    .when(unavailable || state.inputs.test_error.is_some(), |s| {
                        s.text_color(rgb(ALERT))
                    })
                    .when_some(state.inputs.test_error.clone(), |s, e| s.tooltip(hint(e))),
            )
            .child(rule())
            .child(self.audio_slider(Knob::Game, volume, Some((levels.game_db, game_on)), cx))
            .child(self.audio_slider(Knob::Mic, "Mic volume", Some((levels.mic_db, live)), cx))
            .child(rule())
            .child(option().child(suppression).child(help(
                "Reduce steady background sounds such as fans and air conditioning.",
            )))
            .child(
                option()
                    .child(gate_toggle)
                    .when(gate, |c| {
                        c.child(self.audio_slider(Knob::Gate, "Threshold", None, cx))
                    })
                    .child(help(gate_help)),
            )
            .child(rule())
            .child(option().child(tracks).child(help(track_help)))
    }

    pub(super) fn feedback_controls(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let feedback = self.snapshot.settings.save_feedback;
        let startup = self.snapshot.start_on_login;
        let choices = [
            (SaveFeedback::Notification, "Overlay"),
            (SaveFeedback::Sound, "Sound"),
            (SaveFeedback::Both, "Both"),
            (SaveFeedback::Off, "Off"),
        ];
        let buttons = row()
            .flex_1()
            .gap(px(2.))
            .p(px(3.))
            .rounded(px(6.))
            .bg(rgb(WELL))
            .children(choices.map(|(choice, name)| {
                segment(("feedback", choice as usize), name, choice == feedback)
                    .h(px(if compact { 24. } else { 28. }))
                    .child(name)
                    .tooltip(hint(match choice {
                        SaveFeedback::Notification => "Show a Clip saved overlay over the game",
                        SaveFeedback::Sound => "Play a short sound after saving",
                        SaveFeedback::Both => "Show the overlay and play a sound",
                        SaveFeedback::Off => "Only report errors",
                    }))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.send(Command::SetSaveFeedback(choice), cx)
                    }))
            }));
        row().flex_shrink_0().gap(px(10.))
            .child(title("On save"))
            .child(buttons)
            .when(cfg!(windows), |r| {
                let start = checkbox("start-login", "Start with Windows", startup)
                    .tooltip(hint("Open quietly in the tray when you sign in. Disable before moving the program."))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.send(Command::SetStartOnLogin(!startup), cx)
                    }));
                r.child(divider()).child(start)
            })
    }

    pub(super) fn mix_bar(&self, balance: TrackMix, cx: &mut Context<Self>) -> Div {
        let label = if self.export_options.remove_audio {
            "Exports are silent".to_owned()
        } else if balance.silent() {
            "Both tracks muted".into()
        } else if balance == TrackMix::default() {
            "Game and microphone · Export shares one mix".into()
        } else {
            format!(
                "Game {}%  ·  Mic {}%  ·  Export shares one mix",
                balance.game, balance.mic
            )
        };
        row()
            .h(px(36.))
            .gap(px(10.))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(icon(Icon::Volume, 15.).text_color(rgb(MUTED)))
            .child(muted(label).text_size(px(12.)).flex_1().truncate())
            .child(
                action("mix", "Adjust game and microphone audio", false)
                    .h(px(26.))
                    .text_size(px(12.))
                    .child("Adjust audio")
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.audio.balance = balance;
                        app.change_panel(Some(Panel::Balance), window, cx);
                    })),
            )
    }

    pub(super) fn balance_dialog(&self, cx: &mut Context<Self>) -> Div {
        let balance = self.audio.balance;
        let presets = [
            (TrackMix::default(), "Recorded mix"),
            (TrackMix { game: 100, mic: 0 }, "Game only"),
            (TrackMix { game: 0, mic: 100 }, "Mic only"),
        ];
        let silent = self.export_options.remove_audio;
        let choices = row()
            .p(px(3.))
            .gap(px(3.))
            .rounded(px(6.))
            .bg(rgb(WELL))
            .children(presets.map(|(value, label)| {
                segment(label, label, balance == value)
                    .child(label)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.audio.balance = value;
                        cx.notify();
                    }))
            }));
        let hint = if silent {
            "Remove audio from exports is on. You can hear this mix here, but exports will stay silent."
        } else {
            "Exports use this mix. Copying the original file shares all three tracks."
        };
        let cancel = action("cancel-mix", "Cancel", false)
            .child("Cancel")
            .on_click(cx.listener(|app, _, w, cx| app.change_panel(None, w, cx)));
        let apply = action("apply-mix", "Apply and play", true)
            .child("Apply and play")
            .on_click(cx.listener(|app, _, w, cx| {
                let mix = app.audio.balance;
                app.change_panel(None, w, cx);
                if let Some(editor) = app.editor.as_mut() {
                    app.export_options.mix = Some(mix);
                    editor.apply_mix(mix, app.volume, app.muted, cx);
                    cx.notify();
                }
            }));
        let dialog = column()
            .id("mix-dialog")
            .track_focus(&self.panel_focus)
            .tab_group()
            .role(Role::Dialog)
            .aria_label("Adjust clip audio")
            .occlude()
            .w(px(490.))
            .rounded(px(10.))
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER))
            .shadow_lg()
            .p(px(22.))
            .gap(px(16.))
            .child(title("Clip audio").text_size(px(18.)))
            .child(choices)
            .child(self.audio_slider(Knob::ClipGame, "Game", None, cx))
            .child(self.audio_slider(Knob::ClipMic, "Microphone", None, cx))
            .child(
                muted(hint)
                    .line_height(px(18.))
                    .text_size(px(13.))
                    .when(silent, |s| s.text_color(rgb(ALERT))),
            )
            .child(row().gap(px(9.)).justify_end().child(cancel).child(apply));
        row()
            .absolute()
            .inset_0()
            .justify_center()
            .child(
                div()
                    .id("backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(rgba(0x000000ae))
                    .on_click(cx.listener(|app, _, window, cx| app.change_panel(None, window, cx))),
            )
            .child(dialog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audio_knobs_reach_every_value_and_clamp_mouse_positions() {
        for knob in [
            Knob::Game,
            Knob::Mic,
            Knob::Gate,
            Knob::ClipGame,
            Knob::ClipMic,
        ] {
            let (min, max) = knob.bounds();
            assert_eq!(knob.value_at(-1.), min as i32);
            assert_eq!(knob.value_at(2.), max as i32);
            for i in (min as i32)..=(max as i32) {
                assert_eq!(knob.value_at(knob.fraction(i)), i);
            }
        }
    }
}
