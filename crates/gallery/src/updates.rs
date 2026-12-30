//! A quiet gallery reminder and explicit links to the public release page.
use gpui::{Context, Div, div, prelude::*, px, rgb};
use reclip_core::{
    Command, VERSION,
    updates::{CheckStatus, RELEASES_PAGE, Release, UpdateInfo},
};

use crate::{Gallery, Panel, theme::*};

fn github_link(id: &'static str, label: &'static str, url: String) -> Button {
    control(id, label)
        .h(px(30.))
        .px(px(7.))
        .hover(|s| s.bg(rgb(BORDER)))
        .child(label)
        .child(icon(Icon::Reveal, 15.).text_color(rgb(MUTED)))
        .tooltip(hint(url.clone()))
        .on_click(move |_, _, cx| cx.open_url(&url))
}

impl Gallery {
    pub fn update_banner(&self, release: &Release, cx: &mut Context<Self>) -> Div {
        let target = release.clone();
        let label = format!("Reclip {} is available", release.version());
        row()
            .h(px(38.))
            .px(px(12.))
            .gap(px(8.))
            .flex_shrink_0()
            .bg(rgb(HOVER))
            .child(icon(Icon::Info, 16.).text_color(rgb(MUTED)))
            .child(
                control("update-details", label.clone())
                    .flex_shrink(1.)
                    .min_w(px(0.))
                    .h(px(28.))
                    .tooltip(hint("Update settings"))
                    .child(div().min_w(px(0.)).truncate().child(label))
                    .on_click(
                        cx.listener(|app, _, w, cx| app.change_panel(Some(Panel::Updates), w, cx)),
                    ),
            )
            .child(spacer())
            .child(github_link(
                "open-release",
                "View on GitHub",
                release.page(),
            ))
            .child(
                small(
                    "dismiss-update",
                    "Dismiss until the next release",
                    Icon::Close,
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.send(Command::DismissUpdate(target.clone()), cx)
                })),
            )
    }

    pub fn updates_panel(&self, compact: bool, cx: &mut Context<Self>) -> Button {
        let updates = &self.snapshot.updates;
        let enabled = self.snapshot.settings.update_reminders;
        let checking = updates.status == CheckStatus::Checking;
        let (status, color) = check_label(updates, enabled);
        let action_label = if checking { "Checking…" } else { "Check now" };
        let checked = updates
            .last_checked
            .as_ref()
            .map(|when| format!("Last checked {when}"))
            .unwrap_or_else(|| {
                if env!("CARGO_PKG_VERSION_PRE").is_empty() {
                    "This build checks for stable releases only.".into()
                } else {
                    "This build checks for previews and stable releases.".into()
                }
            });
        let gap = if compact { 14. } else { 22. };
        column()
            .id("updates")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .px(px(24.))
            .py(px(gap))
            .gap(px(gap))
            .child(
                row()
                    .flex_shrink_0()
                    .gap(px(12.))
                    .child(icon(Icon::Logo, 34.))
                    .child(
                        column()
                            .gap(px(3.))
                            .child(title("Reclip").text_size(px(18.)))
                            .child(muted(format!("Installed version {VERSION}"))),
                    )
                    .child(spacer())
                    .child(
                        action("check-for-updates", action_label, false)
                            .child(icon(Icon::Refresh, 15.))
                            .child(action_label)
                            .tooltip(hint("Check GitHub for a newer release"))
                            .when(checking, |b| b.opacity(0.6).tab_stop(false).cursor(gpui::CursorStyle::Arrow))
                            .when(!checking, |b| b.on_click(cx.listener(|app, _, _, cx| app.send(Command::CheckForUpdates, cx)))),
                    ),
            )
            .child(rule())
            .child(
                row()
                    .flex_shrink_0()
                    .gap(px(12.))
                    .child(
                        column()
                            .min_w(px(0.))
                            .gap(px(5.))
                            .child(title(status).text_color(rgb(color)).truncate())
                            .child(muted(checked)),
                    )
                    .child(spacer())
                    .when_some(updates.available.as_ref(), |r, release| {
                        r.child(github_link("release-page", "View on GitHub", release.page()))
                    }),
            )
            .child(rule())
            .child(
                column()
                    .flex_shrink_0()
                    .gap(px(5.))
                    .child(
                        checkbox("update-reminders", "Update reminders", enabled)
                            .h(px(24.))
                            .hover(|s| s.text_color(rgb(MUTED)))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.send(Command::SetUpdateReminders(!enabled), cx)
                            })),
                    )
                    .child(
                        muted(if enabled {
                            "Check GitHub once a day while idle. Show new releases in the gallery and tray."
                        } else {
                            "Automatic checks and reminders are off. You can still use Check now."
                        })
                        .pl(px(22.))
                        .line_height(px(19.)),
                    ),
            )
            .child(spacer())
            .child(rule())
            .child(
                column()
                    .flex_shrink_0()
                    .gap(px(8.))
                    .child(
                        row()
                            .child(title("How to update"))
                            .child(spacer())
                            .child(github_link("all-releases", "GitHub releases", RELEASES_PAGE.into())),
                    )
                    .child(
                        muted("Updates are manual. Download the ZIP from GitHub, quit Reclip from the tray, then replace both programs. Your settings and clips stay in place.")
                            .line_height(px(19.)),
                    ),
            )
    }
}

fn check_label(updates: &UpdateInfo, enabled: bool) -> (String, u32) {
    match updates.status {
        CheckStatus::Checking => ("Checking GitHub…".into(), MUTED),
        CheckStatus::Failed => ("Couldn’t check GitHub. Try again later.".into(), ALERT),
        CheckStatus::RateLimited => (
            "GitHub’s request limit was reached. Try again later.".into(),
            ALERT,
        ),
        CheckStatus::Idle => {
            if let Some(release) = &updates.available {
                (format!("Reclip {} is available", release.version()), GOOD)
            } else if updates.last_checked.is_some() {
                ("No newer release found".into(), TEXT)
            } else if enabled {
                ("Waiting for the first check".into(), TEXT)
            } else {
                ("Manual checks only".into(), TEXT)
            }
        }
    }
}
