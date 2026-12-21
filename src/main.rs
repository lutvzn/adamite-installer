//! The installer's window, drawn with Rune. Its state and actions are in model.rs.

use std::borrow::Cow;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{LazyLock, OnceLock};

use adamite_installer::icons;
use adamite_installer::keys::{COLUMNS, Shift, What};
use adamite_installer::model::{
    Act, Effect, Field, Id, Key, Line, List, Model, NetIcon, Segment, Slider,
};
use adamite_installer::words::{
    CONTROLS, ENCRYPT, HOLD, INTRO, KEEP_KEY, KEY_SAVED, KINDS, NO_DISK, NO_WIFI, NOTHING_YET,
    OFFLINE, Page, REMEMBER_WIFI, WAIT, done_words, operation_title,
};
use rune::tok::TextStyle;
use rune::{
    Anim, App, AppSpec, CloseResponse, Color, CpuFirst, Curve, Cx, Easing, Edge, El, GridTrack,
    GrowthSpec, Icon, Image, ImageCache, KeyEvent, LiveRegion, LoopSpec, OwnedIcon, Phase,
    ScrollSpec, SurfaceFit, TextEdit, TouchPhase, Transition, Tx, Waker, col, el, icon, row, text,
    text_input,
};

static BACKGROUND: LazyLock<Color> = LazyLock::new(|| Color::srgb(0x121716));
static TEXT: LazyLock<Color> = LazyLock::new(|| Color::srgb(0xdde4e2));
static DIM: LazyLock<Color> = LazyLock::new(|| Color::srgba(0xdde4e299));
static CARD: LazyLock<Color> = LazyLock::new(|| Color::srgb(0x1e2524));
static ACCENT: LazyLock<Color> = LazyLock::new(|| Color::srgb(0x40e0d0));
static CHOSEN: LazyLock<Color> = LazyLock::new(|| Color::srgba(0x40e0d040));
static BUTTON: LazyLock<Color> = LazyLock::new(|| Color::srgba(0xffffff1a));
static LINE: LazyLock<Color> = LazyLock::new(|| Color::srgba(0xffffff12));
static DANGER: LazyLock<Color> = LazyLock::new(|| Color::srgb(0x9f2b2b));
static HELD: LazyLock<Color> = LazyLock::new(|| Color::srgba(0xff938c59));
static WHITE: LazyLock<Color> = LazyLock::new(|| Color::srgb(0xffffff));

/// The text's size, 13 points as in style.css.
const SIZE: f32 = 17.0;
/// The finger has to move this far to the next letter above a held key.
const ACCENT_WIDTH: f32 = 48.0;

static WAKER: OnceLock<Waker> = OnceLock::new();

struct Ui {
    model: Model,
    edits: [TextEdit; Field::ALL.len()],
    icons: HashMap<&'static str, OwnedIcon>,
    wordmark: Option<Image>,
    /// What Rune was last told to focus, and which row to show.
    shown: Option<(Page, Id, usize, bool)>,
    last_touch_shift: Option<f64>,
}

fn main() {
    let spec = AppSpec::new("Install Adamite", (1280.0, 800.0), start, view);
    let spec = AppSpec {
        setup: Some(|ui: &mut Ui, waker: Waker| {
            let images = ImageCache::new(waker.clone());
            let png: &[u8] = include_bytes!("../data/adamite-wordmark.png");
            ui.wordmark = Some(images.load(png));
            let _ = WAKER.set(waker);
            // Something may have been found before there was a window.
            wake();
        }),
        poll: Some(|ui, _, tx| {
            let changed = ui.model.poll();
            if changed {
                sync(ui, tx);
            }
            changed
        }),
        ..spec
    };
    App::new(spec)
        .app_id("adamite-installer")
        .maximized(true)
        // Smooth enough without the graphics card, which takes more time and memory.
        .cpu_first(CpuFirst::Only)
        // Only restarting or turning off ends this, not a shortcut such as Alt+F4.
        .on_close_request(|_, _| CloseResponse::Defer)
        .on_focus(|ui, focused, tx| {
            if !focused {
                ui.model.cancel_confirmation();
                sync(ui, tx);
            }
        })
        .on_key_capture(|ui, event, tx| key(ui, event, true, tx))
        .on_key_up_capture(|ui, event, tx| key(ui, event, false, tx))
        .run();
}

fn wake() {
    if let Some(waker) = WAKER.get() {
        waker();
    }
}

fn start() -> Ui {
    let model = Model::new(wake);
    let edits = Field::ALL.map(|field| {
        let mut edit = TextEdit::new(model.text(field));
        edit.set_secure(field.is_secret());
        edit
    });
    let icons = icons::ALL.map(|(name, path)| {
        let svg = format!(
            r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="{path}"/></svg>"#
        );
        let icon = Icon::from_restricted_svg(name, &svg);
        (name, icon.expect("the icon is an SVG path"))
    });
    Ui {
        model,
        edits,
        icons: icons.into(),
        wordmark: None,
        shown: None,
        last_touch_shift: None,
    }
}

