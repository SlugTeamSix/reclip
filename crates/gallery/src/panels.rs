use gpui::{
    Context, Div, ElementId, FontWeight, ObjectFit, PathPromptOptions, Role, Toggled, div, img,
    prelude::*, px, rgb, rgba, uniform_list,
};
use reclip_core::{
    Audio, Command, GameWindow, MAX_SECONDS, MIN_SECONDS, Quality, State, library::Clip,
};

use crate::{
    Gallery, Panel,
    sliders::Track,
    theme::*,
    timeline::{clock, file_size},
};

impl Gallery {
    pub fn quick_recorder(&self, compact: bool, cx: &mut Context<Self>) -> Button {
        let mini = self.clips.len() == 2;
        let first = self.clips.is_empty();
        let (color, status) = self.status();
        let settings = &self.snapshot.settings;
        let (height, fps, _) = settings.quality.parameters();
        let audio = match settings.audio {
            Audio::Game => "Game only",
            Audio::System => "All apps",
            Audio::Off => "Off",
        };
        let heading = row()
            .gap(px(9.))
            .flex_shrink_0()
            .when(!compact || first, |r| {
                r.child(icon(Icon::Save, 20.).text_color(rgb(ACCENT)))
            })
            .child(title("Recorder").text_size(px(17.)))
            .child(spacer())
            .child(self.pause_button(cx));
        let current = row()
            .gap(px(8.))
            .flex_shrink_0()
            .child(dot(color))
            .child(muted(status).truncate().min_w(px(0.)));
        let mut panel = column()
            .id("quick")
            .flex_1()
            .min_h(px(0.))
            .rounded(px(20.))
            .bg(rgb(PANEL))
            .overflow_y_scroll()
            .p(px(if compact {
                12.
            } else if mini {
                15.
            } else {
                22.
            }))
            .gap(px(if compact || mini {
                8.
            } else if first {
                18.
            } else {
                14.
            }))
            .child(heading)
            .child(current);
        if !mini {
            panel = panel.child(line()).child(self.length_control(cx));
            if !compact {
                panel = panel
                    .child(line())
                    .child(summary("Video", format!("Up to {height}p · {fps} fps")))
                    .child(summary("Audio", audio))
                    .child(summary(
                        "Game detection",
                        if settings.auto { "Automatic" } else { "Manual" },
                    ));
            }
            if first {
                panel = panel.child(line()).child(self.storage(cx));
            }
        }
        panel = panel.child(spacer());
        if first {
            panel = panel.child(
                muted("Reclip stays in the system tray when you close the gallery.")
                    .flex_shrink_0()
                    .line_height(px(19.))
                    .text_size(px(12.)),
            );
        }
        if compact && self.warning().is_some() && !first {
            return panel;
        }
        panel.child(
            action("quick-settings", "Recording settings", false)
                .child(icon(Icon::Settings, 16.))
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
        let fraction =
            seconds.saturating_sub(MIN_SECONDS) as f32 / (MAX_SECONDS - MIN_SECONDS) as f32;
        column()
            .flex_shrink_0()
            .gap(px(6.))
            .child(
                row()
                    .gap(px(7.))
                    .child(icon(Icon::Clock, 16.).text_color(rgb(ACCENT)))
                    .child(title("Replay length").text_size(px(14.)))
                    .child(spacer())
                    .child(title(format!("{seconds}s")).text_color(rgb(ACCENT))),
            )
            .child(self.slider(Track::Buffer, fraction.min(1.), cx).w_full())
            .child(
                row()
                    .gap(px(4.))
                    .children([20, 30, 60, 90, 120].into_iter().map(|preset: u32| {
                        let label = format!("{preset}s");
                        segment(("preset", preset), label.clone(), seconds == preset)
                            .text_size(px(12.))
                            .h(px(26.))
                            .child(label)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.send(Command::SetBuffer(preset), cx)
                            }))
                    })),
            )
    }

    pub fn panel_view(&self, panel: Panel, height: f32, cx: &mut Context<Self>) -> Div {
        let library = panel == Panel::Library;
        let heading = if library {
            format!("Recent clips  ·  {}", self.clips.len())
        } else {
            "Recording settings".into()
        };
        let header = row()
            .flex_shrink_0()
            .gap(px(6.))
            .h(px(46.))
            .child(title(heading).text_size(px(20.)))
            .child(spacer())
            .when(library, |r| {
                r.child(
                    small("open-library", "Open clips folder", Icon::Folder)
                        .on_click(cx.listener(|app, _, _, cx| app.open_folder(None, cx))),
                )
                .child(
                    small("rescan", "Refresh clips (F5)", Icon::Refresh)
                        .on_click(cx.listener(|app, _, _, cx| app.scan(cx))),
                )
            })
            .child(
                small("close-panel", "Close (Esc)", Icon::Close)
                    .on_click(cx.listener(|app, _, window, cx| app.change_panel(None, window, cx))),
            );
        let tabs = row()
            .gap(px(3.))
            .p(px(4.))
            .rounded(px(13.))
            .bg(rgb(WELL))
            .flex_shrink_0()
            .children(
                [
                    (Panel::Recorder, "Recorder", Icon::Settings),
                    (Panel::Games, "Known games", Icon::Gamepad),
                    (Panel::Windows, "Open windows", Icon::Window),
                ]
                .into_iter()
                .map(|(tab, label, glyph)| {
                    segment(label, label, panel == tab)
                        .child(icon(glyph, 16.))
                        .child(label)
                        .on_click(cx.listener(move |app, _, window, cx| {
                            app.change_panel(Some(tab), window, cx)
                        }))
                }),
            );
        let body = match panel {
            Panel::Recorder => self.recorder(cx).into_any_element(),
            Panel::Games => self.games(cx).into_any_element(),
            Panel::Windows => self.windows(cx).into_any_element(),
            Panel::Library => self.library(cx).into_any_element(),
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
                    .bg(rgba(0x080610aa))
                    .on_click(cx.listener(|app, _, window, cx| app.change_panel(None, window, cx))),
            )
            .child(
                column()
                    .id("panel")
                    .track_focus(&self.panel_focus)
                    .tab_group()
                    .role(Role::Dialog)
                    .aria_label(if library {
                        "Recent clips"
                    } else {
                        "Recording settings"
                    })
                    .occlude()
                    .w(px(if library { 642. } else { 610. }))
                    .h(px((height - 42.).clamp(320., 712.)))
                    .p(px(22.))
                    .pt(px(14.))
                    .gap(px(14.))
                    .rounded(px(23.))
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .shadow_lg()
                    .child(header)
                    .when(!library, |dialog| dialog.child(tabs))
                    .child(body),
            )
    }

    fn recorder(&self, cx: &mut Context<Self>) -> Button {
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
            State::Idle if settings.auto => "Capture starts when a known game opens.".into(),
            State::Idle => "Choose an open window to start buffering.".into(),
            State::Paused => "Resume to start buffering again.".into(),
            State::Suspended { game } => format!("Restore {game} to resume buffering."),
            State::Starting { .. } => "Preparing the video encoder…".into(),
            State::Error { .. } => "Try another window or check your settings.".into(),
        };
        let quality = row()
            .p(px(4.))
            .gap(px(4.))
            .rounded(px(13.))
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
                        .h(px(52.))
                        .flex_col()
                        .gap(px(1.))
                        .child(name)
                        .child(muted(format!("{height}p · {fps} fps")).text_size(px(12.)))
                        .tooltip(hint(format!("Up to {height}p at {} Mbps", bps / 1_000_000)))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.send(Command::SetQuality(value), cx)
                        }))
                }),
            );
        let audio =
            row()
                .p(px(4.))
                .gap(px(4.))
                .rounded(px(13.))
                .bg(rgb(WELL))
                .children(
                    [
                        (Audio::Game, "Game only"),
                        (Audio::System, "All apps"),
                        (Audio::Off, "Off"),
                    ]
                    .into_iter()
                    .map(|(value, label)| {
                        segment(label, label, settings.audio == value)
                            .child(label)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.send(Command::SetAudio(value), cx)
                            }))
                    }),
                );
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
            r.child(
                action("check-recording", "Test recording", false)
                    .h(px(30.))
                    .px(px(11.))
                    .child(if self.checking {
                        "Testing…"
                    } else {
                        "Test recording"
                    })
                    .tooltip(hint(if settings.audio == Audio::Off {
                        "Save a five-second clip of a test window without audio"
                    } else {
                        "Save a five-second clip of a test window with a quiet tone"
                    }))
                    .when(self.checking, |b| {
                        b.opacity(0.6).aria_label("Recording check in progress")
                    })
                    .when(!self.checking, |b| {
                        b.on_click(cx.listener(|app, _, _, cx| app.recording_check(cx)))
                    }),
            )
        });
        column().id("options").flex_1().min_h(px(0.)).overflow_y_scroll().gap(px(16.)).pr(px(2.))
            .child(status
                .when(state.manual, |r| r.child(
                    action("stop-manual", "Stop manual capture", false).h(px(30.)).px(px(10.))
                        .child(icon(Icon::Stop, 13.)).child("Stop")
                        .tooltip(hint("Stop manual capture and return to game detection"))
                        .on_click(cx.listener(|app, _, _, cx| app.send(Command::Stop, cx)))))
                .child(self.pause_button(cx)))
            .when_some(self.warning(), |c, text| c.child(muted(text.to_owned()).text_color(rgb(ALERT)).flex_shrink_0()))
            .child(line())
            .child(self.length_control(cx))
            .child(column().gap(px(7.)).flex_shrink_0().child(title("Recording quality")).child(quality))
            .child(column().gap(px(7.)).flex_shrink_0().child(title("Audio source")).child(audio)
                .child(muted(match settings.audio {
                    Audio::Game => "Record sound from the game and any apps it launches.",
                    Audio::System => "Records all sound on the default output, including calls and notifications.",
                    Audio::Off => "Clips will be saved without sound.",
                })))
            .child(line())
            .child(self.storage(cx))
            .child(muted("The gallery follows this folder. Existing clips stay where they are.").flex_shrink_0())
    }

    fn storage(&self, cx: &mut Context<Self>) -> Div {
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
        column().gap(px(14.)).flex_1().min_h(px(0.))
            .child(row().gap(px(10.)).flex_shrink_0().child(column().flex_1().gap(px(4.))
                .child(title("Automatic game detection"))
                .child(muted("Start buffering when a listed game opens and stop when it closes.")))
                .child(control("auto", "Automatic game detection").role(Role::Switch)
                    .aria_toggled(if auto { Toggled::True } else { Toggled::False })
                    .bg(rgb(if auto { VIOLET } else { BORDER })).w(px(45.)).h(px(25.)).px(px(3.))
                    .when(auto, |s| s.justify_end()).when(!auto, |s| s.justify_start())
                    .child(div().size(px(19.)).bg(rgb(TEXT)).rounded_full())
                    .on_click(cx.listener(move |app, _, _, cx| app.send(Command::SetAuto(!auto), cx)))))
            .child(line())
            .child(row().gap(px(10.)).flex_shrink_0()
                .child(title(format!("Known games  ·  {}", settings.games.len()))).child(spacer())
                .child(action("running", "Choose from open windows", false).child("Open windows")
                    .on_click(cx.listener(|app, _, window, cx| app.change_panel(Some(Panel::Windows), window, cx))))
                .child(action("browse-game", "Add a game executable", true)
                    .child(icon(Icon::Add, 15.)).child("Add .exe")
                    .on_click(cx.listener(|app, _, _, cx| app.pick_path(true, cx)))))
            .child(muted("Matches the executable name in any folder. Choose the executable that runs the game."))
            .child(column().id("known-games").flex_1().min_h(px(0.)).overflow_y_scroll().gap(px(5.))
                .when(settings.games.is_empty(), |c| c.child(muted("No games added yet.").py(px(22.)).text_center()))
                .children(settings.games.iter().cloned().map(|game| {
                    row().flex_shrink_0().h(px(43.)).bg(rgb(WELL)).rounded(px(11.)).pl(px(12.)).pr(px(5.)).gap(px(11.))
                        .child(icon(Icon::Gamepad, 17.).text_color(rgb(MUTED)))
                        .child(div().flex_1().min_w(px(0.)).truncate().child(game.clone()))
                        .child(small((ElementId::from("remove"), game.clone()), format!("Remove {game}"), Icon::Close)
                            .on_click(cx.listener(move |app, _, _, cx| app.send(Command::RemoveGame(game.clone()), cx))))
                })))
    }

    fn windows(&self, cx: &mut Context<Self>) -> Div {
        let windows = &self.snapshot.windows;
        column().gap(px(11.)).flex_1().min_h(px(0.))
            .child(row().flex_shrink_0().gap(px(12.)).child(title("Choose a window")).child(spacer())
                .child(action("reload-windows", "Refresh windows", false)
                    .child(icon(Icon::Refresh, 15.)).child("Refresh")
                    .on_click(cx.listener(|app, _, _, cx| app.send(Command::Refresh, cx)))))
            .child(muted("Record starts a fresh buffer for this window. Use + to add its executable to known games.").flex_shrink_0())
            .child(column().id("windows-list").flex_1().min_h(px(0.)).overflow_y_scroll().gap(px(7.))
                .when(windows.is_empty(), |c| c.child(muted("Open a game and refresh to see its window.").py(px(32.)).text_center()))
                .children(windows.iter().map(|window| self.window_row(window, cx))))
    }

    fn window_row(&self, target: &GameWindow, cx: &mut Context<Self>) -> Div {
        let known = self
            .snapshot
            .settings
            .games
            .iter()
            .any(|exe| exe.eq_ignore_ascii_case(&target.exe));
        let name = target.exe.clone();
        let selected = target.clone();
        row()
            .gap(px(10.))
            .h(px(64.))
            .flex_shrink_0()
            .px(px(13.))
            .bg(rgb(WELL))
            .rounded(px(12.))
            .child(icon(Icon::Window, 18.).text_color(rgb(MUTED)))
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
                    true,
                )
                .h(px(32.))
                .child("Record")
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.send(Command::Record(selected.clone()), cx);
                    app.change_panel(None, window, cx);
                })),
            )
    }

    fn pick_path(&mut self, game: bool, cx: &mut Context<Self>) {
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

    fn library(&self, cx: &mut Context<Self>) -> Div {
        let path = self.snapshot.settings.folder.display().to_string();
        column()
            .flex_1()
            .min_h(px(0.))
            .gap(px(12.))
            .child(
                muted(path)
                    .truncate()
                    .text_ellipsis_middle()
                    .flex_shrink_0(),
            )
            .when(self.clips.is_empty(), |c| {
                c.child(
                    muted("No MP4 files in this folder yet.")
                        .py(px(36.))
                        .text_center(),
                )
            })
            .child(
                uniform_list(
                    "files",
                    self.clips.len(),
                    cx.processor(|app, range: std::ops::Range<usize>, _, cx| {
                        // GPUI first measures one row. Schedule work only for the real viewport.
                        if (range.len() > 1 || app.clips.len() == 1) && range != app.visible_rows {
                            app.visible_rows = range.clone();
                            app.request_previews(cx);
                        }
                        range
                            .filter_map(|i| app.clips.get(i).map(|clip| app.file_row(clip, cx)))
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .w_full(),
            )
    }

    fn file_row(&self, clip: &Clip, cx: &mut Context<Self>) -> Div {
        let selected = self.editor.as_ref().is_some_and(|e| e.clip == *clip);
        let image = self.previews.card(clip);
        let duration = image.as_ref().map(|(_, d)| clock(*d));
        let path = clip.path.clone();
        let target = path.clone();
        let row = row().h(px(82.)).w_full().gap(px(8.)).child(
            control(clip_id("clip", &path), clip.name.clone())
                .flex_1()
                .min_w(px(0.))
                .h(px(76.))
                .tooltip(hint(clip.name.clone()))
                .rounded(px(12.))
                .px(px(8.))
                .gap(px(14.))
                .bg(rgb(if selected { TINT } else { WELL }))
                .hover(|s| s.bg(rgb(HOVER)))
                .child(
                    row()
                        .w(px(104.))
                        .h(px(59.))
                        .rounded(px(8.))
                        .justify_center()
                        .bg(rgb(CANVAS))
                        .when(image.is_none(), |r| {
                            r.child(icon(Icon::Film, 18.).text_color(rgb(MUTED)))
                        })
                        .when_some(image, |r, (frame, _)| {
                            r.child(
                                img(frame)
                                    .size_full()
                                    .object_fit(ObjectFit::Cover)
                                    .rounded(px(8.)),
                            )
                        }),
                )
                .child(
                    column()
                        .flex_1()
                        .min_w(px(0.))
                        .gap(px(6.))
                        .child(div().truncate().child(clip.name.clone()))
                        .child(
                            muted(format!(
                                "{}   ·   {}",
                                duration.unwrap_or_else(|| "MP4".into()),
                                file_size(clip.bytes)
                            ))
                            .text_size(px(12.))
                            .font_weight(FontWeight::NORMAL),
                        ),
                )
                .when(selected, |r| {
                    r.child(icon(Icon::Check, 17.).text_color(rgb(ACCENT)).mr(px(8.)))
                })
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.select_path(&target, cx);
                    app.change_panel(None, window, cx);
                })),
        );
        #[cfg(windows)]
        let row = {
            let file = path.clone();
            row.child(
                small(clip_id("copy", &path), "Copy MP4 file", Icon::CopyFile)
                    .on_click(cx.listener(move |app, _, _, cx| app.copy_file(file.clone(), cx))),
            )
        };
        row.child(
            small(clip_id("reveal", &path), "Show in folder", Icon::Folder).on_click(
                cx.listener(move |app, _, _, cx| app.open_folder(Some(path.clone()), cx)),
            ),
        )
    }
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

fn line() -> Div {
    div().h(px(1.)).flex_shrink_0().bg(rgb(BORDER))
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
