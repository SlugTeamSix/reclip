#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod clipboard;
mod clips;
mod editor;
mod panels;
mod presets;
mod sliders;
mod theme;
mod timeline;
mod views;
mod workers;

use std::{
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use async_channel::{Receiver, Sender};
use gpui::{
    App, Bounds, Context, FocusHandle, ScrollStrategy, Task, TitlebarOptions,
    UniformListScrollHandle, Window, WindowBounds, WindowOptions, prelude::*, px, size,
};
use reclip_core::{
    Command, Snapshot, State,
    library::{self, Clip},
};
use reclip_media::{ExportControl, ExportOptions, Quality};

use editor::Editor;
use sliders::Drag;
use workers::{Export, Previews, Request};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Library,
    Recorder,
    Games,
    Windows,
    Shortcuts,
    Export,
}

struct ActiveExport {
    name: String,
    control: Arc<ExportControl>,
    percent: u8,
}

struct Toast {
    message: String,
    file: Option<PathBuf>,
    error: bool,
    _timeout: Task<()>,
}

#[derive(Default)]
struct ClipList {
    rows: Range<usize>,
    scroll: UniformListScrollHandle,
}

struct Gallery {
    focus: FocusHandle,
    panel_focus: FocusHandle,
    panel: Option<Panel>,
    snapshot: Snapshot,
    connected: bool,
    commands: Sender<Command>,
    clips: Vec<Clip>,
    library: ClipList,
    sidebar: ClipList,
    games_scroll: UniformListScrollHandle,
    windows_scroll: UniformListScrollHandle,
    sidebar_visible: bool,
    library_error: Option<String>,
    previews: Previews,
    scanning: bool,
    refresh_queued: bool,
    #[cfg(windows)]
    checking: bool,
    #[cfg(windows)]
    copying: bool,
    editor: Option<Editor>,
    drag: Option<Drag>,
    buffer_preview: Option<u32>,
    volume: f32,
    muted: bool,
    export_options: ExportOptions,
    encoders: presets::Encoders,
    exporting: Option<ActiveExport>,
    close_after_export: bool,
    toast: Option<Toast>,
}