/// Does what the model wants from the window, after anything that could change it.
fn sync(ui: &mut Ui, tx: &mut Tx) {
    for effect in ui.model.effects() {
        match effect {
            Effect::Set(field) => {
                ui.edits[field as usize].replace_text(ui.model.text(field));
            }
            Effect::Announce(words, now) => {
                let how = if now {
                    LiveRegion::Assertive
                } else {
                    LiveRegion::Polite
                };
                tx.announce(words, how);
            }
            Effect::Type(c) => type_in(ui, 0, Some(c)),
            Effect::Swap(_, c) => type_in(ui, 1, Some(c)),
            Effect::Backspace => type_in(ui, 1, None),
        }
    }
    for field in Field::ALL {
        let reveal = ui.model.show_password && matches!(field, Field::Password | Field::Repeated);
        let hidden = field.is_secret() && !reveal;
        let edit = &mut ui.edits[field as usize];
        if edit.is_secure() != hidden {
            edit.set_secure(hidden);
        }
    }
    let m = &ui.model;
    let focus = m.focus();
    let row = match focus {
        Id::List(list) => m.at(list),
        _ => 0,
    };
    // The touch keyboard takes away room, which can hide what has the focus.
    let now = (m.page, focus, row, m.keys_open);
    if ui.shown == Some(now) {
        return;
    }
    let opened = ui.shown.is_none_or(|shown| shown.0 != m.page);
    ui.shown = Some(now);
    if opened {
        tx.instant();
    }
    // The ring is drawn here, because it also shows for a controller.
    tx.focus_when_shown(focus.name(), false);
    match focus {
        Id::List(list) if opened => tx.scroll_center(row_key(list, row)),
        Id::List(list) => tx.scroll_into_view(row_key(list, row)),
        _ => tx.scroll_into_view(focus.name()),
    }
}

/// What the touch keyboard typed: deletes letters before the caret, then adds one.
fn type_in(ui: &mut Ui, delete: usize, add: Option<char>) {
    let Id::Field(field) = ui.model.focus() else {
        return;
    };
    let edit = &mut ui.edits[field as usize];
    let (start, end) = edit.range();
    if start == end && delete > 0 {
        let before = edit.text[..start].char_indices().next_back();
        edit.set_selection(before.map_or(0, |(i, _)| i), end);
    }
    let mut letter = [0; 4];
    edit.insert(add.map_or("", |c| c.encode_utf8(&mut letter)));
    ui.model.edit(field, &ui.edits[field as usize].text);
}

fn key(ui: &mut Ui, event: &KeyEvent, down: bool, tx: &mut Tx) -> bool {
    let key = match &event.key {
        rune::Key::Up => Key::Up,
        rune::Key::Down => Key::Down,
        rune::Key::Left => Key::Left,
        rune::Key::Right => Key::Right,
        rune::Key::Tab if event.mods.shift => Key::BackTab,
        rune::Key::Tab => Key::Tab,
        rune::Key::Enter => Key::Enter,
        rune::Key::Escape => Key::Escape,
        rune::Key::Text(text) if text == " " => Key::Space,
        _ => return false,
    };
    let held = ui.model.holding;
    if down && matches!(key, Key::Enter | Key::Space) && tx.key_repeat() {
        return !(key == Key::Space && matches!(ui.model.focus(), Id::Field(_)));
    }
    let used = ui.model.key(key, down);
    sync(ui, tx);
    // Rune only draws again after a key that was used, and letting go empties the button.
    used || held != ui.model.holding
}

/// A handler that does something with the model.
fn then(act: impl Fn(&mut Model) + 'static) -> impl Fn(&mut Ui, &mut Tx) + 'static {
    move |ui, tx| {
        act(&mut ui.model);
        sync(ui, tx);
    }
}

// The pieces.

fn style(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight)
}

fn words(label: impl Into<String>, size: f32, weight: f32, color: Color) -> El {
    text(label.into())
        .font(style(size, weight))
        .color(color)
        .wrap()
}

fn plain(label: impl Into<String>) -> El {
    words(label, SIZE, 400.0, *TEXT)
}

fn dim(label: impl Into<String>) -> El {
    words(label, SIZE, 400.0, *DIM)
}

fn heading(label: impl Into<String>) -> El {
    words(label, SIZE, 700.0, *TEXT)
}

fn warning(label: impl Into<String>) -> El {
    col()
        .w_full()
        .px(14.0)
        .py(10.0)
        .radius(12.0)
        .fill(Color::srgb(0x4a3a12))
        .child(words(label, SIZE, 400.0, Color::srgb(0xffe9b0)))
}

fn card() -> El {
    col().w_full().radius(14.0).fill(*CARD)
}

/// Two lines that take the room in the middle of a row.
fn two(title: impl Into<String>, about: impl Into<String>) -> El {
    let about = about.into();
    col()
        .grow(1.0)
        .shrink()
        .gap(2.0)
        .child(heading(title))
        .children((!about.is_empty()).then(|| dim(about)))
}

#[derive(Clone, Copy, PartialEq)]
enum Look {
    Plain,
    Main,
}

impl Ui {
    fn icon(&self, name: &str, size: f32, color: Color) -> El {
        icon(&self.icons[name], size).color(color)
    }

    /// Where the focus is has to be clear from a sofa.
    fn ring(&self, id: Id, part: El, radius: f32) -> El {
        let shows = self.model.ring && self.model.focus() == id;
        part.children(shows.then(|| {
            el().key("ring")
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .radius(radius)
                .border(3.0, *WHITE)
                .transition(Transition::none())
        }))
    }

