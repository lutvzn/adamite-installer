//! What QML sees of the model: one object, with everything there is to draw as JSON.

use std::collections::HashMap;
use std::pin::Pin;

use adamite_installer::icons;
use adamite_installer::keys::{COLUMNS, Shift, What};
use adamite_installer::model::{
    Act, Effect, Field, Id, Key, Line, List, Model, NetIcon, Segment, Slider,
};
use adamite_installer::words::{
    CONTROLS, ENCRYPT, INTRO, KEEP_KEY, KEY_SAVED, KINDS, NO_DISK, NO_WIFI, NOTHING_YET, OFFLINE,
    Page, REMEMBER_WIFI, WAIT, done_words, operation_title,
};
use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;
use serde_json::{Value, json};

#[cxx_qt::bridge]
pub mod qobject {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;
    }

    #[auto_cxx_name]
    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        #[qproperty(QString, ui)]
        type App = super::AppRust;

        /// What the touch keyboard typed.
        #[qsignal]
        fn typed(self: Pin<&mut App>, letter: QString);
        #[qsignal]
        fn swapped(self: Pin<&mut App>, letter: QString);
        #[qsignal]
        fn erased(self: Pin<&mut App>);
        #[qsignal]
        fn text_set(self: Pin<&mut App>, field: QString, text: QString);
        #[qsignal]
        fn announced(self: Pin<&mut App>, words: QString, now: bool);

        /// Words and pictures that never change.
        #[qinvokable]
        fn fixed(self: &App) -> QString;
        #[qinvokable]
        fn rows(self: &App, list: &QString) -> QString;
        #[qinvokable]
        fn bar(self: &App, width: f64) -> QString;
        #[qinvokable]
        fn text(self: &App, field: &QString) -> QString;

        #[qinvokable]
        fn press(self: Pin<&mut App>, id: &QString);
        #[qinvokable]
        fn press_row(self: Pin<&mut App>, list: &QString, row: i32);
        #[qinvokable]
        fn press_field(self: Pin<&mut App>, field: &QString, touch: bool);
        #[qinvokable]
        fn edit(self: Pin<&mut App>, field: &QString, text: &QString);
        #[qinvokable]
        fn key(self: Pin<&mut App>, key: &QString, down: bool) -> bool;
        #[qinvokable]
        fn slide(self: Pin<&mut App>, room: bool, at: f64);
        #[qinvokable]
        fn hold(self: Pin<&mut App>, down: bool);
        #[qinvokable]
        fn touch_key(self: Pin<&mut App>, key: i32, twice: bool);
        #[qinvokable]
        fn slide_key(self: Pin<&mut App>, by: i32);
        #[qinvokable]
        fn release_key(self: Pin<&mut App>, key: i32);
    }

    impl cxx_qt::Threading for App {}
    impl cxx_qt::Initialize for App {}
}

#[derive(Default)]
pub struct AppRust {
    ui: QString,
    model: Option<Model>,
    /// The rows QML has, and how often they changed.
    lists: HashMap<&'static str, (Vec<Line>, usize)>,
}

fn field(name: &QString) -> Option<Field> {
    let name = name.to_string();
    Field::ALL.into_iter().find(|f| format!("{f:?}") == name)
}

fn list(name: &str) -> Option<List> {
    List::ALL.into_iter().find(|l| format!("{l:?}") == name)
}

impl cxx_qt::Initialize for qobject::App {
    fn initialize(mut self: Pin<&mut Self>) {
        let thread = self.qt_thread();
        let model = Model::new(move || {
            // Fails only when the window is already gone.
            let _ = thread.queue(|mut app| {
                let model = app.as_mut().rust_mut().get_mut().model.as_mut();
                if model.is_some_and(Model::poll) {
                    app.refresh();
                }
            });
        });
        self.as_mut().rust_mut().model = Some(model);
        self.refresh();
    }
}

impl qobject::App {
    fn model(&self) -> &Model {
        self.model.as_ref().expect("it's made with the object")
    }

    /// Does something with the model, then tells QML what's new.
    fn then<T>(mut self: Pin<&mut Self>, act: impl FnOnce(&mut Model) -> T) -> Option<T> {
        let done = self.as_mut().rust_mut().get_mut().model.as_mut().map(act);
        self.refresh();
        done
    }

