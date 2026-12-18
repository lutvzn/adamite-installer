//! Game controllers, and which other controls there are, for interfaces without GTK.

// shortcut: a copy of adamite-keyboard's gamepad.rs on threads, because that one needs GTK. Move it there
// if an interface without GTK stays.

use std::collections::HashSet;
use std::ffi::c_ulong;
use std::fs::File;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::{env, fs, thread};

// From linux/input-event-codes.h.
const KEY: u16 = 1;
const AXIS: u16 = 3;
const A: u16 = 0x130;
const TRIGGER: u16 = 0x138;

/// A button, by its name on an Xbox controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Up,
    Left,
    Down,
    Right,
    Lt,
    Rt,
    Lb,
    Rb,
    X,
    Y,
    A,
    B,
    View,
    Menu,
    /// None of them: one was let go.
    Released,
}

pub enum Event {
    Press(Button),
    /// The first one came, or the last one went.
    Connected(bool),
}

/// `struct input_event`: 16 bytes of time, then the type, the code and the value.
const EVENT: usize = 24;

struct Pad {
    /// The axes of the left and right trigger. Some controllers have buttons for them instead.
    triggers: Option<[u16; 2]>,
    down: [bool; 2],
    /// Sony's controllers name these two by their place, and the others by the letter on them.
    swapped: bool,
    /// The lowest and highest value of the left stick, sideways and up and down.
    range: Option<[(i32, i32); 2]>,
    /// Where the left stick is, from -1 to 1, and the direction that counts as.
    stick: [f64; 2],
    tilt: Button,
}

impl Pad {
    /// Knows a controller by what the kernel says about it in /sys.
    fn new(keys: &str, axes: &str, vendor: &str) -> Option<Self> {
        let axis = |code| has(axes, code);
        has(keys, A).then(|| Self {
            triggers: match () {
                () if has(keys, TRIGGER) => None,
                // The gas and the brake, over Bluetooth. Then 2 and 5 are the right stick.
                () if axis(9) && axis(10) => Some([10, 9]),
                () if axis(2) && axis(5) && axis(3) => Some([2, 5]),
                () => None,
            },
            down: [false; 2],
            swapped: vendor.trim() == "054c",
            range: None,
            stick: [0.0; 2],
            tilt: Button::Released,
        })
    }

    /// The left stick as a D-pad. It has to go far to count, and stays that way until it's nearly back.
    fn tilt(&mut self, axis: usize, value: i32) -> Option<Button> {
        let (low, high) = self.range?[axis];
        let (low, high) = (f64::from(low), f64::from(high));
        self.stick[axis] = (2.0 * f64::from(value) - low - high) / (high - low);
        let [x, y] = self.stick;
        let far = match self.tilt {
            Button::Up => -y,
            Button::Left => -x,
            Button::Down => y,
            Button::Right => x,
            _ => 0.0,
        };
        if far > 0.4 {
            return None;
        }
        let new = match () {
            () if x.abs().max(y.abs()) < 0.6 => Button::Released,
            () if x.abs() > y.abs() && x < 0.0 => Button::Left,
            () if x.abs() > y.abs() => Button::Right,
            () if y < 0.0 => Button::Up,
            () => Button::Down,
        };
        let changed = new != self.tilt;
        self.tilt = new;
        changed.then_some(new)
    }

    fn press(&mut self, kind: u16, code: u16, value: i32) -> Option<Button> {
        if kind == AXIS
            && let Some(i) = self
                .triggers
                .and_then(|t| t.iter().position(|a| *a == code))
        {
            // Full is 255 for some and 1023 or more for others. It has to come back a bit before the next press.
            let down = value > if self.down[i] { 50 } else { 100 };
            let changed = down != self.down[i];
            self.down[i] = down;
            return changed.then_some(match (down, i) {
                (false, _) => Button::Released,
                (true, 0) => Button::Lt,
                (true, _) => Button::Rt,
            });
        }
        if kind == AXIS && code < 2 {
            return self.tilt(code.into(), value);
        }
        Some(match (kind, code, value) {
            (AXIS, 0x11, -1) | (KEY, 0x220, 1) => Button::Up,
            (AXIS, 0x10, -1) | (KEY, 0x222, 1) => Button::Left,
            (AXIS, 0x11, 1) | (KEY, 0x221, 1) => Button::Down,
            (AXIS, 0x10, 1) | (KEY, 0x223, 1) => Button::Right,
            (KEY, TRIGGER, 1) => Button::Lt,
            (KEY, 0x139, 1) => Button::Rt,
            (KEY, 0x136, 1) => Button::Lb,
            (KEY, 0x137, 1) => Button::Rb,
            (KEY, 0x133 | 0x134, 1) if (code == 0x134) != self.swapped => Button::Y,
            (KEY, 0x133 | 0x134, 1) => Button::X,
            (KEY, 0x13a, 1) => Button::View,
            (KEY, 0x13b, 1) => Button::Menu,
            (KEY, A, 1) => Button::A,
            (KEY, 0x131, 1) => Button::B,
            (AXIS, 0x10 | 0x11, 0) | (KEY, _, 0) => Button::Released,
            _ => return None,
        })
    }
}

unsafe extern "C" {
    fn ioctl(fd: i32, request: c_ulong, ...) -> i32;
}

/// The lowest and highest value of the left stick, which only the kernel knows. Every controller differs.
fn range(device: &File) -> Option<[(i32, i32); 2]> {
    let axis = |axis: c_ulong| {
        // `struct input_absinfo`: the value, the lowest, the highest, and three more.
        let mut info = [0_i32; 6];
        // SAFETY: EVIOCGABS writes these 24 bytes, and the file is open.
        let done = unsafe { ioctl(device.as_raw_fd(), 0x8018_4540 + axis, info.as_mut_ptr()) };
        (done >= 0 && info[1] < info[2]).then_some((info[1], info[2]))
    };
    Some([axis(0)?, axis(1)?])
}