    fn control(&self, id: Id, label: &str, radius: f32) -> El {
        let can = self.model.can(id);
        let part = row()
            .key(id.name())
            .center()
            .radius(radius)
            .role("button")
            .label(label)
            .focusable(can)
            .focus_ring(0.0, 0.0, Color::TRANSPARENT)
            .disabled(!can)
            .opacity(if can { 1.0 } else { 0.4 })
            .on_press(then(move |m| m.press(id)));
        self.ring(id, part, radius)
    }

    fn button(&self, id: Id, label: &str, look: Look) -> El {
        let (fill, color) = match look {
            Look::Plain => (*BUTTON, *TEXT),
            Look::Main => (*ACCENT, *BACKGROUND),
        };
        self.control(id, label, 14.0)
            .min_h(46.0)
            .min_w(46.0)
            .px(18.0)
            .py(6.0)
            .gap(10.0)
            .fill(fill)
            .press(fill.alpha(0.6))
            .child(words(label, SIZE, 700.0, color).shrink())
    }

    /// One of the bar's buttons, with a picture of the controller's button that presses it.
    fn bar_button(&self, id: Id, label: &str, look: Look, badge: Option<&str>) -> Option<El> {
        if !self.model.shows(id) {
            return None;
        }
        let color = if look == Look::Main {
            *BACKGROUND
        } else {
            *TEXT
        };
        let badge = badge.filter(|_| self.model.has_pad);
        let button = self.button(id, label, look).min_w(132.0);
        Some(button.children(badge.map(|b| self.badge(b, color))))
    }

    fn badge(&self, name: &str, color: Color) -> El {
        let face = if name == "menu" {
            self.icon("menu", 14.0, color)
        } else {
            words(name, 13.0, 700.0, color)
        };
        row()
            .center()
            .size(24.0, 24.0)
            .radius(12.0)
            .border(2.0, color)
            .child(face)
    }

    fn check(&self, id: Id, label: &str, on: bool) -> Option<El> {
        if !self.model.shows(id) {
            return None;
        }
        let tick = self.icon("check", 18.0, *BACKGROUND);
        let box_ = row().center().size(24.0, 24.0).radius(7.0);
        let box_ = if on {
            box_.fill(*ACCENT).child(tick)
        } else {
            box_.border(2.0, *DIM)
        };
        let check = self.control(id, label, 10.0).role("checkbox").checked(on);
        Some(
            check
                .w_full()
                .justify_start()
                .min_h(46.0)
                .px(8.0)
                .py(6.0)
                .gap(12.0)
                .child(box_)
                .child(plain(label).grow(1.0).shrink()),
        )
    }

    fn field(&self, field: Field, placeholder: &str) -> El {
        let id = Id::Field(field);
        let focused = self.model.focus() == id;
        let input = text_input(&self.edits[field as usize], style(SIZE, 400.0))
            .key(id.name())
            .single_line()
            .grow(1.0)
            .shrink()
            .color(*TEXT)
            .caret_color(*ACCENT)
            .placeholder(placeholder, *DIM)
            .label(field.label())
            .on_edit(move |ui: &mut Ui| &mut ui.edits[field as usize])
            .on_input_change(move |ui: &mut Ui, tx: &mut Tx| {
                let Ui { model, edits, .. } = ui;
                model.edit(field, &edits[field as usize].text);
                sync(ui, tx);
            })
            .on_input_press(move |ui: &mut Ui, press, tx| {
                ui.model.press_field(field, press.touch());
                sync(ui, tx);
                false
            });
        row()
            .grow(1.0)
            .shrink()
            .items_center()
            .h(46.0)
            .px(12.0)
            .radius(10.0)
            .fill(*BUTTON)
            .border(if focused { 3.0 } else { 0.0 }, *WHITE)
            .child(input)
    }

    /// A list, which scrolls unless it's `whole`. Long ones only have the rows that show.
    fn list(&self, list: List, whole: bool) -> El {
        let m = &self.model;
        let lines = Rc::new(m.lines(list));
        let focused = m.ring && m.focus() == Id::List(list);
        let (chosen, at) = (m.chosen(list), m.at(list));
        let rows = col()
            .key(Id::List(list).name())
            .w_full()
            .role("listbox")
            .label(list.label())
            .focusable(!lines.is_empty())
            .focus_ring(0.0, 0.0, Color::TRANSPARENT);
        let count = lines.len();
        let build = move |ui: &Ui, i: usize| {
            let part = ui.line(&lines[i]).fill(if chosen == Some(i) {
                *CHOSEN
            } else {
                Color::TRANSPARENT
            });
            part.key(row_key(list, i))
                .role("option")
                .label(format!("{}. {}", lines[i].title, lines[i].about))
                .checked(chosen == Some(i))
                .border(if focused && at == i { 3.0 } else { 0.0 }, *WHITE)
                .on_press(then(move |m| m.press_row(list, i)))
        };
        if whole {
            return rows.children((0..count).map(|i| build(self, i)));
        }
        let rows = rows.growth(GrowthSpec::default()).virtual_rows(
            count,
            48.0,
            move |_: &Ui, i| Cow::Owned(row_key(list, i)),
            build,
        );
        // At least a few rows, and the page scrolls if there's no room for them.
        col()
            .key(format!("{list:?}-scroll"))
            .w_full()
            .grow(1.0)
            .flex_basis(170.0)
            .min_h(0.0)
            .radius(14.0)
            .clip_rounded(14.0)
            .fill(*CARD)
            .scroll(ScrollSpec::default())
            .child(rows)
    }

