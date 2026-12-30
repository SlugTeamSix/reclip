use gpui::{
    Context, Div, ElementId, Entity, FontWeight, PathPromptOptions, Role, ScrollStrategy, Toggled,
    Window, div, prelude::*, px, relative, rgb, rgba, uniform_list,
};
use reclip_core::{
    Audio, Command, GameWindow, MAX_SECONDS, MIN_SECONDS, MicStatus, Quality, SaveKey, State,
};

use crate::{
    Gallery, Panel,
    sliders::{Scrollbar, Track},
    text_input::{InputEvent, TextInput},
    theme::*,
};

impl Gallery {
    pub fn quick_recorder(&self, compact: bool, cx: &mut Context<Self>) -> Button {
        let settings = &self.snapshot.settings;
        let (height, fps, _) = settings.quality.parameters();
        let source = match settings.audio {
            Audio::Game => "Game",
            Audio::System => "All apps",
            Audio::Off => "Off",
        };
        let audio = match &self.snapshot.microphone {
            _ if !settings.mic_enabled() => source.to_owned(),
            MicStatus::Unavailable(_) => format!("{source} · mic unavailable"),
            _ => format!("{source} + mic"),
        };
        column()
            .id("quick")
            .w(px(if compact { 302. } else { 336. }))
            .h_full()
            .flex_shrink_0()
            .border_l_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .overflow_y_scroll()
            .p(px(if compact { 16. } else { 22. }))
            .gap(px(if compact { 12. } else { 19. }))
            .child(
                row()
                    .flex_shrink_0()
                    .child(title("Recorder").text_size(px(16.)))
                    .child(spacer())
                    .child(self.pause_button(cx)),
            )
            .child(rule())
            .child(self.length_control(cx))
            .child(rule())
            .child(summary("Video", format!("Up to {height}p · {fps} fps")))
            .child(summary("Audio", audio))
            .child(summary(
                "Game detection",
                if settings.auto { "Automatic" } else { "Manual" },
            ))
            .child(rule())
            .child(self.storage(cx))
            .child(spacer())
            .when(!compact, |c| {
                c.child(
                    muted("Closing the gallery leaves the recorder in the system tray.")
                        .flex_shrink_0()
                        .line_height(px(18.))
                        .text_size(px(12.)),
                )
            })
            .child(
                action("quick-settings", "Recording settings", false)
                    .child("Recording settings")
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.change_panel(Some(Panel::Recorder), window, cx)
                    })),
            )
    }

    fn pause_button(&self, cx: &mut Context<Self>) -> Button {
        let paused = matches!(self.snapshot.state, State::Paused);
        let label = if paused { "Resume" } else { "Pause" };
        action("pause-recorder", label, false)
            .h(px(30.))
            .px(px(11.))
            .text_size(px(12.))
            .child(icon(if paused { Icon::Play } else { Icon::Pause }, 13.))
            .child(label)
            .tooltip(hint(if paused {
                "Resume recording"
            } else {
                "Pause recording and clear the replay buffer"
            }))
            .on_click(cx.listener(move |app, _, _, cx| {
                app.send(
                    if paused {
                        Command::Resume
                    } else {
                        Command::Pause
                    },
                    cx,
                )
            }))
    }

    fn length_control(&self, cx: &mut Context<Self>) -> Div {
        let seconds = self
            .buffer_preview
            .unwrap_or(self.snapshot.settings.buffer_seconds);
        let mb = self.snapshot.settings.replay_bytes(seconds) as f64 / 1e6;
        let fraction = |s: u32| {
            (s.clamp(MIN_SECONDS, MAX_SECONDS) - MIN_SECONDS) as f32
                / (MAX_SECONDS - MIN_SECONDS) as f32
        };
        column()
            .flex_shrink_0()
            .child(
                row()
                    .mb(px(5.))
                    .child(title("Replay length"))
                    .child(
                        muted(format!("~{mb:.0} MB RAM"))
                            .id("buffer-ram")
                            .ml(px(12.))
                            .text_size(px(12.))
                            .whitespace_nowrap()
                            .tooltip(hint(
                                "Estimated replay data. The encoder and app use additional memory.",
                            )),
                    )
                    .child(spacer())
                    .child(mono(format!("{seconds} s")).text_size(px(14.))),
            )
            .child(self.slider(Track::Buffer, fraction(seconds), cx).w_full())
            .child(div().relative().h(px(23.)).mx(px(10.)).children(
                [20, 30, 60, 90, 120].into_iter().map(|preset: u32| {
                    let label = format!("{preset}s");
                    control(("preset", preset), format!("Keep {preset} seconds"))
                        .absolute()
                        .left(relative(fraction(preset)))
                        .ml(px(if preset <= 30 { -12. } else { -17. }))
                        .w(px(if preset <= 30 { 24. } else { 34. }))
                        .h(px(23.))
                        .text_size(px(12.))
                        .text_color(rgb(if seconds == preset { TEXT } else { MUTED }))
                        .hover(|s| s.bg(rgb(HOVER)).text_color(rgb(TEXT)))
                        .child(label)
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.send(Command::SetBuffer(preset), cx)
                        }))
                }),
            ))
    }

    pub fn panel_view(&self, panel: Panel, height: f32, cx: &mut Context<Self>) -> Div {
        let compact = height < 622.;
        let heading = "Settings";
        let header = row()
            .flex_shrink_0()
            .gap(px(8.))
            .pl(px(24.))
            .pr(px(14.))
            .h(px(if compact { 44. } else { 58. }))
            .child(title(heading).text_size(px(20.)))
            .child(spacer())
            .child(
                small("close-panel", "Close (Esc)", Icon::Close)
                    .on_click(cx.listener(|app, _, window, cx| app.change_panel(None, window, cx))),
            );
        let tabs = row()
            .id("tabs")
            .role(Role::TabList)
            .px(px(24.))
            .gap(px(24.))
            .flex_shrink_0()
            .children(
                [
                    (Panel::Recorder, "Recorder"),
                    (Panel::Audio, "Audio"),
                    (Panel::Storage, "Storage"),
                    (Panel::Games, "Known games"),
                    (Panel::Windows, "Open windows"),
                    (Panel::Shortcuts, "Shortcuts"),
                    (Panel::Updates, "Updates"),
                ]
                .into_iter()
                .map(|(tab, label)| {
                    control(label, label)
                        .role(Role::Tab)
                        .aria_selected(panel == tab)
                        .h(px(if compact { 33. } else { 37. }))
                        .rounded(px(0.))
                        .border_b_2()
                        .when(panel == tab, |b| {
                            b.border_color(rgb(TEXT)).font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(panel != tab, |b| {
                            b.text_color(rgb(MUTED))
                                .border_color(rgb(PANEL))
                                .hover(|s| s.text_color(rgb(TEXT)).border_color(rgb(BORDER)))
                        })
                        .child(label)
                        .on_click(cx.listener(move |app, _, window, cx| {
                            app.change_panel(Some(tab), window, cx)
                        }))
                }),
            );
        let body = match panel {
            Panel::Recorder => self.recorder(compact, cx).into_any_element(),
            Panel::Audio => self.audio_settings(compact, cx).into_any_element(),
            Panel::Storage => self.storage_panel(compact, cx).into_any_element(),
            Panel::Filters => return self.filters_dialog(height, cx),
            Panel::Rename => return self.rename_dialog(cx),
            Panel::Balance => return self.balance_dialog(cx),
            Panel::Shortcuts => self.shortcuts(compact, cx).into_any_element(),
            Panel::Updates => self.updates_panel(compact, cx).into_any_element(),
            Panel::Games => self.games(cx).into_any_element(),
            Panel::Windows => self.windows(cx).into_any_element(),
            Panel::Export => return self.export_menu(cx),
            Panel::Delete => return self.delete_dialog(cx),
        };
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
            .child(
                column()
                    .id("panel")
                    .track_focus(&self.panel_focus)
                    .tab_group()
                    .role(Role::Dialog)
                    .aria_label(heading)
                    .occlude()
                    .w(px(756.))
                    .max_w(relative(0.94))
                    .h(px(
                        (height - if compact { 16. } else { 40. }).clamp(320., 734.)
                    ))
                    .rounded(px(10.))
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .shadow_lg()
                    .overflow_hidden()
                    .child(header)
                    .child(tabs)
                    .child(rule())
                    .child(body),
            )
    }

    fn shortcuts(&self, compact: bool, cx: &mut Context<Self>) -> Button {
        let chosen = self.snapshot.settings.save_key;
        let conflict = self.snapshot.shortcut_conflict();
        let note = if conflict {
            format!(
                "{} is in use. Pick another key or use Save replay in the tray.",
                chosen.label()
            )
        } else if chosen == SaveKey::Off {
            "Use Save replay in the gallery or tray.".to_owned()
        } else {
            "Active only during capture. Changing the key keeps your replay.".to_owned()
        };
        let keys = row()
            .id("save-key")
            .role(Role::RadioGroup)
            .aria_label("Save replay key")
            .flex_shrink_0()
            .bg(rgb(WELL))
            .rounded(px(6.))
            .p(px(3.))
            .gap(px(3.))
            .children(SaveKey::ALL.map(|key| {
                let selected = chosen == key;
                segment(key.label(), key.label(), selected)
                    .role(Role::RadioButton)
                    .aria_toggled(if selected {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .child(key.label())
                    .on_click(
                        cx.listener(move |app, _, _, cx| app.send(Command::SetSaveKey(key), cx)),
                    )
            }));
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
                        .child(mono(binding))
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
            .child(
                column()
                    .flex_shrink_0()
                    .gap(px(8.))
                    .child(title("Save replay"))
                    .child(keys)
                    .child(
                        muted(note)
                            .text_size(px(12.))
                            .when(conflict, |t| t.text_color(rgb(ALERT))),
                    ),
            )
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

    pub(super) fn audio_source(&self, compact: bool, cx: &mut Context<Self>) -> Button {
        let settings = &self.snapshot.settings;

        row()
            .id("audio")
            .role(Role::RadioGroup)
            .aria_label("Audio source")
            .gap(px(if compact { 16. } else { 22. }))
            .children(
                [
                    (Audio::Game, "Game"),
                    (Audio::System, "All apps"),
                    (Audio::Off, "Off"),
                ]
                .into_iter()
                .map(|(value, label)| {
                    let selected = settings.audio == value;
                    control(label, label)
                        .role(Role::RadioButton)
                        .aria_toggled(if selected {
                            Toggled::True
                        } else {
                            Toggled::False
                        })
                        .h(px(28.))
                        .gap(px(8.))
                        .text_color(rgb(if selected { TEXT } else { MUTED }))
                        .hover(|s| s.text_color(rgb(TEXT)))
                        .child(
                            row()
                                .size(px(14.))
                                .border_1()
                                .border_color(rgb(if selected { TEXT } else { GUIDES }))
                                .rounded_full()
                                .justify_center()
                                .when(selected, |r| {
                                    r.child(div().size(px(8.)).rounded_full().bg(rgb(TEXT)))
                                }),
                        )
                        .child(label)
                        .on_click(
                            cx.listener(move |app, _, _, cx| {
                                app.send(Command::SetAudio(value), cx)
                            }),
                        )
                }),
            )
    }

    fn recorder(&self, compact: bool, cx: &mut Context<Self>) -> Button {
        let state = &self.snapshot;
        let settings = &state.settings;
        let (color, label) = self.status();
        let detail = match &state.state {
            State::Recording {
                width,
                height,
                fps,
                encoder,
                hardware,
                ..
            } => {
                let mode = if *hardware { "GPU" } else { "CPU" };
                format!("{width} × {height} · {fps} fps · {mode} · {encoder}")
            }
            State::Idle if self.detecting_games() => {
                "Capture starts when a known game opens.".into()
            }
            State::Idle => "Choose an open window to start buffering.".into(),
            State::Paused if state.manual => "Resume to record the selected window again.".into(),
            State::Paused if !self.detecting_games() => {
                "Resume and choose a window to record.".into()
            }
            State::Paused => "Resume to start buffering again.".into(),
            State::Suspended { game } => format!("Restore {game} to resume buffering."),
            State::Starting { .. } => "Preparing the video encoder…".into(),
            State::Error { .. } => "Try another window or check your settings.".into(),
        };
        let quality = row()
            .p(px(3.))
            .gap(px(3.))
            .rounded(px(6.))
            .bg(rgb(WELL))
            .children(
                [
                    (Quality::Performance, "Performance"),
                    (Quality::Balanced, "Balanced"),
                    (Quality::High, "High"),
                ]
                .into_iter()
                .map(|(value, name)| {
                    let (height, fps, bps) = value.parameters();
                    segment(name, name, settings.quality == value)
                        .h(px(if compact { 42. } else { 49. }))
                        .flex_col()
                        .gap(px(1.))
                        .child(format!("{height}p  ·  {fps} fps"))
                        .child(muted(name).text_size(px(12.)))
                        .tooltip(hint(format!("Up to {height}p at {} Mbps", bps / 1_000_000)))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.send(Command::SetQuality(value), cx)
                        }))
                }),
            );
        let audio = self.audio_source(compact, cx);
        let status = row().flex_shrink_0().gap(px(10.)).child(dot(color)).child(
            column()
                .gap(px(4.))
                .flex_1()
                .min_w(px(0.))
                .child(title(label).truncate())
                .child(
                    muted(detail.clone())
                        .truncate()
                        .id("encoder")
                        .tooltip(hint(detail)),
                ),
        );
        #[cfg(windows)]
        let status = status.when(matches!(state.state, State::Idle | State::Paused), |r| {
            let test = if settings.mic_enabled() { "Test with mic" } else { "Test recording" };
            r.child(
                action("check-recording", test, false)
                    .h(px(30.))
                    .px(px(11.))
                    .child(if self.checking {
                        "Testing…"
                    } else {
                        test
                    })
                    .tooltip(hint(if settings.audio == Audio::Off {
                        "Save a five-second clip of a test window without audio"
                    } else if settings.mic_enabled() {
                        "Save five seconds of your voice and a quiet tone. Close the test window to cancel."
                    } else {
                        "Save a five-second clip of a test window with a quiet tone"
                    }))
                    .when(self.checking, |b| {
                        b.opacity(0.6)
                            .tab_stop(false)
                            .cursor(gpui::CursorStyle::Arrow)
                            .aria_label("Recording check in progress")
                    })
                    .when(!self.checking, |b| {
                        b.on_click(cx.listener(|app, _, _, cx| app.recording_check(cx)))
                    }),
            )
        });
        let status = status
            .when(state.manual, |r| {
                r.child(
                    action("stop-manual", "Stop manual capture", false)
                        .h(px(30.))
                        .px(px(10.))
                        .child(icon(Icon::Stop, 13.))
                        .child("Stop")
                        .tooltip(hint(if settings.auto {
                            "End manual capture and return to game detection"
                        } else {
                            "End manual capture"
                        }))
                        .on_click(cx.listener(|app, _, _, cx| app.send(Command::Stop, cx))),
                )
            })
            .child(self.pause_button(cx));
        let quality_label = row().gap(px(12.)).child(title("Recording quality")).when(
            matches!(state.state, State::Recording { .. }),
            |r| {
                r.child(spacer()).child(
                    muted("Changing quality or the audio source clears the replay.")
                        .text_size(px(12.))
                        .text_color(rgb(ALERT)),
                )
            },
        );
        let audio_controls = row()
            .gap(px(16.))
            .child(title("Audio"))
            .child(audio)
            .child(divider())
            .child(self.mic_control(true, cx));
        let warning = self.warning();
        // Use the available height for breathing room. Keep a small minimum
        // between groups on shorter displays before switching to scrolling.
        let gap = if compact { 3. } else { 7. };
        column()
            .id("options")
            .flex_1()
            .justify_between()
            .min_h(px(0.))
            .overflow_y_scroll()
            .gap(px(gap))
            .px(px(24.))
            .py(px(if compact { 6. } else { 21. }))
            .child(status)
            .when_some(warning, |c, text| {
                c.child(
                    muted(text.to_owned())
                        .text_color(rgb(ALERT))
                        .flex_shrink_0()
                        .truncate()
                        .id("settings-warning")
                        .tooltip(hint(text.to_owned())),
                )
            })
            .child(rule())
            .child(self.length_control(cx))
            .child(
                column()
                    .gap(px(8.))
                    .flex_shrink_0()
                    .child(quality_label)
                    .child(quality),
            )
            .child(
                column()
                    .gap(px(4.))
                    .flex_shrink_0()
                    .child(audio_controls)
                    .child(
                        row()
                            .gap(px(10.))
                            .child(
                                muted(match settings.audio {
                                    Audio::Off => "Clips will be silent, including your mic.",
                                    Audio::Game => "Includes the game and apps it launches.",
                                    Audio::System => {
                                        "Includes calls and notifications on the default output."
                                    }
                                })
                                .text_size(px(12.)),
                            )
                            .child(spacer())
                            .child(
                                control("mix-settings", "Audio settings")
                                    .h(px(20.))
                                    .text_size(px(12.))
                                    .hover(|s| s.text_color(rgb(MUTED)))
                                    .child("Audio settings")
                                    .child(icon(Icon::Reveal, 13.))
                                    .on_click(cx.listener(|app, _, w, cx| {
                                        app.change_panel(Some(Panel::Audio), w, cx)
                                    })),
                            ),
                    ),
            )
            .child(self.feedback_controls(compact, cx))
            .when(cfg!(windows), |c| c.child(self.border_control(cx)))
            .child(rule())
            .child(
                column()
                    .flex_shrink_0()
                    .gap(px(6.))
                    .child(self.storage(cx))
                    .when(!compact, |c| {
                        c.child(
                    muted("The gallery shows the new folder. Existing clips stay where they are.")
                        .text_size(px(12.)))
                    }),
            )
    }

    pub(super) fn mic_hint(&self) -> &'static str {
        let settings = &self.snapshot.settings;
        match &self.snapshot.microphone {
            _ if settings.audio == Audio::Off => {
                "Audio is off. Choose Game or All apps in Settings to use your mic."
            }
            _ if !settings.microphone => "Record the selected microphone with game or app audio.",
            MicStatus::Inactive => {
                "The selected mic will turn on when recording starts. Click to turn it off."
            }
            MicStatus::Unavailable(_) => {
                "Check your Windows input and mic permissions. Reclip will retry automatically. Turning off the mic clears your voice from the unsaved replay."
            }
            MicStatus::Starting | MicStatus::Live => {
                "Turn off your mic and clear its audio from the unsaved replay. Video and game audio stay in the buffer."
            }
        }
    }

    pub(super) fn mic_control(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let settings = &self.snapshot.settings;
        let off = settings.audio == Audio::Off;
        let enabled = settings.mic_enabled();
        let description = self.mic_hint();
        let (message, color) = match &self.snapshot.microphone {
            _ if off => ("Choose Game or All apps to use your mic.", MUTED),
            _ if !enabled => ("Mic off", MUTED),
            MicStatus::Inactive => ("Uses the selected input while recording.", MUTED),
            MicStatus::Starting => ("Connecting to your mic…", MUTED),
            MicStatus::Live => ("Recording from the selected input.", TEXT),
            MicStatus::Unavailable(_) => ("Mic unavailable. Check the selected input.", ALERT),
        };
        row()
            .flex_shrink_0()
            .gap(px(12.))
            .child(
                checkbox("record-mic", "Record microphone", enabled)
                    .h(px(28.))
                    .aria_description(description)
                    .tooltip(hint(description))
                    .when(off, |b| {
                        b.opacity(0.6)
                            .tab_stop(false)
                            .cursor(gpui::CursorStyle::Arrow)
                    })
                    .when(!off, |b| {
                        b.hover(|s| s.text_color(rgb(MUTED))).on_click(cx.listener(
                            move |app, _, _, cx| app.send(Command::SetMicrophone(!enabled), cx),
                        ))
                    }),
            )
            .when(!compact, |r| {
                r.child(
                    muted(message)
                        .text_size(px(12.))
                        .text_color(rgb(color))
                        .min_w(px(0.))
                        .truncate()
                        .id("mic-status")
                        .tooltip(hint(match &self.snapshot.microphone {
                            MicStatus::Unavailable(reason) => reason.clone(),
                            _ => description.to_owned(),
                        })),
                )
            })
            .when(
                cfg!(windows)
                    && enabled
                    && matches!(self.snapshot.microphone, MicStatus::Unavailable(_)),
                |r| {
                    r.when(!compact, |r| r.child(spacer())).child(
                        control("mic-settings", "Open Windows microphone permissions")
                            .h(px(28.))
                            .px(px(6.))
                            .text_size(px(12.))
                            .hover(|s| s.bg(rgb(HOVER)))
                            .when(compact, |b| b.text_color(rgb(ALERT)))
                            .child(if compact {
                                "Mic unavailable"
                            } else {
                                "Mic permissions"
                            })
                            .tooltip(hint("Open Windows microphone permissions"))
                            .child(icon(Icon::Reveal, 14.).text_color(rgb(MUTED)))
                            .on_click(|_, _, cx| cx.open_url("ms-settings:privacy-microphone")),
                    )
                },
            )
    }

    fn border_control(&self, cx: &mut Context<Self>) -> Div {
        use reclip_core::BorderStatus::*;
        let hidden = self.snapshot.settings.hide_capture_border;
        let status = self.snapshot.border;
        let (message, color) = match status {
            Normal if hidden => ("Windows may still show the border.", MUTED),
            Normal => ("Requires permission from Windows.", MUTED),
            Requesting => ("Waiting for Windows…", MUTED),
            Denied => ("Permission denied in Windows.", ALERT),
            Restricted => ("Blocked by Windows or your organization.", ALERT),
            Unavailable => ("Windows couldn’t grant access.", ALERT),
            ChangeFailed => ("Change failed for this recording.", ALERT),
        };
        row()
            .flex_shrink_0()
            .gap(px(12.))
            .child(
                checkbox("hide-border", "Hide capture border", hidden)
                    .h(px(28.))
                    .hover(|s| s.text_color(rgb(MUTED)))
                    .tooltip(hint("Ask Windows to hide the yellow outline. Another recorder or a work policy may require it. Changing this keeps the replay buffer."))
                    .when(status == Requesting, |b| b.opacity(0.6).tab_stop(false))
                    .when(status != Requesting, |b| b.on_click(cx.listener(move |app, _, _, cx| {
                        app.send(Command::SetHideCaptureBorder(!hidden), cx)
                    }))),
            )
            .child(muted(message).text_size(px(12.)).text_color(rgb(color)).truncate().min_w(px(0.)))
            .child(spacer())
            .child(
                control("border-settings", "Open Windows screenshot border settings")
                    .h(px(28.)).px(px(6.)).text_size(px(12.))
                    .hover(|s| s.bg(rgb(HOVER)))
                    .tooltip(hint("Privacy & security → Screenshot borders"))
                    .child("Windows settings")
                    .child(icon(Icon::Reveal, 14.).text_color(rgb(MUTED)))
                    .on_click(|_, _, cx| cx.open_url("ms-settings:privacy-graphicscapturewithoutborder")),
            )
    }

    pub(super) fn storage(&self, cx: &mut Context<Self>) -> Div {
        let folder = self.snapshot.settings.folder.display().to_string();
        row()
            .flex_shrink_0()
            .gap(px(8.))
            .child(
                column()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(4.))
                    .child(title("Clips folder"))
                    .child(
                        muted(folder.clone())
                            .truncate()
                            .text_ellipsis_middle()
                            .id("path")
                            .tooltip(hint(folder)),
                    ),
            )
            .child(
                small("browse-output", "Open clips folder", Icon::Folder)
                    .on_click(cx.listener(|app, _, _, cx| app.open_folder(None, cx))),
            )
            .child(
                action("change-folder", "Change clips folder", false)
                    .h(px(32.))
                    .px(px(12.))
                    .child("Change")
                    .on_click(cx.listener(|app, _, _, cx| app.pick_path(false, cx))),
            )
    }

    fn games(&self, cx: &mut Context<Self>) -> Div {
        let settings = &self.snapshot.settings;
        let auto = settings.auto;
        column()
            .gap(px(16.))
            .flex_1()
            .min_h(px(0.))
            .px(px(24.))
            .pt(px(21.))
            .pb(px(10.))
            .child(
                row()
                    .gap(px(12.))
                    .flex_shrink_0()
                    .child(
                        column()
                            .flex_1()
                            .gap(px(3.))
                            .child(title("Automatic game detection"))
                            .child(muted(
                                "Start buffering when a listed game opens and stop when it closes.",
                            )),
                    )
                    .child(
                        control("auto", "Automatic game detection")
                            .role(Role::Switch)
                            .aria_toggled(if auto { Toggled::True } else { Toggled::False })
                            .bg(rgb(if auto { TEXT } else { BORDER }))
                            .w(px(40.))
                            .h(px(22.))
                            .px(px(3.))
                            .rounded_full()
                            .when(auto, |s| s.justify_end())
                            .when(!auto, |s| s.justify_start())
                            .child(
                                div()
                                    .size(px(16.))
                                    .bg(rgb(if auto { CANVAS } else { TEXT }))
                                    .rounded_full(),
                            )
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.send(Command::SetAuto(!auto), cx)
                            })),
                    ),
            )
            .child(rule())
            .child(
                row()
                    .gap(px(9.))
                    .flex_shrink_0()
                    .child(title("Known games"))
                    .child(muted(settings.games.len().to_string()))
                    .child(spacer())
                    .when(self.missing_games, |r| r.child(
                        action("add-defaults", "Add missing games", false)
                            .child("Add missing games")
                            .tooltip(hint("Add all built-in game names, including any you previously removed. Keep custom entries."))
                            .on_click(cx.listener(|app,_,_,cx|app.send(Command::AddMissingGames,cx))),
                    ))
                    .child(
                        action("running", "Choose from open windows", false)
                            .child("Open windows")
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.change_panel(Some(Panel::Windows), window, cx)
                            })),
                    )
                    .child(
                        action("browse-game", "Browse for a game executable", false)
                            .child("Browse")
                            .tooltip(hint("Choose the game’s .exe"))
                            .on_click(cx.listener(|app, _, _, cx| app.pick_path(true, cx))),
                    ),
            )
            .child(
                row()
                    .gap(px(9.))
                    .flex_shrink_0()
                    .child(
                        row()
                            .id("game-name")
                            .flex_1()
                            .min_w(px(0.))
                            .h(px(34.))
                            .px(px(10.))
                            .rounded(px(5.))
                            .border_1()
                            .border_color(rgb(BORDER))
                            .bg(rgb(WELL))
                            .child(self.game_input.clone()),
                    )
                    .child(
                        action("add-game-name", "Add this game", true)
                            .child(icon(Icon::Add, 15.).text_color(rgb(CANVAS)))
                            .child("Add")
                            .on_click(cx.listener(|app, _, _, cx| app.add_typed_game(cx))),
                    ),
            )
            .child(
                muted("Matches the filename in any folder. Use * for a part that changes, such as Game_*.exe.")
                    .flex_shrink_0(),
            )
            .when(settings.games.is_empty(), |c| {
                c.child(muted("No games added yet.").py(px(22.)).text_center())
            })
            .child(
                uniform_list(
                    "known-games",
                    settings.games.len(),
                    cx.processor(|app, range: std::ops::Range<usize>, _, cx| {
                        app.snapshot.settings.games[range]
                            .iter()
                            .map(|game| game_row(game, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.games_scroll)
                .with_decoration(Scrollbar::new(&self.games_scroll, cx))
                .flex_1()
                .w_full(),
            )
    }

    fn windows(&self, cx: &mut Context<Self>) -> Div {
        let windows = &self.snapshot.windows;
        column()
            .gap(px(13.))
            .flex_1()
            .min_h(px(0.))
            .px(px(24.))
            .pt(px(21.))
            .pb(px(10.))
            .child(
                row()
                    .flex_shrink_0()
                    .gap(px(12.))
                    .child(
                        column()
                            .flex_1()
                            .gap(px(3.))
                            .child(title("Record a window"))
                            .child(muted(
                                "Recording starts a new buffer. Use + to remember a game.",
                            )),
                    )
                    .child(
                        action("reload-windows", "Refresh windows", false)
                            .child(icon(Icon::Refresh, 15.))
                            .child("Refresh")
                            .on_click(cx.listener(|app, _, _, cx| app.send(Command::Refresh, cx))),
                    ),
            )
            .when(windows.is_empty(), |c| {
                c.child(
                    muted("Open a game and refresh to see its window.")
                        .py(px(32.))
                        .text_center(),
                )
            })
            .child(
                uniform_list(
                    "windows-list",
                    windows.len(),
                    cx.processor(|app, range: std::ops::Range<usize>, _, cx| {
                        app.snapshot.windows[range]
                            .iter()
                            .map(|window| app.window_row(window, cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.windows_scroll)
                .with_decoration(Scrollbar::new(&self.windows_scroll, cx))
                .flex_1()
                .w_full(),
            )
    }

    fn window_row(&self, target: &GameWindow, cx: &mut Context<Self>) -> Div {
        let known = reclip_core::game_lookup(&self.snapshot.settings.games)(&target.exe);
        let name = target.exe.clone();
        let selected = target.clone();
        row()
            .gap(px(10.))
            .h(px(64.))
            .w_full()
            .pr(px(10.))
            .flex_shrink_0()
            .border_t_1()
            .border_color(rgb(BORDER))
            .child(
                column()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(3.))
                    .child(title(target.title.clone()).text_size(px(14.)).truncate())
                    .child(muted(format!("{}   ·   PID {}", target.exe, target.pid)).truncate()),
            )
            .when(known, |r| {
                r.child(icon(Icon::Check, 18.).mx(px(8.)).text_color(rgb(ACCENT)))
            })
            .when(!known, |r| {
                r.child(
                    small(
                        window_id("add-game", target),
                        "Add to known games",
                        Icon::Add,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.send(Command::AddGame(name.clone()), cx)
                    })),
                )
            })
            .child(
                action(
                    window_id("record", target),
                    format!("Record {}", selected.title),
                    false,
                )
                .h(px(32.))
                .child("Record")
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.send(Command::Record(selected.clone()), cx);
                    app.change_panel(None, window, cx);
                })),
            )
    }

    pub(super) fn game_field(window: &mut Window, cx: &mut Context<Self>) -> Entity<TextInput> {
        let input = cx.new(|cx| TextInput::new("Game.exe", cx));
        cx.subscribe_in(&input, window, |app, _, event, w, cx| {
            if app.panel != Some(Panel::Games) {
                return;
            }
            match event {
                InputEvent::Changed => cx.notify(),
                InputEvent::Cancel => app.change_panel(None, w, cx),
                InputEvent::Submit => app.add_typed_game(cx),
            }
        })
        .detach();
        input
    }

    fn typed_game(&self, cx: &Context<Self>) -> Option<String> {
        with_extension(self.game_input.read(cx).text())
    }

    // The recorder checks the name. Keep the text until it is in the list so
    // a rejected one can be corrected.
    fn add_typed_game(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.typed_game(cx) else {
            return;
        };
        if self.listed(&name).is_some() {
            self.show(format!("{name} is already in the list."), None, false, cx);
            self.confirm_typed_game(cx);
        } else {
            self.send(Command::AddGame(name), cx);
        }
    }

    fn listed(&self, name: &str) -> Option<usize> {
        let mut games = self.snapshot.settings.games.iter();
        games.position(|game| game.eq_ignore_ascii_case(name))
    }

    pub(super) fn confirm_typed_game(&mut self, cx: &mut Context<Self>) {
        if self.panel == Some(Panel::Games)
            && let Some(at) = self.typed_game(cx).and_then(|name| self.listed(&name))
        {
            self.games_scroll.scroll_to_item(at, ScrollStrategy::Center);
            self.game_input
                .update(cx, |input, cx| input.set_text(String::new(), cx));
        }
    }

    pub(super) fn pick_path(&mut self, game: bool, cx: &mut Context<Self>) {
        if !game && self.saving_library {
            self.show(
                "Saving your library. Try changing folders again in a moment.",
                None,
                false,
                cx,
            );
            return;
        }
        let result = cx.prompt_for_paths(PathPromptOptions {
            files: game,
            directories: !game,
            multiple: false,
            prompt: Some(if game { "Add game" } else { "Use folder" }.into()),
        });
        cx.spawn(async move |view, cx| {
            let selection = result.await;
            let _ = view.update(cx, |app, cx| match selection {
                Ok(Ok(Some(paths))) => {
                    let Some(path) = paths.into_iter().next() else {
                        return;
                    };
                    if !game {
                        app.send(Command::SetFolder(path), cx);
                    } else if path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                        && let Some(exe) = path.file_name().and_then(|name| name.to_str())
                    {
                        app.send(Command::AddGame(exe.into()), cx);
                    } else {
                        app.show("Choose a game executable ending in .exe.", None, true, cx);
                    }
                }
                Ok(Ok(None)) => {}
                _ => app.show("Couldn't open the system file picker.", None, true, cx),
            });
        })
        .detach();
    }
}

