//! The settings page. A side menu picks a section and the title bar stays in
//! use, so a replay can still be saved from here.
use gpui::{Context, Div, FontWeight, Role, Window, div, prelude::*, px, rgb, rgba};

use reclip_core::updates::Install;

use crate::{Gallery, Panel, theme::*};

/// Keeps long rows readable on a wide screen.
const WIDTH: f32 = 860.;

const MENU: [(&str, &[Panel]); 3] = [
    (
        "Recording",
        &[Panel::Recorder, Panel::Audio, Panel::Shortcuts],
    ),
    ("Games", &[Panel::Games, Panel::Windows]),
    (
        "Reclip",
        &[Panel::Storage, Panel::Appearance, Panel::Updates],
    ),
];

impl Panel {
    /// The menu entry of a settings section. Other panels are dialogs.
    fn section(self) -> Option<(&'static str, Icon)> {
        Some(match self {
            Panel::Recorder => ("Recorder", Icon::Record),
            Panel::Audio => ("Audio", Icon::Volume),
            Panel::Shortcuts => ("Shortcuts", Icon::Keyboard),
            Panel::Games => ("Known games", Icon::Gamepad),
            Panel::Windows => ("Open windows", Icon::Window),
            Panel::Storage => ("Storage", Icon::Folder),
            Panel::Appearance => ("Appearance", Icon::Drop),
            Panel::Updates => ("Updates", Icon::Refresh),
            Panel::Export
            | Panel::Balance
            | Panel::Delete
            | Panel::Filters
            | Panel::Rename
            | Panel::Update => return None,
        })
    }

    pub fn is_settings(self) -> bool {
        self.section().is_some()
    }
}

impl Gallery {
    pub fn in_settings(&self) -> bool {
        self.panel.is_some_and(Panel::is_settings)
    }

    pub fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = (!self.in_settings()).then_some(Panel::Recorder);
        self.change_panel(panel, window, cx);
    }

    pub fn settings_menu_width(width: f32) -> f32 {
        if width >= 948. { 236. } else { 190. }
    }

    pub fn settings_page(
        &self,
        panel: Panel,
        menu: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let compact = height < 622.;
        let (name, _) = panel.section().unwrap_or(("Settings", Icon::Settings));
        let body = match panel {
            Panel::Audio => self.audio_settings(compact, cx).into_any_element(),
            Panel::Shortcuts => self.shortcuts(compact, cx).into_any_element(),
            Panel::Games => self.games(cx).into_any_element(),
            Panel::Windows => self.windows(cx).into_any_element(),
            Panel::Storage => self.storage_panel(compact, cx).into_any_element(),
            Panel::Appearance => self.appearance_panel(compact, cx).into_any_element(),
            Panel::Updates => self.updates_panel(compact, cx).into_any_element(),
            _ => self.recorder(compact, cx).into_any_element(),
        };
        let content = column()
            .id("section")
            .role(Role::TabPanel)
            .aria_label(name)
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .bg(rgb(PANEL))
            .when(!compact, |c| c.px(px(12.)))
            .child(
                title(name)
                    .flex_shrink_0()
                    .px(px(24.))
                    .pt(px(if compact { 12. } else { 24. }))
                    .text_size(px(20.))
                    .line_height(px(28.)),
            )
            .child(
                column()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .max_w(px(WIDTH))
                    .child(body),
            );
        div().flex().flex_1().min_h(px(0.)).child(
            div()
                .id("settings-page")
                .track_focus(&self.panel_focus)
                .tab_group()
                .flex()
                .size_full()
                .capture_any_mouse_down(cx.listener(Self::hear_button))
                .child(self.settings_menu(panel, menu, compact, cx))
                .child(content),
        )
    }

    fn settings_menu(
        &self,
        current: Panel,
        width: f32,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        column()
            .id("settings-menu")
            .role(Role::TabList)
            .aria_label("Settings")
            .w(px(width))
            .h_full()
            .flex_shrink_0()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .py(px(if compact { 6. } else { 14. }))
            .gap(px(if compact { 6. } else { 14. }))
            .children(MENU.map(|(group, panels)| {
                column()
                    .flex_shrink_0()
                    .child(
                        muted(group)
                            .px(px(17.))
                            .py(px(if compact { 3. } else { 6. }))
                            .text_size(px(12.)),
                    )
                    .children(
                        panels
                            .iter()
                            .filter_map(|&panel| self.settings_entry(panel, current == panel, cx)),
                    )
            }))
    }

    fn settings_entry(
        &self,
        panel: Panel,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> Option<Button> {
        let (name, glyph) = panel.section()?;
        // The page hides the banners that would otherwise point here.
        let note = match panel {
            Panel::Shortcuts if self.snapshot.shortcut_conflict() => Some(ALERT),
            Panel::Storage if self.library_error.is_some() => Some(ALERT),
            Panel::Updates if matches!(self.snapshot.updates.install, Install::Failed(_)) => {
                Some(ALERT)
            }
            Panel::Updates if self.snapshot.update_reminder().is_some() => Some(GOOD),
            _ => None,
        };
        let color = if selected { TEXT } else { MUTED };
        Some(
            control(name, name)
                .role(Role::Tab)
                .aria_selected(selected)
                .h(px(36.))
                .px(px(15.))
                .gap(px(11.))
                .justify_start()
                .rounded(px(0.))
                .border_l_2()
                .border_color(if selected {
                    rgb(primary())
                } else {
                    rgba(0x00000000)
                })
                .text_color(rgb(color))
                .when(selected, |b| {
                    b.bg(rgb(TINT)).font_weight(FontWeight::SEMIBOLD)
                })
                .when(!selected, |b| {
                    b.hover(|s| s.bg(rgb(HOVER)).text_color(rgb(TEXT)))
                })
                .child(icon(glyph, 16.).text_color(rgb(color)))
                .child(name)
                .child(spacer())
                .children(note.map(dot))
                .on_click(
                    cx.listener(move |app, _, window, cx| {
                        app.change_panel(Some(panel), window, cx)
                    }),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_menu_entry_opens_a_section_once() {
        let panels: Vec<_> = MENU.iter().flat_map(|(_, panels)| *panels).collect();
        assert_eq!(panels.len(), 8);
        for (index, panel) in panels.iter().enumerate() {
            assert!(panel.is_settings());
            assert!(!panels[index + 1..].contains(panel));
        }
        assert!(!Panel::Delete.is_settings());
    }
}