    fn line(&self, line: &Line) -> El {
        let tall = !line.about.is_empty();
        let color = line
            .color
            .map(|color| el().size(14.0, 14.0).radius(4.0).fill(rgba(color)));
        let signal = line
            .signal
            .map(|n| self.icon(&format!("wifi-{n}"), 24.0, *TEXT));
        row()
            .w_full()
            .min_h(48.0)
            .px(14.0)
            .py(if tall { 12.0 } else { 4.0 })
            .gap(14.0)
            .radius(10.0)
            .items_center()
            .children(color)
            .children(signal)
            .child(if tall {
                two(&line.title, &line.about)
            } else {
                plain(&line.title).grow(1.0).shrink()
            })
            .children(line.secured.then(|| self.icon("lock", 18.0, *DIM)))
            .children(line.connected.then(|| self.icon("check", 20.0, *ACCENT)))
    }

    fn slider(&self, slider: Slider, words: String) -> El {
        let id = Id::Slider(slider);
        let at = self.model.handle(slider) as f32;
        let handle = row()
            .center()
            .absolute_frac(at, 0.0)
            .w(0.0)
            .h_full()
            .child(el().size(28.0, 28.0).radius(14.0).fill(*WHITE));
        let track = |from: f32, width: f32, color| {
            el().absolute_frac(from, 20.0 / 46.0)
                .w_frac(width)
                .h(6.0)
                .radius(3.0)
                .fill(color)
        };
        let part = el()
            .key(id.name())
            .grow(1.0)
            .h(46.0)
            .role("slider")
            .label("Size")
            .description(words)
            .range_value(f64::from(at) * 100.0, 0.0, 100.0)
            .focusable(true)
            .focus_ring(0.0, 0.0, Color::TRANSPARENT)
            .child(track(0.0, 1.0, *BUTTON))
            .child(if self.model.fills_right(slider) {
                track(at, 1.0 - at, *ACCENT)
            } else {
                track(0.0, at, *ACCENT)
            })
            .child(handle)
            .touch_drags_at_once()
            .on_drag(move |ui: &mut Ui, drag, tx| {
                ui.model.slide(slider, f64::from(drag.x / drag.w));
                tx.instant();
                sync(ui, tx);
            });
        self.ring(id, part, 14.0)
    }
}

fn row_key(list: List, row: usize) -> String {
    format!("{list:?}-{row}")
}

fn rgba([r, g, b, a]: [f64; 4]) -> Color {
    let byte = |part: f64| (part * 255.0).round() as u32;
    Color::srgba(byte(r) << 24 | byte(g) << 16 | byte(b) << 8 | byte(a))
}

/// Pieces next to each other, in pixels.
fn bar(pieces: &[Segment], radius: f32) -> El {
    let piece = |(i, p): (usize, &Segment)| {
        el().key(format!("piece-{i}"))
            .absolute(p.start as f32 + 1.0, 0.0)
            .size((p.size as f32 - 2.0).max(0.0), 44.0)
            .fill(rgba(p.color))
            .border(if p.chosen { 3.0 } else { 0.0 }, *WHITE)
    };
    el().w_full()
        .h(44.0)
        .clip_rounded(radius)
        .children(pieces.iter().enumerate().map(piece))
}

// The pages.

