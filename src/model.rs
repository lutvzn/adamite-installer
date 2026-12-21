//! Everything the window knows and does, without a toolkit: the pages, where the focus is, and what moves
//! between them. The interfaces in rune/ and qt/ draw it and pass on what's pressed. The GTK one in ui.rs
//! is older and keeps all of this in its widgets.

use std::collections::HashMap;
use std::process::Command;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use crate::beside::{self, Beside, MIB};
use crate::disk::{self, Disk, MIN_SIZE, size};
use crate::editor::{self, Item as Piece, Layout, MIN_PART};
use crate::export::{self, Destination};
use crate::install::{self, Choices, Failure, How, Step};
use crate::keys::{self, Keyboard, What};
use crate::lists::{self, Group, Item};
use crate::luks;
use crate::machine::{self, Battery};
use crate::network::{self, Wifi};
use crate::pad::{self, Button};
use crate::recovery::{self, Recovery};
use crate::user::{self, User};
use crate::words::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    FullName,
    Name,
    Password,
    Repeated,
    Hostname,
    Uid,
    Gid,
    Wifi,
    Unlock,
}

impl Field {
    pub const ALL: [Self; 9] = [
        Self::FullName,
        Self::Name,
        Self::Password,
        Self::Repeated,
        Self::Hostname,
        Self::Uid,
        Self::Gid,
        Self::Wifi,
        Self::Unlock,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::FullName => "Full name",
            Self::Name => "Username",
            Self::Password => "Password",
            Self::Repeated => "Password again",
            Self::Hostname => "Device name",
            Self::Uid => "User ID",
            Self::Gid => "Group ID",
            Self::Wifi => "Wi-Fi password",
            Self::Unlock => "Passphrase",
        }
    }

    pub fn is_secret(self) -> bool {
        matches!(
            self,
            Self::Password | Self::Repeated | Self::Wifi | Self::Unlock
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    Wifi,
    Layout,
    Variant,
    Region,
    City,
    Disk,
    Locked,
    Space,
    Parts,
}

impl List {
    pub const ALL: [Self; 9] = [
        Self::Wifi,
        Self::Layout,
        Self::Variant,
        Self::Region,
        Self::City,
        Self::Disk,
        Self::Locked,
        Self::Space,
        Self::Parts,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Wifi => "Wi-Fi network",
            Self::Layout => "Layout",
            Self::Variant => "Variant",
            Self::Region => "Region",
            Self::City => "City",
            Self::Disk => "Disk",
            Self::Locked => "Encrypted partitions",
            Self::Space => "Where to install",
            Self::Parts => "Partitions",
        }
    }
}

/// What can be done with a partition or free space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    New,
    Resize,
    Delete,
    Root,
    Esp,
    Home,
    Table,
    Undo,
}

impl Act {
    /// Short rows, so that the page fits a handheld's screen at 2x scale or more.
    pub const ROWS: [&[Self]; 3] = [
        &[Self::New, Self::Resize, Self::Delete],
        &[Self::Root, Self::Esp, Self::Home],
        &[Self::Table, Self::Undo],
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::New => "New partition",
            Self::Resize => "Resize",
            Self::Delete => "Delete",
            Self::Root => "Install Adamite here",
            Self::Esp => "Use for EFI",
            Self::Home => REUSE_HOME,
            Self::Table => "New partition table",
            Self::Undo => "Undo all changes",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slider {
    Room,
    Card,
}

/// Everything that can have the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Id {
    Nothing,
    Back,
    Next,
    Keyboard,
    Power,
    Field(Field),
    List(List),
    Slider(Slider),
    Connect,
    Unlock,
    ShowPassword,
    OwnIds,
    RememberWifi,
    Offline,
    Encrypt,
    Start,
    Act(Act),
    Kind(usize),
    CardCancel,
    CardOk,
    SaveExport,
    CancelExport,
    ConfirmExport,
    KeySaved,
    Restart,
    Again,
    Change,
    TurnOff,
    PowerOff,
    Reboot,
    Sleep,
    Cancel,
}

impl Id {
    /// For the interface to name what it draws.
    pub fn name(self) -> String {
        format!("{self:?}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Tab,
    BackTab,
    Enter,
    Space,
    Escape,
}

/// What the interface has to do, because only its text fields know where the caret is.
#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    Type(char),
    /// Another letter instead of the one just typed, chosen by holding its key.
    Swap(char, char),
    Backspace,
    /// The text of this field changed here.
    Set(Field),
    /// For a screen reader, now or when it's done talking.
    Announce(String, bool),
}

/// A row of a list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub title: String,
    pub about: String,
    /// A partition's color, which the bar has too.
    pub color: Option<[f64; 4]>,
    /// A network's signal, from 0 to 3.
    pub signal: Option<usize>,
    pub secured: bool,
    pub connected: bool,
}

/// A piece of a bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    pub start: f64,
    pub size: f64,
    pub color: [f64; 4],
    pub chosen: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetIcon {
    Online,
    Offline,
    Joining,
    Warning,
}

/// The size and kind of a new partition, or the new size of one. Sizes are in MiB.
pub struct Card {
    edit: Edit,
    pub title: String,
    pub kind: usize,
    min: f64,
    max: f64,
    value: f64,
}

impl Card {
    pub fn is_new(&self) -> bool {
        matches!(self.edit, Edit::Create(_))
    }

    pub fn size(&self) -> String {
        size(self.value as u64 * MIB)
    }

    fn step(&self) -> f64 {
        ((self.max - self.min) / 100.0).max(64.0).round()
    }
}

/// The letters above a held key of the touch keyboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Accents {
    /// The key, by its place in `Keyboard::keys`.
    pub key: usize,
    pub chars: Vec<char>,
    start: usize,
    pub now: usize,
}

#[derive(Clone, Copy, Default)]
struct Cursor {
    /// Where the focus is in the list. Moving it selects, but it can be on a row nobody chose yet.
    at: usize,
    chosen: Option<usize>,
}

#[derive(Clone, Copy)]
enum Repeat {
    Move(Button),
    KeyStep(Button),
    Backspace,
}

/// Runs on the interface's thread, and says whether anything changed.
type Job = Box<dyn FnOnce(&mut Model) -> bool + Send>;

pub struct Model {
    pub page: Page,
    focus: Id,
    /// Whether to show where the focus is: after a key or a button, not after a finger.
    pub ring: bool,
    pub has_pad: bool,
    pub has_touch: bool,
    pub has_keyboard: bool,
    pub keys_open: bool,
    pub keys: Keyboard,
    /// The key that's held down with a finger.
    pub key_down: Option<usize>,
    pub accents: Option<Accents>,
    pub power_menu: bool,
    show_power: bool,
    cursors: [Cursor; List::ALL.len()],
    // shortcut: passwords are plain strings here, which GTK's password fields keep out of swap. The live
    // system only swaps to memory. Lock this memory if that changes.
    texts: [String; Field::ALL.len()],
    /// The last username that was made from the full name. Anything else was typed, and stays.
    suggested: String,
    pub show_password: bool,
    pub own_ids: bool,
    pub offline: bool,
    pub encrypt: bool,
    /// What's wrong with the user.
    pub message: &'static str,
    layouts: Vec<Group>,
    zones: Vec<Group>,
    online: Option<String>,
    active_wifi: Option<String>,
    pub remember_wifi: bool,
    joining: String,
    /// Why the last try didn't connect. Shown until it's online.
    join_failed: String,
    wifis: Vec<Wifi>,
    looked: bool,
    disks: Vec<Disk>,
    disk: Option<Disk>,
    hows: Vec<How>,
    how: Option<How>,
    pub space_note: String,
    locked: Vec<u32>,
    unlocking: bool,
    pub unlock_label: String,
    /// Passphrases that unlock encrypted partitions, by the partition's path.
    unlocked: HashMap<String, String>,
    /// The way next to Windows with the most room, which the slider makes smaller, in GB.
    room: Option<Beside>,
    room_gb: f64,
    /// EFI partitions with a fedora folder, next to which Adamite gets an EFI partition of its own.
    fedora_esps: Vec<u32>,
    /// The partitions as they will be. Kept while going back and forth, for the same disk.
    layout: Option<Layout>,
    pub part_note: String,
    measuring: bool,
    room_look: u64,
    pub card: Option<Card>,
    pub battery: Option<Battery>,
    enough_memory: bool,
    refuses_adamite: bool,
    can_offline: bool,
    has_tpm: bool,
    /// The last button is held down.
    pub holding: bool,
    /// So that an old timer doesn't end a new press.
    holds: u64,
    repeats: u64,
    /// Enter stays down when a page opens, and must not press something there.
    enter_down: bool,
    pub doing: String,
    pub download: Option<(f64, String)>,
    pub failure: String,
    pub log: String,
    pub recovery: String,
    pub key_saved: bool,
    pub export_prompt: bool,
    export_search: u64,
    export_destination: Option<(Disk, Destination)>,
    pub saving: bool,
    pub export_note: String,
    effects: Vec<Effect>,
    send: Sender<Job>,
    jobs: Receiver<Job>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Model {
    /// `wake` has to make the interface call `poll` soon, from any thread.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let model = Self::still(wake);
        // These can't change.
        model.quiet(
            || {
                (
                    machine::enough_memory(),
                    machine::refuses_adamite(),
                    install::can_install_offline(),
                    machine::has_tpm2(),
                )
            },
            |m, (memory, refuses, offline, tpm)| {
                m.enough_memory = memory;
                m.refuses_adamite = refuses;
                m.can_offline = offline;
                m.has_tpm = tpm;
                m.look_around();
                true
            },
        );
        let (send, wake) = (model.send.clone(), model.wake.clone());
        pad::watch(move |event| {
            let _ = send.send(Box::new(move |m| {
                m.pad(event);
                true
            }));
            wake();
        });
        model
    }

    /// The desktop top bar provides power controls in the live session.
    pub fn without_power_menu(mut self) -> Self {
        self.show_power = false;
        self.power_menu = false;
        self.fix_focus();
        self
    }

    /// Without looking at anything.
    fn still(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let (send, jobs) = channel();
        let mut texts: [String; Field::ALL.len()] = Default::default();
        texts[Field::Hostname as usize] = "adamite".into();
        texts[Field::Uid as usize] = "1000".into();
        texts[Field::Gid as usize] = "1000".into();
        let mut model = Self {
            page: Page::Welcome,
            focus: Id::Next,
            ring: false,
            has_pad: false,
            has_touch: false,
            has_keyboard: false,
            keys_open: false,
            keys: Keyboard::default(),
            key_down: None,
            accents: None,
            power_menu: false,
            show_power: true,
            cursors: Default::default(),
            texts,
            suggested: String::new(),
            show_password: false,
            own_ids: false,
            offline: false,
            encrypt: true,
            message: "",
            layouts: lists::layouts(),
            zones: lists::time_zones(),
            online: None,
            active_wifi: None,
            remember_wifi: false,
            joining: String::new(),
            join_failed: String::new(),
            wifis: Vec::new(),
            looked: false,
            disks: Vec::new(),
            disk: None,
            hows: Vec::new(),
            how: None,
            space_note: String::new(),
            locked: Vec::new(),
            unlocking: false,
            unlock_label: String::new(),
            unlocked: HashMap::new(),
            room: None,
            room_gb: 0.0,
            fedora_esps: Vec::new(),
            layout: None,
            part_note: String::new(),
            measuring: false,
            room_look: 0,
            card: None,
            battery: None,
            enough_memory: true,
            refuses_adamite: false,
            can_offline: false,
            has_tpm: false,
            holding: false,
            holds: 0,
            repeats: 0,
            enter_down: false,
            doing: String::new(),
            download: None,
            failure: String::new(),
            log: String::new(),
            recovery: String::new(),
            key_saved: false,
            export_prompt: false,
            export_search: 0,
            export_destination: None,
            saving: false,
            export_note: String::new(),
            effects: Vec::new(),
            send,
            jobs,
            wake: Arc::new(wake),
        };
        let us = model.layouts.iter().position(|g| g.item.id == "us");
        let us = us.unwrap_or(0);
        *model.cursor(List::Layout) = Cursor {
            at: us,
            chosen: Some(us),
        };
        model.cursor(List::Variant).chosen = Some(0);
        model
    }

