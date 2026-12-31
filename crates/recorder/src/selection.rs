//! Keep an active game across alt-tab. Switching between known games follows
//! the foreground game. An explicit manual selection always wins until closed.
use reclip_core::{GameWindow, Settings};

#[derive(Default)]
pub struct Desktop {
    pub windows: Vec<GameWindow>,
    /// Open on another virtual desktop. Only a window picked by hand waits
    /// there. The picker and automatic detection leave these out.
    pub elsewhere: Vec<GameWindow>,
    /// Handles with no picture to record, including the ones elsewhere.
    pub minimized: Vec<u64>,
    pub foreground: u64,
}

pub fn same(a: &GameWindow, b: &GameWindow) -> bool {
    (a.hwnd, a.pid) == (b.hwnd, b.pid) && a.exe.eq_ignore_ascii_case(&b.exe)
}

pub fn label(window: &GameWindow) -> String {
    reclip_core::game_label(&window.exe).to_owned()
}

impl Desktop {
    pub fn find(&self, window: &GameWindow) -> Option<&GameWindow> {
        self.windows
            .iter()
            .chain(&self.elsewhere)
            .find(|w| same(w, window))
    }

    pub fn choose<'a>(
        &'a self,
        settings: &Settings,
        paused: bool,
        manual: Option<&GameWindow>,
        current: Option<&GameWindow>,
    ) -> Option<&'a GameWindow> {
        if paused {
            return None;
        }
        if let Some(manual) = manual {
            return self.find(manual);
        }
        if !settings.auto {
            return None;
        }
        let listed = reclip_core::game_lookup(&settings.games);
        let known = |w: &&GameWindow| listed(&w.exe);
        let mut candidates = self.windows.iter().filter(known);
        let mut visible = candidates
            .clone()
            .filter(|w| !self.minimized.contains(&w.hwnd));
        visible
            .clone()
            .find(|w| w.hwnd == self.foreground)
            .or_else(|| current.and_then(|target| visible.clone().find(|w| same(target, w))))
            .or_else(|| visible.next())
            .or_else(|| candidates.next())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_chooses_the_running_build() {
        let desktop = Desktop {
            windows: vec![
                window(1, "FiveM.exe"),
                window(2, "FiveM_b3258_GTAProcess.exe"),
            ],
            ..Default::default()
        };
        let settings = Settings::default();
        let chosen = desktop.choose(&settings, false, None, None).unwrap();
        assert_eq!((chosen.hwnd, label(chosen).as_str()), (2, "FiveM"));
    }

    fn window(hwnd: u64, exe: &str) -> GameWindow {
        GameWindow {
            hwnd,
            pid: hwnd as u32 + 10,
            title: format!("window {hwnd}"),
            exe: exe.into(),
        }
    }

    #[test]
    fn filenames_use_stable_game_names_and_never_private_window_titles() {
        assert_eq!(label(&window(1, "Cs2.Exe")), "Counter-Strike 2");
        assert_eq!(label(&window(1, "New game.EXE")), "New game");
    }

    #[test]
    fn manual_resume_requires_the_same_process_and_window_even_with_auto_off() {
        let selected = window(7, "custom.exe");
        let settings = Settings {
            auto: false,
            ..Settings::default()
        };
        let mut desktop = Desktop {
            windows: vec![selected.clone()],
            ..Default::default()
        };
        assert!(
            desktop
                .choose(&settings, true, Some(&selected), None)
                .is_none()
        );
        assert_eq!(
            desktop.choose(&settings, false, Some(&selected), None),
            Some(&selected)
        );
        desktop.windows[0].pid += 1;
        assert!(
            desktop
                .choose(&settings, false, Some(&selected), None)
                .is_none()
        );
    }

    #[test]
    fn only_a_pinned_window_waits_on_another_virtual_desktop() {
        let game = window(2, "cs2.exe");
        let desktop = Desktop {
            elsewhere: vec![game.clone()],
            minimized: vec![game.hwnd],
            ..Default::default()
        };
        let settings = Settings::default();
        assert_eq!(
            desktop.choose(&settings, false, Some(&game), None),
            Some(&game)
        );
        assert!(
            desktop
                .choose(&settings, false, None, Some(&game))
                .is_none()
        );
    }

    #[test]
    fn exact_matching_alt_tab_and_manual_priority() {
        let other = window(1, "not-cs2.exe");
        let a = window(2, "CS2.EXE");
        let b = window(3, "RocketLeague.exe");
        let mut desktop = Desktop {
            foreground: 1,
            minimized: Vec::new(),
            elsewhere: Vec::new(),
            windows: vec![other.clone(), a.clone(), b.clone()],
        };
        let mut pref = Settings::default();
        assert_eq!(desktop.choose(&pref, false, None, None), Some(&a));
        assert_eq!(desktop.choose(&pref, false, None, Some(&b)), Some(&b));
        desktop.foreground = 2;
        assert_eq!(desktop.choose(&pref, false, None, Some(&b)), Some(&a));
        assert_eq!(
            desktop.choose(&pref, false, Some(&other), Some(&b)),
            Some(&other)
        );
        assert!(desktop.choose(&pref, true, Some(&other), None).is_none());
        desktop.minimized.push(a.hwnd);
        assert_eq!(desktop.choose(&pref, false, None, Some(&a)), Some(&b));
        assert_eq!(desktop.choose(&pref, false, Some(&a), None), Some(&a));
        desktop.minimized.push(b.hwnd);
        assert_eq!(desktop.choose(&pref, false, None, None), Some(&a));
        pref.auto = false;
        assert!(desktop.choose(&pref, false, None, Some(&a)).is_none());
        assert_eq!(desktop.choose(&pref, false, Some(&b), None), Some(&b));
        desktop.windows[2].pid += 1;
        assert!(desktop.find(&b).is_none());
    }
}