    fn refresh(mut self: Pin<&mut Self>) {
        let mut rust = self.as_mut().rust_mut();
        let AppRust { model, lists, .. } = &mut *rust;
        let Some(model) = model else {
            return;
        };
        let effects = model.effects();
        let texts: Vec<QString> = (effects.iter())
            .map(|effect| match effect {
                Effect::Set(field) => QString::from(model.text(*field)),
                _ => QString::default(),
            })
            .collect();
        let ui = QString::from(&draw(model, lists).to_string());
        for (effect, text) in effects.into_iter().zip(texts) {
            let letter = |c: char| QString::from(&c.to_string());
            match effect {
                Effect::Type(c) => self.as_mut().typed(letter(c)),
                Effect::Swap(_, c) => self.as_mut().swapped(letter(c)),
                Effect::Backspace => self.as_mut().erased(),
                Effect::Set(field) => {
                    let field = QString::from(&format!("{field:?}"));
                    self.as_mut().text_set(field, text);
                }
                Effect::Announce(words, now) => {
                    self.as_mut().announced(QString::from(&words), now);
                }
            }
        }
        // Does nothing if it's the same.
        self.set_ui(ui);
    }

    fn fixed(&self) -> QString {
        let icons: serde_json::Map<String, Value> = (icons::ALL.iter())
            .map(|(name, path)| ((*name).into(), (*path).into()))
            .collect();
        let fields: serde_json::Map<String, Value> = (Field::ALL.iter())
            .map(|f| {
                let about = json!({"label": f.label(), "secret": f.is_secret()});
                (format!("{f:?}"), about)
            })
            .collect();
        let acts = Act::ROWS.map(|row| {
            let acts = row
                .iter()
                .map(|act| json!({"id": Id::Act(*act).name(), "label": act.label()}));
            acts.collect::<Vec<_>>()
        });
        let fixed = json!({
            "icons": icons, "fields": fields, "acts": acts,
            "kinds": KINDS.map(|k| k.0),
            "controls": CONTROLS,
            "intro": INTRO, "wait": WAIT, "keepKey": KEEP_KEY,
            "nothingYet": NOTHING_YET, "noWifi": NO_WIFI, "noDisk": NO_DISK,
            "offline": OFFLINE, "encrypt": ENCRYPT,
            "rememberWifi": REMEMBER_WIFI, "keySaved": KEY_SAVED,
        });
        QString::from(&fixed.to_string())
    }

    fn rows(&self, name: &QString) -> QString {
        let name = name.to_string();
        let lines = self.lists.get(name.as_str()).map_or(&[][..], |l| &l.0);
        let line = |l: &Line| {
            json!({
                "title": l.title, "about": l.about, "color": l.color.map(color),
                "signal": l.signal, "secured": l.secured, "connected": l.connected,
            })
        };
        let lines: Vec<Value> = lines.iter().map(line).collect();
        QString::from(&Value::from(lines).to_string())
    }

    /// The pieces of the bar on this page.
    fn bar(&self, width: f64) -> QString {
        let model = self.model();
        let pieces = if model.page == Page::Size {
            let scale = |p: Segment| Segment {
                start: p.start * width,
                size: p.size * width,
                ..p
            };
            model.room_bar().map(scale).to_vec()
        } else {
            model.parts_bar(width)
        };
        let piece = |p: &Segment| json!({"start": p.start, "size": p.size, "color": color(p.color), "chosen": p.chosen});
        let pieces: Vec<Value> = pieces.iter().map(piece).collect();
        QString::from(&Value::from(pieces).to_string())
    }

    fn text(&self, name: &QString) -> QString {
        field(name).map_or(QString::default(), |f| QString::from(self.model().text(f)))
    }

    fn press(self: Pin<&mut Self>, id: &QString) {
        let id = id.to_string();
        self.then(|m| {
            if let Some(id) = m.find(&id) {
                m.press(id);
            }
        });
    }

    fn press_row(self: Pin<&mut Self>, name: &QString, row: i32) {
        if let (Some(list), Ok(row)) = (list(&name.to_string()), usize::try_from(row)) {
            self.then(|m| m.press_row(list, row));
        }
    }