    // What runs on other threads.

    /// Does something slow on another thread. `then` says whether anything changed.
    fn quiet<T: Send + 'static>(
        &self,
        slow: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut Self, T) -> bool + Send + 'static,
    ) {
        let (send, wake) = (self.send.clone(), self.wake.clone());
        thread::spawn(move || {
            let done = slow();
            let _ = send.send(Box::new(move |m| then(m, done)));
            wake();
        });
    }

    fn wait<T: Send + 'static>(
        &self,
        slow: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut Self, T) + Send + 'static,
    ) {
        self.quiet(slow, |m, done| {
            then(m, done);
            true
        });
    }

    fn after(&self, time: u64, then: impl FnOnce(&mut Self) + Send + 'static) {
        self.wait(
            move || thread::sleep(Duration::from_millis(time)),
            |m, ()| then(m),
        );
    }

    /// Takes in what other threads found. Says whether anything changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(job) = self.jobs.try_recv() {
            changed |= job(self);
        }
        if changed {
            self.fix_focus();
        }
        changed
    }

    pub fn effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    fn announce(&mut self, words: &str, now: bool) {
        self.effects.push(Effect::Announce(words.into(), now));
    }

    /// Looks at what can change while the window is open: disks, the battery and the controls.
    fn look_around(&mut self) {
        // Also before its page, so the list is there when that opens.
        if matches!(self.page, Page::Welcome | Page::Network) {
            self.look_for_networks();
        }
        let disks = matches!(self.page, Page::Welcome | Page::Disk);
        self.quiet(
            move || {
                (
                    disks.then(disk::list),
                    machine::battery(),
                    pad::touch_and_keyboard(),
                    network::active_wifi(),
                )
            },
            |m, (disks, battery, (touch, keyboard), wifi)| {
                let mut changed = disks.is_some_and(|d| m.set_disks(d));
                changed |= (m.battery, m.has_touch, m.has_keyboard) != (battery, touch, keyboard);
                (m.battery, m.has_touch, m.has_keyboard) = (battery, touch, keyboard);
                changed |= m.set_active_wifi(wifi);
                m.quiet(
                    || thread::sleep(Duration::from_secs(2)),
                    |m, ()| {
                        m.look_around();
                        false
                    },
                );
                changed
            },
        );
    }

    fn look_for_networks(&mut self) {
        self.quiet(
            || (network::connected(), network::wifis()),
            |m, (online, wifis)| m.set_wifis(online, wifis),
        );
    }

    fn set_active_wifi(&mut self, wifi: Option<String>) -> bool {
        if self.active_wifi == wifi {
            return false;
        }
        self.active_wifi = wifi;
        self.remember_wifi = false;
        true
    }

    /// The list only changes when the networks do, not their signal.
    fn set_wifis(&mut self, online: Option<String>, wifis: Vec<Wifi>) -> bool {
        if online.is_some() {
            self.join_failed.clear();
        }
        let connection = self.online != online;
        self.online = online;
        let same = self.wifis.len() == wifis.len()
            && self
                .wifis
                .iter()
                .zip(&wifis)
                .all(|(a, b)| a.name == b.name && a.secured == b.secured);
        // Nor while a password is typed for one of them.
        if same || self.can_join() && !connection {
            return connection;
        }
        let chosen = self.chosen_wifi().map(|w| w.name.clone());
        let row = wifis.iter().position(|w| Some(&w.name) == chosen.as_ref());
        self.wifis = wifis;
        let at = row.unwrap_or(0);
        *self.cursor(List::Wifi) = Cursor { at, chosen: row };
        true
    }

    fn set_disks(&mut self, disks: Result<Vec<Disk>, String>) -> bool {
        let disks = disks.unwrap_or_else(|e| {
            eprintln!("{e}");
            Vec::new()
        });
        let first = !std::mem::replace(&mut self.looked, true);
        if self.disks == disks {
            return first;
        }
        let row = disks.iter().position(|d| Some(d) == self.disk.as_ref());
        self.disks = disks;
        if row.is_none() {
            self.disk = None;
        }
        let at = row.unwrap_or(0);
        *self.cursor(List::Disk) = Cursor { at, chosen: row };
        if first && self.page == Page::Welcome {
            self.focus = Id::Next;
        }
        true
    }

    // What there is to see.

    pub fn focus(&self) -> Id {
        self.focus
    }

    pub fn text(&self, field: Field) -> &str {
        &self.texts[field as usize]
    }

    pub fn how(&self) -> Option<&How> {
        self.how.as_ref()
    }

    fn is_recovery(&self) -> bool {
        matches!(self.how, Some(How::Recover(_)))
    }

    /// Such as "2 of 7", or nothing.
    pub fn progress(&self) -> String {
        // Partitioning by hand is part of choosing where to install.
        let counted = match self.page {
            Page::Partitions | Page::Size => Page::Space,
            page => page,
        };
        let recovery = self.is_recovery();
        let skip = recovery.then_some(Page::User);
        let step = Page::QUESTIONS
            .iter()
            .filter(|p| Some(**p) != skip)
            .position(|p| *p == counted);
        let steps = Page::QUESTIONS.len() - 1 - usize::from(recovery);
        step.filter(|i| *i > 0)
            .map_or(String::new(), |i| format!("{i} of {steps}"))
    }

    fn is_question(&self) -> bool {
        self.page.step(0).is_some() || matches!(self.page, Page::Partitions | Page::Size)
    }

    /// Whether a button of the bar is there.
    pub fn shows(&self, id: Id) -> bool {
        match id {
            Id::Back => self.is_question() && self.page != Page::Welcome,
            Id::Next => self.is_question() && self.page != Page::Confirm,
            Id::Keyboard => matches!(self.page, Page::User | Page::Network),
            Id::Power => self.show_power && self.is_question(),
            Id::RememberWifi => self.active_wifi.is_some() && !self.is_recovery(),
            Id::Offline => self.can_offline && !self.is_recovery(),
            Id::Encrypt => self.has_tpm && !self.is_recovery() && !reuses_home(self.how.as_ref()),
            Id::SaveExport => {
                self.disk.is_some()
                    && (self.page == Page::Failed
                        || self.page == Page::Done && !self.recovery.is_empty())
            }
            Id::KeySaved => self.page == Page::Done && !self.recovery.is_empty(),
            _ => true,
        }
    }

    /// Whether it can be used now.
    pub fn can(&self, id: Id) -> bool {
        if self.saving {
            return false;
        }
        if self.export_prompt {
            return id == Id::CancelExport
                || id == Id::ConfirmExport && self.export_destination.is_some();
        }
        match id {
            Id::Next => match self.page {
                Page::Welcome => self.looked && self.enough_memory && !self.disks.is_empty(),
                Page::Keyboard => self.variant().is_some(),
                Page::TimeZone => self.zone().is_some(),
                Page::Disk => self.disk.is_some(),
                Page::Space => self.how.is_some(),
                Page::Partitions => {
                    self.card.is_none() && self.layout.as_ref().is_some_and(|l| l.check().is_ok())
                }
                _ => true,
            },
            Id::Connect => self.joining.is_empty(),
            Id::Unlock => !self.unlocking,
            Id::Restart => self.recovery.is_empty() || self.key_saved,
            Id::Act(act) => self.can_act(act),
            _ => true,
        }
    }

    fn can_act(&self, act: Act) -> bool {
        let Some(layout) = &self.layout else {
            return false;
        };
        let item = self.chosen_piece();
        let slot = match item {
            Some(Piece::Slot(i)) => layout.slots.get(i),
            _ => None,
        };
        match act {
            Act::New => matches!(item, Some(Piece::Free { .. })),
            Act::Resize => slot.is_some_and(|s| !layout.is_home(s)) && !self.measuring,
            Act::Delete => slot.is_some_and(|s| !layout.is_home(s)),
            Act::Root => slot.is_some_and(|s| !layout.is_root(s) && !layout.is_home(s)),
            Act::Esp => slot
                .is_some_and(|s| layout.can_be_esp(s) && !layout.is_esp(s) && !layout.is_root(s)),
            Act::Home => slot.is_some_and(|s| layout.is_home(s) || layout.can_be_home(s)),
            Act::Table => !(layout.new_table && layout.slots.is_empty()),
            Act::Undo => (self.disk.as_ref()).is_some_and(|d| *layout != Layout::new(d)),
        }
    }

    /// What can have the focus now, from top to bottom and left to right.
    pub fn rows(&self) -> Vec<Vec<Id>> {
        if self.power_menu {
            return vec![vec![Id::PowerOff, Id::Reboot, Id::Sleep], vec![Id::Cancel]];
        }
        let field = |f| Id::Field(f);
        let mut rows = vec![vec![Id::Back, Id::Keyboard, Id::Next, Id::Power]];
        match self.page {
            Page::Network => {
                rows.push(vec![Id::List(List::Wifi)]);
                if let Some(wifi) = self.joinable() {
                    let mut join = vec![Id::Connect];
                    if wifi.secured {
                        join.insert(0, field(Field::Wifi));
                    }
                    rows.push(join);
                }
            }
            Page::Keyboard => rows.push(vec![Id::List(List::Layout), Id::List(List::Variant)]),
            Page::TimeZone => rows.push(vec![Id::List(List::Region), Id::List(List::City)]),
            Page::Disk => rows.push(vec![Id::List(List::Disk)]),
            Page::Space => {
                rows.push(vec![Id::List(List::Locked)]);
                if self.chosen(List::Locked).is_some() {
                    rows.push(vec![field(Field::Unlock), Id::Unlock]);
                }
                rows.push(vec![Id::List(List::Space)]);
            }
            Page::Partitions => {
                rows.push(vec![Id::List(List::Parts)]);
                match &self.card {
                    Some(card) => {
                        if card.is_new() {
                            rows.push((0..KINDS.len()).map(Id::Kind).collect());
                        }
                        rows.push(vec![Id::Slider(Slider::Card)]);
                        rows.push(vec![Id::CardCancel, Id::CardOk]);
                    }
                    None => {
                        let acts = Act::ROWS.iter();
                        rows.extend(acts.map(|row| row.iter().copied().map(Id::Act).collect()));
                    }
                }
            }
            Page::Size => rows.push(vec![Id::Slider(Slider::Room)]),
            Page::User => {
                rows.push(vec![field(Field::FullName), field(Field::Name)]);
                rows.push(vec![field(Field::Password), field(Field::Repeated)]);
                rows.push(vec![field(Field::Hostname), Id::ShowPassword]);
                rows.push(vec![Id::OwnIds]);
                if self.own_ids {
                    rows.push(vec![field(Field::Uid), field(Field::Gid)]);
                }
            }
            Page::Confirm => rows.extend([
                vec![Id::Offline],
                vec![Id::RememberWifi],
                vec![Id::Encrypt],
                vec![Id::Start],
            ]),
            Page::Done | Page::Failed => {
                if self.export_prompt {
                    rows.push(vec![Id::CancelExport, Id::ConfirmExport]);
                } else {
                    rows.push(vec![Id::SaveExport]);
                }
                if self.page == Page::Done {
                    rows.extend([vec![Id::KeySaved], vec![Id::Restart]]);
                } else {
                    rows.push(vec![Id::Again, Id::Change, Id::TurnOff]);
                }
            }
            Page::Welcome | Page::Installing => {}
        }
        for row in &mut rows {
            row.retain(|id| {
                self.shows(*id)
                    && self.can(*id)
                    && !matches!(id, Id::List(list) if self.len(*list) == 0)
            });
        }
        rows.retain(|row| !row.is_empty());
        rows
    }

    /// What has this name, if it can be used now.
    pub fn find(&self, name: &str) -> Option<Id> {
        let rows = self.rows();
        rows.into_iter().flatten().find(|id| id.name() == name)
    }

    pub fn len(&self, list: List) -> usize {
        match list {
            List::Wifi => self.wifis.len(),
            List::Layout => self.layouts.len(),
            List::Variant => self.group(List::Layout).map_or(0, |g| g.items.len()),
            List::Region => self.zones.len(),
            List::City => self.group(List::Region).map_or(0, |g| g.items.len()),
            List::Disk => self.disks.len(),
            List::Locked => self.locked.len(),
            List::Space => self.hows.len(),
            List::Parts => self.pieces().len(),
        }
    }

    pub fn lines(&self, list: List) -> Vec<Line> {
        let named = |name: &str| Line {
            title: name.into(),
            ..Line::default()
        };
        let words = |(title, about)| Line {
            title,
            about,
            ..Line::default()
        };
        let items = |list| {
            let group = self.group(list);
            let items = group.map_or(&[][..], |g| &g.items);
            items.iter().map(|i| named(&i.name)).collect()
        };
        match list {
            List::Wifi => (self.wifis.iter())
                .map(|wifi| {
                    let connected = self.online.as_ref() == Some(&wifi.name);
                    Line {
                        title: wifi.name.clone(),
                        about: wifi_words(wifi, connected),
                        signal: ["weak", "ok", "good", "excellent"]
                            .iter()
                            .position(|s| *s == signal(wifi)),
                        secured: wifi.secured,
                        connected,
                        color: None,
                    }
                })
                .collect(),
            List::Layout => self.layouts.iter().map(|g| named(&g.item.name)).collect(),
            List::Region => self.zones.iter().map(|g| named(&g.item.name)).collect(),
            List::Variant => items(List::Layout),
            List::City => items(List::Region),
            List::Disk => (self.disks.iter())
                .map(|d| words((describe(d), contents(d))))
                .collect(),
            List::Locked => {
                let Some(disk) = &self.disk else {
                    return Vec::new();
                };
                let bytes = |n: &u32| disk.parts.iter().find(|p| p.number == *n);
                let line = |n: &u32| {
                    let bytes = size(bytes(n).map_or(0, |p| p.size));
                    words((
                        format!("Encrypted partition {n}, {bytes}"),
                        "Unlock it with its passphrase to install Adamite next to the system on it."
                            .into(),
                    ))
                };
                self.locked.iter().map(line).collect()
            }
            List::Space => {
                let Some(disk) = &self.disk else {
                    return Vec::new();
                };
                let hows = self.hows.iter();
                hows.map(|how| words(how_words(disk, how, self.spent(how))))
                    .collect()
            }
            List::Parts => {
                let Some(layout) = &self.layout else {
                    return Vec::new();
                };
                let pieces = self.pieces();
                let line = |piece| Line {
                    color: Some(rgba(layout, piece)),
                    ..words(part_words(layout, piece))
                };
                pieces.iter().map(line).collect()
            }
        }
    }

    pub fn chosen(&self, list: List) -> Option<usize> {
        self.cursors[list as usize].chosen
    }

    /// The row with the focus, when the list has it.
    pub fn at(&self, list: List) -> usize {
        self.cursors[list as usize].at
    }

    fn cursor(&mut self, list: List) -> &mut Cursor {
        &mut self.cursors[list as usize]
    }

    fn group(&self, list: List) -> Option<&Group> {
        let groups = match list {
            List::Layout => &self.layouts,
            _ => &self.zones,
        };
        groups.get(self.chosen(list)?)
    }

    fn variant(&self) -> Option<&Item> {
        (self.group(List::Layout)?.items).get(self.chosen(List::Variant)?)
    }

    fn zone(&self) -> Option<&Item> {
        (self.group(List::Region)?.items).get(self.chosen(List::City)?)
    }

    /// What would stop the installation, before asking any questions.
    pub fn problems(&self) -> Vec<&'static str> {
        let mut problems = Vec::new();
        if !self.enough_memory {
            problems.push("This device doesn't have enough memory. Adamite needs at least 4 GB.");
        }
        if self.looked && self.disks.is_empty() {
            problems
                .push("There's no disk that Adamite can use. It needs one with at least 32 GB.");
        }
        if self.refuses_adamite {
            problems.push(SECURE_BOOT);
        }
        problems
    }

    pub fn has_no_disks(&self) -> bool {
        self.looked && self.disks.is_empty()
    }

    /// Whether it's online, what it's connected to, and what went wrong connecting.
    pub fn network(&self) -> (NetIcon, String, &str) {
        if !self.joining.is_empty() {
            let words = format!("Connecting to {}…", self.joining);
            return (NetIcon::Joining, words, "");
        }
        match &self.online {
            Some(name) => (
                NetIcon::Online,
                if name.is_empty() {
                    "Connected to the internet".into()
                } else {
                    format!("Connected to {name}")
                },
                "The newest Adamite will be downloaded while installing.",
            ),
            None if !self.join_failed.is_empty() => {
                (NetIcon::Warning, "Not connected".into(), &self.join_failed)
            }
            None => (
                NetIcon::Offline,
                "Not connected".into(),
                "Choose a network below, or connect a cable. You can also go on without.",
            ),
        }
    }

    fn chosen_wifi(&self) -> Option<&Wifi> {
        self.wifis.get(self.chosen(List::Wifi)?)
    }

    /// The chosen network, if it isn't connected yet.
    pub fn joinable(&self) -> Option<&Wifi> {
        self.chosen_wifi()
            .filter(|w| self.online.as_ref() != Some(&w.name))
    }

    fn can_join(&self) -> bool {
        self.page == Page::Network && self.joinable().is_some()
    }

    pub fn join_label(&self) -> String {
        self.joinable().map_or(String::new(), |wifi| {
            if wifi.secured {
                format!("Password for {}", wifi.name)
            } else {
                format!("{} is open and needs no password", wifi.name)
            }
        })
    }

    pub fn encrypts(&self) -> bool {
        self.shows(Id::Encrypt) && self.encrypt
    }

    /// What Adamite's boot partitions take of its room, so that the sizes shown are its own partition's.
    fn spent(&self, how: &How) -> u64 {
        let How::Beside(way) = how else {
            return 0;
        };
        let mut spent = 0;
        if self.fedora_esps.contains(&way.esp) {
            spent += install::OWN_ESP;
        }
        if self.encrypts() {
            spent += install::BOOT_SIZE;
        }
        spent
    }

    /// What was chosen, for the last page.
    pub fn summary(&self) -> Vec<(&'static str, String)> {
        let keyboard = match (self.group(List::Layout), self.variant()) {
            (Some(group), Some(variant)) if variant.id.is_empty() => group.item.name.clone(),
            (_, Some(variant)) => variant.name.clone(),
            _ => String::new(),
        };
        let user = self.user();
        let who = if user.full_name.is_empty() {
            user.name
        } else {
            format!("{} ({})", user.full_name, user.name)
        };
        let how = self.how.as_ref().map_or(String::new(), |how| {
            chosen_words(self.disk.as_ref(), how, self.spent(how))
        });
        let mut summary = vec![
            ("Disk", self.disk.as_ref().map(describe).unwrap_or_default()),
            ("How", how),
        ];
        if self.is_recovery() {
            return summary;
        }
        summary.push(("User", who));
        if self.own_ids || reuses_home(self.how.as_ref()) {
            let ids = format!("{} and {}", user.uid, user.gid);
            summary.push(("User and group ID", ids));
        }
        let zone = self.zone().map_or(String::new(), |z| z.name.clone());
        let from = if self.offline {
            "Copied from this USB stick (experimental)"
        } else {
            "Downloaded while installing. Needs the internet."
        };
        let encryption = encryption_words(self.how.as_ref(), self.encrypts());
        summary.extend([
            ("Device name", self.text(Field::Hostname).into()),
            ("Keyboard", keyboard),
            ("Time zone", zone),
            ("Adamite", from.into()),
            ("Encryption", encryption.into()),
        ]);
        summary
    }

    pub fn warnings(&self) -> Vec<String> {
        let mut warnings = vec![last_words(self.how.as_ref(), self.disk.as_ref()).0];
        if self.refuses_adamite {
            warnings.push(SECURE_BOOT.into());
        }
        if self.battery.is_some_and(Battery::is_low) {
            warnings.push("The battery is low. Connect the charger first.".into());
        }
        warnings
    }

    /// What the last button says.
    pub fn start_label(&self) -> String {
        last_words(self.how.as_ref(), self.disk.as_ref()).1
    }

    pub fn battery_label(&self) -> String {
        self.battery.map_or(String::new(), |b| {
            let power = if b.plugged_in { ", plugged in" } else { "" };
            format!("Battery {}%{power}", b.percent)
        })
    }

    // The room next to another system.

    /// The bar's bytes: the partition that gets smaller and the room after it, or the free space.
    fn room_span(&self) -> Option<(&Beside, f64)> {
        let max = self.room.as_ref()?;
        let parts = &self.disk.as_ref()?.parts;
        let windows = (max.shrink).and_then(|(n, _)| parts.iter().find(|p| p.number == n));
        let from = windows.map_or(max.start, |w| w.start);
        Some((max, (max.start + max.size - from) as f64 / 1e9))
    }

    /// Half of the room, so that neither gets too little before anyone moved the slider.
    fn reset_room(&mut self) {
        if let Some(max) = &self.room {
            self.room_gb = ((MIN_SIZE + max.size) as f64 / 2e9).round();
        }
    }

    /// Adamite gets no less than it needs, and the other system keeps what it uses.
    fn set_room(&mut self, gb: f64) {
        if let Some(max) = &self.room {
            let (min, most) = (MIN_SIZE as f64 / 1e9, max.size as f64 / 1e9);
            self.room_gb = gb.clamp(min, most.max(min));
        }
    }

    /// The way next to Windows, with as much room as the slider says.
    fn sized(&self) -> Option<Beside> {
        let bytes = (self.room_gb * 1e9) as u64;
        Some(beside::sized(
            self.disk.as_ref()?,
            self.room.as_ref()?,
            bytes,
        ))
    }

    /// What's on the left of the bar, and on the right.
    pub fn room_labels(&self) -> (String, String) {
        let (Some(way), Some(max), Some(disk)) = (self.sized(), &self.room, &self.disk) else {
            return Default::default();
        };
        let spent = self.spent(&How::Beside(way.clone()));
        let adamite = format!("Adamite gets {}", size(way.size - spent));
        match max.shrink {
            Some((number, _)) => {
                let windows = disk.parts.iter().find(|p| p.number == number);
                let keeps = way.shrink.map(|s| s.1).or(windows.map(|w| w.size));
                let name = way.next_to.as_deref().unwrap_or("Windows");
                let keeps = keeps.map_or(String::new(), size);
                (format!("{name} keeps {keeps}"), adamite)
            }
            None => (adamite, format!("{} stays free", size(max.size - way.size))),
        }
    }

    /// Where a slider's handle is, from 0 on the left to 1.
    pub fn handle(&self, slider: Slider) -> f64 {
        match slider {
            Slider::Room => self.room_span().map_or(0.0, |(max, whole)| {
                let part = self.room_gb / whole;
                // Windows is on the left of the bar, so Adamite gets more toward the left.
                if max.shrink.is_some() {
                    1.0 - part
                } else {
                    part
                }
            }),
            Slider::Card => self.card.as_ref().map_or(0.0, |c| {
                (c.value - c.min) / (c.max - c.min).max(f64::MIN_POSITIVE)
            }),
        }
    }

    /// Whether Adamite is on the right of the bar, and so on the right of the slider's handle too.
    pub fn fills_right(&self, slider: Slider) -> bool {
        slider == Slider::Room && self.room.as_ref().is_some_and(|r| r.shrink.is_some())
    }

    /// Windows and Adamite, or Adamite and free space, from 0 to 1, in the colors of the partition editor.
    pub fn room_bar(&self) -> [Segment; 2] {
        let at = self.handle(Slider::Room);
        let colors = if self.fills_right(Slider::Room) {
            [[0.33, 0.52, 0.86, 1.0], [0.25, 0.88, 0.82, 1.0]]
        } else {
            [[0.25, 0.88, 0.82, 1.0], [1.0, 1.0, 1.0, 0.08]]
        };
        let piece = |start, size, color| Segment {
            start,
            size,
            color,
            chosen: false,
        };
        [piece(0.0, at, colors[0]), piece(at, 1.0 - at, colors[1])]
    }

    // Partitioning by hand.

    fn pieces(&self) -> Vec<Piece> {
        self.layout.as_ref().map_or(Vec::new(), Layout::items)
    }

    fn chosen_piece(&self) -> Option<Piece> {
        self.pieces().get(self.chosen(List::Parts)?).copied()
    }

    pub fn selected_home(&self) -> bool {
        let (Some(layout), Some(Piece::Slot(i))) = (&self.layout, self.chosen_piece()) else {
            return false;
        };
        layout.is_home(&layout.slots[i])
    }

    /// The disk from left to right, in a bar this wide and in the colors of the list.
    pub fn parts_bar(&self, width: f64) -> Vec<Segment> {
        let (Some(layout), Some(disk)) = (&self.layout, &self.disk) else {
            return Vec::new();
        };
        let whole = disk.size as f64;
        let chosen = self.chosen(List::Parts);
        let pieces = self.pieces();
        let mut after = 0.0;
        let segment = |(i, piece): (usize, &Piece)| {
            let (start, size) = match *piece {
                Piece::Free { start, size } => (start, size),
                Piece::Slot(i) => (layout.slots[i].start, layout.slots[i].size),
            };
            // A thin partition pushes the next one along, instead of being covered by it.
            let start = (start as f64 / whole * width).floor().max(after);
            // Or an EFI partition of 100 MB would be too thin to see.
            let size = (size as f64 / whole * width).max(8.0);
            after = start + size;
            Segment {
                start,
                size,
                color: rgba(layout, piece),
                chosen: chosen == Some(i),
            }
        };
        pieces.iter().enumerate().map(segment).collect()
    }

    fn refresh_parts(&mut self) {
        let Some(layout) = &self.layout else {
            return;
        };
        self.part_note = partition_note(layout);
        let last = self.len(List::Parts).saturating_sub(1);
        let cursor = self.cursor(List::Parts);
        let at = cursor.chosen.unwrap_or(0).min(last);
        *cursor = Cursor {
            at,
            chosen: Some(at),
        };
    }

    fn act(&mut self, act: Act) {
        match (act, self.chosen_piece()) {
            (Act::New, _) => return self.start_create(),
            (Act::Resize, _) => return self.start_resize(),
            (Act::Undo, _) => self.layout = self.disk.as_ref().map(Layout::new),
            (Act::Table, _) => {
                if let Some(layout) = &mut self.layout {
                    layout.new_table();
                }
            }
            (_, Some(Piece::Slot(i))) => {
                if let Some(layout) = &mut self.layout {
                    let start = layout.slots[i].start;
                    match act {
                        Act::Delete => layout.delete(i),
                        Act::Root => layout.set_root(start),
                        Act::Esp => layout.set_esp(start),
                        Act::Home => {
                            let set = !layout.is_home(&layout.slots[i]);
                            layout.set_home(set.then_some(start));
                        }
                        Act::New | Act::Resize | Act::Undo | Act::Table => unreachable!(),
                    }
                }
            }
            _ => return,
        }
        self.refresh_parts();
    }

    fn start_create(&mut self) {
        let (Some(Piece::Free { start, size: room }), Some(layout)) =
            (self.chosen_piece(), &self.layout)
        else {
            return;
        };
        // Adamite's first, then an EFI partition, then whatever's wanted.
        let kind = if layout.root.is_none() && room >= MIN_SIZE {
            0
        } else if layout.esp.is_none() {
            1
        } else {
            3
        };
        let title = "New partition".into();
        self.open_card(Edit::Create(start), title, MIN_PART, room, room);
        self.pick_kind(kind);
    }

    fn start_resize(&mut self) {
        let (Some(Piece::Slot(i)), Some(layout), Some(disk)) =
            (self.chosen_piece(), &self.layout, &self.disk)
        else {
            return;
        };
        let slot = layout.slots[i].clone();
        let max = layout.max_size(i);
        let title = slot.number.map_or("Resize the new partition".into(), |n| {
            format!("Resize partition {n}")
        });
        // What's erased anyway can be any size.
        let part = layout.part(&slot).filter(|_| slot.format.is_none());
        let Some(part) = part.cloned() else {
            return self.open_card(Edit::Resize(i), title, MIN_PART, max, slot.size);
        };
        let partition = disk.partition(part.number);
        let seq = disk.seq;
        self.measuring = true;
        self.part_note = "Looking at how small it can get…".into();
        self.wait(
            move || editor::min_size(&partition, &part.fstype),
            move |m, min| {
                m.measuring = false;
                // Something else was done meanwhile.
                let now = m
                    .layout
                    .as_ref()
                    .and_then(|l| l.slots.get(i).filter(|current| !l.is_home(current)));
                if m.page != Page::Partitions
                    || m.card.is_some()
                    || m.disk.as_ref().map(|disk| disk.seq) != Some(seq)
                    || now != Some(&slot)
                {
                    return;
                }
                match min {
                    Ok(min) => {
                        m.part_note = format!("It can get as small as {}.", size(min));
                        let min = min.min(slot.size);
                        m.open_card(Edit::Resize(i), title, min, max, slot.size);
                    }
                    Err(why) => {
                        let number = part.number;
                        m.part_note = format!("Partition {number} can't be resized. {why}");
                    }
                }
            },
        );
    }

    fn open_card(&mut self, edit: Edit, title: String, min: u64, max: u64, now: u64) {
        let mib = |bytes: u64| (bytes / MIB) as f64;
        self.card = Some(Card {
            edit,
            title,
            kind: 0,
            min: mib(min),
            max: mib(max),
            value: mib(now),
        });
        self.focus = Id::Slider(Slider::Card);
    }

    /// EFI partitions are small, Adamite's gets all the room there is.
    fn pick_kind(&mut self, kind: usize) {
        if let Some(card) = &mut self.card {
            card.kind = kind;
            match kind {
                0 => card.value = card.max,
                1 => card.value = 1024_f64.min(card.max),
                _ => {}
            }
        }
    }

    fn close_card(&mut self) {
        self.card = None;
        self.focus = Id::List(List::Parts);
    }

    fn finish_card(&mut self) {
        if let (Some(card), Some(layout)) = (&self.card, &mut self.layout) {
            let bytes = card.value as u64 * MIB;
            match card.edit {
                Edit::Create(start) => {
                    let (_, fs, esp) = KINDS[card.kind];
                    layout.create(start, bytes, fs, esp);
                }
                Edit::Resize(i) => layout.resize(i, bytes),
            }
        }
        self.close_card();
        self.refresh_parts();
    }

    // What was pressed.

    /// Something went away that had the focus.
    fn fix_focus(&mut self) {
        if self.holding && self.focus != Id::Start {
            self.hold(false);
        }
        let rows = self.rows();
        let all = || rows.iter().flatten().copied();
        if all().any(|id| id == self.focus) {
            return;
        }
        let parts = Id::List(List::Parts);
        let was_editing = matches!(self.focus, Id::Act(_) | Id::Kind(_) | Id::Slider(_));
        self.focus = if was_editing && all().any(|id| id == parts) {
            parts
        } else {
            all()
                .find(|id| *id == Id::Next)
                .or(all().next())
                .unwrap_or(Id::Nothing)
        };
    }

    /// A finger or the mouse on anything but a row or a text field.
    pub fn press(&mut self, id: Id) {
        self.ring = false;
        if !self.rows().iter().flatten().any(|i| *i == id) {
            return;
        }
        // Those in the bar leave the focus in the text field.
        if !matches!(id, Id::Back | Id::Next | Id::Keyboard | Id::Power) {
            self.focus = id;
        }
        // The last button has to be held.
        if id != Id::Start {
            self.activate(id);
        }
        self.fix_focus();
    }

    /// A finger or the mouse on a row.
    pub fn press_row(&mut self, list: List, row: usize) {
        self.ring = false;
        if self.power_menu || row >= self.len(list) {
            return;
        }
        self.focus = Id::List(list);
        self.choose(list, row);
        self.activate_list(list);
        self.fix_focus();
    }

    /// A finger or the mouse in a text field.
    pub fn press_field(&mut self, field: Field, touch: bool) {
        self.ring = false;
        self.focus = Id::Field(field);
        if touch {
            self.show_keys(true);
        }
        self.fix_focus();
    }

    fn activate(&mut self, id: Id) {
        match id {
            Id::Back => self.go_back(),
            Id::Next => self.go_on(),
            Id::Keyboard => self.show_keys(!self.keys_open),
            Id::Power => {
                self.show_keys(false);
                self.power_menu = true;
                // There's no second question, so pressing Enter twice must not turn the device off.
                self.focus = Id::Cancel;
            }
            Id::Field(field) => self.submit(field),
            Id::List(list) => {
                self.choose(list, self.at(list));
                self.activate_list(list);
            }
            Id::Connect => self.join(),
            Id::Unlock => self.unlock(),
            Id::ShowPassword => self.show_password = !self.show_password,
            Id::OwnIds => self.own_ids = !self.own_ids,
            Id::RememberWifi => self.remember_wifi = !self.remember_wifi,
            Id::Offline => self.offline = !self.offline,
            Id::Encrypt => self.encrypt = !self.encrypt,
            Id::Act(act) => self.act(act),
            Id::Kind(kind) => self.pick_kind(kind),
            Id::CardCancel => self.close_card(),
            Id::CardOk => self.finish_card(),
            Id::SaveExport => self.find_export_destination(),
            Id::CancelExport => self.cancel_export(),
            Id::ConfirmExport => self.save_export(),
            Id::KeySaved => self.key_saved = !self.key_saved,
            Id::Restart => systemctl("reboot"),
            Id::Again => self.try_again(),
            Id::Change => {
                self.choose_no_disk();
                self.go(Page::Disk);
            }
            Id::TurnOff => systemctl("poweroff"),
            Id::PowerOff | Id::Reboot | Id::Sleep => {
                self.close_power();
                systemctl(match id {
                    Id::PowerOff => "poweroff",
                    Id::Reboot => "reboot",
                    _ => "suspend",
                });
            }
            Id::Cancel => self.close_power(),
            Id::Start | Id::Slider(_) | Id::Nothing => {}
        }
    }

    fn close_power(&mut self) {
        self.power_menu = false;
        self.focus = Id::Power;
    }

    /// Where to go after a row was chosen.
    fn activate_list(&mut self, list: List) {
        self.focus = match list {
            List::Layout => Id::List(List::Variant),
            List::Region => Id::List(List::City),
            List::Locked => Id::Field(Field::Unlock),
            List::Parts => [
                Act::New,
                Act::Resize,
                Act::Home,
                Act::Root,
                Act::Esp,
                Act::Delete,
            ]
            .into_iter()
            .find(|act| self.can_act(*act))
            .map_or(Id::List(list), Id::Act),
            List::Wifi => match self.joinable() {
                Some(wifi) if wifi.secured => Id::Field(Field::Wifi),
                Some(_) => return self.join(),
                None => Id::Next,
            },
            _ => Id::Next,
        };
    }

    fn choose(&mut self, list: List, row: usize) {
        *self.cursor(list) = Cursor {
            at: row,
            chosen: Some(row),
        };
        match list {
            List::Layout => {
                *self.cursor(List::Variant) = Cursor {
                    at: 0,
                    chosen: Some(0),
                };
                self.use_layout();
            }
            List::Variant => self.use_layout(),
            // The first city can't stand for a choice nobody made.
            List::Region => *self.cursor(List::City) = Cursor::default(),
            List::Disk => self.disk = self.disks.get(row).cloned(),
            List::Space => self.choose_how(row),
            List::Locked => {
                let number = self.locked[row];
                self.unlock_label = format!("Passphrase for partition {number}");
                self.set(Field::Unlock, "");
            }
            List::Wifi | List::City | List::Parts => {}
        }
    }

    fn choose_how(&mut self, row: usize) {
        let mut how = self.hows.get(row).cloned();
        // The changes made before stay, for the same disk.
        if let Some(How::Manual(layout)) = &mut how
            && let Some(made) = &self.layout
            && self.disk.as_ref().is_some_and(|d| made.is_for(d))
        {
            *layout = made.clone();
        }
        if let Some(How::Beside(max)) = &how
            && self.room.as_ref() != Some(max)
        {
            self.room = Some(max.clone());
            self.reset_room();
        }
        self.how = how;
    }

    /// Makes the installer use the chosen layout too. Otherwise a password typed on a physical keyboard
    /// would be saved with other characters than the new system gets for the same keys.
    fn use_layout(&self) {
        let (Some(group), Some(variant)) = (self.group(List::Layout), self.variant()) else {
            return;
        };
        let plus = if variant.id.is_empty() { "" } else { "+" };
        let sources = format!("[('xkb', '{}{plus}{}')]", group.item.id, variant.id);
        self.quiet(
            move || {
                // Fails where GNOME's settings aren't there, and then there's nothing to change.
                let _ = Command::new("gsettings")
                    .args(["set", "org.gnome.desktop.input-sources", "sources"])
                    .arg(sources)
                    .output();
            },
            |_, ()| false,
        );
    }

    /// The text of a field, as it is after typing.
    pub fn edit(&mut self, field: Field, text: &str) {
        if self.text(field) == text {
            return;
        }
        self.texts[field as usize] = text.into();
        self.message = "";
        if field == Field::FullName && self.text(Field::Name) == self.suggested {
            let name = user::suggest_name(text);
            self.suggested.clone_from(&name);
            self.set(Field::Name, &name);
        }
    }

    fn set(&mut self, field: Field, text: &str) {
        self.texts[field as usize] = text.into();
        self.effects.push(Effect::Set(field));
    }

    /// Enter in a text field.
    fn submit(&mut self, field: Field) {
        match field {
            Field::Wifi => self.join(),
            Field::Unlock => self.unlock(),
            _ => {
                let rows = self.rows();
                let mut after = rows
                    .into_iter()
                    .flatten()
                    .skip_while(|id| *id != self.focus);
                after.next();
                match after.find(|id| matches!(id, Id::Field(_))) {
                    Some(next) => self.focus = next,
                    None => self.go_on(),
                }
            }
        }
    }

    /// A key of a physical keyboard. False if the text field should have it.
    pub fn key(&mut self, key: Key, down: bool) -> bool {
        let enter = matches!(key, Key::Enter | Key::Space);
        if !down {
            if enter {
                self.enter_down = false;
                self.hold(false);
            }
            return false;
        }
        let typing = matches!(self.focus, Id::Field(_));
        if typing && matches!(key, Key::Left | Key::Right | Key::Space) {
            return false;
        }
        self.ring = true;
        match key {
            Key::Escape => self.escape(),
            Key::Tab => self.tab(1),
            Key::BackTab => self.tab(-1),
            Key::Up => self.step(Button::Up),
            Key::Down => self.step(Button::Down),
            Key::Left => self.step(Button::Left),
            Key::Right => self.step(Button::Right),
            Key::Enter | Key::Space => {
                if !self.enter_down {
                    if self.focus == Id::Start {
                        self.hold(true);
                    } else {
                        self.activate(self.focus);
                    }
                }
                self.enter_down = true;
            }
        }
        self.fix_focus();
        true
    }

    fn tab(&mut self, by: isize) {
        let all: Vec<Id> = self.rows().into_iter().flatten().collect();
        let here = all.iter().position(|id| *id == self.focus);
        if let Some(here) = here {
            let next = (here as isize + by).rem_euclid(all.len() as isize);
            self.focus = all[next as usize];
        }
    }

    /// Moves the focus, in a list or a slider first.
    fn step(&mut self, to: Button) {
        let by = match to {
            Button::Up | Button::Left => -1,
            _ => 1,
        };
        let sideways = matches!(to, Button::Left | Button::Right);
        match self.focus {
            Id::Slider(slider) if sideways => return self.nudge(slider, f64::from(by)),
            // In a list, up and down also select. At its ends they leave it.
            Id::List(list) if !sideways => {
                let next = self.at(list).checked_add_signed(by as isize);
                if let Some(next) = next.filter(|i| *i < self.len(list)) {
                    return self.choose(list, next);
                }
            }
            _ => {}
        }
        let rows = self.rows();
        let place = rows.iter().enumerate().find_map(|(r, row)| {
            let column = row.iter().position(|id| *id == self.focus)?;
            Some((r, column))
        });
        let Some((row, column)) = place else {
            return;
        };
        let next = if sideways {
            column
                .checked_add_signed(by as isize)
                .and_then(|c| rows[row].get(c))
        } else {
            let next = row.checked_add_signed(by as isize);
            next.and_then(|r| rows.get(r)).map(|to| {
                // Below or above, as far as rows with another number of things have that.
                let part = (column as f64 + 0.5) / rows[row].len() as f64;
                &to[(part * to.len() as f64) as usize]
            })
        };
        if let Some(next) = next {
            self.focus = *next;
        }
    }

    /// Left and right change a slider's value.
    fn nudge(&mut self, slider: Slider, by: f64) {
        match slider {
            Slider::Room => {
                let Some(max) = &self.room else {
                    return;
                };
                let room = max.size.saturating_sub(MIN_SIZE) as f64 / 1e9;
                let step = (room / 100.0).max(1.0).round();
                let by = if max.shrink.is_some() { -by } else { by };
                self.set_room(self.room_gb + by * step);
            }
            Slider::Card => {
                if let Some(card) = &mut self.card {
                    card.value = (card.value + by * card.step()).clamp(card.min, card.max);
                }
            }
        }
    }

    /// The handle was dragged to a place from 0 on the left to 1.
    pub fn slide(&mut self, slider: Slider, at: f64) {
        self.ring = false;
        self.focus = Id::Slider(slider);
        let at = at.clamp(0.0, 1.0);
        match slider {
            Slider::Room => {
                let Some((max, whole)) = self.room_span() else {
                    return;
                };
                let part = if max.shrink.is_some() { 1.0 - at } else { at };
                self.set_room(part * whole);
            }
            Slider::Card => {
                if let Some(card) = &mut self.card {
                    card.value = card.min + at * (card.max - card.min);
                }
            }
        }
    }

    fn escape(&mut self) {
        if self.export_prompt {
            self.cancel_export();
        } else if self.power_menu {
            self.close_power();
        } else if self.card.is_some() {
            self.close_card();
        } else if self.keys_open {
            self.show_keys(false);
        } else if self.shows(Id::Back) {
            self.go_back();
        }
    }

    /// The last button acts after being held.
    pub fn hold(&mut self, down: bool) {
        if !down {
            self.holding = false;
            return;
        }
        // A key repeats while it's held.
        if self.holding || self.page != Page::Confirm || self.power_menu {
            return;
        }
        self.holding = true;
        self.focus = Id::Start;
        self.holds += 1;
        let this = self.holds;
        self.after(HOLD.as_millis() as u64, move |m| {
            if m.holding && m.holds == this && m.focus == Id::Start {
                m.holding = false;
                m.install();
            }
        });
    }

    pub fn cancel_confirmation(&mut self) {
        self.enter_down = false;
        self.hold(false);
    }

    // The controller and the touch keyboard.

    fn show_keys(&mut self, show: bool) {
        self.keys_open = show;
        self.accents = None;
        self.key_down = None;
    }

    pub fn pad(&mut self, event: pad::Event) {
        let button = match event {
            pad::Event::Connected(there) => {
                self.has_pad = there;
                return;
            }
            pad::Event::Press(button) => button,
        };
        self.repeats += 1;
        if button == Button::Released {
            return self.hold(false);
        }
        self.ring = true;
        // The power menu covers the keyboard too.
        if self.power_menu || !self.keys_open {
            self.navigate(button);
        } else {
            self.type_with(button);
        }
        self.fix_focus();
    }

    fn navigate(&mut self, button: Button) {
        match button {
            Button::Up | Button::Down | Button::Left | Button::Right => {
                self.step(button);
                self.repeat(490, 70, Repeat::Move(button));
            }
            Button::B => self.escape(),
            Button::Menu if !self.power_menu => self.go_on(),
            Button::A => match self.focus {
                Id::Field(_) => self.show_keys(true),
                Id::Start => self.hold(true),
                id => self.activate(id),
            },
            _ => {}
        }
    }

    fn type_with(&mut self, button: Button) {
        match button {
            Button::Up | Button::Down | Button::Left | Button::Right => {
                self.keys.step(button);
                self.repeat(530, 110, Repeat::KeyStep(button));
            }
            Button::B => self.show_keys(false),
            Button::Menu => self.go_on(),
            Button::X => {
                self.press_key(What::Backspace, false);
                self.repeat(480, 60, Repeat::Backspace);
            }
            // It counts as the second press in a row, so shift locks on the next one.
            Button::A => {
                if let Some(key) = self.keys.here() {
                    self.press_key(key.what, true);
                }
            }
            Button::Y => self.press_key(What::Space, true),
            Button::Lt => self.press_key(What::Shift, true),
            Button::Lb => self.press_key(What::Page, true),
            Button::Rt => self.press_key(What::Enter, true),
            _ => {}
        }
    }

    /// Does it again and again until something else is pressed or let go.
    fn repeat(&mut self, first: u64, every: u64, what: Repeat) {
        let this = self.repeats;
        self.after(first, move |m| {
            if m.repeats != this {
                return;
            }
            match what {
                Repeat::Move(to) => m.step(to),
                Repeat::KeyStep(to) => m.keys.step(to),
                Repeat::Backspace => m.press_key(What::Backspace, false),
            }
            m.repeat(every, every, what);
        });
    }

    fn press_key(&mut self, what: What, twice: bool) {
        let typing = matches!(self.focus, Id::Field(_));
        match what {
            What::Shift => self.keys.press_shift(twice),
            What::Page => self.keys.press_page(),
            What::Enter => {
                // Or the controller would stay on the last letter of the password.
                self.keys = Keyboard::default();
                if let Id::Field(field) = self.focus {
                    self.submit(field);
                }
            }
            What::Backspace if typing => self.effects.push(Effect::Backspace),
            What::Space if typing => self.effects.push(Effect::Type(' ')),
            What::Char(c) => {
                if typing {
                    self.effects.push(Effect::Type(c));
                }
                self.keys.typed();
            }
            _ => {}
        }
    }

    /// A finger landed on a key, which acts at once, so fast typing keeps its order.
    pub fn touch_key(&mut self, i: usize, twice: bool) {
        let Some(key) = self.keys.keys().get(i).copied() else {
            return;
        };
        self.repeats += 1;
        self.accents = None;
        self.key_down = Some(i);
        self.press_key(key.what, twice);
        match key.what {
            What::Backspace => self.repeat(480, 60, Repeat::Backspace),
            What::Char(c) => {
                let mut chars = keys::held(c);
                if chars.is_empty() {
                    return;
                }
                let mut start = 0;
                // Near the right edge there's only room on the left.
                if key.column >= keys::COLUMNS / 2 {
                    chars.reverse();
                    start = chars.len() - 1;
                }
                let this = self.repeats;
                self.after(400, move |m| {
                    if m.repeats == this && m.key_down == Some(i) {
                        m.accents = Some(Accents {
                            key: i,
                            chars,
                            start,
                            now: start,
                        });
                    }
                });
            }
            _ => {}
        }
        self.fix_focus();
    }

    /// The finger slid this many letters sideways on a held key.
    pub fn slide_key(&mut self, by: i32) {
        if let Some(accents) = &mut self.accents {
            let last = accents.chars.len() as i32 - 1;
            accents.now = (accents.start as i32 + by).clamp(0, last) as usize;
        }
    }

    pub fn release_key(&mut self, i: usize) {
        // With two thumbs, the next key is pressed before the last one is let go.
        if self.key_down != Some(i) {
            return;
        }
        self.repeats += 1;
        self.key_down = None;
        if let Some(a) = self.accents.take()
            && a.now != a.start
        {
            let swap = Effect::Swap(a.chars[a.start], a.chars[a.now]);
            self.effects.push(swap);
        }
    }

    pub fn cancel_key(&mut self, i: usize) {
        if self.key_down == Some(i) {
            self.accents = None;
            self.release_key(i);
        }
    }

    // From page to page.

    fn go_back(&mut self) {
        let page = match (self.page, &self.how) {
            (Page::Confirm, Some(How::Recover(_))) => Some(Page::Space),
            (Page::Partitions | Page::Size, _) => Some(Page::Space),
            (Page::User, Some(How::Manual(_))) => Some(Page::Partitions),
            (Page::User, Some(How::Beside(_))) => Some(Page::Size),
            (page, _) => page.step(-1),
        };
        if let Some(page) = page {
            self.go(page);
        }
    }

    fn go_on(&mut self) {
        if !self.shows(Id::Next) || !self.can(Id::Next) {
            return;
        }
        if self.page == Page::User
            && let Err((field, problem)) = self.check_user()
        {
            self.message = problem;
            self.focus = Id::Field(field);
            return self.announce(problem, true);
        }
        let page = match (self.page, &self.how) {
            (Page::Space, Some(How::Recover(_))) => Some(Page::Confirm),
            (Page::Space, Some(How::Manual(_))) => Some(Page::Partitions),
            (Page::Space, Some(How::Beside(_))) => Some(Page::Size),
            (Page::Size, _) => {
                self.how = self.sized().map(How::Beside);
                Some(Page::User)
            }
            (Page::Partitions, _) => {
                self.how = self.layout.clone().map(How::Manual);
                Some(Page::User)
            }
            (page, _) => page.step(1),
        };
        if let Some(page) = page {
            self.go(page);
        }
    }

    fn go(&mut self, page: Page) {
        self.show_keys(false);
        self.hold(false);
        self.export_note.clear();
        self.page = page;
        match page {
            // Without the internet, downloading can't work.
            Page::Confirm if !self.is_recovery() && self.online.is_none() && self.can_offline => {
                self.offline = true
            }
            Page::Disk => self.wait(disk::list, |m, disks| {
                m.set_disks(disks);
            }),
            Page::Network => self.look_for_networks(),
            Page::Space => self.look_for_room(),
            Page::Partitions => self.open_parts(),
            _ => {}
        }
        let list = match page {
            Page::Network => Some(List::Wifi),
            Page::Keyboard => Some(List::Layout),
            Page::TimeZone => Some(List::Region),
            Page::Disk => Some(List::Disk),
            Page::Space => Some(List::Space),
            Page::Partitions => Some(List::Parts),
            _ => None,
        };
        self.focus = match page {
            _ if let Some(list) = list.filter(|l| self.len(*l) > 0) => Id::List(list),
            Page::User => Id::Field(Field::FullName),
            Page::Size => Id::Slider(Slider::Room),
            Page::Confirm => Id::Back,
            Page::Done if self.recovery.is_empty() => Id::Restart,
            Page::Done => Id::KeySaved,
            Page::Failed => Id::Again,
            _ => Id::Next,
        };
        self.fix_focus();
    }

    fn choose_no_disk(&mut self) {
        self.disk = None;
        *self.cursor(List::Disk) = Cursor::default();
    }

    fn try_again(&mut self) {
        // What's on the disk changed, but it has to be the same disk.
        self.disk = self.disk.as_ref().and_then(Disk::refreshed);
        let rescan = matches!(
            self.how,
            Some(How::Beside(_) | How::Manual(_) | How::Recover(_))
        );
        match self.disk {
            // The partitions changed, so the ways to fit Adamite in may have too.
            Some(_) if rescan => self.go(Page::Space),
            Some(_) => self.go(Page::Confirm),
            None => {
                self.choose_no_disk();
                self.go(Page::Disk);
            }
        }
    }

    fn user(&self) -> User {
        let id = |field| {
            if self.own_ids {
                user::parse_id(self.text(field))
            } else {
                1000
            }
        };
        User {
            full_name: self.text(Field::FullName).trim().to_owned(),
            name: self.text(Field::Name).into(),
            password: self.text(Field::Password).into(),
            uid: id(Field::Uid),
            gid: id(Field::Gid),
        }
    }

    /// The first problem, and the field to fix it in.
    fn check_user(&self) -> Result<(), (Field, &'static str)> {
        let user = self.user();
        user::check_name(&user.name).map_err(|e| (Field::Name, e))?;
        user::check_full_name(&user.full_name).map_err(|e| (Field::FullName, e))?;
        user::check_password(&user.password).map_err(|e| (Field::Password, e))?;
        if user.password != self.text(Field::Repeated) {
            return Err((Field::Repeated, "The two passwords are different."));
        }
        if !user::IDS.contains(&user.uid) {
            return Err((Field::Uid, user::BAD_UID));
        }
        if !user::IDS.contains(&user.gid) {
            return Err((Field::Gid, user::BAD_GID));
        }
        install::check_hostname(self.text(Field::Hostname)).map_err(|e| (Field::Hostname, e))
    }

    fn join(&mut self) {
        let Some(wifi) = self.joinable().cloned() else {
            return;
        };
        if !self.joining.is_empty() {
            return;
        }
        self.joining.clone_from(&wifi.name);
        self.show_keys(false);
        let password = self.text(Field::Wifi).to_owned();
        self.wait(
            move || (network::connect(&wifi, &password), wifi.name),
            |m, (result, name)| {
                m.joining.clear();
                match result {
                    Ok(()) => {
                        m.set(Field::Wifi, "");
                        m.look_for_networks();
                        if m.page == Page::Network {
                            m.focus = Id::Next;
                        }
                    }
                    Err(why) => {
                        m.join_failed = format!("Couldn't connect to {name}. {why}");
                        m.announce(&m.join_failed.clone(), true);
                    }
                }
            },
        );
    }

    /// The ways to install on the chosen disk. Looking at Windows can take a few seconds.
    fn look_for_room(&mut self) {
        self.room_look += 1;
        let look = self.room_look;
        let Some(disk) = self.disk.clone() else {
            return;
        };
        self.hows.clear();
        self.locked.clear();
        *self.cursor(List::Locked) = Cursor::default();
        *self.cursor(List::Space) = Cursor::default();
        self.space_note = "Looking at what's on the disk…".into();
        let unlocked = self.unlocked.clone();
        self.quiet(
            move || {
                if disk.parts.is_empty() {
                    return (disk, Ok(Vec::new()), Vec::new(), Vec::new());
                }
                let found = beside::look(&disk, &unlocked);
                let recoveries = recovery::options(&disk);
                let mut esps: Vec<u32> = found.iter().flatten().map(|w| w.esp).collect();
                esps.dedup();
                esps.retain(|n| install::has_fedora(&disk.partition(*n)).unwrap_or(false));
                (disk, found, esps, recoveries)
            },
            move |m, (disk, found, esps, recoveries)| {
                if m.room_look != look {
                    return false;
                }
                m.show_room(&disk, found, esps, recoveries);
                true
            },
        );
    }

    fn show_room(
        &mut self,
        disk: &Disk,
        found: Result<Vec<Beside>, String>,
        esps: Vec<u32>,
        recoveries: Vec<Recovery>,
    ) {
        // Someone went back and chose another disk meanwhile.
        if self.disk.as_ref() != Some(disk) {
            return;
        }
        self.fedora_esps = esps;
        // In free space, nothing gets smaller, so there's nothing to unlock.
        let free = matches!(&found, Ok(ways) if ways.iter().any(|w| w.shrink.is_none()));
        let is_locked = |p: &&disk::Part| {
            p.fstype == "crypto_LUKS"
                && p.size > MIN_SIZE
                && !self.unlocked.contains_key(&disk.partition(p.number))
        };
        self.locked = if free {
            Vec::new()
        } else {
            let locked = disk.parts.iter().filter(is_locked);
            locked.map(|p| p.number).collect()
        };
        self.space_note = match &found {
            Err(why) if !self.locked.is_empty() => format!(
                "To install Adamite next to the system on an encrypted partition, unlock it first. \
                 Adamite can't go next to what's there. {why}"
            ),
            Err(why) => format!("Adamite can't go next to what's there. {why}"),
            Ok(_) => String::new(),
        };
        let ways = found.unwrap_or_default().into_iter().map(How::Beside);
        let others = [How::Erase, How::Manual(Layout::new(disk))];
        let recoveries = recoveries.into_iter().map(How::Recover);
        self.hows = ways.chain(recoveries).chain(others).collect();
        let row = self.hows.iter().position(|h| match (h, &self.how) {
            (How::Manual(_), Some(How::Manual(_))) => true,
            // The chosen one was made smaller with the slider.
            (How::Beside(a), Some(How::Beside(b))) => {
                a.shrink.map(|s| s.0) == b.shrink.map(|s| s.0)
            }
            (h, chosen) => Some(h) == chosen.as_ref(),
        });
        match row {
            Some(row) => self.choose(List::Space, row),
            None => {
                self.how = None;
                *self.cursor(List::Space) = Cursor::default();
            }
        }
        if self.page == Page::Space && !self.power_menu {
            self.focus = Id::List(List::Space);
        }
    }

    fn unlock(&mut self) {
        let row = self.chosen(List::Locked);
        let (Some(number), Some(disk)) = (
            row.and_then(|i| self.locked.get(i)).copied(),
            self.disk.as_ref(),
        ) else {
            return;
        };
        if self.unlocking {
            return;
        }
        let part = disk.partition(number);
        let pass = self.text(Field::Unlock).to_owned();
        self.unlocking = true;
        self.unlock_label = "Unlocking…".into();
        self.show_keys(false);
        self.wait(
            move || {
                let result = luks::look(&part, &pass).map(|_| luks::close());
                (result, part, pass)
            },
            move |m, (result, part, pass)| {
                m.unlocking = false;
                match result {
                    Ok(()) => {
                        m.unlocked.insert(part, pass);
                        m.set(Field::Unlock, "");
                        m.look_for_room();
                    }
                    Err(why) => {
                        m.unlock_label = format!("Partition {number}: {why}");
                        m.announce(&m.unlock_label.clone(), true);
                    }
                }
            },
        );
    }

    /// A new layout for another disk. The changes for the same disk stay.
    fn open_parts(&mut self) {
        let Some(disk) = &self.disk else {
            return;
        };
        if !self.layout.as_ref().is_some_and(|l| l.is_for(disk)) {
            self.layout = Some(Layout::new(disk));
        }
        self.card = None;
        self.refresh_parts();
    }

    fn recovery_key_for(&self, how: &How) -> Option<String> {
        (self.encrypts() && !matches!(how, How::Recover(_))).then(install::recovery_key)
    }

    fn wifi_for(&self, how: &How) -> Option<String> {
        if matches!(how, How::Recover(_)) {
            return None;
        }
        self.active_wifi.clone().filter(|_| self.remember_wifi)
    }

    fn install(&mut self) {
        let (Some(disk), Some(layout), Some(variant), Some(zone), Some(how)) = (
            self.disk.clone(),
            self.group(List::Layout),
            self.variant(),
            self.zone(),
            self.how.clone(),
        ) else {
            return;
        };
        let unlock = match &how {
            How::Beside(Beside {
                shrink: Some((number, _)),
                ..
            }) => self.unlocked.get(&disk.partition(*number)).cloned(),
            _ => None,
        };
        let steps = step_words(&how);
        let recovery_key = self.recovery_key_for(&how);
        let wifi = self.wifi_for(&how);
        let source = if matches!(how, How::Recover(_)) || self.offline {
            install::Source::ThisStick
        } else {
            install::Source::Download
        };
        let choices = Choices {
            disk,
            user: self.user(),
            layout: layout.item.id.clone(),
            variant: variant.id.clone(),
            time_zone: zone.id.clone(),
            hostname: self.text(Field::Hostname).into(),
            source,
            recovery_key,
            unlock,
            wifi,
            how,
        };
        self.recovery = choices.recovery_key.clone().unwrap_or_default();
        self.key_saved = false;
        self.doing.clone_from(&steps[0]);
        self.download = None;
        self.go(Page::Installing);
        let (send, wake) = (self.send.clone(), self.wake.clone());
        self.wait(
            move || {
                install::install_with_progress(
                    &choices,
                    |now: Step| {
                        let words = steps[now as usize].clone();
                        let _ = send.send(Box::new(move |m| {
                            m.announce(&words, false);
                            m.doing = words;
                            m.download = None;
                            true
                        }));
                        wake();
                    },
                    |download| {
                        let download = download_words(download);
                        let _ = send.send(Box::new(move |m| {
                            if m.download == download {
                                return false;
                            }
                            m.download = download;
                            true
                        }));
                        wake();
                    },
                )
            },
            |m, result| match result {
                Ok(()) => m.go(Page::Done),
                Err(failure) => m.show_failure(&failure),
            },
        );
    }

    pub fn export_label(&self) -> &'static str {
        if self.page == Page::Done {
            "Save recovery key to USB"
        } else {
            "Save log to USB"
        }
    }

    pub fn export_warning(&self) -> &'static str {
        if self.page == Page::Done {
            SAVE_KEY
        } else {
            SAVE_LOG
        }
    }

    fn cancel_export(&mut self) {
        self.export_prompt = false;
        self.export_destination = None;
        self.export_note.clear();
        self.focus = Id::SaveExport;
    }

    fn find_export_destination(&mut self) {
        let Some(disk) = self.disk.clone() else {
            return;
        };
        self.export_prompt = true;
        self.export_search += 1;
        self.export_note = "Looking for a USB drive…".into();
        self.focus = Id::CancelExport;
        self.announce(self.export_warning(), true);
        let search = self.export_search;
        self.quiet(
            move || {
                let result = export::destination(&disk);
                (disk, result)
            },
            move |m, (disk, result)| {
                if m.export_search != search || !m.export_prompt {
                    return false;
                }
                m.export_note = match result {
                    Ok(destination) => {
                        let description = destination.description();
                        m.export_destination = Some((disk, destination));
                        format!("Save to {description}?")
                    }
                    Err(why) => why,
                };
                m.announce(&m.export_note.clone(), false);
                true
            },
        );
    }

    fn save_export(&mut self) {
        let Some((disk, destination)) = self.export_destination.take() else {
            return;
        };
        let key = (self.page == Page::Done).then(|| self.recovery.clone());
        self.export_prompt = false;
        self.saving = true;
        self.export_note = "Saving… Keep the USB drive connected.".into();
        self.announce(&self.export_note.clone(), false);
        self.wait(
            move || export::save_to(&disk, &destination, key.as_deref()),
            |m, result| {
                m.saving = false;
                m.export_note = result.unwrap_or_else(|why| why);
                m.announce(&m.export_note.clone(), true);
                m.focus = Id::SaveExport;
            },
        );
    }

    fn show_failure(&mut self, failure: &Failure) {
        let disk = match (failure.disk_changed, &self.how) {
            (false, _) => "Nothing on the disk was changed.",
            (_, Some(How::Recover(_))) => "Recovery may have changed the disk or firmware.",
            (_, Some(How::Beside(_) | How::Manual(_))) => "The disk has already been changed.",
            _ => "The disk has already been erased.",
        };
        self.failure = format!("{}\n{disk}", failure.reason);
        self.announce(&failure.reason, true);
        let log = std::fs::read(install::LOG).unwrap_or_default();
        let log = String::from_utf8_lossy(&log)
            .replace('\r', "\n")
            .replace('\0', "");
        // Why it failed is at the end.
        let lines: Vec<&str> = log.lines().collect();
        self.log = lines[lines.len().saturating_sub(200)..].join("\n");
        self.go(Page::Failed);
    }
}