fn with_extension(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        None
    } else if name.to_ascii_lowercase().ends_with(".exe") {
        Some(name.into())
    } else {
        Some(format!("{name}.exe"))
    }
}

fn game_row(exe: &str, cx: &mut Context<Gallery>) -> Div {
    let game = exe.to_owned();
    row()
        .w_full()
        .h(px(42.))
        .pr(px(10.))
        .border_b_1()
        .border_color(rgb(BORDER))
        .gap(px(11.))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .child(reclip_core::game_label(exe).to_owned()),
        )
        .child(
            mono(game.clone())
                .text_color(rgb(MUTED))
                .max_w(px(276.))
                .truncate()
                .id((ElementId::from("exe-name"), game.clone()))
                .tooltip(hint(game.clone())),
        )
        .child(
            small(
                (ElementId::from("remove"), game.clone()),
                format!("Remove {game}"),
                Icon::Close,
            )
            .on_click(
                cx.listener(move |app, _, _, cx| app.send(Command::RemoveGame(game.clone()), cx)),
            ),
        )
}

// Windows can reorder while the user holds the mouse button. GPUI must
// associate the press with the original process and window, never a row index.
fn window_id(action: &'static str, window: &GameWindow) -> ElementId {
    (
        ElementId::from((action, window.hwnd)),
        window.pid.to_string(),
    )
        .into()
}

fn summary(name: &'static str, value: impl Into<gpui::SharedString>) -> Div {
    row()
        .gap(px(7.))
        .flex_shrink_0()
        .child(muted(name))
        .child(spacer())
        .child(div().font_weight(FontWeight::SEMIBOLD).child(value.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_games_can_leave_out_the_extension() {
        assert_eq!(with_extension("  "), None);
        assert_eq!(with_extension(" Game_* ").unwrap(), "Game_*.exe");
        assert_eq!(with_extension("cs2.EXE").unwrap(), "cs2.EXE");
    }

    #[test]
    fn control_identity_survives_title_changes_but_rejects_reused_handles() {
        let mut window = GameWindow {
            hwnd: 23,
            pid: 51,
            exe: "Game.exe".into(),
            title: "Lobby".into(),
        };
        let original = window_id("record", &window);
        window.title = "Playing".into();
        assert_eq!(original, window_id("record", &window));
        assert_ne!(original, window_id("add-game", &window));
        window.pid += 1;
        assert_ne!(original, window_id("record", &window));
        window.pid -= 1;
        window.hwnd += 1;
        assert_ne!(original, window_id("record", &window));
    }
}