    fn press_field(self: Pin<&mut Self>, name: &QString, touch: bool) {
        if let Some(field) = field(name) {
            self.then(|m| m.press_field(field, touch));
        }
    }

    fn edit(self: Pin<&mut Self>, name: &QString, text: &QString) {
        if let Some(field) = field(name) {
            self.then(|m| m.edit(field, &text.to_string()));
        }
    }

    /// False if the text field should have it.
    fn key(self: Pin<&mut Self>, key: &QString, down: bool) -> bool {
        let key = match key.to_string().as_str() {
            "Up" => Key::Up,
            "Down" => Key::Down,
            "Left" => Key::Left,
            "Right" => Key::Right,
            "Tab" => Key::Tab,
            "BackTab" => Key::BackTab,
            "Enter" => Key::Enter,
            "Space" => Key::Space,
            "Escape" => Key::Escape,
            _ => return false,
        };
        self.then(|m| m.key(key, down)).unwrap_or(false)
    }

    fn slide(self: Pin<&mut Self>, room: bool, at: f64) {
        let slider = if room { Slider::Room } else { Slider::Card };
        self.then(|m| m.slide(slider, at));
    }

    fn hold(self: Pin<&mut Self>, down: bool) {
        self.then(|m| m.hold(down));
    }

    fn touch_key(self: Pin<&mut Self>, key: i32, twice: bool) {
        self.then(|m| m.touch_key(key as usize, twice));
    }

    fn slide_key(self: Pin<&mut Self>, by: i32) {
        self.then(|m| m.slide_key(by));
    }

    fn release_key(self: Pin<&mut Self>, key: i32) {
        self.then(|m| m.release_key(key as usize));
    }
}

/// As QML writes colors: #AARRGGBB.
fn color([r, g, b, a]: [f64; 4]) -> String {
    let [a, r, g, b] = [a, r, g, b].map(|part| (part * 255.0).round() as u8);
    format!("#{a:02x}{r:02x}{g:02x}{b:02x}")
}