fn rgba(layout: &Layout, piece: &Piece) -> [f64; 4] {
    let (r, g, b, a) = color(layout, piece).1;
    [r, g, b, a]
}

fn systemctl(command: &'static str) {
    if let Err(e) = Command::new("systemctl").arg(command).spawn() {
        eprintln!("systemctl {command}: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::{Kind, Part};
    use std::time::Instant;

    fn disk(seq: u64) -> Disk {
        let part = |number, start, size, fstype: &str, kind: &str| Part {
            number,
            start,
            size,
            fstype: fstype.into(),
            kind: kind.into(),
            label: String::new(),
        };
        Disk {
            seq,
            size: 512_110_190_592,
            model: "Disk".into(),
            serial: "123".into(),
            kind: Kind::Internal,
            partitions: 2,
            windows: true,
            parts: vec![
                part(1, MIB, 100 * MIB, "vfat", "EFI System"),
                part(2, 200 * MIB, 400_000 * MIB, "ntfs", "Microsoft basic data"),
            ],
        }
    }

    fn model() -> Model {
        let mut m = Model::still(|| {});
        m.set_disks(Ok(vec![disk(1), disk(2)]));
        m
    }

    /// Waits for what other threads do.
    fn until(m: &mut Model, done: impl Fn(&Model) -> bool) {
        let begun = Instant::now();
        while !done(m) {
            assert!(begun.elapsed() < Duration::from_secs(5), "it never came");
            thread::sleep(Duration::from_millis(5));
            m.poll();
        }
    }

    fn tap(m: &mut Model, key: Key) {
        m.key(key, true);
        m.key(key, false);
    }

    #[test]
    fn no_disk_is_chosen_by_itself() {
        let mut m = model();
        m.page = Page::Disk;
        m.focus = Id::List(List::Disk);
        assert!(m.chosen(List::Disk).is_none() && !m.can(Id::Next));
        // Leaving the list without choosing doesn't either.
        tap(&mut m, Key::Tab);
        assert!(m.disk.is_none());
        m.press_row(List::Disk, 1);
        assert_eq!(m.disk, Some(disk(2)));
        assert_eq!(m.focus, Id::Next);
        // It's gone, and another one is in its place.
        m.set_disks(Ok(vec![disk(1), disk(3)]));
        assert!(m.disk.is_none() && m.chosen(List::Disk).is_none());
        // The same one is at another place.
        m.press_row(List::Disk, 0);
        m.set_disks(Ok(vec![disk(3), disk(1)]));
        assert_eq!((m.chosen(List::Disk), &m.disk), (Some(1), &Some(disk(1))));
    }

    #[test]
    fn nothing_starts_without_holding() {
        let mut m = model();
        m.page = Page::Confirm;
        m.disk = Some(disk(1));
        m.how = Some(How::Erase);
        // A tap, and Enter that opened the page.
        m.press(Id::Start);
        assert!(!m.holding && m.page == Page::Confirm);
        m.hold(true);
        m.hold(false);
        m.hold(true);
        let begun = Instant::now();
        until(&mut m, |m| !m.holding);
        // The first press' timer must not count for the second one.
        assert!(begun.elapsed() >= HOLD - Duration::from_millis(50));
        // Without a time zone nothing is installed. That's the last check before the disk.
        assert_eq!(m.page, Page::Confirm);
    }

    #[test]
    fn leaving_start_cancels_the_confirmation_hold() {
        let mut m = model();
        m.go(Page::Confirm);
        m.press(Id::Start);
        m.key(Key::Enter, true);
        assert!(m.holding);

        tap(&mut m, Key::Tab);
        assert_ne!(m.focus(), Id::Start);
        assert!(!m.holding);
        tap(&mut m, Key::BackTab);
        assert_eq!(m.focus(), Id::Start);
        m.key(Key::Enter, true);
        assert!(!m.holding, "a held key cannot start a new confirmation");

        m.key(Key::Enter, false);
        m.key(Key::Enter, true);
        assert!(m.holding);
        m.cancel_confirmation();
        assert!(!m.holding);
    }

    #[test]
    fn moving_around() {
        let mut m = model();
        m.page = Page::User;
        m.focus = Id::Field(Field::FullName);
        for (key, focus) in [
            (Key::Down, Id::Field(Field::Password)),
            (Key::Down, Id::Field(Field::Hostname)),
            (Key::Tab, Id::ShowPassword),
            (Key::Left, Id::Field(Field::Hostname)),
            (Key::Down, Id::OwnIds),
            (Key::Enter, Id::OwnIds),
            (Key::Down, Id::Field(Field::Gid)),
            (Key::BackTab, Id::Field(Field::Uid)),
        ] {
            tap(&mut m, key);
            assert_eq!(m.focus, focus, "{key:?}");
        }
        // In text, these belong to the caret.
        assert!(!m.key(Key::Left, true) && !m.key(Key::Space, true));
        // What has the focus goes away.
        m.press(Id::OwnIds);
        m.focus = Id::Field(Field::Uid);
        m.fix_focus();
        assert_eq!(m.focus, Id::Next);
    }

    #[test]
    fn a_region_has_no_city_yet() {
        let mut m = model();
        m.page = Page::TimeZone;
        m.press_row(List::Region, 0);
        assert_eq!(m.focus, Id::List(List::City));
        assert!(!m.can(Id::Next));
        m.press_row(List::City, 0);
        assert!(m.can(Id::Next));
        m.press_row(List::Region, 1);
        assert!(!m.can(Id::Next));
    }

    #[test]
    fn checks_the_user() {
        let mut m = model();
        m.page = Page::User;
        m.edit(Field::FullName, "José Silva");
        assert_eq!(m.text(Field::Name), "jose");
        assert_eq!(m.effects(), [Effect::Set(Field::Name)]);
        m.edit(Field::Name, "ze");
        m.edit(Field::FullName, "Ana");
        assert_eq!(m.text(Field::Name), "ze");
        m.edit(Field::Password, "a");
        m.edit(Field::Repeated, "b");
        m.press(Id::Next);
        assert_eq!((m.page, m.focus), (Page::User, Id::Field(Field::Repeated)));
        assert!(!m.message.is_empty());
        m.edit(Field::Repeated, "a");
        assert!(m.message.is_empty());
        m.press(Id::Next);
        assert_eq!((m.page, m.focus), (Page::Confirm, Id::Back));
    }

    #[test]
    fn room_next_to_windows() {
        let mut m = model();
        m.disk = Some(disk(1));
        let way = Beside {
            shrink: Some((2, 100_000 * MIB)),
            start: 100_200 * MIB,
            size: 300_000 * MIB,
            esp: 1,
            next_to: Some("Windows".into()),
        };
        m.show_room(&disk(1), Ok(vec![way.clone()]), Vec::new(), Vec::new());
        assert!(m.how.is_none(), "nobody chose it yet");
        m.choose(List::Space, 0);
        m.page = Page::Size;
        m.focus = Id::Slider(Slider::Room);
        // Windows is on the left, so the handle goes left for more room.
        let (before, size) = (m.handle(Slider::Room), m.sized().unwrap().size);
        tap(&mut m, Key::Left);
        assert!(m.handle(Slider::Room) < before && m.sized().unwrap().size > size);
        m.slide(Slider::Room, 0.0);
        assert!(m.sized().unwrap().size <= way.size);
        m.slide(Slider::Room, 1.0);
        assert!(m.sized().unwrap().size + MIB >= MIN_SIZE);
    }

    #[test]
    fn partitions_by_hand() {
        let mut m = model();
        m.disk = Some(disk(1));
        m.page = Page::Partitions;
        m.open_parts();
        assert!(!m.can(Id::Next) && !m.can(Id::Act(Act::Undo)));
        m.press_row(List::Parts, 1);
        assert!(m.can(Id::Act(Act::Delete)));
        m.press(Id::Act(Act::Delete));
        m.press(Id::Act(Act::New));
        assert_eq!(m.card.as_ref().map(|c| c.kind), Some(0));
        assert!(!m.can(Id::Next), "the card is open");
        m.press(Id::CardOk);
        assert!(m.card.is_none() && m.can(Id::Act(Act::Undo)));
        // What's drawn never overlaps, and even a thin piece can be seen.
        let mut end = 0.0;
        for piece in m.parts_bar(800.0) {
            assert!(piece.start >= end && piece.size >= 8.0);
            end = piece.start + piece.size;
        }
    }

    #[test]
    fn reusing_home_locks_resize_and_turns_off_install_encryption() {
        let mut m = model();
        let mut disk = disk(1);
        disk.parts[1].fstype = "btrfs".into();
        m.disk = Some(disk);
        m.has_tpm = true;
        m.go(Page::Partitions);

        let home = Id::Act(Act::Home);
        let resize = Id::Act(Act::Resize);
        assert!(!m.can(home), "the EFI partition is selected first");
        let row = m
            .pieces()
            .iter()
            .position(|p| *p == Piece::Slot(1))
            .unwrap();
        m.press_row(List::Parts, row);
        assert!(m.can(home) && m.can(resize));
        m.press(home);
        assert!(m.selected_home() && !m.can(resize));
        assert!(!m.can(Id::Act(Act::Delete)) && !m.can(Id::Act(Act::Root)));
        assert!(m.lines(List::Parts)[row].about.contains("/home"));
        assert!(m.part_note.contains("UID and GID"));
        assert!(m.part_note.contains("default subvolume"));
        m.press_row(List::Parts, row);
        assert_eq!(m.focus(), home);
        m.pad(pad::Event::Press(Button::A));
        assert!(!m.selected_home() && m.can(resize));
        tap(&mut m, Key::Enter);
        assert!(m.selected_home());

        m.press_row(List::Parts, m.len(List::Parts) - 1);
        m.press(Id::Act(Act::New));
        m.press(Id::CardOk);
        m.press(Id::Next);
        assert_eq!(m.page, Page::User);
        m.go(Page::Confirm);
        assert!(m.encrypt && !m.shows(Id::Encrypt) && !m.encrypts());
        assert_eq!(m.recovery_key_for(m.how.as_ref().unwrap()), None);
        let summary = m.summary();
        assert!(summary.iter().any(|(name, value)| *name == "How"
            && value.contains("for /home")
            && value.contains("UID and GID")));
        assert!(summary.contains(&("User and group ID", "1000 and 1000".into())));
        assert!(summary.iter().any(|(name, value)| *name == "Encryption"
            && value.contains("/home partition stays unencrypted")));

        m.go(Page::Partitions);
        m.press_row(List::Parts, row);
        m.press(home);
        m.press(Id::Next);
        m.go(Page::Confirm);
        assert!(m.shows(Id::Encrypt) && m.encrypts());
    }

    #[test]
    fn the_touch_keyboard() {
        let mut m = model();
        m.page = Page::User;
        m.press_field(Field::FullName, true);
        assert!(m.keys_open);
        let e = |m: &Model| {
            let is_e = |k: &keys::Key| matches!(k.what, What::Char('e' | 'E'));
            m.keys.keys().iter().position(is_e).unwrap()
        };
        let key = e(&m);
        m.touch_key(key, false);
        assert_eq!(m.effects(), [Effect::Type('e')]);
        until(&mut m, |m| m.accents.is_some());
        m.slide_key(1);
        m.release_key(key);
        assert_eq!(m.effects(), [Effect::Swap('e', 'é')]);
        // The controller: its first button moves, B closes the keyboard and not the page.
        m.pad(pad::Event::Press(Button::A));
        assert_eq!(m.effects(), [Effect::Type('g')]);
        m.pad(pad::Event::Press(Button::B));
        assert_eq!((m.keys_open, m.page), (false, Page::User));
    }

    #[test]
    fn turning_off_needs_a_choice() {
        let mut m = model();
        m.press(Id::Power);
        assert!(m.power_menu);
        assert_eq!(m.focus, Id::Cancel);
        m.press(Id::Next);
        assert_eq!(m.page, Page::Welcome, "it's covered");
        tap(&mut m, Key::Enter);
        assert!(!m.power_menu);
    }

    #[test]
    fn desktop_power_is_not_focusable_in_the_installer() {
        let mut m = model().without_power_menu();
        m.go(Page::Network);
        assert!(!m.rows().iter().flatten().any(|id| *id == Id::Power));
        m.press(Id::Power);
        assert!(!m.power_menu);
        m.go(Page::Done);
        assert!(m.rows().iter().flatten().any(|id| *id == Id::Restart));
    }

    #[test]
    fn wifi_consent_is_only_for_the_active_profile() {
        let mut m = model();
        m.page = Page::Confirm;
        assert!(m.find("RememberWifi").is_none());
        m.set_active_wifi(Some("a".into()));
        assert!(!m.remember_wifi);
        m.press(Id::RememberWifi);
        m.set_active_wifi(Some("a".into()));
        assert!(m.remember_wifi);
        m.set_active_wifi(Some("b".into()));
        assert!(!m.remember_wifi);
        m.set_active_wifi(None);
        assert!(m.find("RememberWifi").is_none());
    }

    #[test]
    fn recovery_acknowledgement_and_export_gate_end_page_actions() {
        let mut m = model();
        m.page = Page::Done;
        m.disk = Some(disk(1));
        assert_eq!(m.find("Restart"), Some(Id::Restart));
        m.recovery = "key".into();
        assert!(m.find("Restart").is_none());
        m.press(Id::KeySaved);
        assert_eq!(m.find("Restart"), Some(Id::Restart));
        m.export_prompt = true;
        assert_eq!(m.rows(), vec![vec![Id::CancelExport]]);
        tap(&mut m, Key::Escape);
        assert_eq!(m.focus(), Id::SaveExport);
        m.saving = true;
        assert!(m.rows().is_empty());
        m.page = Page::Failed;
        assert!(m.rows().is_empty());
        m.press(Id::Again);
        m.press(Id::Change);
        assert_eq!(m.page, Page::Failed);
    }

    #[test]
    fn names_are_found_again() {
        let mut m = model();
        for page in [Page::Welcome, Page::User, Page::Confirm, Page::Failed] {
            m.page = page;
            for id in m.rows().into_iter().flatten() {
                assert_eq!(m.find(&id.name()), Some(id));
            }
        }
        assert_eq!(m.find("Restart"), None);
    }

    #[test]
    fn recovery_skips_user_and_simplifies_confirm() {
        let mut m = model();
        let how = How::Recover(crate::recovery::Recovery::Interrupted {
            esp: 2,
            original: 1,
        });
        m.disk = Some(disk(1));
        m.how = Some(how.clone());
        m.page = Page::Space;
        m.can_offline = true;
        m.has_tpm = true;
        m.encrypt = true;
        m.active_wifi = Some("home".into());
        m.remember_wifi = true;
        m.go_on();
        assert_eq!(m.page, Page::Confirm);
        assert_eq!(m.progress(), "6 of 6");
        assert!(!m.offline);
        assert!(!m.shows(Id::Offline));
        assert!(!m.shows(Id::RememberWifi));
        assert!(!m.shows(Id::Encrypt));
        assert!(
            m.rows()
                .iter()
                .flatten()
                .all(|id| !matches!(id, Id::Offline | Id::RememberWifi | Id::Encrypt))
        );
        assert_eq!(
            m.summary()
                .into_iter()
                .map(|(name, _)| name)
                .collect::<Vec<_>>(),
            ["Disk", "How"]
        );
        assert_eq!(m.recovery_key_for(&how), None);
        assert_eq!(m.wifi_for(&how), None);
        // Back goes to Space, not User.
        m.disk = None;
        m.go_back();
        assert_eq!(m.page, Page::Space);
    }

    #[test]
    fn recovery_failure_and_options() {
        let mut m = model();
        let disk = disk(1);
        let recovery = Recovery::Interrupted {
            esp: 2,
            original: 1,
        };
        let how = How::Recover(recovery.clone());
        m.disk = Some(disk.clone());
        m.how = Some(how);
        m.show_room(&disk, Ok(Vec::new()), Vec::new(), vec![recovery]);
        assert!(matches!(m.hows.first(), Some(How::Recover(_))));
        m.show_failure(&Failure {
            reason: "failed".into(),
            disk_changed: true,
        });
        assert!(
            m.failure
                .contains("Recovery may have changed the disk or firmware.")
        );
        assert!(!m.failure.contains("erased"));
        m.show_failure(&Failure {
            reason: "failed".into(),
            disk_changed: false,
        });
        assert!(m.failure.contains("Nothing on the disk was changed."));
    }
}
