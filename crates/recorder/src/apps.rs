//! Decide which processes to record for the apps chosen beside the game.
//! Windows records a process together with everything it started, so two
//! captures must never cover the same process or sound would be added twice.
use std::collections::HashMap;

use reclip_core::{AppSound, AppStatus, Settings};

use crate::replay::AppId;

#[derive(Clone, Debug)]
pub struct Process {
    pub pid: u32,
    pub parent: u32,
    pub exe: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub targets: Vec<AppId>,
    /// One entry for each app in the settings.
    pub status: Vec<(String, AppStatus)>,
    /// Apps whose sound is part of another app's capture, by its process.
    pub shared: Vec<(u32, String)>,
    /// Processes that can't be recorded without an app that is turned off.
    pub blocked: Vec<AppId>,
}

/// Windows and Reclip. The desktop starts most programs, so recording it would
/// take in apps that nobody chose.
const SYSTEM: &[&str] = &[
    "reclip.exe",
    "reclip-gallery.exe",
    "explorer.exe",
    "sihost.exe",
    "svchost.exe",
    "services.exe",
    "wininit.exe",
    "winlogon.exe",
    "audiodg.exe",
    "ApplicationFrameHost.exe",
    "RuntimeBroker.exe",
    "ShellExperienceHost.exe",
    "StartMenuExperienceHost.exe",
    "SearchHost.exe",
    "TextInputHost.exe",
    "SystemSettings.exe",
    "LockApp.exe",
    "Taskmgr.exe",
];

pub fn part_of_windows(exe: &str) -> bool {
    SYSTEM.iter().any(|name| name.eq_ignore_ascii_case(exe))
}

/// Several copies of one app can run at once, each with its own capture.
const MAX_CAPTURES: usize = 8;

struct Tree<'a>(HashMap<u32, &'a Process>);

impl Tree<'_> {
    /// Every process above this one. A parent that exited ends the chain.
    /// Reused IDs could form a loop, so bound the walk.
    fn above(&self, pid: u32) -> impl Iterator<Item = u32> {
        let next = |pid: &u32| {
            let parent = self.0.get(pid)?.parent;
            (parent != 0 && parent != *pid && self.0.contains_key(&parent)).then_some(parent)
        };
        std::iter::successors(next(&pid), next).take(32)
    }
}

pub fn plan(processes: &[Process], settings: &Settings, game: u32) -> Plan {
    let tree = Tree(processes.iter().map(|p| (p.pid, p)).collect());
    let above_game: Vec<u32> = tree.above(game).collect();
    let is = |app: &AppSound, pid: u32| {
        let process = tree.0.get(&pid);
        process.is_some_and(|p| p.exe.eq_ignore_ascii_case(&app.exe))
    };
    // The game counts as its own sound even when that sound is turned off.
    // Leaving it out must also leave out anything recorded through it.
    let in_game = |pid| pid == game || tree.above(pid).any(|above| above == game);
    let allowed = |pid| !in_game(pid) && !above_game.contains(&pid);
    let chosen: Vec<&AppSound> = settings.recorded_apps().collect();
    // An app that is turned off must not be heard through the one above it.
    let mut holds_muted: HashMap<u32, &str> = HashMap::new();
    for app in settings.apps.iter().filter(|app| !app.enabled) {
        for process in processes.iter().filter(|p| is(app, p.pid)) {
            holds_muted.extend(
                tree.above(process.pid)
                    .map(|above| (above, app.exe.as_str())),
            );
        }
    }
    let recorded = |pid| {
        allowed(pid) && !holds_muted.contains_key(&pid) && chosen.iter().any(|app| is(app, pid))
    };
    let mut plan = Plan::default();
    for app in &settings.apps {
        let mut status = AppStatus::NotRunning;
        if !chosen.contains(&app) {
            status = AppStatus::Idle;
        } else {
            // With several copies, show the one that says the most.
            for process in processes.iter().filter(|p| is(app, p.pid)) {
                let pid = process.pid;
                // The outermost recorded process above this one covers it.
                let outer = tree.above(pid).filter(|&above| recorded(above)).last();
                let found = if above_game.contains(&pid) {
                    AppStatus::HoldsGame
                } else if in_game(pid) {
                    AppStatus::InGame
                } else if let Some(muted) = holds_muted.get(&pid) {
                    plan.blocked.push(AppId {
                        exe: app.exe.clone(),
                        pid,
                    });
                    AppStatus::HoldsApp((*muted).to_owned())
                } else if let Some(outer) = outer {
                    let exe = &tree.0[&outer].exe;
                    if exe.eq_ignore_ascii_case(&app.exe) {
                        // One of the app's own helpers. Its first process counts.
                        continue;
                    }
                    plan.shared.push((outer, app.exe.clone()));
                    AppStatus::InApp(exe.clone())
                } else if plan.targets.len() == MAX_CAPTURES {
                    AppStatus::Unavailable("Too many copies of these apps are open".into())
                } else {
                    plan.targets.push(AppId {
                        exe: app.exe.clone(),
                        pid,
                    });
                    AppStatus::Live
                };
                if rank(&found) > rank(&status) {
                    status = found;
                }
            }
        }
        plan.status.push((app.exe.clone(), status));
    }
    plan
}

