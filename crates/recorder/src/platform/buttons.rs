//! Mouse and controller shortcuts. Windows can't register these buttons, so
//! read them about 60 times a second, and only while there is something to save
//! or record. Nothing is hooked or blocked. The game still sees every press.
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    thread,
    time::Duration,
};

use reclip_core::{Bind, Modifiers, MouseButton, Trigger, pads::Pads};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

use crate::Input;

const POLL: Duration = Duration::from_millis(16);
const BUTTONS: [(MouseButton, u16); 3] = [
    (MouseButton::Middle, VK_MBUTTON),
    (MouseButton::Back, VK_XBUTTON1),
    (MouseButton::Forward, VK_XBUTTON2),
];

/// Stops reading when dropped.
pub struct Buttons {
    pub binds: Vec<Bind>,
    stop: Arc<AtomicBool>,
}

impl Drop for Buttons {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Buttons {
    pub fn watch(binds: Vec<Bind>, tx: Sender<Input>) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (signal, list) = (stop.clone(), binds.clone());
        thread::Builder::new()
            .name("buttons".into())
            .spawn(move || {
                let has = |kind: fn(&Trigger) -> bool| list.iter().any(|s| kind(&s.trigger));
                let mouse = has(|t| matches!(t, Trigger::Mouse(..)));
                let mut pads = has(|t| matches!(t, Trigger::Pad(_))).then(Pads::default);
                // A button that is already down belongs to something else.
                let mut presses = Presses::new(&list, &Held::read(mouse, pads.as_mut()));
                loop {
                    thread::sleep(POLL);
                    if signal.load(Ordering::Acquire) {
                        return;
                    }
                    let held = Held::read(mouse, pads.as_mut());
                    if let Some(bind) = presses.update(&list, &held)
                        && tx.send(Input::Command(bind.action.command())).is_err()
                    {
                        return;
                    }
                }
            })?;
        Ok(Self { binds, stop })
    }
}

#[derive(Clone, Default)]
struct Held {
    /// Down now, or pressed and released since the last read.
    mouse: Vec<MouseButton>,
    mods: Modifiers,
    pads: [u16; 4],
}

impl Held {
    fn read(mouse: bool, pads: Option<&mut Pads>) -> Self {
        // SAFETY: These calls only read the state of one key.
        let state = |key: u16| unsafe { GetAsyncKeyState(i32::from(key)) };
        let mut held = Self::default();
        if mouse {
            for (button, key) in BUTTONS {
                if state(key) != 0 {
                    held.mouse.push(button);
                }
            }
            held.mods = Modifiers {
                ctrl: state(VK_CONTROL) < 0,
                alt: state(VK_MENU) < 0,
                shift: state(VK_SHIFT) < 0,
            };
        }
        if let Some(pads) = pads {
            held.pads = pads.held();
        }
        held
    }

    fn includes(&self, trigger: &Trigger) -> bool {
        match trigger {
            Trigger::Mouse(button, mods) => {
                // Sprinting or crouching must not stop a save.
                self.mouse.contains(button)
                    && (!mods.ctrl || self.mods.ctrl)
                    && (!mods.alt || self.mods.alt)
                    && (!mods.shift || self.mods.shift)
            }
            // All of the buttons on the same controller.
            Trigger::Pad(buttons) => self.pads.iter().any(|pad| pad & buttons == *buttons),
            Trigger::Key(..) => false,
        }
    }
}

struct Presses {
    down: Vec<bool>,
    mouse: Vec<MouseButton>,
}

impl Presses {
    fn new(list: &[Bind], held: &Held) -> Self {
        Self {
            down: list.iter().map(|s| held.includes(&s.trigger)).collect(),
            mouse: held.mouse.clone(),
        }
    }

    /// At most one action for each press, from the shortcut that asks for the
    /// most held keys.
    fn update(&mut self, list: &[Bind], held: &Held) -> Option<Bind> {
        let before = std::mem::replace(self, Self::new(list, held));
        list.iter()
            .zip(before.down.iter().zip(&self.down))
            .filter(|(shortcut, (before_down, down))| {
                **down
                    && !**before_down
                    // Pressing Ctrl after the button is not a new press.
                    && !matches!(shortcut.trigger, Trigger::Mouse(button, _)
                        if before.mouse.contains(&button))
            })
            .map(|(shortcut, _)| *shortcut)
            .max_by_key(|shortcut| match shortcut.trigger {
                Trigger::Mouse(_, m) => u32::from(m.ctrl) + u32::from(m.alt) + u32::from(m.shift),
                Trigger::Pad(buttons) => buttons.count_ones(),
                Trigger::Key(..) => 0,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reclip_core::Action;

    fn list(entries: &[(&str, Option<u32>)]) -> Vec<Bind> {
        entries
            .iter()
            .map(|(text, seconds)| Bind {
                trigger: text.parse().unwrap(),
                action: Action::Save(*seconds),
            })
            .collect()
    }

    fn mouse(button: MouseButton, mods: Modifiers) -> Held {
        Held {
            mouse: vec![button],
            mods,
            ..Default::default()
        }
    }

    #[test]
    fn one_press_saves_once_even_when_held() {
        let list = list(&[("Mouse 4", None), ("Ctrl+Mouse 4", Some(30))]);
        let (up, plain) = (Held::default(), Modifiers::default());
        let ctrl = Modifiers {
            ctrl: true,
            shift: true,
            ..plain
        };
        // Already down when the replay became available.
        let mut presses = Presses::new(&list, &mouse(MouseButton::Back, plain));
        let mut press = |held: &Held| presses.update(&list, held).map(|b| b.action);
        assert_eq!(press(&mouse(MouseButton::Back, plain)), None);
        assert_eq!(press(&up), None);
        assert_eq!(
            press(&mouse(MouseButton::Back, plain)),
            Some(Action::Save(None))
        );
        assert_eq!(press(&mouse(MouseButton::Back, plain)), None);
        // Adding or releasing Ctrl during that press changes nothing.
        assert_eq!(press(&mouse(MouseButton::Back, ctrl)), None);
        assert_eq!(press(&up), None);
        // The more specific shortcut wins. Shift is just the player running.
        assert_eq!(
            press(&mouse(MouseButton::Back, ctrl)),
            Some(Action::Save(Some(30)))
        );
        assert_eq!(press(&mouse(MouseButton::Back, plain)), None);
        assert_eq!(press(&mouse(MouseButton::Forward, plain)), None);
    }

    #[test]
    fn controller_buttons_must_be_held_together_on_one_controller() {
        let list = list(&[("Pad View+RB", None)]);
        let mut presses = Presses::new(&list, &Held::default());
        let mut press = |pads| {
            let held = Held {
                pads,
                ..Default::default()
            };
            presses.update(&list, &held).is_some()
        };
        assert!(!press([0x0020, 0x0200, 0, 0]));
        assert!(!press([0, 0x0200, 0, 0]));
        assert!(press([0, 0x0220, 0, 0]));
        // Other buttons join in without saving again.
        assert!(!press([0, 0x1220, 0, 0]));
        assert!(!press([0, 0x0020, 0, 0]));
        assert!(press([0, 0x1220, 0, 0]));
    }
}