fn draw(m: &Model, lists: &mut HashMap<&'static str, (Vec<Line>, usize)>) -> Value {
    let on_page: &[(&'static str, List)] = match m.page {
        Page::Network => &[("Wifi", List::Wifi)],
        Page::Keyboard => &[("Layout", List::Layout), ("Variant", List::Variant)],
        Page::TimeZone => &[("Region", List::Region), ("City", List::City)],
        Page::Disk => &[("Disk", List::Disk)],
        Page::Space => &[("Locked", List::Locked), ("Space", List::Space)],
        Page::Partitions => &[("Parts", List::Parts)],
        _ => &[],
    };
    let mut shown = serde_json::Map::new();
    for (name, list) in on_page {
        let lines = m.lines(*list);
        let (old, changes) = lists.entry(name).or_default();
        if *old != lines {
            *old = lines;
            *changes += 1;
        }
        let chosen = m.chosen(*list).map_or(-1, |i| i as i64);
        let about = json!({
            "changes": changes, "count": old.len(), "chosen": chosen, "at": m.at(*list),
            "label": list.label(),
        });
        shown.insert((*name).into(), about);
    }
    let usable: Vec<String> = m.rows().into_iter().flatten().map(Id::name).collect();
    let export = || {
        json!({
            "shown": m.shows(Id::SaveExport), "label": m.export_label(),
            "prompt": if m.export_prompt { m.export_warning() } else { "" },
            "note": m.export_note,
        })
    };
    let mut ui = json!({
        "page": m.page.name(), "title": operation_title(m.page, m.how()), "about": m.page.about(),
        "progress": m.progress(), "battery": m.battery_label(),
        "focus": m.focus().name(), "ring": m.ring, "pad": m.has_pad, "power": m.power_menu,
        "shows": {
            "Back": m.shows(Id::Back), "Next": m.shows(Id::Next),
            "Keyboard": m.shows(Id::Keyboard), "Power": m.shows(Id::Power),
        },
        "usable": usable, "lists": shown, "typing": m.keys_open,
    });
    let more = match m.page {
        Page::Welcome => json!({
            "there": [m.has_touch, m.has_pad, m.has_keyboard], "problems": m.problems(),
        }),
        Page::Network => {
            let (icon, title, about) = m.network();
            let icon = match icon {
                NetIcon::Online => "on",
                NetIcon::Offline => "off",
                NetIcon::Joining => "joining",
                NetIcon::Warning => "warning",
            };
            let secured = m.joinable().map(|w| w.secured);
            json!({"net": {
                "icon": icon, "title": title, "about": about,
                "join": m.join_label(), "secured": secured,
            }})
        }
        Page::Disk => json!({"noDisks": m.has_no_disks()}),
        Page::Space => json!({"note": m.space_note, "unlock": m.unlock_label}),
        Page::Partitions => json!({
            "note": m.part_note, "partHome": m.selected_home(),
            // So that the bar is drawn again.
            "bar": m.parts_bar(1000.0).iter().map(|p| p.start + p.size).collect::<Vec<_>>(),
            "card": m.card.as_ref().map(|c| json!({
                "title": c.title, "new": c.is_new(), "kind": c.kind, "size": c.size(),
                "handle": m.handle(Slider::Card),
            })),
        }),
        Page::Size => {
            let (left, right) = m.room_labels();
            json!({"left": left, "right": right, "handle": m.handle(Slider::Room),
                "fillsRight": m.fills_right(Slider::Room)})
        }
        Page::User => json!({
            "message": m.message, "showPassword": m.show_password, "ownIds": m.own_ids,
        }),
        Page::Confirm => json!({
            "warnings": m.warnings(), "summary": m.summary(), "start": m.start_label(),
            "offline": m.offline, "encrypt": m.encrypt, "holding": m.holding,
            "canOffline": m.shows(Id::Offline), "canEncrypt": m.shows(Id::Encrypt),
            "canRemember": m.shows(Id::RememberWifi), "remember": m.remember_wifi,
        }),
        Page::Installing => json!({
            "doing": m.doing,
            "download": m.download.as_ref().map(|(at, text)| json!({"at": at, "text": text})),
        }),
        Page::Done => json!({
            "recovery": m.recovery, "keySaved": m.key_saved,
            "done": done_words(m.how()), "export": export(),
        }),
        Page::Keyboard | Page::TimeZone => json!({}),
        Page::Failed => json!({"failure": m.failure, "log": m.log, "export": export()}),
    };
    let keys = m.keys_open.then(|| {
        let here = m.keys.here().filter(|_| m.has_pad && m.ring);
        let keys = m.keys.keys();
        let face = |(i, key): (usize, &adamite_installer::keys::Key)| {
            let (label, icon) = match key.what {
                What::Char(c) => (c.to_string(), ""),
                What::Space => (String::new(), ""),
                What::Backspace => (String::new(), "backspace"),
                What::Enter => (String::new(), "enter"),
                What::Shift if m.keys.shift == Shift::Locked => (String::new(), "shift-lock"),
                What::Shift => (String::new(), "shift"),
                What::Page if m.keys.is_symbols() => ("abc".into(), ""),
                What::Page => ("123".into(), ""),
            };
            let name = match key.what {
                What::Char(c) => c.to_string(),
                what => format!("{what:?}"),
            };
            json!({
                "label": label, "icon": icon, "name": name,
                "column": key.column, "row": key.row, "width": key.width,
                "plain": matches!(key.what, What::Char(_) | What::Space),
                "on": m.key_down == Some(i)
                    || key.what == What::Shift && m.keys.shift != Shift::Off,
                "here": here == Some(*key),
            })
        };
        let accents = m.accents.as_ref().map(|a| {
            let key = keys[a.key];
            json!({
                "chars": a.chars, "now": a.now, "row": key.row,
                // On the right half they go to the left, with the letter itself last.
                "toLeft": key.column >= COLUMNS / 2,
                "column": if key.column >= COLUMNS / 2 { key.column + key.width } else { key.column },
            })
        });
        let faces: Vec<Value> = keys.iter().enumerate().map(face).collect();
        json!({"faces": faces, "accents": accents, "columns": COLUMNS})
    });
    if let (Some(ui), Value::Object(mut more)) = (ui.as_object_mut(), more) {
        more.insert("keys".into(), keys.unwrap_or(Value::Null));
        ui.append(&mut more);
    }
    ui
}