fn rank(status: &AppStatus) -> u8 {
    match status {
        AppStatus::Idle | AppStatus::NotRunning => 0,
        AppStatus::InGame => 1,
        AppStatus::HoldsGame => 2,
        AppStatus::HoldsApp(_) => 3,
        AppStatus::Unavailable(_) => 4,
        AppStatus::InApp(_) => 5,
        AppStatus::Live => 6,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reclip_core::Audio;

    fn processes(list: &[(u32, u32, &str)]) -> Vec<Process> {
        list.iter()
            .map(|&(pid, parent, exe)| Process {
                pid,
                parent,
                exe: exe.into(),
            })
            .collect()
    }

    fn settings(apps: &[&str]) -> Settings {
        Settings {
            apps: apps.iter().map(|&exe| AppSound::new(exe)).collect(),
            ..Default::default()
        }
    }

    fn pids(plan: &Plan) -> Vec<u32> {
        plan.targets.iter().map(|t| t.pid).collect()
    }

    fn status(plan: Plan) -> Vec<AppStatus> {
        plan.status.into_iter().map(|(_, status)| status).collect()
    }

    const GAME: u32 = 50;

    #[test]
    fn records_each_running_copy_once_through_its_first_process() {
        let list = processes(&[
            (10, 4, "explorer.exe"),
            (20, 999, "Discord.exe"),
            (21, 20, "discord.exe"),
            (22, 21, "Discord.exe"),
            (30, 10, "Discord.exe"),
            (GAME, 10, "game.exe"),
        ]);
        let result = plan(&list, &settings(&["Discord.exe", "Spotify.exe"]), GAME);
        assert_eq!(pids(&result), [20, 30]);
        assert_eq!(status(result), [AppStatus::Live, AppStatus::NotRunning]);
    }

    #[test]
    fn a_launcher_never_brings_the_game_along() {
        let list = processes(&[
            (5, 1, "steam.exe"),
            (6, 5, "steamwebhelper.exe"),
            (GAME, 5, "game.exe"),
            (51, GAME, "overlay.exe"),
        ]);
        let mut choice = settings(&["steam.exe", "steamwebhelper.exe", "overlay.exe"]);
        for game_sound in [true, false] {
            choice.game_sound = game_sound;
            let result = plan(&list, &choice, GAME);
            // Voice chat in the launcher's own helper is still available.
            assert_eq!(pids(&result), [6]);
            assert_eq!(
                status(result),
                [AppStatus::HoldsGame, AppStatus::Live, AppStatus::InGame]
            );
        }
    }

    #[test]
    fn nested_choices_are_covered_by_the_outer_app() {
        let list = processes(&[
            (5, 1, "steam.exe"),
            (6, 5, "steamwebhelper.exe"),
            (GAME, 1, "game.exe"),
        ]);
        let result = plan(&list, &settings(&["steamwebhelper.exe", "steam.exe"]), GAME);
        assert_eq!(pids(&result), [5]);
        assert_eq!(result.shared, [(5, "steamwebhelper.exe".to_owned())]);
        assert_eq!(
            status(result),
            [AppStatus::InApp("steam.exe".into()), AppStatus::Live]
        );
    }

    #[test]
    fn an_app_that_is_turned_off_is_not_heard_through_the_one_that_started_it() {
        let list = processes(&[
            (5, 1, "steam.exe"),
            (6, 5, "steamwebhelper.exe"),
            (7, 6, "steamwebhelper.exe"),
            (20, 1, "Discord.exe"),
            (21, 20, "chrome.exe"),
            (30, 1, "Discord.exe"),
            (GAME, 1, "game.exe"),
        ]);
        let names = [
            "steam.exe",
            "steamwebhelper.exe",
            "Discord.exe",
            "chrome.exe",
        ];
        let mut choice = settings(&names);
        assert_eq!(pids(&plan(&list, &choice, GAME)), [5, 20, 30]);
        // The chat goes quiet with everything above it. Other copies go on.
        choice.apps[1].enabled = false;
        choice.apps[3].enabled = false;
        let result = plan(&list, &choice, GAME);
        assert_eq!(pids(&result), [30]);
        let blocked: Vec<_> = result.blocked.iter().map(|id| id.pid).collect();
        assert_eq!(blocked, [5, 20]);
        assert!(result.shared.is_empty());
        assert_eq!(
            status(result),
            [
                AppStatus::HoldsApp("steamwebhelper.exe".into()),
                AppStatus::Idle,
                AppStatus::Live,
                AppStatus::Idle
            ]
        );
        // With only the outer app turned off, the inner one stands alone.
        choice.apps[0].enabled = false;
        choice.apps[1].enabled = true;
        assert_eq!(pids(&plan(&list, &choice, GAME)), [6, 30]);
    }

    #[test]
    fn parts_of_windows_are_recognized() {
        assert!(part_of_windows("Explorer.EXE") && !part_of_windows("Discord.exe"));
    }

    #[test]
    fn nothing_is_recorded_for_other_sources_disabled_apps_or_the_game_itself() {
        let list = processes(&[(20, 1, "Discord.exe"), (GAME, 1, "game.exe")]);
        let mut choice = settings(&["Discord.exe", "game.exe"]);
        assert_eq!(pids(&plan(&list, &choice, GAME)), [20]);
        assert_eq!(status(plan(&list, &choice, GAME))[1], AppStatus::InGame);
        choice.apps[0].enabled = false;
        assert!(plan(&list, &choice, GAME).targets.is_empty());
        choice.apps[0].enabled = true;
        for audio in [Audio::System, Audio::Off] {
            choice.audio = audio;
            let result = plan(&list, &choice, GAME);
            assert!(result.targets.is_empty());
            assert_eq!(status(result), [AppStatus::Idle, AppStatus::Idle]);
        }
    }

    #[test]
    fn reused_process_ids_cannot_loop_forever_and_captures_are_limited() {
        let mut list = processes(&[(20, 21, "Discord.exe"), (21, 20, "helper.exe")]);
        // Each one appears to be above the other. Neither reaches the game.
        list.extend(processes(&[(GAME, GAME, "game.exe")]));
        let result = plan(&list, &settings(&["Discord.exe"]), GAME);
        assert!(result.targets.len() <= 1);
        let many: Vec<_> = (100..150).map(|pid| (pid, 1, "Tab.exe")).collect();
        let result = plan(&processes(&many), &settings(&["Tab.exe"]), GAME);
        assert_eq!(result.targets.len(), MAX_CAPTURES);
        // An app that gets no capture must not look recorded.
        let mut list = processes(&many);
        list.push(processes(&[(20, 1, "Discord.exe")]).remove(0));
        let result = plan(&list, &settings(&["Tab.exe", "Discord.exe"]), GAME);
        assert!(matches!(
            status(result)[..],
            [AppStatus::Live, AppStatus::Unavailable(_)]
        ));
    }
}