/// Whether a list of codes from /sys has this one. It's in hexadecimal words of 64 bits, the last one first.
fn has(codes: &str, code: u16) -> bool {
    let word = codes.split_whitespace().rev().nth(usize::from(code / 64));
    word.and_then(|w| u64::from_str_radix(w, 16).ok())
        .is_some_and(|w| w >> (code % 64) & 1 == 1)
}

/// Whether our console is showing, and not a text login.
fn on_screen() -> bool {
    let Ok(ours) = env::var("XDG_VTNR") else {
        return true;
    };
    let shown = fs::read_to_string("/sys/class/tty/tty0/active");
    shown.is_ok_and(|tty| tty.trim() == format!("tty{ours}"))
}

/// What the kernel says about every input device: its name and a way to read more.
fn devices() -> impl Iterator<Item = (String, impl Fn(&str) -> String)> {
    let all = fs::read_dir("/sys/class/input").into_iter().flatten();
    all.flatten().filter_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        name.starts_with("event").then(|| {
            let folder = entry.path().join("device");
            (name, move |file: &str| {
                fs::read_to_string(folder.join(file)).unwrap_or_default()
            })
        })
    })
}

/// Whether there's a touchscreen, and a keyboard with letters.
pub fn touch_and_keyboard() -> (bool, bool) {
    let mut found = (false, false);
    for (_, read) in devices() {
        let keys = read("capabilities/key");
        // INPUT_PROP_DIRECT with BTN_TOUCH, and the A with the space bar.
        found.0 |= has(&read("properties"), 1) && has(&keys, 0x14a);
        found.1 |= has(&keys, 30) && has(&keys, 57);
    }
    found
}

/// Calls `send` from other threads for every button, and when controllers come and go.
pub fn watch(send: impl Fn(Event) + Clone + Send + 'static) {
    let open = Arc::new(Mutex::new(HashSet::new()));
    let count = Arc::new(AtomicUsize::new(0));
    thread::spawn(move || {
        loop {
            for (name, read) in devices() {
                let keys = read("capabilities/key");
                let axes = read("capabilities/abs");
                let Some(mut pad) = Pad::new(&keys, &axes, &read("id/vendor")) else {
                    continue;
                };
                // It isn't allowed yet if it was just connected. This runs again once it is.
                if open.lock().unwrap().contains(&name) {
                    continue;
                }
                let Ok(mut device) = File::open(Path::new("/dev/input").join(&name)) else {
                    continue;
                };
                open.lock().unwrap().insert(name.clone());
                pad.range = range(&device);
                count.fetch_add(1, Ordering::SeqCst);
                send(Event::Connected(true));
                let (open, count, send) = (open.clone(), count.clone(), send.clone());
                thread::spawn(move || {
                    let mut events = [0; EVENT * 32];
                    while let Ok(read @ 1..) = device.read(&mut events) {
                        for e in events[..read].as_chunks::<EVENT>().0 {
                            let half = |i| u16::from_ne_bytes([e[i], e[i + 1]]);
                            let value = i32::from_ne_bytes([e[20], e[21], e[22], e[23]]);
                            if let Some(pressed) = pad.press(half(16), half(18), value)
                                && (pressed == Button::Released || on_screen())
                            {
                                send(Event::Press(pressed));
                            }
                        }
                    }
                    // It was unplugged.
                    send(Event::Press(Button::Released));
                    send(Event::Connected(count.fetch_sub(1, Ordering::SeqCst) > 1));
                    open.lock().unwrap().remove(&name);
                });
            }
            thread::sleep(Duration::from_secs(2));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    // As the kernel lists them for an Xbox 360 controller, which the ROG Ally's also says it is.
    const XBOX: (&str, &str) = ("7cdb000000000000 0 0 0 0", "3003f");

    fn pressed(mut pad: Pad, events: &[(u16, u16, i32)]) -> Vec<Button> {
        let pressed = events.iter().filter_map(|(k, c, v)| pad.press(*k, *c, *v));
        pressed.collect()
    }

    #[test]
    fn buttons_triggers_and_stick() {
        let mut pad = Pad::new(XBOX.0, XBOX.1, "045e\n").unwrap();
        pad.range = Some([(-32768, 32767); 2]);
        let events = [
            (AXIS, 0x11, -1),
            (AXIS, 0x11, 0),
            (AXIS, 2, 255),
            (AXIS, 2, 90),
            (AXIS, 2, 0),
            (KEY, A, 1),
            (KEY, A, 0),
            (KEY, 0x134, 1),
            (AXIS, 0, 12000),
            (AXIS, 0, 30000),
            (AXIS, 0, 20000),
            (AXIS, 0, 0),
        ];
        use Button::{Lt, Released, Right, Up, Y};
        let expected = [
            Up,
            Released,
            Lt,
            Released,
            Button::A,
            Released,
            Y,
            Right,
            Released,
        ];
        assert_eq!(pressed(pad, &events), expected);
    }

    #[test]
    fn sony_and_keyboards() {
        let sony = Pad::new("7fdb000000000000 0 0 0 0", "3003f", "054c\n").unwrap();
        let events = [(KEY, 0x133, 1), (KEY, 0x134, 1)];
        assert_eq!(pressed(sony, &events), [Button::Y, Button::X]);
        let keyboard = "1000000000007 ff9f207ac14057ff febeffdfffefffff fffffffffffffffe";
        assert!(Pad::new(keyboard, "0", "0001").is_none());
        assert!(has(keyboard, 30) && has(keyboard, 57) && !has(XBOX.0, 30));
    }
}