impl Gallery {
    fn new(
        updates: Receiver<Snapshot>,
        commands: Sender<Command>,
        previews: Previews,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // A live list can remove its focused button, such as after removing
        // a known game. Keep Escape and keyboard shortcuts available.
        cx.on_focus_lost(window, |app, window, cx| {
            if app.panel.is_some() {
                window.focus(&app.panel_focus, cx);
            } else {
                window.focus(&app.focus, cx);
            }
        })
        .detach();
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            view.update(cx, |app, cx| {
                if app.exporting.is_some() {
                    app.close_after_export = true;
                    app.show("Finishing the export before closing…", None, false, cx);
                    return false;
                }
                true
            })
            .unwrap_or(true)
        });
        cx.observe_window_visibility(window, |app, visibility, _, cx| {
            let visible = visibility.is_visible();
            if !visible {
                app.pause_playback();
            }
            app.previews.set_visible(visible);
            if app.panel == Some(Panel::Windows) {
                app.send(Command::WatchWindows(visible), cx);
            }
            cx.notify();
        })
        .detach();
        cx.spawn(async move |view, cx| {
            while let Ok(state) = updates.recv().await {
                if view.update(cx, |app, cx| app.receive(state, cx)).is_err() {
                    return;
                }
            }
            // The recorder closed its end of the pipe. Don't leave an orphan
            // editor around, but allow an in-progress export to finish.
            let _ = view.update(cx, |app, cx| {
                app.connected = false;
                if app.exporting.is_some() {
                    app.close_after_export = true;
                } else {
                    cx.quit();
                }
            });
        })
        .detach();
        let images = previews.results.clone();
        cx.spawn(async move |view, cx| {
            while let Ok(result) = images.recv().await {
                if view
                    .update(cx, |app, cx| {
                        app.previews.accept(result);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
        Self {
            focus,
            panel_focus: cx.focus_handle(),
            panel: None,
            snapshot: Snapshot::default(),
            connected: false,
            commands,
            clips: vec![],
            library: ClipList::default(),
            sidebar: ClipList::default(),
            games_scroll: UniformListScrollHandle::new(),
            windows_scroll: UniformListScrollHandle::new(),
            sidebar_visible: false,
            library_error: None,
            previews,
            scanning: false,
            refresh_queued: false,
            #[cfg(windows)]
            checking: false,
            #[cfg(windows)]
            copying: false,
            editor: None,
            drag: None,
            buffer_preview: None,
            volume: 1.,
            muted: false,
            export_options: Quality::Source.into(),
            encoders: presets::Encoders::Unknown,
            exporting: None,
            close_after_export: false,
            toast: None,
        }
    }

    fn receive(&mut self, state: Snapshot, cx: &mut Context<Self>) {
        if self.connected && state == self.snapshot {
            return;
        }
        let folder_changed =
            !self.connected || state.settings.folder != self.snapshot.settings.folder;
        let saved = state.saved.is_some() && state.saved != self.snapshot.saved;
        if self.connected
            && (state.notice != self.snapshot.notice
                || state.notice_is_error != self.snapshot.notice_is_error)
            && let Some(text) = &state.notice
        {
            self.show(
                text.clone(),
                if saved { state.saved.clone() } else { None },
                state.notice_is_error,
                cx,
            );
        }
        self.connected = true;
        self.snapshot = state;
        if folder_changed {
            self.library_error = None;
            self.sidebar = ClipList::default();
            self.library = ClipList::default();
            self.clips.clear();
            self.select(None, cx);
        }
        if folder_changed || saved {
            self.scan(cx);
        }
        cx.notify();
    }

    fn send(&mut self, command: Command, cx: &mut Context<Self>) {
        if self.commands.try_send(command).is_err() {
            self.show("The recorder is busy. Please try again.", None, true, cx);
        }
    }

    fn can_save(&self) -> bool {
        matches!(self.snapshot.state, State::Recording { .. })
            && self.snapshot.buffered_ms > 0
            && !self.snapshot.saving
    }

    fn show(
        &mut self,
        message: impl Into<String>,
        file: Option<PathBuf>,
        error: bool,
        cx: &mut Context<Self>,
    ) {
        let timer = cx
            .background_executor()
            .timer(Duration::from_secs(if error { 10 } else { 6 }));
        let timeout = cx.spawn(async move |view, cx| {
            timer.await;
            let _ = view.update(cx, |app, cx| {
                app.toast = None;
                cx.notify();
            });
        });
        self.toast = Some(Toast {
            message: message.into(),
            file,
            error,
            _timeout: timeout,
        });
        cx.notify();
    }

    fn change_panel(&mut self, panel: Option<Panel>, window: &mut Window, cx: &mut Context<Self>) {
        if panel.is_some() {
            self.pause_playback();
            window.focus(&self.panel_focus, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        // A shortcut can open a panel before the mouse is released.
        self.buffer_preview = None;
        if self.drag.is_some() {
            self.release(cx);
        }
        let picker = panel == Some(Panel::Windows);
        if picker != (self.panel == Some(Panel::Windows)) && window.is_visible() {
            self.send(Command::WatchWindows(picker), cx);
        }
        self.panel = panel;
        self.library.rows = 0..0;
        self.request_previews(cx);
        match panel {
            Some(Panel::Library) => self.scan(cx),
            Some(Panel::Export) => self.check_encoders(cx),
            _ => {}
        }
        cx.notify();
    }

    #[cfg(windows)]
    fn recording_check(&mut self, cx: &mut Context<Self>) {
        use std::process::Stdio;
        if self.checking || !matches!(self.snapshot.state, State::Idle | State::Paused) {
            return;
        }
        self.checking = true;
        self.pause_playback();
        cx.notify();
        // Use an independent process so closing the gallery won't interrupt
        // the file write. It must not inherit the gallery's control pipes.
        let task = cx.background_executor().spawn(async {
            recorder_command()?
                .arg("--check")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map_err(|err| err.to_string())
        });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |app, cx| {
                app.checking = false;
                match result {
                    Ok(status) if status.success() => app.scan(cx),
                    Ok(_) => {} // The check reports capture failures in its own dialog.
                    Err(err) => app.show(
                        format!("Can't start the recording check. {err}"),
                        None,
                        true,
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn scan(&mut self, cx: &mut Context<Self>) {
        if self.scanning {
            self.refresh_queued = true;
            return;
        }
        self.scanning = true;
        let folder = self.snapshot.settings.folder.clone();
        let task = cx
            .background_executor()
            .spawn(async move { library::scan(&folder) });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |app, cx| {
                app.scanning = false;
                if std::mem::take(&mut app.refresh_queued) {
                    app.scan(cx);
                    return;
                }
                match result {
                    Ok(clips) => {
                        app.library_error = None;
                        // Saving or refreshing must not interrupt an unsaved trim.
                        let current = app.editor.as_ref().map(|e| &e.clip);
                        let index = current
                            .and_then(|c| clips.iter().position(|item| item == c))
                            .or_else(|| (!clips.is_empty()).then_some(0));
                        app.clips = clips;
                        app.select(index, cx);
                    }
                    Err(err) => {
                        app.library_error = Some(match err.kind() {
                            std::io::ErrorKind::PermissionDenied =>
                                "Access denied. Choose a clips folder you can read and write to.".into(),
                            std::io::ErrorKind::NotFound =>
                                "Clips folder missing. Reconnect the drive or choose another folder.".into(),
                            _ => format!("Can't read the clips folder. {err}"),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn select(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        let next = index.and_then(|i| self.clips.get(i));
        if next != self.editor.as_ref().map(|e| &e.clip)
            || self.editor.as_ref().is_some_and(|e| e.error.is_some())
        {
            self.drag = None;
            if self.panel == Some(Panel::Export) {
                self.panel = None;
            }
            if let Some(editor) = self.editor.take()
                && let Some(image) = editor.frame
            {
                cx.drop_image(image, None);
            }
            self.editor = next.map(|clip| Editor::open(clip.clone(), self.volume, self.muted, cx));
        }
        self.request_previews(cx);
        cx.notify();
    }

    // A new hotkey save can reorder the gallery between paint and click.
    fn select_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(index) = self.clips.iter().position(|clip| clip.path == path) {
            // Keep the highlighted item in view after switching between the
            // sidebar and expanded library, even for clips far down the list.
            self.sidebar
                .scroll
                .scroll_to_item(index, ScrollStrategy::Nearest);
            self.library
                .scroll
                .scroll_to_item(index, ScrollStrategy::Nearest);
            self.select(Some(index), cx);
        }
    }

    fn request_previews(&mut self, cx: &mut Context<Self>) {
        let mut requests = Vec::new();
        if let Some(editor) = &self.editor
            && editor.trim.duration > 0
        {
            requests.push(Request::Strip(editor.clip.clone(), editor.trim.duration));
        }
        // The expanded library and the sidebar can both be mounted. Only
        // switch to the library once layout has measured its first real range.
        let visible = if self.panel == Some(Panel::Library) && !self.library.rows.is_empty() {
            self.library.rows.clone()
        } else if self.sidebar_visible {
            self.sidebar.rows.clone()
        } else {
            0..0
        };
        requests.extend(visible.filter_map(|i| self.clips.get(i).cloned().map(Request::Card)));
        self.previews.request(requests, cx);
    }

    fn open_folder(&mut self, file: Option<PathBuf>, cx: &mut Context<Self>) {
        let folder = self.snapshot.settings.folder.clone();
        let task = cx.background_executor().spawn(async move {
            match file {
                Some(path) => library::reveal(&path),
                None => library::open_folder(&folder),
            }
        });
        cx.spawn(async move |view, cx| {
            if let Err(err) = task.await {
                let _ = view.update(cx, |app, cx| {
                    app.show(format!("Can't open the folder. {err}"), None, true, cx)
                });
            }
        })
        .detach();
    }

    fn export(&mut self, copy: bool, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else { return };
        if self.exporting.is_some()
            || self.drag.is_some()
            || editor.trim.length() == 0
            || editor.error.is_some()
        {
            return;
        }
        let Some(info) = &editor.info else { return };
        if self
            .export_options
            .estimate(info, editor.trim.start, editor.trim.end)
            .is_none()
        {
            self.show(
                "Shorten the selection or choose a larger file size.",
                None,
                true,
                cx,
            );
            return;
        }
        #[cfg(windows)]
        let clipboard = copy.then(clipboard::sequence);
        #[cfg(not(windows))]
        let _ = copy;
        let control = Arc::new(ExportControl::default());
        let updates = match workers::export_clip(
            editor.clip.clone(),
            self.snapshot.settings.folder.clone(),
            editor.trim.start,
            editor.trim.end,
            self.export_options,
            control.clone(),
        ) {
            Ok(updates) => updates,
            Err(err) => {
                self.show(format!("Can't start the export. {err}"), None, true, cx);
                return;
            }
        };
        self.exporting = Some(ActiveExport {
            name: clips::caption(&editor.clip.name).0.to_owned(),
            control,
            percent: 0,
        });
        self.pause_playback();
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = loop {
                match updates.recv().await {
                    Ok(Export::Progress(value)) => {
                        let _ = view.update(cx, |app, cx| {
                            if let Some(task) = &mut app.exporting {
                                task.percent = value;
                                cx.notify();
                            }
                        });
                    }
                    Ok(Export::Cancelled) => {
                        let _ = view.update(cx, |app, cx| {
                            app.exporting = None;
                            if app.close_after_export {
                                cx.quit();
                            } else {
                                app.show("Export cancelled", None, false, cx);
                            }
                        });
                        return;
                    }
                    Ok(Export::Done(result)) => break result,
                    Err(_) => break Err("The export stopped unexpectedly.".to_string()),
                }
            };
            // Keep the gallery alive through an explicitly requested copy.
            // The worker only ever sees the newly published MP4.
            #[cfg(windows)]
            let copied = match (clipboard, &result) {
                (Some(sequence), Ok((path, _))) => {
                    // Done may have replaced the final progress update in the
                    // queue. Hide Cancel while waiting for the shell.
                    let _ = view.update(cx, |_, cx| cx.notify());
                    Some(clipboard::copy_path(path.clone(), Some(sequence)).await)
                }
                _ => None,
            };
            #[cfg(not(windows))]
            let copied: Option<Result<(), String>> = None;
            let copy_failed = matches!(copied, Some(Err(_)));
            let _ = view.update(cx, |app, cx| {
                app.exporting = None;
                if app.close_after_export && ((result.is_ok() && !copy_failed) || !app.connected) {
                    if let Err(reason) = &result {
                        // The recorder has already quit. A toast would vanish
                        // before the user could see why the export failed.
                        report(&format!("Could not export the MP4.\n\n{reason}"));
                    } else if let Some(Err(reason)) = &copied {
                        report(&format!("MP4 exported.\n\n{reason}"));
                    }
                    cx.quit();
                    return;
                }
                app.close_after_export = false;
                match result {
                    Ok((path, bytes)) => {
                        let mut message = match copied {
                            Some(Ok(())) => "MP4 copied. Paste with Ctrl+V.".to_owned(),
                            Some(Err(reason)) => format!("MP4 exported. {reason}"),
                            None => "MP4 exported".to_owned(),
                        };
                        if let Some(size) = bytes {
                            message.push_str(&format!(" · {}", timeline::file_size(size)));
                        }
                        app.show(message, Some(path), copy_failed, cx);
                        app.scan(cx);
                    }
                    Err(reason) => app.show(reason, None, true, cx),
                }
            });
        })
        .detach();
    }
}

fn report(message: &str) {
    eprintln!("{message}");
    #[cfg(windows)]
    {
        use windows::{
            Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
            core::{HSTRING, w},
        };
        // SAFETY: MessageBoxW uses these NUL-terminated strings synchronously.
        unsafe {
            MessageBoxW(
                None,
                &HSTRING::from(message),
                w!("Reclip"),
                MB_OK | MB_ICONERROR,
            );
        }
    }
}

#[cfg(windows)]
fn recorder_command() -> Result<std::process::Command, String> {
    let path = std::env::current_exe().map_err(|err| err.to_string())?;
    if path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("reclip.exe"))
    {
        return Err(
            "Keep both programs in their original folder with their original names.".into(),
        );
    }
    Ok(std::process::Command::new(
        path.with_file_name("reclip.exe"),
    ))
}

#[cfg(windows)]
fn open_recorder() -> Result<(), String> {
    recorder_command()?.spawn().map(|_| ()).map_err(|err| {
        format!("Cannot start Reclip. Keep reclip.exe and reclip-gallery.exe together.\n\n{err}")
    })
}

fn main() {
    if let Err(message) = start() {
        report(&message);
    }
}

fn start() -> Result<(), String> {
    // A double-click on either executable opens the same recorder. The parent
    // supplies --linked only when it has established the private control pipes.
    #[cfg(windows)]
    if !std::env::args_os().skip(1).any(|arg| arg == "--linked") {
        return open_recorder();
    }
    let (updates, commands) =
        workers::connect().map_err(|err| format!("Cannot connect to the recorder. {err}"))?;
    let previews =
        Previews::start().map_err(|err| format!("Cannot start the thumbnail worker. {err}"))?;
    #[cfg(windows)]
    let application = gpui::Application::with_platform(std::rc::Rc::new(
        gpui_platform_windows::WindowsPlatform::new(false)
            .map_err(|err| format!("Cannot initialize the gallery on this PC.\n\n{err:#}"))?,
    ));
    #[cfg(not(windows))]
    let application = gpui_platform::application();

    application.run(move |cx: &mut App| {
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let min_size = size(px(740.), px(510.));
        let mut dimensions = size(px(1160.), px(762.));
        if let Some(display) = cx.primary_display() {
            let available = display.visible_bounds().size;
            dimensions.width = dimensions
                .width
                .min(available.width - px(36.))
                .max(min_size.width);
            dimensions.height = dimensions
                .height
                .min(available.height - px(80.))
                .max(min_size.height);
        }
        let bounds = Bounds::centered(None, dimensions, cx);
        let task = cx.open_window(
            WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("Reclip".into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(min_size),
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| Gallery::new(updates, commands, previews, window, cx)),
        );
        cx.spawn(async move |cx| {
            if let Err(err) = task.await {
                report(&format!(
                    "Cannot open the Reclip gallery. Check your graphics driver.\n\n{err:#}"
                ));
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.activate(true);
    });
    Ok(())
}