fn view(ui: &Ui, cx: &mut Cx<Ui>) -> El {
    let m = &ui.model;
    let (width, height) = cx.window_size();
    let title = col()
        .grow(1.0)
        .shrink()
        .items_center()
        .child(
            words(operation_title(m.page, m.how()), 22.0, 700.0, *TEXT)
                .truncate()
                .role("heading"),
        )
        .children(Some(m.progress()).filter(|p| !p.is_empty()).map(dim));
    let power = m.shows(Id::Power).then(|| {
        ui.control(Id::Power, "Power", 16.0)
            .h(54.0)
            .px(14.0)
            .gap(8.0)
            .fill(*BUTTON)
            .child(words("Power", 20.0, 700.0, *TEXT))
            .child(ui.icon("power", 24.0, *TEXT))
    });
    let typing = m.keys_open;
    let keyboard = ui
        .bar_button(Id::Keyboard, "Keyboard", Look::Plain, typing.then_some("B"))
        .map(|b| if typing { b.fill(*CHOSEN) } else { b });
    let bar = row()
        .w_full()
        .min_h(70.0)
        .px(14.0)
        .gap(12.0)
        .items_center()
        .children(ui.bar_button(Id::Back, "Back", Look::Plain, (!typing).then_some("B")))
        .child(title)
        .children(keyboard)
        .children(ui.bar_button(Id::Next, "Next", Look::Main, Some("menu")))
        .children(power);
    let footer = Some(m.battery_label()).filter(|b| !b.is_empty()).map(|b| {
        let footer = row().w_full().min_h(62.0).px(14.0).items_center();
        footer.child(dim(b))
    });
    let about = m.page.about();
    let inner = (width.min(900.0) - 36.0).max(0.0);
    let page = col()
        .key(m.page.name())
        .w_full()
        .max_w(900.0)
        .self_center()
        .grow(1.0)
        .px(18.0)
        .pt(6.0)
        .pb(14.0)
        .gap(12.0)
        .children((!about.is_empty()).then(|| plain(about)))
        .children(ui.page(inner));
    let scroll = col()
        .key("page")
        .w_full()
        .grow(1.0)
        .h(0.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(page);
    // On a large screen everything stays together, instead of the buttons going to the corners.
    let middle = col()
        .w_full()
        .max_w(1100.0)
        .max_h(760.0)
        .grow(1.0)
        .h(0.0)
        .min_h(0.0)
        .child(bar)
        .child(scroll)
        .children(footer);
    let screen = col()
        .w_full()
        .grow(1.0)
        .h(0.0)
        .min_h(0.0)
        .center()
        .child(middle);
    col()
        .size(width, height)
        .fill(*BACKGROUND)
        .child(screen)
        .children(m.keys_open.then(|| ui.keyboard(width, height)))
        .children(m.power_menu.then(|| ui.power()))
}

impl Ui {
    fn page(&self, width: f32) -> Vec<El> {
        let m = &self.model;
        let pair = |key, a, b| row().key(key).w_full().gap(18.0).child(a).child(b);
        match m.page {
            Page::Welcome => self.welcome(),
            Page::Network => self.network(),
            Page::Keyboard => vec![self.lists(List::Layout, List::Variant)],
            Page::TimeZone => vec![self.lists(List::Region, List::City)],
            Page::Disk => {
                let mut parts: Vec<El> = m
                    .has_no_disks()
                    .then(|| plain(NO_DISK))
                    .into_iter()
                    .collect();
                parts.push(self.list(List::Disk, false));
                parts
            }
            Page::Space => {
                let mut parts = Vec::new();
                if !m.space_note.is_empty() {
                    parts.push(dim(&m.space_note));
                }
                if m.len(List::Locked) > 0 {
                    parts.push(words("Encrypted partitions", SIZE, 700.0, *DIM));
                    parts.push(self.list(List::Locked, true));
                }
                if m.chosen(List::Locked).is_some() {
                    let unlock = self.button(Id::Unlock, "Unlock", Look::Main);
                    parts.push(self.ask(&m.unlock_label, Some(Field::Unlock), unlock));
                }
                parts.push(self.list(List::Space, false));
                parts
            }
            Page::Partitions => self.parts(width),
            Page::Size => {
                let pieces = m.room_bar().map(|p| Segment {
                    start: p.start * f64::from(width),
                    size: p.size * f64::from(width),
                    ..p
                });
                let (left, right) = m.room_labels();
                let labels = row()
                    .w_full()
                    .justify_between()
                    .gap(18.0)
                    .child(words(&left, 20.0, 700.0, *TEXT))
                    .child(words(&right, 20.0, 700.0, *TEXT));
                let slider = self.slider(Slider::Room, format!("{left}, {right}"));
                vec![bar(&pieces, 0.0), labels, row().w_full().child(slider)]
            }
            Page::User => {
                let field = |field: Field| {
                    col()
                        .grow(1.0)
                        .w(0.0)
                        .gap(2.0)
                        .child(plain(field.label()))
                        .child(row().w_full().child(self.field(field, "")))
                };
                let show = self.check(Id::ShowPassword, "Show the password", m.show_password);
                let show = col().grow(1.0).w(0.0).justify_end().children(show);
                let mut parts = Vec::new();
                if !m.message.is_empty() {
                    parts.push(warning(m.message).key("message"));
                }
                parts.extend([
                    pair("names", field(Field::FullName), field(Field::Name)),
                    pair("passwords", field(Field::Password), field(Field::Repeated)),
                    pair("device", field(Field::Hostname), show),
                ]);
                parts.extend(self.check(Id::OwnIds, "Choose the user and group ID", m.own_ids));
                if m.own_ids {
                    parts.push(pair("ids", field(Field::Uid), field(Field::Gid)));
                }
                parts
            }
            Page::Confirm => self.confirm(),
            Page::Installing => {
                let fill = el().h_full().radius(4.0).fill(*ACCENT);
                let track = el()
                    .w_full()
                    .h(8.0)
                    .clip_rounded(4.0)
                    .fill(*BUTTON)
                    .role("progressbar");
                let track = match &m.download {
                    Some((at, text)) => track
                        .label(text.as_str())
                        .range_value(at * 100.0, 0.0, 100.0)
                        .child(fill.w_frac(*at as f32)),
                    None => track.label(m.doing.as_str()).child(
                        fill.w_frac(0.3)
                            .looping(LoopSpec::slide(2.0, [-1.0, 0.0], [3.4, 0.0])),
                    ),
                };
                vec![
                    col()
                        .w_full()
                        .grow(1.0)
                        .justify_center()
                        .gap(24.0)
                        .child(words(&m.doing, 18.0, 700.0, *TEXT))
                        .child(track)
                        .children(m.download.as_ref().map(|(_, text)| plain(text)))
                        .child(plain(WAIT)),
                ]
            }
            Page::Done => {
                let key = (!m.recovery.is_empty()).then(|| {
                    card()
                        .px(16.0)
                        .py(14.0)
                        .gap(8.0)
                        .child(heading("Your recovery key"))
                        .child(
                            text(m.recovery.clone())
                                .font(style(20.0, 700.0).mono())
                                .color(*TEXT)
                                .wrap()
                                .selectable(true),
                        )
                        .child(plain(KEEP_KEY))
                });
                vec![
                    col()
                        .w_full()
                        .grow(1.0)
                        .justify_center()
                        .items_center()
                        .gap(24.0)
                        .child(plain(done_words(m.how())))
                        .children(key)
                        .children(self.export_controls())
                        .children(self.check(Id::KeySaved, KEY_SAVED, m.key_saved))
                        .child(
                            self.button(Id::Restart, "Restart", Look::Main)
                                .min_w(260.0)
                                .min_h(64.0),
                        ),
                ]
            }
            Page::Failed => vec![
                warning(&m.failure),
                self.export_controls().unwrap_or_else(el),
                row()
                    .w_full()
                    .center()
                    .gap(12.0)
                    .child(self.button(Id::Again, "Try again", Look::Main))
                    .child(self.button(Id::Change, "Change something", Look::Plain))
                    .child(self.button(Id::TurnOff, "Turn off", Look::Plain)),
                col()
                    .key("log")
                    .w_full()
                    .h(0.0)
                    .grow(1.0)
                    .min_h(160.0)
                    .scroll(ScrollSpec::stick_bottom())
                    .child(
                        text(m.log.clone())
                            .font(style(13.0, 400.0).mono())
                            .color(*TEXT)
                            .wrap()
                            .selectable(true),
                    ),
            ],
        }
    }

    fn export_controls(&self) -> Option<El> {
        let m = &self.model;
        if !m.export_prompt && !m.shows(Id::SaveExport) {
            return None;
        }
        let buttons = row().center().gap(12.0);
        let controls = col().w_full().gap(8.0);
        let note = (!m.export_note.is_empty()).then(|| plain(&m.export_note));
        let controls = if m.export_prompt {
            controls
                .child(warning(m.export_warning()))
                .children(note)
                .child(
                    buttons
                        .child(self.button(Id::CancelExport, "Cancel", Look::Plain))
                        .child(self.button(Id::ConfirmExport, "Save to USB", Look::Main)),
                )
        } else {
            controls
                .child(buttons.child(self.button(Id::SaveExport, m.export_label(), Look::Plain)))
                .children(note)
        };
        Some(controls)
    }

    fn lists(&self, first: List, second: List) -> El {
        let side = |list| {
            col()
                .grow(1.0)
                .w(0.0)
                .h_full()
                .child(self.list(list, false))
        };
        row()
            .w_full()
            .h(0.0)
            .grow(1.0)
            .min_h(170.0)
            .gap(18.0)
            .child(side(first))
            .child(side(second))
    }

    /// Asks for a password, with a button next to it.
    fn ask(&self, label: &str, field: Option<Field>, button: El) -> El {
        card()
            .px(16.0)
            .py(14.0)
            .gap(8.0)
            .child(heading(label))
            .child(
                row()
                    .w_full()
                    .gap(12.0)
                    .children(field.map(|f| self.field(f, f.label())))
                    .child(button),
            )
    }

    fn welcome(&self) -> Vec<El> {
        let m = &self.model;
        let picture = self.wordmark.as_ref().map(|image| {
            el().self_center()
                .size(280.0, 78.0)
                .role("image")
                .label("Adamite")
                .pixels_fit(image.pixels(), SurfaceFit::Fit)
        });
        let there = [m.has_touch, m.has_pad, m.has_keyboard];
        let controls = CONTROLS.iter().zip(there).enumerate();
        let controls = controls.flat_map(|(i, ([name, how], there))| {
            let tick = row().center().size(28.0, 28.0).radius(14.0);
            let tick = if there {
                tick.fill(*ACCENT)
                    .child(self.icon("check", 18.0, *BACKGROUND))
            } else {
                tick.border(2.0, *BUTTON)
            };
            // What isn't there is faint. Reading that takes more than color.
            let missing = (!there).then(|| dim("Not connected"));
            let part = row()
                .w_full()
                .px(16.0)
                .py(12.0)
                .gap(14.0)
                .items_center()
                .child(tick)
                .child(two(*name, *how).opacity(if there { 1.0 } else { 0.6 }))
                .children(missing);
            let line = (i > 0).then(|| el().w_full().h(1.0).fill(*LINE));
            line.into_iter().chain([part])
        });
        let mut parts: Vec<El> = picture.into_iter().collect();
        parts.push(plain(INTRO));
        parts.extend(m.problems().into_iter().map(warning));
        parts.push(card().children(controls));
        parts
    }

    fn network(&self) -> Vec<El> {
        let m = &self.model;
        let (picture, title, about) = m.network();
        let on = picture == NetIcon::Online;
        let color = if on { *ACCENT } else { *TEXT };
        let picture = match picture {
            NetIcon::Online => self.icon("online", 28.0, color),
            NetIcon::Joining => self
                .icon("restart", 28.0, color)
                .looping(LoopSpec::rotation(1.0)),
            NetIcon::Offline => self.icon("online", 28.0, *DIM),
            NetIcon::Warning => self.icon("warning", 28.0, color),
        };
        let circle = row()
            .center()
            .size(48.0, 48.0)
            .radius(24.0)
            .fill(if on { ACCENT.alpha(0.18) } else { *BUTTON })
            .child(picture);
        let status = card().child(
            row()
                .w_full()
                .px(16.0)
                .py(14.0)
                .gap(14.0)
                .items_center()
                .child(circle)
                .child(two(title, about)),
        );
        let mut parts = vec![status, words("Wi-Fi networks", SIZE, 700.0, *DIM)];
        if m.len(List::Wifi) == 0 {
            parts.push(dim(NO_WIFI));
        }
        parts.push(self.list(List::Wifi, false));
        if let Some(wifi) = m.joinable() {
            let connect = self.button(Id::Connect, "Connect", Look::Main);
            let password = wifi.secured.then_some(Field::Wifi);
            parts.push(self.ask(&m.join_label(), password, connect));
        }
        parts
    }

    fn parts(&self, width: f32) -> Vec<El> {
        let m = &self.model;
        let mut parts = vec![
            bar(&m.parts_bar(f64::from(width)), 10.0),
            self.list(List::Parts, false),
            dim(&m.part_note),
        ];
        let wide = |button: El| button.grow(1.0).w(0.0);
        let Some(open) = &m.card else {
            let rows = Act::ROWS.iter().enumerate().map(|(i, acts)| {
                let buttons = acts.iter().map(|&act| {
                    let id = Id::Act(act);
                    let label = act.label();
                    if act == Act::Home {
                        let on = m.selected_home();
                        let look = if on { Look::Main } else { Look::Plain };
                        wide(self.button(id, label, look).role("checkbox").checked(on))
                    } else {
                        wide(self.button(id, label, Look::Plain))
                    }
                });
                row()
                    .key(format!("acts-{i}"))
                    .w_full()
                    .gap(8.0)
                    .children(buttons)
            });
            parts.extend(rows);
            return parts;
        };
        let kinds = open.is_new().then(|| {
            let kinds = KINDS.iter().enumerate().map(|(i, (label, ..))| {
                let on = open.kind == i;
                let look = if on { Look::Main } else { Look::Plain };
                wide(
                    self.button(Id::Kind(i), label, look)
                        .role("radio")
                        .checked(on),
                )
            });
            row().w_full().gap(8.0).children(kinds)
        });
        let sizes = row()
            .w_full()
            .px(14.0)
            .gap(26.0)
            .items_center()
            .child(self.slider(Slider::Card, open.size()))
            .child(plain(open.size()));
        let buttons = row()
            .w_full()
            .gap(8.0)
            .justify_end()
            .child(self.button(Id::CardCancel, "Cancel", Look::Plain))
            .child(self.button(Id::CardOk, "OK", Look::Main));
        parts.push(
            card()
                .key("card")
                .px(16.0)
                .py(14.0)
                .gap(12.0)
                .child(heading(&open.title))
                .children(kinds)
                .child(sizes)
                .child(buttons),
        );
        parts
    }

    fn confirm(&self) -> Vec<El> {
        let m = &self.model;
        let mut parts: Vec<El> = m.warnings().into_iter().map(warning).collect();
        let summary = m
            .summary()
            .into_iter()
            .flat_map(|(name, what)| [dim(name), plain(what).role("definition")]);
        parts.push(
            el().w_full()
                .grid_columns(&[GridTrack::fixed(170.0), GridTrack::fr(1.0)])
                .gap(8.0)
                .children(summary),
        );
        parts.extend(self.check(Id::Offline, OFFLINE, m.offline));
        parts.extend(self.check(Id::RememberWifi, REMEMBER_WIFI, m.remember_wifi));
        parts.extend(self.check(Id::Encrypt, ENCRYPT, m.encrypt));

        // Fills the button while it's held.
        let sweep = LoopSpec::slide(HOLD.as_secs_f64(), [-1.0, 0.0], [0.0, 0.0]);
        let sweep = sweep.easing(Easing::Linear);
        let fill = m.holding.then(|| {
            el().key("fill")
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(*HELD)
                .looping(sweep.essential(true).follow_clock(true))
                .loop_times(1)
                .transition_motion(Anim::INSTANT, Anim::INSTANT)
        });
        let badge =
            (m.has_pad && m.ring && m.focus() == Id::Start).then(|| self.badge("A", *WHITE));
        let part = row()
            .key(Id::Start.name())
            .w_full()
            .min_h(64.0)
            .center()
            .gap(12.0)
            .clip_rounded(16.0)
            .radius(16.0)
            .fill(*DANGER)
            .role("button")
            .label(m.start_label())
            .description("Hold for 2 seconds")
            .focusable(true)
            .focus_ring(0.0, 0.0, Color::TRANSPARENT)
            .children(fill)
            .child(words(m.start_label(), 20.0, 700.0, *WHITE).shrink())
            .children(badge)
            .touch_drags_at_once()
            .on_drag(|ui: &mut Ui, drag, tx| {
                let inside = (0.0..=drag.w).contains(&drag.x) && (0.0..=drag.h).contains(&drag.y);
                match drag.phase {
                    Phase::Down => ui.model.hold(true),
                    Phase::Move if inside => return,
                    _ => ui.model.hold(false),
                }
                sync(ui, tx);
            });
        parts.push(self.ring(Id::Start, part, 16.0));
        parts
    }

    /// Covers the whole window.
    fn power(&self) -> El {
        let choices = [
            (Id::PowerOff, "power", "Power off"),
            (Id::Reboot, "restart", "Restart"),
            (Id::Sleep, "moon", "Sleep"),
        ];
        let choices = choices.map(|(id, picture, label)| {
            self.control(id, label, 14.0)
                .size(140.0, 140.0)
                .fill(*BUTTON)
                .child(
                    col()
                        .items_center()
                        .gap(12.0)
                        .child(self.icon(picture, 48.0, *TEXT))
                        .child(heading(label)),
                )
        });
        col()
            .key("power-menu")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .fill(*BACKGROUND)
            .center()
            .gap(24.0)
            .role("dialog")
            .label("Power")
            .child(plain(NOTHING_YET))
            .child(row().gap(12.0).children(choices))
            .child(self.button(Id::Cancel, "Cancel", Look::Plain))
    }

    /// As wide as the window, with keys the same size as in adamite-keyboard.
    fn keyboard(&self, width: f32, height: f32) -> El {
        let m = &self.model;
        let tall = (height * 200.0 / 540.0).round();
        let (gap, step) = (6.0, (width - 6.0) / COLUMNS as f32);
        let high = (tall - gap) / 4.0;
        let here = m.keys.here().filter(|_| m.has_pad && m.ring);
        let keys = m.keys.keys();
        let faces = keys.iter().enumerate().map(|(i, key)| {
            let shift = key.what == What::Shift;
            let locked = m.keys.shift == Shift::Locked;
            let face = match key.what {
                What::Char(c) => words(c.to_string(), 22.0, 500.0, *TEXT),
                What::Space => el(),
                What::Backspace => self.icon("backspace", 26.0, *TEXT),
                What::Enter => self.icon("enter", 26.0, *TEXT),
                What::Shift if locked => self.icon("shift-lock", 26.0, *ACCENT),
                What::Shift => self.icon("shift", 26.0, *TEXT),
                What::Page if m.keys.is_symbols() => words("abc", 18.0, 500.0, *TEXT),
                What::Page => words("123", 18.0, 500.0, *TEXT),
            };
            let name = match key.what {
                What::Char(c) => c.to_string(),
                what => format!("{what:?}"),
            };
            let plain = matches!(key.what, What::Char(_) | What::Space);
            let on = shift && m.keys.shift != Shift::Off;
            let fill = match () {
                () if m.key_down == Some(i) || on => *CHOSEN,
                () if plain => *BUTTON,
                () => *LINE,
            };
            row()
                .key(format!("key-{i}"))
                .absolute(gap + key.column as f32 * step, gap + key.row as f32 * high)
                .size(key.width as f32 * step - gap, high - gap)
                .center()
                .radius(10.0)
                .fill(fill)
                .border(if here == Some(*key) { 3.0 } else { 0.0 }, *WHITE)
                .role("button")
                .label(name)
                .focusable(false)
                .child(face)
                // Every finger, because the next key is pressed before the last one is let go.
                .on_touch(move |ui: &mut Ui, touch, tx| {
                    match touch.phase {
                        TouchPhase::Started => {
                            let last = ui.last_touch_shift.take();
                            let twice = shift && last.is_some_and(|t| touch.time - t <= 0.4);
                            ui.last_touch_shift = (shift && !twice).then_some(touch.time);
                            ui.model.touch_key(i, twice);
                        }
                        TouchPhase::Moved if ui.model.key_down == Some(i) => {
                            ui.slide(touch.x - touch.start_x);
                        }
                        TouchPhase::Ended => ui.model.release_key(i),
                        TouchPhase::Cancelled => ui.model.cancel_key(i),
                        _ => {}
                    }
                    sync(ui, tx);
                    true
                })
                .on_drag(move |ui: &mut Ui, drag, tx| {
                    match drag.phase {
                        Phase::Down => ui.model.touch_key(i, drag.clicks > 1),
                        Phase::Move => ui.slide(drag.dx),
                        Phase::Up => ui.model.release_key(i),
                    }
                    sync(ui, tx);
                })
                .preserve_focus_on_press(true)
        });
        let accents = m.accents.as_ref().map(|a| {
            let key = keys[a.key];
            let wide = a.chars.len() as f32 * ACCENT_WIDTH;
            let left = gap + key.column as f32 * step;
            // On the right half they go to the left, with the letter itself last.
            let left = if key.column >= COLUMNS / 2 {
                left + key.width as f32 * step - gap - wide
            } else {
                left
            };
            let letters = a.chars.iter().enumerate().map(|(i, c)| {
                row()
                    .center()
                    .size(ACCENT_WIDTH, 56.0)
                    .radius(10.0)
                    .fill(if i == a.now {
                        *ACCENT
                    } else {
                        Color::TRANSPARENT
                    })
                    .child(words(
                        c.to_string(),
                        22.0,
                        500.0,
                        if i == a.now { *BACKGROUND } else { *TEXT },
                    ))
            });
            row()
                .key("accents")
                .absolute(left.max(0.0), key.row as f32 * high - 60.0)
                .radius(10.0)
                .fill(Color::srgb(0x2e3736))
                .children(letters)
        });
        let slide = Curve::tween(0.12, Easing::EASE_OUT);
        el().key("keyboard")
            .size(width, tall)
            .fill(Color::srgb(0x1a201f))
            .children(faces)
            .children(accents)
            .transition(Transition::move_edge(Edge::Bottom))
            .transition_motion(slide, slide)
    }

    fn slide(&mut self, by: f32) {
        self.model.slide_key((by / ACCENT_WIDTH).round() as i32);
    }
}
