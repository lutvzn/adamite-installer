//! The window: one page after the other, and what moves between them.

use std::cell::{Cell, RefCell};
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{DirectionType, gdk, gio, glib, pango};

use crate::beside::{self, Beside};
use crate::disk::{self, Disk, Kind};
use crate::gamepad::{self, Button};
use crate::install::{self, Choices, Failure, How, Step};
use crate::keyboard::{self, GAMEPAD, Press};
use crate::lists::{self, Group, Item};
use crate::machine;
use crate::network::{self, Wifi};
use crate::user::{self, User};

/// How long the last button has to be held. A stray tap must not erase a disk.
const HOLD: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Welcome,
    Network,
    Keyboard,
    TimeZone,
    Disk,
    Space,
    User,
    Confirm,
    Installing,
    Done,
    Failed,
}

impl Page {
    /// The questions, in their order.
    const QUESTIONS: [Self; 8] = [
        Self::Welcome,
        Self::Network,
        Self::Keyboard,
        Self::TimeZone,
        Self::Disk,
        Self::Space,
        Self::User,
        Self::Confirm,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Welcome => "Install Adamite",
            Self::Network => "Internet",
            Self::Keyboard => "Physical keyboard",
            Self::TimeZone => "Time zone",
            Self::Disk => "Disk",
            Self::Space => "Where to install",
            Self::User => "Your user",
            Self::Confirm => "Ready to install",
            Self::Installing => "Installing Adamite",
            Self::Done => "Adamite is installed",
            Self::Failed => "Adamite wasn't installed",
        }
    }

    fn name(self) -> String {
        format!("{self:?}")
    }

    fn step(self, by: isize) -> Option<Self> {
        let here = Self::QUESTIONS.iter().position(|page| *page == self)?;
        Self::QUESTIONS.get(here.checked_add_signed(by)?).copied()
    }
}

/// Two lists side by side. What is chosen in the first decides what the second has.
struct Lists {
    place: gtk::Box,
    first: gtk::ListBox,
    second: gtk::ListBox,
    groups: Vec<Group>,
}

impl Lists {
    fn new(groups: Vec<Group>, names: [&str; 2]) -> Self {
        let place = gtk::Box::builder()
            .spacing(12)
            .homogeneous(true)
            .vexpand(true)
            .build();
        let [first, second] = names.map(|name| {
            let list = list(name);
            place.append(&scrolled(&list));
            list
        });
        for group in &groups {
            first.append(&text_row(&group.item.name));
        }
        Self {
            place,
            first,
            second,
            groups,
        }
    }

    fn group(&self) -> Option<&Group> {
        self.groups.get(selected(&self.first)?)
    }

    fn item(&self) -> Option<&Item> {
        self.group()?.items.get(selected(&self.second)?)
    }

    fn fill_second(&self, choose: bool) {
        self.second.remove_all();
        for item in self.group().map_or(&[][..], |g| &g.items) {
            self.second.append(&text_row(&item.name));
        }
        if choose {
            self.second.select_row(self.second.row_at_index(0).as_ref());
        }
    }
}

/// The text fields, in the order in which Enter goes through them.
struct Fields {
    full_name: gtk::Entry,
    name: gtk::Entry,
    password: gtk::Entry,
    repeated: gtk::Entry,
    hostname: gtk::Entry,
    /// Shows the IDs. Without it, both are 1000.
    own_ids: gtk::CheckButton,
    uid: gtk::Entry,
    gid: gtk::Entry,
    /// What's wrong with them.
    message: gtk::Label,
    /// The last username that was made from the full name. Anything else was typed, and stays.
    suggested: RefCell<String>,
}

impl Fields {
    fn all(&self) -> [&gtk::Entry; 7] {
        [
            &self.full_name,
            &self.name,
            &self.password,
            &self.repeated,
            &self.hostname,
            &self.uid,
            &self.gid,
        ]
    }

    fn user(&self) -> User {
        let id = |entry: &gtk::Entry| {
            if self.own_ids.is_active() {
                user::parse_id(&entry.text())
            } else {
                1000
            }
        };
        User {
            full_name: self.full_name.text().trim().to_owned(),
            name: self.name.text().into(),
            password: self.password.text().into(),
            uid: id(&self.uid),
            gid: id(&self.gid),
        }
    }

    /// The first problem, and the field to fix it in.
    fn check(&self) -> Result<(), (&gtk::Entry, &'static str)> {
        let user = self.user();
        user::check_name(&user.name).map_err(|e| (&self.name, e))?;
        user::check_full_name(&user.full_name).map_err(|e| (&self.full_name, e))?;
        user::check_password(&user.password).map_err(|e| (&self.password, e))?;
        if self.password.text() != self.repeated.text() {
            return Err((&self.repeated, "The two passwords are different."));
        }
        if !user::IDS.contains(&user.uid) {
            return Err((&self.uid, user::BAD_UID));
        }
        if !user::IDS.contains(&user.gid) {
            return Err((&self.gid, user::BAD_GID));
        }
        install::check_hostname(&self.hostname.text()).map_err(|e| (&self.hostname, e))
    }
}

struct Ui {
    window: adw::Window,
    stack: gtk::Stack,
    page: Cell<Page>,
    title: gtk::Label,
    progress: gtk::Label,
    back: gtk::Button,
    next: gtk::Button,
    /// Opens and closes the touch keyboard. Only on the page with text fields.
    keyboard: gtk::Button,
    keys: gtk::Revealer,
    /// The power button and the battery. Makes room for the keyboard.
    footer: gtk::Box,
    power: gtk::Button,
    battery: gtk::Label,
    problems: gtk::Box,
    /// Says whether it's online, and what went wrong connecting.
    net_icon: gtk::Image,
    net_title: gtk::Label,
    net_detail: gtk::Label,
    is_online: Cell<bool>,
    /// What NetworkManager is connected through, to mark it in the list.
    connected_to: RefCell<String>,
    /// The password and Connect, for the chosen network.
    join_box: gtk::Box,
    join_label: gtk::Label,
    wifi_list: gtk::ListBox,
    wifis: RefCell<Vec<Wifi>>,
    wifi_password: gtk::Entry,
    join: gtk::Button,
    /// The status stays as it is meanwhile.
    joining: Cell<bool>,
    /// Why the last try didn't connect. Shown until it's online.
    join_failed: RefCell<String>,
    layouts: Lists,
    zones: Lists,
    disk_list: gtk::ListBox,
    no_disks: gtk::Label,
    disks: RefCell<Vec<Disk>>,
    disk: RefCell<Option<Disk>>,
    /// The ways to install on the chosen disk, one for each row.
    space_list: gtk::ListBox,
    space_note: gtk::Label,
    hows: RefCell<Vec<How>>,
    how: RefCell<Option<How>>,
    /// Opens GNOME Disks, to change the partitions by hand.
    edit_parts: gtk::Button,
    start_label: gtk::Label,
    /// Something is wrong that only another PC or USB stick fixes.
    blocked: Cell<bool>,
    refuses_adamite: Cell<bool>,
    fields: Fields,
    summary: gtk::Grid,
    /// Installs from the USB stick instead of downloading. Only where that's possible.
    offline: gtk::CheckButton,
    warnings: gtk::Box,
    start: gtk::Button,
    filling: gtk::ProgressBar,
    /// Since when the last button is held.
    held: Cell<Option<Instant>>,
    doing: gtk::Label,
    moving: gtk::ProgressBar,
    failure: gtk::Label,
    log: gtk::TextView,
    restart: gtk::Button,
    /// Repeats a direction of the controller while it's held.
    repeat: RefCell<Option<glib::SourceId>>,
}

pub fn open() {
    let title = gtk::Label::builder().css_classes(["title-2"]).build();
    let progress = gtk::Label::builder().css_classes(["dim-label"]).build();
    let titles = gtk::Box::new(gtk::Orientation::Vertical, 0);
    titles.append(&title);
    titles.append(&progress);
    let back = bar_button("Back");
    back.add_css_class("back");
    let next = bar_button("Next");
    next.add_css_class("suggested-action");
    let keyboard = bar_button("Keyboard");
    keyboard.add_css_class("opens-keys");
    let end = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    end.append(&badged(&keyboard, Button::B));
    end.append(&badged(&next, Button::Menu));
    let power = corner_button("system-shutdown-symbolic", "Power");
    end.append(&power);
    let bar = gtk::CenterBox::builder()
        .start_widget(&badged(&back, Button::B))
        .center_widget(&titles)
        .end_widget(&end)
        .css_classes(["bar"])
        .build();

    let stack = gtk::Stack::builder()
        .vexpand(true)
        // Or a page would have to be as high as the highest one, also above the touch keyboard.
        .vhomogeneous(false)
        .build();
    let battery = gtk::Label::builder().css_classes(["dim-label"]).build();
    let footer = gtk::Box::builder().spacing(12).css_classes(["bar"]).build();
    footer.append(&battery);
    let keys = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::SlideUp)
        .transition_duration(120)
        // Its keys expand, so it would take half the window even while it's closed.
        .vexpand(false)
        .build();
    let middle = gtk::Box::new(gtk::Orientation::Vertical, 0);
    middle.append(&bar);
    middle.append(&stack);
    middle.append(&footer);
    // On a large screen everything stays together, instead of the buttons going to the corners.
    let middle = adw::Clamp::builder()
        .orientation(gtk::Orientation::Vertical)
        .maximum_size(760)
        .tightening_threshold(760)
        .child(
            &adw::Clamp::builder()
                .maximum_size(1100)
                .tightening_threshold(1100)
                .child(&middle)
                .build(),
        )
        .vexpand(true)
        .build();
    let screen = gtk::Box::new(gtk::Orientation::Vertical, 0);
    screen.append(&middle);
    screen.append(&keys);
    let window = adw::Window::builder()
        .title("Install Adamite")
        .content(&screen)
        .maximized(true)
        .build();
    // Only restarting or turning off ends this, not a shortcut such as Alt+F4.
    window.connect_close_request(|_| glib::Propagation::Stop);

    let ui = Rc::new(Ui {
        window,
        stack,
        page: Cell::new(Page::Welcome),
        title,
        progress,
        back,
        next,
        keyboard,
        keys,
        footer,
        power,
        battery,
        problems: gtk::Box::new(gtk::Orientation::Vertical, 8),
        net_icon: gtk::Image::builder()
            .pixel_size(28)
            .css_classes(["net-icon"])
            .build(),
        net_title: text(""),
        net_detail: text(""),
        is_online: Cell::default(),
        connected_to: RefCell::default(),
        join_box: gtk::Box::new(gtk::Orientation::Vertical, 8),
        join_label: text(""),
        wifi_list: list("Wi-Fi network"),
        wifis: RefCell::default(),
        wifi_password: entry(true),
        join: bar_button("Connect"),
        joining: Cell::default(),
        join_failed: RefCell::default(),
        layouts: Lists::new(lists::layouts(), ["Layout", "Variant"]),
        zones: Lists::new(lists::time_zones(), ["Region", "City"]),
        disk_list: list("Disk"),
        no_disks: text(
            "No disk that Adamite can use. It needs one with at least 32 GB that can be erased.",
        ),
        disks: RefCell::default(),
        disk: RefCell::default(),
        space_list: list("Where to install"),
        space_note: text(""),
        hows: RefCell::default(),
        how: RefCell::default(),
        edit_parts: gtk::Button::builder()
            .label("Change partitions in GNOME Disks")
            .halign(gtk::Align::Start)
            .build(),
        start_label: gtk::Label::new(None),
        blocked: Cell::new(true),
        refuses_adamite: Cell::default(),
        fields: fields(),
        summary: gtk::Grid::builder()
            .column_spacing(18)
            .row_spacing(6)
            .build(),
        offline: gtk::CheckButton::with_label(
            "Install from this USB stick instead of downloading. Experimental, but works offline.",
        ),
        warnings: gtk::Box::new(gtk::Orientation::Vertical, 8),
        start: gtk::Button::builder()
            .css_classes(["destructive-action", "start"])
            .build(),
        filling: gtk::ProgressBar::builder()
            .css_classes(["filling"])
            .can_target(false)
            .build(),
        held: Cell::default(),
        doing: text(""),
        moving: gtk::ProgressBar::builder().pulse_step(0.04).build(),
        failure: text(""),
        log: gtk::TextView::builder()
            .editable(false)
            .cursor_visible(false)
            .monospace(true)
            .wrap_mode(gtk::WrapMode::WordChar)
            .css_classes(["log"])
            .build(),
        restart: choice_button("Restart"),
        repeat: RefCell::default(),
    });

    ui.add_pages();
    ui.connect_bar();
    ui.connect_lists();
    ui.refresh_join();
    ui.connect_fields();
    ui.connect_hold();
    ui.connect_escape();
    ui.connect_controller();
    let us = ui
        .layouts
        .groups
        .iter()
        .position(|g| g.item.id == "us")
        .unwrap_or(0);
    ui.layouts
        .first
        .select_row(ui.layouts.first.row_at_index(us as i32).as_ref());
    ui.go(Page::Welcome);
    ui.window.present();
    ui.keep_looking();
}

impl Ui {
    fn add_pages(self: &Rc<Self>) {
        let add = |page: Page, content: &gtk::Widget| {
            self.stack.add_named(content, Some(&page.name()));
        };
        add(Page::Welcome, &self.welcome_page());
        add(Page::Network, &self.network_page());
        add(
            Page::Keyboard,
            &page(
                "Only for a keyboard that you connect or that's built in. The touch keyboard doesn't change.",
                &self.layouts.place,
            ),
        );
        add(
            Page::TimeZone,
            &page(
                "Choose a city near you, with the same time.",
                &self.zones.place,
            ),
        );

        let disks = gtk::Box::new(gtk::Orientation::Vertical, 12);
        disks.append(&self.no_disks);
        disks.append(&scrolled(&self.disk_list));
        add(
            Page::Disk,
            &page(
                "Everything on the disk you choose will be erased at the end.",
                &disks,
            ),
        );

        let space = gtk::Box::new(gtk::Orientation::Vertical, 12);
        self.space_note.add_css_class("dim-label");
        space.append(&self.space_note);
        space.append(&scrolled(&self.space_list));
        space.append(&self.edit_parts);
        add(
            Page::Space,
            &page(
                "Install Adamite next to what's on the disk, or erase it all.",
                &space,
            ),
        );

        add(Page::User, &self.user_page());
        add(Page::Confirm, &self.confirm_page());

        let installing = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(24)
            .valign(gtk::Align::Center)
            .vexpand(true)
            .build();
        self.doing.add_css_class("title-4");
        installing.append(&self.doing);
        installing.append(&self.moving);
        installing.append(&text(
            "This takes a few minutes. Don't turn off the device or take out the USB stick.",
        ));
        add(Page::Installing, &page("", &installing));

        let done = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(24)
            .valign(gtk::Align::Center)
            .vexpand(true)
            .build();
        done.append(&text(
            "Press Restart, and take out the USB stick as soon as the screen turns black. Next to Windows, \
             choose Windows or Adamite in the menu that shows when the device starts.",
        ));
        self.restart.connect_clicked(|_| systemctl("reboot"));
        done.append(&self.restart);
        add(Page::Done, &page("", &done));

        add(Page::Failed, &self.failed_page());
    }

    fn welcome_page(&self) -> gtk::Widget {
        let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
        // From res/branding in Adamite's repository, with white letters for a dark background.
        let wordmark = gdk::Texture::from_bytes(&glib::Bytes::from_static(include_bytes!(
            "../data/adamite-wordmark.png"
        )))
        .expect("the wordmark is a PNG");
        // A scrolled page gets only its minimum height when the window is short, as on a 7-inch screen at
        // 2.25 times the size, so without one the picture shrank to a few pixels.
        let picture = gtk::Picture::builder()
            .paintable(&wordmark)
            .alternative_text("Adamite")
            .height_request(48)
            .build();
        // The picture is as wide as there's room for, and as high as that needs.
        content.append(
            &adw::Clamp::builder()
                .maximum_size(280)
                .child(&picture)
                .css_classes(["wordmark"])
                .build(),
        );
        content.append(&text(
            "This erases one disk of this device and installs Adamite on it. Nothing is erased before you \
             have answered a few questions and confirmed the last one.",
        ));
        content.append(&self.problems);
        let controls = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["card", "controls"])
            .build();
        for (class, name, how) in [
            (
                "touch",
                "Touch",
                "Tap what you want. A keyboard opens for typing.",
            ),
            (
                "controller",
                "Controller",
                "Move with the D-pad, choose with A, go back with B.",
            ),
            (
                "physical",
                "Keyboard",
                "Move with Tab and the arrow keys, choose with Enter.",
            ),
        ] {
            let row = gtk::Box::builder()
                .spacing(14)
                .css_classes(["control", class])
                .build();
            let tick = gtk::Image::builder()
                .icon_name("object-select-symbolic")
                .valign(gtk::Align::Center)
                .css_classes(["tick"])
                .build();
            row.append(&tick);
            let words = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(2)
                .hexpand(true)
                .build();
            words.append(
                &gtk::Label::builder()
                    .label(name)
                    .xalign(0.0)
                    .css_classes(["heading"])
                    .build(),
            );
            let how = text(how);
            how.add_css_class("dim-label");
            words.append(&how);
            row.append(&words);
            // What isn't there is faint. Reading that takes more than color.
            row.append(
                &gtk::Label::builder()
                    .label("Not connected")
                    .valign(gtk::Align::Center)
                    .css_classes(["missing"])
                    .build(),
            );
            controls.append(&row);
        }
        content.append(&controls);
        page("", &content)
    }

    fn network_page(&self) -> gtk::Widget {
        self.net_title.add_css_class("heading");
        self.net_detail.add_css_class("dim-label");
        let words = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(2)
            .valign(gtk::Align::Center)
            .hexpand(true)
            .build();
        words.append(&self.net_title);
        words.append(&self.net_detail);
        let status = gtk::Box::builder()
            .spacing(14)
            .css_classes(["card", "net-status"])
            .build();
        status.append(&self.net_icon);
        status.append(&words);

        self.wifi_password.set_hexpand(true);
        self.wifi_password
            .update_property(&[gtk::accessible::Property::Label("Wi-Fi password")]);
        self.wifi_password.set_placeholder_text(Some("Password"));
        self.join.add_css_class("suggested-action");
        let typing = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        typing.append(&self.wifi_password);
        typing.append(&self.join);
        self.join_label.add_css_class("heading");
        self.join_box.add_css_class("card");
        self.join_box.add_css_class("join");
        self.join_box.append(&self.join_label);
        self.join_box.append(&typing);

        let networks = gtk::Label::builder()
            .label("Wi-Fi networks")
            .xalign(0.0)
            .css_classes(["heading", "dim-label"])
            .build();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.append(&status);
        content.append(&networks);
        content.append(&scrolled(&self.wifi_list));
        content.append(&self.join_box);
        page(
            "Connecting is recommended, but not necessary. With the internet, the newest Adamite is downloaded \
             while installing. Without it, Adamite is copied from this USB stick instead.",
            &content,
        )
    }

    fn show_network(&self, icon: &str, title: &str, detail: &str) {
        self.net_icon.set_icon_name(Some(icon));
        set_class(&self.net_icon, "on", self.is_online.get());
        self.net_title.set_label(title);
        self.net_detail.set_label(detail);
        self.net_detail.set_visible(!detail.is_empty());
    }

    fn user_page(&self) -> gtk::Widget {
        let f = &self.fields;
        let grid = gtk::Grid::builder()
            .column_homogeneous(true)
            .column_spacing(18)
            .row_spacing(8)
            .build();
        let labels = [
            "Full name",
            "Username",
            "Password",
            "Password again",
            "Device name",
            "User ID",
            "Group ID",
        ];
        let places = [(0, 0), (1, 0), (0, 1), (1, 1), (0, 2), (0, 4), (1, 4)];
        for ((entry, label), (column, row)) in f.all().into_iter().zip(labels).zip(places) {
            let caption = gtk::Label::builder()
                .label(label)
                .xalign(0.0)
                .mnemonic_widget(entry)
                .build();
            let both = gtk::Box::new(gtk::Orientation::Vertical, 2);
            both.append(&caption);
            both.append(entry);
            grid.attach(&both, column, row, 1, 1);
            if row == 4 {
                f.own_ids
                    .bind_property("active", &both, "visible")
                    .sync_create()
                    .build();
            }
        }
        let show = gtk::CheckButton::builder()
            .label("Show the password")
            .valign(gtk::Align::End)
            .build();
        for entry in [&f.password, &f.repeated] {
            show.bind_property("active", entry, "visibility")
                .sync_create()
                .build();
        }
        grid.attach(&show, 1, 2, 1, 1);
        grid.attach(&f.own_ids, 0, 3, 2, 1);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
        content.append(&f.message);
        content.append(&grid);
        page("", &content)
    }

    fn confirm_page(&self) -> gtk::Widget {
        let face = gtk::Overlay::builder().child(&self.filling).build();
        face.add_overlay(&self.start_label);
        self.start.set_child(Some(&face));
        self.start.update_property(&[
            gtk::accessible::Property::Label("Erase the disk and install"),
            gtk::accessible::Property::Description("Hold for 2 seconds"),
        ]);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 14);
        content.append(&self.warnings);
        content.append(&self.summary);
        content.append(&self.offline);
        content.append(&badged(&self.start, Button::A));
        page("", &content)
    }

    fn failed_page(self: &Rc<Self>) -> gtk::Widget {
        let again = bar_button("Try again");
        again.add_css_class("suggested-action");
        let change = bar_button("Change something");
        let off = bar_button("Turn off");
        let ui = self;
        again.connect_clicked(glib::clone!(
            #[strong]
            ui,
            move |_| {
                // What's on the disk changed, but it has to be the same disk.
                let disk = ui.disk.borrow().as_ref().and_then(Disk::refreshed);
                ui.disk.replace(disk);
                let beside = !matches!(*ui.how.borrow(), Some(How::Erase) | None);
                ui.go(match ui.disk.borrow().is_some() {
                    // The partitions changed, so the ways to fit Adamite in may have too.
                    true if beside => Page::Space,
                    true => Page::Confirm,
                    false => Page::Disk,
                });
            }
        ));
        change.connect_clicked(glib::clone!(
            #[strong]
            ui,
            move |_| {
                ui.choose_no_disk();
                ui.go(Page::Disk);
            }
        ));
        off.connect_clicked(|_| systemctl("poweroff"));
        let buttons = gtk::Box::builder()
            .spacing(12)
            .halign(gtk::Align::Center)
            .build();
        for button in [&again, &change, &off] {
            buttons.append(button);
        }
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.append(&self.failure);
        content.append(&buttons);
        let log = scrolled(&self.log);
        log.set_min_content_height(160);
        content.append(&log);
        page("", &content)
    }

    fn connect_bar(self: &Rc<Self>) {
        let ui = self;
        self.back.connect_clicked(glib::clone!(
            #[strong]
            ui,
            move |_| ui.go_back()
        ));
        self.next.connect_clicked(glib::clone!(
            #[strong]
            ui,
            move |_| ui.go_on()
        ));
        self.power.connect_clicked(glib::clone!(
            #[strong]
            ui,
            move |_| ui.power_menu()
        ));
        self.keyboard.connect_clicked(glib::clone!(
            #[strong]
            ui,
            move |_| ui.show_keys(!ui.keys.reveals_child())
        ));
    }

    fn connect_lists(self: &Rc<Self>) {
        let ui = self;
        for (lists, choose) in [(&self.layouts, true), (&self.zones, false)] {
            // The first row of a list can't stand for a choice nobody made, except for the standard variant.
            let is_layouts = choose;
            lists.first.connect_row_selected(glib::clone!(
                #[strong]
                ui,
                move |_, _| {
                    ui.lists(is_layouts).fill_second(choose);
                    ui.refresh_bar();
                }
            ));
            lists.second.connect_row_selected(glib::clone!(
                #[strong]
                ui,
                move |_, _| {
                    if is_layouts {
                        ui.use_layout();
                    }
                    ui.refresh_bar();
                }
            ));
            lists.first.connect_row_activated(glib::clone!(
                #[strong]
                ui,
                move |_, _| {
                    let second = &ui.lists(is_layouts).second;
                    if let Some(row) = second.selected_row().or_else(|| second.row_at_index(0)) {
                        row.grab_focus();
                    }
                }
            ));
            lists.second.connect_row_activated(glib::clone!(
                #[strong]
                ui,
                move |_, _| {
                    ui.next.grab_focus();
                }
            ));
        }
        self.disk_list.connect_row_selected(glib::clone!(
            #[strong]
            ui,
            move |list, _| {
                let disk = selected(list).and_then(|i| ui.disks.borrow().get(i).cloned());
                ui.disk.replace(disk);
                ui.refresh_bar();
            }
        ));
        self.disk_list.connect_row_activated(glib::clone!(
            #[strong]
            ui,
            move |_, _| {
                ui.next.grab_focus();
            }
        ));
        self.space_list.connect_row_selected(glib::clone!(
            #[strong]
            ui,
            move |list, _| {
                let how = selected(list).and_then(|i| ui.hows.borrow().get(i).cloned());
                ui.how.replace(how);
                ui.refresh_bar();
            }
        ));
        self.edit_parts.connect_clicked(glib::clone!(
            #[strong]
            ui,
            move |_| ui.edit_partitions()
        ));
        self.space_list.connect_row_activated(glib::clone!(
            #[strong]
            ui,
            move |_, _| {
                ui.next.grab_focus();
            }
        ));
        self.wifi_list.connect_row_selected(glib::clone!(
            #[strong]
            ui,
            move |_, _| ui.refresh_join()
        ));
        self.wifi_list.connect_row_activated(glib::clone!(
            #[strong]
            ui,
            move |_, _| {
                if WidgetExt::is_visible(&ui.join_box) && WidgetExt::is_visible(&ui.wifi_password) {
                    ui.wifi_password.grab_focus();
                } else {
                    ui.join();
                }
            }
        ));
        self.wifi_password.connect_activate(glib::clone!(
            #[strong]
            ui,
            move |_| ui.join()
        ));
        self.join.connect_clicked(glib::clone!(
            #[strong]
            ui,
            move |_| ui.join()
        ));
        self.offline.connect_toggled(glib::clone!(
            #[strong]
            ui,
            move |_| ui.fill_summary()
        ));
    }

    fn lists(&self, layouts: bool) -> &Lists {
        if layouts { &self.layouts } else { &self.zones }
    }

    /// Makes the installer use the chosen layout too. Otherwise a password typed on a physical keyboard
    /// would be saved with other characters than the new system gets for the same keys.
    fn use_layout(&self) {
        const SCHEMA: &str = "org.gnome.desktop.input-sources";
        let (Some(group), Some(variant)) = (self.layouts.group(), self.layouts.item()) else {
            return;
        };
        let known = gio::SettingsSchemaSource::default().and_then(|s| s.lookup(SCHEMA, true));
        if known.is_none() {
            return;
        }
        let layout = &group.item.id;
        let id = if variant.id.is_empty() {
            layout.clone()
        } else {
            format!("{layout}+{}", variant.id)
        };
        if let Err(e) =
            gio::Settings::new(SCHEMA).set_value("sources", &vec![("xkb", id)].to_variant())
        {
            eprintln!("can't change the keyboard layout: {e}");
        }
    }

    fn connect_fields(self: &Rc<Self>) {
        let ui = self;
        self.fields.full_name.connect_changed(glib::clone!(
            #[strong]
            ui,
            move |entry| {
                let f = &ui.fields;
                if f.name.text() == *f.suggested.borrow() {
                    let name = user::suggest_name(&entry.text());
                    f.suggested.replace(name.clone());
                    f.name.set_text(&name);
                }
            }
        ));
        for (i, entry) in self.fields.all().into_iter().enumerate() {
            entry.connect_activate(glib::clone!(
                #[strong]
                ui,
                // Past the IDs while they're hidden.
                move |_| match ui.fields.all()[i + 1..]
                    .iter()
                    .find(|e| WidgetExt::is_visible(**e))
                {
                    Some(next) => {
                        next.grab_focus();
                    }
                    None => ui.go_on(),
                }
            ));
            entry.connect_changed(glib::clone!(
                #[strong]
                ui,
                move |_| ui.fields.message.set_visible(false)
            ));
        }
        for entry in self.fields.all().into_iter().chain([&self.wifi_password]) {
            let touch = gtk::GestureClick::builder()
                .touch_only(true)
                .propagation_phase(gtk::PropagationPhase::Capture)
                .build();
            touch.connect_pressed(glib::clone!(
                #[strong]
                ui,
                move |_, _, _, _| ui.show_keys(true)
            ));
            entry.add_controller(touch);
        }
    }

    /// The last button acts after being held with a finger, the mouse, Enter or the space bar. A
    /// controller calls `hold` itself.
    fn connect_hold(self: &Rc<Self>) {
        let ui = self;
        let finger = gtk::GestureClick::builder()
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        finger.connect_pressed(glib::clone!(
            #[strong]
            ui,
            move |_, _, _, _| ui.hold(true)
        ));
        finger.connect_end(glib::clone!(
            #[strong]
            ui,
            move |_, _| ui.hold(false)
        ));
        self.start.add_controller(finger);
        let keys = gtk::EventControllerKey::builder()
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let is_enter = |key| matches!(key, gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space);
        keys.connect_key_pressed(glib::clone!(
            #[strong]
            ui,
            move |_, key, _, _| {
                if !is_enter(key) {
                    return glib::Propagation::Proceed;
                }
                ui.hold(true);
                glib::Propagation::Stop
            }
        ));
        keys.connect_key_released(glib::clone!(
            #[strong]
            ui,
            move |_, key, _, _| {
                if is_enter(key) {
                    ui.hold(false);
                }
            }
        ));
        self.start.add_controller(keys);
        // The button lets go of everything if it loses the focus meanwhile.
        self.start.connect_has_focus_notify(glib::clone!(
            #[strong]
            ui,
            move |button| {
                if !button.has_focus() {
                    ui.hold(false);
                }
            }
        ));
    }

    fn hold(self: &Rc<Self>, down: bool) {
        if !down {
            self.held.set(None);
            self.filling.set_fraction(0.0);
            return;
        }
        // A key repeats while it's held.
        if self.held.get().is_some() || self.page.get() != Page::Confirm {
            return;
        }
        let since = Instant::now();
        self.held.set(Some(since));
        let ui = self;
        self.filling.add_tick_callback(glib::clone!(
            #[strong]
            ui,
            move |bar, _| {
                if ui.held.get() != Some(since) {
                    return glib::ControlFlow::Break;
                }
                let part = since.elapsed().as_secs_f64() / HOLD.as_secs_f64();
                bar.set_fraction(part.min(1.0));
                if part < 1.0 {
                    return glib::ControlFlow::Continue;
                }
                ui.hold(false);
                ui.install();
                glib::ControlFlow::Break
            }
        ));
    }

    fn connect_escape(self: &Rc<Self>) {
        let ui = self;
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[strong]
            ui,
            move |_, key, _, _| {
                if key != gdk::Key::Escape {
                    return glib::Propagation::Proceed;
                }
                ui.escape();
                glib::Propagation::Stop
            }
        ));
        self.window.add_controller(keys);
    }

    fn escape(self: &Rc<Self>) {
        if let Some(menu) = self.window.visible_dialog() {
            menu.close();
        } else if self.keys.reveals_child() {
            self.show_keys(false);
        } else if self.back.is_visible() {
            self.go_back();
        }
    }

    fn go_back(self: &Rc<Self>) {
        if let Some(page) = self.page.get().step(-1) {
            self.go(page);
        }
    }

    fn go_on(self: &Rc<Self>) {
        if !self.next.is_visible() || !self.next.is_sensitive() {
            return;
        }
        if self.page.get() == Page::User
            && let Err((entry, problem)) = self.fields.check()
        {
            let message = &self.fields.message;
            message.set_label(problem);
            message.set_visible(true);
            message.announce(problem, gtk::AccessibleAnnouncementPriority::High);
            entry.grab_focus();
            // The message moved it down, maybe out of sight.
            let entry = entry.clone();
            glib::timeout_add_local_once(Duration::from_millis(60), move || show_middle(&entry));
            return;
        }
        if let Some(page) = self.page.get().step(1) {
            self.go(page);
        }
    }

    /// Covers the window with the power choices, as in adamite-greeter.
    fn power_menu(self: &Rc<Self>) {
        self.show_keys(false);
        let choices = gtk::Box::builder().spacing(12).homogeneous(true).build();
        let cancel = gtk::Button::builder()
            .label("Cancel")
            .halign(gtk::Align::Center)
            .build();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 24);
        let nothing = text("Nothing has been installed. You can start again at any time.");
        nothing.set_halign(gtk::Align::Center);
        content.append(&nothing);
        content.append(&choices);
        content.append(&cancel);
        let menu = adw::Dialog::builder()
            .title("Power")
            .child(&content)
            .follows_content_size(true)
            .presentation_mode(adw::DialogPresentationMode::Floating)
            // There's no second question, so pressing Enter twice must not turn the device off.
            .focus_widget(&cancel)
            .build();
        menu.add_css_class("power");
        cancel.connect_clicked(glib::clone!(
            #[weak]
            menu,
            move |_| {
                menu.close();
            }
        ));
        for (icon, label, command) in [
            ("system-shutdown-symbolic", "Power off", "poweroff"),
            ("system-reboot-symbolic", "Restart", "reboot"),
            ("weather-clear-night-symbolic", "Sleep", "suspend"),
        ] {
            let face = gtk::Box::new(gtk::Orientation::Vertical, 12);
            face.set_valign(gtk::Align::Center);
            face.append(&gtk::Image::builder().icon_name(icon).pixel_size(48).build());
            face.append(&gtk::Label::new(Some(label)));
            let button = gtk::Button::builder()
                .child(&face)
                .css_classes(["power-choice"])
                .build();
            button.update_property(&[gtk::accessible::Property::Label(label)]);
            button.connect_clicked(glib::clone!(
                #[weak]
                menu,
                move |_| {
                    menu.close();
                    systemctl(command);
                }
            ));
            choices.append(&button);
        }
        menu.present(Some(&self.window));
    }

    fn go(self: &Rc<Self>, page: Page) {
        self.show_keys(false);
        self.hold(false);
        self.page.set(page);
        let chosen = self.disk.borrow().is_some();
        match page {
            Page::Confirm => {
                // Without the internet, downloading can't work.
                // Not `is_visible`, which is false until the page shows.
                if !self.is_online.get() && self.offline.get_visible() {
                    self.offline.set_active(true);
                }
                self.fill_summary();
            }
            Page::Disk => self.look_for_disks(),
            Page::Network => self.look_for_networks(),
            Page::Space => self.look_for_room(),
            _ => {}
        }
        // Otherwise GTK moves the focus to the first row of the next page's list, and selects it.
        GtkWindowExt::set_focus(&self.window, gtk::Widget::NONE);
        self.stack.set_visible_child_name(&page.name());
        self.title.set_label(page.title());
        let step = Page::QUESTIONS
            .iter()
            .position(|p| *p == page)
            .filter(|i| *i > 0);
        let steps = Page::QUESTIONS.len() - 1;
        self.progress
            .set_label(&step.map_or(String::new(), |i| format!("{i} of {steps}")));
        self.progress.set_visible(step.is_some());
        self.refresh_bar();

        let lists = match page {
            Page::Keyboard => Some(&self.layouts.first),
            Page::TimeZone => Some(&self.zones.first),
            Page::Disk => Some(&self.disk_list),
            Page::Network => Some(&self.wifi_list),
            Page::Space => Some(&self.space_list),
            _ => None,
        };
        let row = lists.and_then(|list| list.selected_row().or_else(|| list.row_at_index(0)));
        let focus: gtk::Widget = match page {
            _ if row.is_some() => row.unwrap().upcast(),
            Page::User => self.fields.full_name.clone().upcast(),
            Page::Confirm => self.back.clone().upcast(),
            Page::Done => self.restart.clone().upcast(),
            Page::Failed => {
                let child = self.stack.visible_child();
                child
                    .and_then(|c| first_button(&c))
                    .unwrap_or_else(|| self.back.clone().upcast())
            }
            _ => self.next.clone().upcast(),
        };
        focus.grab_focus();
        // Whatever GTK does with the focus, no disk may be selected that nobody chose.
        if page == Page::Disk && !chosen {
            self.choose_no_disk();
            self.refresh_bar();
        }
        // A list can only scroll to its chosen row once it has a size.
        if let Ok(row) = focus.downcast::<gtk::ListBoxRow>() {
            glib::timeout_add_local_once(Duration::from_millis(60), move || show_middle(&row));
        }
    }

    /// Shows only the buttons that work on this page.
    fn refresh_bar(&self) {
        let page = self.page.get();
        let question = page.step(0).is_some();
        self.back.set_visible(question && page != Page::Welcome);
        self.next.set_visible(question && page != Page::Confirm);
        self.next.set_sensitive(match page {
            Page::Welcome => !self.blocked.get(),
            Page::Keyboard => self.layouts.item().is_some(),
            Page::TimeZone => self.zones.item().is_some(),
            Page::Disk => self.disk.borrow().is_some(),
            Page::Space => self.how.borrow().is_some(),
            _ => true,
        });
        self.keyboard
            .set_visible(matches!(page, Page::User | Page::Network));
        self.power.set_visible(question);
        for button in [&self.back, &self.next, &self.keyboard] {
            // Or the picture of the controller's button would stay behind.
            if let Some(place) = button.parent() {
                // Not `is_visible`, which is false until the window is open.
                place.set_visible(button.get_visible());
            }
        }
    }

    fn show_keys(self: &Rc<Self>, show: bool) {
        self.footer.set_visible(!show);
        self.keys.set_reveal_child(show);
        set_class(&self.window, "typing", show);
    }

    /// Looks at what can change while the window is open: disks, the battery and the controls.
    fn keep_looking(self: &Rc<Self>) {
        let ui = self;
        glib::spawn_future_local(glib::clone!(
            #[strong]
            ui,
            async move {
                // These can't change.
                let (memory, refuses, offline) = wait(|| {
                    (
                        machine::enough_memory(),
                        machine::refuses_adamite(),
                        install::can_install_offline(),
                    )
                })
                .await;
                ui.refuses_adamite.set(refuses);
                ui.offline.set_visible(offline);
                loop {
                    if matches!(ui.page.get(), Page::Welcome | Page::Disk) {
                        let disks = wait(disk::list).await;
                        ui.set_disks(disks);
                        ui.show_problems(memory);
                    }
                    // Also before, so the list is there when the page opens.
                    if matches!(ui.page.get(), Page::Welcome | Page::Network) {
                        ui.look_for_networks();
                    }
                    ui.show_battery(wait(machine::battery).await);
                    ui.show_controls();
                    glib::timeout_future_seconds(2).await;
                }
            }
        ));
    }

    fn look_for_networks(self: &Rc<Self>) {
        let ui = self;
        glib::spawn_future_local(glib::clone!(
            #[strong]
            ui,
            async move {
                let (online, wifis) = wait(|| (network::connected(), network::wifis())).await;
                ui.is_online.set(online.is_some());
                if online.is_some() {
                    ui.join_failed.take();
                }
                if !ui.joining.get() {
                    let failed = ui.join_failed.borrow().clone();
                    match &online {
                        Some(name) => ui.show_network(
                            "network-wireless-signal-excellent-symbolic",
                            &if name.is_empty() {
                                "Connected to the internet".into()
                            } else {
                                format!("Connected to {name}")
                            },
                            "The newest Adamite will be downloaded while installing.",
                        ),
                        None if !failed.is_empty() => ui.show_network(
                            "dialog-warning-symbolic",
                            "Not connected",
                            &failed,
                        ),
                        None => ui.show_network(
                            "network-wireless-offline-symbolic",
                            "Not connected",
                            "Choose a network below, or connect a cable. You can also go on without.",
                        ),
                    }
                }
                ui.set_wifis(wifis, online.unwrap_or_default());
            }
        ));
    }

    /// Like `set_disks`: the list only changes when the networks do, not their signal.
    fn set_wifis(&self, wifis: Vec<Wifi>, connected: String) {
        let same = |a: &[Wifi], b: &[Wifi]| {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(a, b)| a.name == b.name && a.secured == b.secured)
        };
        if same(&self.wifis.borrow(), &wifis) && *self.connected_to.borrow() == connected {
            return;
        }
        let focused = self
            .wifi_list
            .state_flags()
            .contains(gtk::StateFlags::FOCUS_WITHIN);
        let chosen = selected(&self.wifi_list)
            .and_then(|i| self.wifis.borrow().get(i).map(|w| w.name.clone()));
        self.wifi_list.remove_all();
        for wifi in &wifis {
            self.wifi_list
                .append(&wifi_row(wifi, wifi.name == connected));
        }
        let row = wifis.iter().position(|w| Some(&w.name) == chosen.as_ref());
        self.wifis.replace(wifis);
        self.connected_to.replace(connected);
        if let Some(i) = row {
            self.wifi_list
                .select_row(self.wifi_list.row_at_index(i as i32).as_ref());
        }
        if focused {
            match self
                .wifi_list
                .selected_row()
                .or_else(|| self.wifi_list.row_at_index(0))
            {
                Some(row) => row.grab_focus(),
                None => self.next.grab_focus(),
            };
        }
        self.refresh_join();
    }

    fn chosen_wifi(&self) -> Option<Wifi> {
        selected(&self.wifi_list).and_then(|i| self.wifis.borrow().get(i).cloned())
    }

    fn refresh_join(&self) {
        let wifi = self.chosen_wifi();
        let connected = wifi
            .as_ref()
            .is_some_and(|w| *self.connected_to.borrow() == w.name);
        self.join_box.set_visible(wifi.is_some() && !connected);
        self.wifi_password
            .set_visible(wifi.as_ref().is_some_and(|w| w.secured));
        if let Some(wifi) = &wifi {
            self.join_label.set_label(&if wifi.secured {
                format!("Password for {}", wifi.name)
            } else {
                format!("{} is open and needs no password", wifi.name)
            });
        }
        self.join
            .set_sensitive(wifi.is_some() && !self.joining.get());
    }

    fn join(self: &Rc<Self>) {
        let Some(wifi) = self.chosen_wifi() else {
            return;
        };
        if self.joining.get() {
            return;
        }
        self.joining.set(true);
        self.refresh_join();
        self.show_keys(false);
        self.show_network(
            "network-wireless-acquiring-symbolic",
            &format!("Connecting to {}…", wifi.name),
            "",
        );
        let password = self.wifi_password.text().to_string();
        let ui = self;
        glib::spawn_future_local(glib::clone!(
            #[strong]
            ui,
            async move {
                let name = wifi.name.clone();
                let result = wait(move || network::connect(&wifi, &password)).await;
                ui.joining.set(false);
                ui.refresh_join();
                match result {
                    Ok(()) => {
                        ui.wifi_password.set_text("");
                        ui.look_for_networks();
                        ui.next.grab_focus();
                    }
                    Err(why) => {
                        let message = format!("Couldn't connect to {name}. {why}");
                        ui.join_failed.replace(message.clone());
                        ui.show_network("dialog-warning-symbolic", "Not connected", &message);
                        ui.net_title
                            .announce(&message, gtk::AccessibleAnnouncementPriority::High);
                    }
                }
            }
        ));
    }

    /// The ways to install on the chosen disk. Looking at Windows can take a few seconds.
    fn look_for_room(self: &Rc<Self>) {
        let Some(disk) = self.disk.borrow().clone() else {
            return;
        };
        self.space_list.remove_all();
        self.hows.replace(Vec::new());
        self.space_note.set_label("Looking at what's on the disk…");
        self.space_note.set_visible(true);
        let ui = self;
        glib::spawn_future_local(glib::clone!(
            #[strong]
            ui,
            async move {
                let looked = disk.clone();
                let found = wait(move || {
                    if looked.parts.is_empty() {
                        return Ok(Vec::new());
                    }
                    beside::ways(&looked, |n| beside::ntfs_min(&looked.partition(n)))
                })
                .await;
                // Someone went back and chose another disk meanwhile.
                if ui.disk.borrow().as_ref() != Some(&disk) {
                    return;
                }
                let mut hows: Vec<How> = match &found {
                    Ok(ways) => ways.iter().cloned().map(How::Beside).collect(),
                    Err(_) => Vec::new(),
                };
                hows.push(How::Erase);
                let own = if disk.parts.is_empty() {
                    Ok(Vec::new())
                } else {
                    beside::own_choices(&disk)
                };
                for how in own.as_ref().map_or(&[][..], Vec::as_slice) {
                    if !hows.contains(how) {
                        hows.push(how.clone());
                    }
                }
                match (&found, &own) {
                    (Err(why), _) => ui
                        .space_note
                        .set_label(&format!("Adamite can't go next to what's there. {why}")),
                    (_, Err(why)) => ui.space_note.set_label(why),
                    _ => ui.space_note.set_visible(false),
                }
                for how in &hows {
                    ui.space_list.append(&how_row(&disk, how));
                }
                let chosen = ui.how.borrow().clone();
                let row = hows.iter().position(|h| Some(h) == chosen.as_ref());
                ui.hows.replace(hows);
                match row {
                    Some(i) => ui
                        .space_list
                        .select_row(ui.space_list.row_at_index(i as i32).as_ref()),
                    None => {
                        ui.space_list.unselect_all();
                        ui.how.replace(None);
                    }
                }
                ui.refresh_bar();
                if ui.page.get() == Page::Space
                    && let Some(row) = ui
                        .space_list
                        .selected_row()
                        .or_else(|| ui.space_list.row_at_index(0))
                {
                    row.grab_focus();
                }
            }
        ));
    }

    /// Opens GNOME Disks on the chosen disk, and looks again once it's closed.
    fn edit_partitions(self: &Rc<Self>) {
        let Some(disk) = self.disk.borrow().clone() else {
            return;
        };
        let child = Command::new("gnome-disks")
            .args(["--block-device", &disk.path()])
            .spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(e) => {
                self.space_note
                    .set_label(&format!("GNOME Disks didn't open: {e}"));
                self.space_note.set_visible(true);
                return;
            }
        };
        self.edit_parts.set_sensitive(false);
        self.space_note
            .set_label("Change the partitions in GNOME Disks, then close it to come back here.");
        self.space_note.set_visible(true);
        let ui = self;
        glib::spawn_future_local(glib::clone!(
            #[strong]
            ui,
            async move {
                let _ = wait(move || child.wait()).await;
                ui.edit_parts.set_sensitive(true);
                let disk = wait(move || disk.refreshed()).await;
                let gone = disk.is_none();
                ui.disk.replace(disk);
                if gone {
                    // Something on it is in use now, or it was unplugged.
                    ui.go(Page::Disk);
                } else if ui.page.get() == Page::Space {
                    ui.look_for_room();
                }
            }
        ));
    }

    fn look_for_disks(self: &Rc<Self>) {
        let ui = self;
        glib::spawn_future_local(glib::clone!(
            #[strong]
            ui,
            async move { ui.set_disks(wait(disk::list).await) }
        ));
    }

    fn set_disks(&self, disks: Result<Vec<Disk>, String>) {
        let disks = disks.unwrap_or_else(|e| {
            eprintln!("{e}");
            Vec::new()
        });
        self.no_disks.set_visible(disks.is_empty());
        if *self.disks.borrow() == disks {
            return;
        }
        let focused = self
            .disk_list
            .state_flags()
            .contains(gtk::StateFlags::FOCUS_WITHIN);
        // Emptying the list forgets the choice.
        let chosen = self.disk.borrow().clone();
        self.disk_list.remove_all();
        for disk in &disks {
            self.disk_list.append(&disk_row(disk));
        }
        let row = disks.iter().position(|d| Some(d) == chosen.as_ref());
        self.disks.replace(disks);
        match row {
            Some(i) => self
                .disk_list
                .select_row(self.disk_list.row_at_index(i as i32).as_ref()),
            None => self.choose_no_disk(),
        }
        if focused {
            let row = self
                .disk_list
                .selected_row()
                .or_else(|| self.disk_list.row_at_index(0));
            match row {
                Some(row) => row.grab_focus(),
                None => self.back.grab_focus(),
            };
        }
        self.refresh_bar();
    }

    fn choose_no_disk(&self) {
        self.disk_list.unselect_all();
        self.disk.replace(None);
    }

    fn show_problems(&self, memory: bool) {
        let mut problems = Vec::new();
        if !memory {
            problems.push("This device doesn't have enough memory. Adamite needs at least 4 GB.");
        }
        if self.disks.borrow().is_empty() {
            problems
                .push("There's no disk that Adamite can use. It needs one with at least 32 GB.");
        }
        self.blocked.set(!problems.is_empty());
        if self.refuses_adamite.get() {
            problems.push(SECURE_BOOT);
        }
        // Filling it again would only flicker.
        let shown = children(&self.problems).filter_map(|w| w.downcast::<gtk::Label>().ok());
        if !shown.map(|l| l.label()).eq(problems.iter().copied()) {
            fill_warnings(&self.problems, &problems);
        }
        let was = self.next.is_sensitive();
        self.refresh_bar();
        if !was && self.next.is_sensitive() && self.page.get() == Page::Welcome {
            self.next.grab_focus();
        }
    }

    fn show_battery(&self, battery: Option<machine::Battery>) {
        self.battery.set_visible(battery.is_some());
        if let Some(battery) = battery {
            let power = if battery.plugged_in {
                ", plugged in"
            } else {
                ""
            };
            self.battery
                .set_label(&format!("Battery {}%{power}", battery.percent));
        }
    }

    fn show_controls(&self) {
        let display = gtk::prelude::WidgetExt::display(&self.window);
        let seat = gdk::prelude::DisplayExt::default_seat(&display);
        let has = seat.map_or(gdk::SeatCapabilities::empty(), |s| s.capabilities());
        for (class, there) in [
            ("has-touch", has.contains(gdk::SeatCapabilities::TOUCH)),
            (
                "has-physical",
                has.contains(gdk::SeatCapabilities::KEYBOARD),
            ),
        ] {
            set_class(&self.window, class, there);
        }
    }

    fn fill_summary(&self) {
        while let Some(child) = self.summary.first_child() {
            self.summary.remove(&child);
        }
        let f = &self.fields;
        let keyboard = match (self.layouts.group(), self.layouts.item()) {
            (Some(group), Some(variant)) if variant.id.is_empty() => group.item.name.clone(),
            (_, Some(variant)) => variant.name.clone(),
            _ => String::new(),
        };
        let disk = self.disk.borrow();
        let user = f.user();
        let who = if user.full_name.is_empty() {
            user.name
        } else {
            format!("{} ({})", user.full_name, user.name)
        };
        let ids = f.own_ids.is_active().then(|| {
            (
                "User and group ID",
                format!("{} and {}", user.uid, user.gid),
            )
        });
        for (i, (name, value)) in [
            Some(("Disk", disk.as_ref().map(describe).unwrap_or_default())),
            Some((
                "How",
                match &*self.how.borrow() {
                    Some(how @ (How::Beside(_) | How::Partition { .. })) => {
                        let (title, about) = how_words(disk.as_ref(), how);
                        format!("{title}. {about}")
                    }
                    _ => "Erase the whole disk".into(),
                },
            )),
            Some(("User", who)),
            ids,
            Some(("Device name", f.hostname.text().into())),
            Some(("Keyboard", keyboard)),
            Some((
                "Time zone",
                self.zones
                    .item()
                    .map(|zone| zone.name.clone())
                    .unwrap_or_default(),
            )),
            Some((
                "Adamite",
                if self.offline.is_active() {
                    "Copied from this USB stick (experimental)"
                } else {
                    "Downloaded while installing. Needs the internet."
                }
                .into(),
            )),
            Some((
                "Encryption",
                "None. Anyone who has the disk can read your files.".into(),
            )),
        ]
        .into_iter()
        .flatten()
        .enumerate()
        {
            let name = gtk::Label::builder()
                .label(name)
                .xalign(1.0)
                .css_classes(["dim-label"])
                .build();
            name.set_valign(gtk::Align::Start);
            self.summary.attach(&name, 0, i as i32, 1, 1);
            let value = text(&value);
            value.set_hexpand(true);
            self.summary.attach(&value, 1, i as i32, 1, 1);
        }
        let how = self.how.borrow().clone();
        let erased = match (&how, disk.as_ref()) {
            (
                Some(How::Beside(Beside {
                    shrink: Some(_), ..
                })),
                _,
            ) => {
                "Windows will be made smaller. Back up your files first: if the power goes off meanwhile, \
                 they can be lost. Windows checks its disk once when it starts next, which is normal."
            }
            (Some(How::Beside(_)), _) => "Nothing else on this disk changes.",
            (Some(How::Partition { .. }), _) => {
                "Everything on this partition will be erased. There's no way back. Nothing else on the \
                 disk changes."
            }
            (_, Some(disk)) if disk.windows => {
                "Windows and everything else on this disk will be erased. There's no way back."
            }
            _ => "Everything on this disk will be erased. There's no way back.",
        };
        self.start_label.set_label(match &how {
            Some(How::Beside(Beside {
                shrink: Some(_), ..
            })) => "Hold to make Windows smaller and install",
            Some(How::Beside(_)) => "Hold to install",
            Some(How::Partition { .. }) => "Hold to erase the partition and install",
            _ => "Hold to erase the disk and install",
        });
        let mut warnings = vec![erased];
        if self.refuses_adamite.get() {
            warnings.push(SECURE_BOOT);
        }
        if machine::battery().is_some_and(machine::Battery::is_low) {
            warnings.push("The battery is low. Connect the charger first.");
        }
        fill_warnings(&self.warnings, &warnings);
    }

    fn install(self: &Rc<Self>) {
        let (Some(disk), Some(layout), Some(variant), Some(zone), Some(how)) = (
            self.disk.borrow().clone(),
            self.layouts.group(),
            self.layouts.item(),
            self.zones.item(),
            self.how.borrow().clone(),
        ) else {
            return;
        };
        let copying = match &how {
            How::Erase => "Erasing the disk and copying Adamite",
            How::Beside(_) | How::Partition { .. } => "Copying Adamite",
        };
        let making_room = match &how {
            How::Beside(Beside {
                shrink: Some(_), ..
            }) => "Making Windows smaller",
            How::Partition { .. } => "Erasing the partition",
            _ => "Making room for Adamite",
        };
        let choices = Choices {
            disk,
            user: self.fields.user(),
            layout: layout.item.id.clone(),
            variant: variant.id.clone(),
            time_zone: zone.id.clone(),
            hostname: self.fields.hostname.text().into(),
            source: if self.offline.is_active() {
                install::Source::ThisStick
            } else {
                install::Source::Download
            },
            how,
        };
        self.go(Page::Installing);
        let step = Arc::new(AtomicUsize::new(0));
        let ui = self;
        let pulse = glib::timeout_add_local(
            Duration::from_millis(80),
            glib::clone!(
                #[strong]
                ui,
                #[strong]
                step,
                move || {
                    ui.moving.pulse();
                    let words = [
                        "Checking the disk",
                        making_room,
                        copying,
                        "Setting up your user",
                        "Finishing",
                    ];
                    let now = words[step.load(Ordering::Relaxed).min(words.len() - 1)];
                    if ui.doing.label() != now {
                        ui.doing.set_label(now);
                        ui.doing
                            .announce(now, gtk::AccessibleAnnouncementPriority::Medium);
                    }
                    glib::ControlFlow::Continue
                }
            ),
        );
        glib::spawn_future_local(glib::clone!(
            #[strong]
            ui,
            async move {
                let result = wait(move || {
                    install::install(&choices, |now: Step| {
                        step.store(now as usize, Ordering::Relaxed)
                    })
                })
                .await;
                pulse.remove();
                match result {
                    Ok(()) => ui.go(Page::Done),
                    Err(failure) => ui.show_failure(&failure),
                }
            }
        ));
    }

    fn show_failure(self: &Rc<Self>, failure: &Failure) {
        let disk = if failure.disk_changed {
            match &*self.how.borrow() {
                Some(How::Beside(_) | How::Partition { .. }) => {
                    "The disk has already been changed."
                }
                _ => "The disk has already been erased.",
            }
        } else {
            "Nothing on the disk was changed."
        };
        self.failure
            .set_label(&format!("{}\n{disk}", failure.reason));
        self.failure
            .announce(&failure.reason, gtk::AccessibleAnnouncementPriority::High);
        let log = std::fs::read(install::LOG).unwrap_or_default();
        let log = String::from_utf8_lossy(&log)
            .replace('\r', "\n")
            .replace('\0', "");
        // Why it failed is at the end.
        let lines: Vec<&str> = log.lines().collect();
        self.log
            .buffer()
            .set_text(&lines[lines.len().saturating_sub(200)..].join("\n"));
        self.go(Page::Failed);
        let log = self.log.clone();
        glib::idle_add_local_once(move || {
            log.scroll_to_iter(&mut log.buffer().end_iter(), 0.0, false, 0.0, 0.0);
        });
    }

    fn connect_controller(self: &Rc<Self>) {
        let ui = self;
        let (keys, controller) = keyboard::new(glib::clone!(
            #[strong]
            ui,
            move |press| ui.press(press)
        ));
        let clamp = adw::Clamp::builder()
            .maximum_size(1100)
            .tightening_threshold(1100)
            .css_classes(["keys"])
            .child(&keys)
            .build();
        self.keys.set_child(Some(&clamp));
        // Four rows of 48 pixels on a 7-inch screen, or 60 if there's room, and a margin.
        self.window.connect_realize(move |window| {
            let Some(surface) = window.surface() else {
                return;
            };
            let clamp = clamp.clone();
            surface.connect_height_notify(move |surface| {
                clamp.set_height_request(if surface.height() < 700 { 200 } else { 248 });
            });
        });
        let press = glib::clone!(
            #[strong]
            ui,
            move |button: Button, _stick: bool| {
                if let Some(timer) = ui.repeat.take() {
                    timer.remove();
                }
                if button == Button::Released {
                    ui.hold(false);
                    controller(button);
                    return;
                }
                // Also after a button that opens another page.
                ui.window.set_focus_visible(true);
                // The power menu covers the keyboard too.
                if ui.window.visible_dialog().is_some() || !ui.keys.reveals_child() {
                    ui.navigate(button);
                } else if button == Button::B {
                    ui.show_keys(false);
                } else if button == Button::Menu {
                    ui.go_on();
                } else {
                    controller(button);
                }
            }
        );
        let connected = glib::clone!(
            #[strong]
            ui,
            move |there| set_class(&ui.window, GAMEPAD, there)
        );
        gamepad::watch(press, connected);
    }

    /// Moves around with a game controller while the touch keyboard is closed.
    fn navigate(self: &Rc<Self>, button: Button) {
        let direction = match button {
            Button::Up => DirectionType::Up,
            Button::Left => DirectionType::Left,
            Button::Down => DirectionType::Down,
            Button::Right => DirectionType::Right,
            Button::B => return self.escape(),
            Button::Menu if self.window.visible_dialog().is_none() => return self.go_on(),
            Button::A => {
                let Some(here) = GtkWindowExt::focus(&self.window) else {
                    return;
                };
                if here.ancestor(gtk::Entry::static_type()).is_some() {
                    self.show_keys(true);
                } else if here == self.start {
                    self.hold(true);
                } else {
                    here.activate();
                }
                return;
            }
            _ => return,
        };
        self.move_focus(direction);
        let ui = self.clone();
        let waited = Cell::new(0);
        self.repeat.replace(Some(glib::timeout_add_local(
            Duration::from_millis(70),
            move || {
                waited.set(waited.get() + 1);
                if waited.get() > 6 {
                    ui.move_focus(direction);
                }
                glib::ControlFlow::Continue
            },
        )));
    }

    fn move_focus(&self, direction: DirectionType) {
        self.window.set_focus_visible(true);
        let here = GtkWindowExt::focus(&self.window);
        // In a list, up and down also select, as the arrow keys do. At its ends they leave it.
        if let Some(row) = here.and_then(|w| w.downcast::<gtk::ListBoxRow>().ok())
            && let Some(list) = row.parent().and_downcast::<gtk::ListBox>()
        {
            let by = match direction {
                DirectionType::Up => -1,
                DirectionType::Down => 1,
                _ => 0,
            };
            if by != 0
                && let Some(next) = list.row_at_index(row.index() + by)
            {
                list.select_row(Some(&next));
                next.grab_focus();
                return;
            }
        }
        self.window.child_focus(direction);
    }

    /// Types what was pressed on the touch keyboard into the field with the focus.
    fn press(self: &Rc<Self>, press: Press) {
        let here = GtkWindowExt::focus(&self.window);
        let entry = here.and_then(|w| w.ancestor(gtk::Entry::static_type()));
        let Some(entry) = entry.and_downcast::<gtk::Entry>() else {
            return;
        };
        match press {
            Press::Enter => entry.emit_activate(),
            Press::Char(c) => {
                entry.delete_selection();
                let mut at = entry.position();
                entry.insert_text(c.encode_utf8(&mut [0; 4]), &mut at);
                entry.set_position(at);
            }
            Press::Swap(old, new) => {
                let at = entry.position();
                let before = usize::try_from(at - 1).ok();
                // Another finger may have typed meanwhile.
                if before.and_then(|i| entry.text().chars().nth(i)) == Some(old) {
                    entry.delete_text(at - 1, at);
                    self.press(Press::Char(new));
                }
            }
            Press::Backspace if entry.selection_bounds().is_some() => entry.delete_selection(),
            Press::Backspace => {
                let at = entry.position();
                if at > 0 {
                    entry.delete_text(at - 1, at);
                }
            }
        }
    }
}

const SECURE_BOOT: &str = "Secure Boot is on, and this device doesn't trust Adamite's key. After installing, it \
    won't start Adamite until you turn Secure Boot off in the firmware settings.";

/// Does something slow on another thread.
async fn wait<T: Send + 'static>(slow: impl FnOnce() -> T + Send + 'static) -> T {
    gio::spawn_blocking(slow).await.expect("a thread failed")
}

fn systemctl(command: &'static str) {
    if let Err(e) = Command::new("systemctl").arg(command).spawn() {
        eprintln!("systemctl {command}: {e}");
    }
}

/// Text that wraps, and never reads anything in it as markup.
fn text(label: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(label)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .xalign(0.0)
        .build()
}

/// A page with a line of explanation, as wide as is comfortable to read. It scrolls if it has to.
fn page(explanation: &str, content: &impl IsA<gtk::Widget>) -> gtk::Widget {
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .css_classes(["page"])
        .build();
    if !explanation.is_empty() {
        column.append(&text(explanation));
    }
    column.append(content);
    let clamp = adw::Clamp::builder()
        .maximum_size(900)
        .tightening_threshold(900)
        .child(&column)
        .build();
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&clamp)
        .build();
    scroll.upcast()
}

/// Scrolls until the widget is in the middle.
fn show_middle(widget: &impl IsA<gtk::Widget>) {
    let scroll = widget
        .ancestor(gtk::ScrolledWindow::static_type())
        .and_downcast::<gtk::ScrolledWindow>();
    // What scrolls, inside the viewport that GTK puts around it.
    let content =
        scroll
            .as_ref()
            .and_then(|s| s.child())
            .and_then(|c| match c.downcast::<gtk::Viewport>() {
                Ok(viewport) => viewport.child(),
                Err(c) => Some(c),
            });
    if let (Some(content), Some(scroll)) = (content, scroll)
        && let Some(place) = widget.compute_bounds(&content)
    {
        let at = scroll.vadjustment();
        let middle = f64::from(place.y() + place.height() / 2.0);
        at.set_value(middle - at.page_size() / 2.0);
    }
}

fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(child)
        .css_classes(["card"])
        .build()
}

fn list(name: &str) -> gtk::ListBox {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .build();
    list.update_property(&[gtk::accessible::Property::Label(name)]);
    list
}

fn selected(list: &gtk::ListBox) -> Option<usize> {
    list.selected_row()
        .and_then(|row| usize::try_from(row.index()).ok())
}

fn text_row(name: &str) -> gtk::ListBoxRow {
    let label = text(name);
    label.set_valign(gtk::Align::Center);
    gtk::ListBoxRow::builder().child(&label).build()
}

/// The size as shops print it.
fn size(bytes: u64) -> String {
    let gb = bytes as f64 / 1e9;
    if gb >= 1000.0 {
        format!("{:.1} TB", gb / 1000.0)
    } else {
        format!("{gb:.0} GB")
    }
}

/// A disk in one line. The end of the serial number tells two equal ones apart.
fn describe(disk: &Disk) -> String {
    let model = if disk.model.is_empty() {
        "Disk without a name"
    } else {
        &disk.model
    };
    let kind = match disk.kind {
        Kind::Internal => "internal",
        Kind::Usb => "USB",
        Kind::SdCard => "SD card",
    };
    let serial: Vec<char> = disk.serial.chars().collect();
    let end: String = serial[serial.len().saturating_sub(6)..].iter().collect();
    let serial = if end.is_empty() {
        String::new()
    } else {
        format!(", serial number …{end}")
    };
    format!("{model}, {}, {kind}{serial}", size(disk.size))
}

fn contents(disk: &Disk) -> String {
    match disk.partitions {
        _ if disk.windows => "Has Windows on it".into(),
        0 => "Empty".into(),
        1 => "Has 1 partition on it".into(),
        n => format!("Has {n} partitions on it"),
    }
}

fn disk_row(disk: &Disk) -> gtk::ListBoxRow {
    let name = text(&describe(disk));
    name.add_css_class("heading");
    let on_it = text(&contents(disk));
    on_it.add_css_class("dim-label");
    let both = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .valign(gtk::Align::Center)
        .css_classes(["disk"])
        .build();
    both.append(&name);
    both.append(&on_it);
    gtk::ListBoxRow::builder().child(&both).build()
}

/// A way to install, in a heading and a line, and for the summary.
fn beside_words(disk: Option<&Disk>, way: &Beside) -> (String, String) {
    let adamite = size(way.size);
    match way.shrink {
        Some((number, keeps)) => {
            let was = disk
                .and_then(|d| d.parts.iter().find(|p| p.number == number))
                .map_or(String::new(), |p| format!(" from {}", size(p.size)));
            (
                format!("Next to Windows, with {adamite} for Adamite"),
                format!("Windows shrinks{was} to {}.", size(keeps)),
            )
        }
        None => (
            format!("In the free space, with {adamite} for Adamite"),
            "Nothing else on the disk changes.".into(),
        ),
    }
}

/// Any way but erasing the whole disk, in a heading and a line.
fn how_words(disk: Option<&Disk>, how: &How) -> (String, String) {
    match how {
        How::Beside(way) => beside_words(disk, way),
        How::Partition { number, .. } => {
            let part = disk.and_then(|d| d.parts.iter().find(|p| p.number == *number));
            let name = part
                .map(|p| {
                    if p.label.is_empty() {
                        p.kind.clone()
                    } else {
                        p.label.clone()
                    }
                })
                .filter(|n| !n.is_empty())
                .map_or(String::new(), |n| format!(": {n}"));
            let what = part.map_or(String::new(), |p| {
                let fs = if p.fstype.is_empty() {
                    "Empty"
                } else {
                    &p.fstype
                };
                format!("{fs}, {}. ", size(p.size))
            });
            (
                format!("Partition {number}{name}"),
                format!("{what}Erase it and put Adamite there."),
            )
        }
        How::Erase => (String::new(), String::new()),
    }
}

fn how_row(disk: &Disk, how: &How) -> gtk::ListBoxRow {
    let (title, about) = match how {
        How::Beside(_) | How::Partition { .. } => how_words(Some(disk), how),
        How::Erase => (
            "Erase the whole disk".into(),
            if disk.windows {
                format!(
                    "Adamite gets all {}. Windows and everything else on it is lost.",
                    size(disk.size)
                )
            } else {
                format!(
                    "Adamite gets all {}. Everything on it is lost.",
                    size(disk.size)
                )
            },
        ),
    };
    let name = text(&title);
    name.add_css_class("heading");
    let about = text(&about);
    about.add_css_class("dim-label");
    let both = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .valign(gtk::Align::Center)
        .css_classes(["disk"])
        .build();
    both.append(&name);
    both.append(&about);
    gtk::ListBoxRow::builder().child(&both).build()
}

fn wifi_row(wifi: &Wifi, connected: bool) -> gtk::ListBoxRow {
    let bars = match wifi.signal {
        75.. => "excellent",
        50..75 => "good",
        25..50 => "ok",
        _ => "weak",
    };
    let icon = gtk::Image::builder()
        .icon_name(format!("network-wireless-signal-{bars}-symbolic"))
        .pixel_size(24)
        .build();
    let name = text(&wifi.name);
    name.add_css_class("heading");
    let mut about = vec![match bars {
        "excellent" => "Strong signal",
        "good" => "Good signal",
        "ok" => "Fair signal",
        _ => "Weak signal",
    }];
    about.push(if wifi.secured {
        "Needs a password"
    } else {
        "Open"
    });
    if connected {
        about.insert(0, "Connected");
    }
    let about = text(&about.join(" · "));
    about.add_css_class("dim-label");
    let words = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();
    words.append(&name);
    words.append(&about);
    let line = gtk::Box::builder()
        .spacing(14)
        .css_classes(["wifi"])
        .build();
    line.append(&icon);
    line.append(&words);
    if wifi.secured {
        line.append(
            &gtk::Image::builder()
                .icon_name("changes-prevent-symbolic")
                .css_classes(["dim-label"])
                .build(),
        );
    }
    if connected {
        line.append(
            &gtk::Image::builder()
                .icon_name("object-select-symbolic")
                .css_classes(["connected"])
                .build(),
        );
    }
    gtk::ListBoxRow::builder().child(&line).build()
}

fn entry(secret: bool) -> gtk::Entry {
    let entry = gtk::Entry::builder()
        .enable_undo(!secret)
        .input_hints(gtk::InputHints::NO_EMOJI)
        .build();
    if secret {
        // This buffer keeps the text in memory that isn't swapped out.
        entry.set_buffer(&gtk::PasswordEntryBuffer::new());
        entry.set_visibility(false);
        entry.set_input_purpose(gtk::InputPurpose::Password);
    }
    entry
}

fn fields() -> Fields {
    let hostname = entry(false);
    hostname.set_text("adamite");
    let id = || {
        let entry = entry(false);
        entry.set_text("1000");
        entry.set_input_purpose(gtk::InputPurpose::Digits);
        entry
    };
    let message = text("");
    message.add_css_class("warning-box");
    message.set_visible(false);
    Fields {
        full_name: entry(false),
        name: entry(false),
        password: entry(true),
        repeated: entry(true),
        hostname,
        own_ids: gtk::CheckButton::with_label("Choose the user and group ID"),
        uid: id(),
        gid: id(),
        message,
        suggested: RefCell::default(),
    }
}

fn bar_button(label: &str) -> gtk::Button {
    gtk::Button::builder()
        .label(label)
        .css_classes(["bar-button"])
        .valign(gtk::Align::Center)
        .focus_on_click(false)
        .build()
}

/// Big, with a picture after the name, as in adamite-greeter.
fn corner_button(icon: &str, label: &str) -> gtk::Button {
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    content.append(&gtk::Label::new(Some(label)));
    content.append(&gtk::Image::from_icon_name(icon));
    let button = gtk::Button::builder()
        .child(&content)
        .css_classes(["corner"])
        .valign(gtk::Align::Center)
        .focus_on_click(false)
        .build();
    button.update_property(&[gtk::accessible::Property::Label(label)]);
    button
}

fn choice_button(label: &str) -> gtk::Button {
    gtk::Button::builder()
        .label(label)
        .css_classes(["choice"])
        .halign(gtk::Align::Center)
        .build()
}

/// A button with a picture of the controller's button that presses it.
fn badged(button: &gtk::Button, which: Button) -> gtk::Overlay {
    let place = gtk::Overlay::builder()
        .child(button)
        .css_classes(["badged"])
        .build();
    place.add_overlay(&keyboard::badge(which));
    place
}

fn fill_warnings(place: &gtk::Box, warnings: &[&str]) {
    while let Some(child) = place.first_child() {
        place.remove(&child);
    }
    for warning in warnings {
        let label = text(warning);
        label.add_css_class("warning-box");
        place.append(&label);
    }
    place.set_visible(!warnings.is_empty());
}

fn children(widget: &impl IsA<gtk::Widget>) -> impl Iterator<Item = gtk::Widget> {
    std::iter::successors(widget.first_child(), |w| w.next_sibling())
}

fn first_button(widget: &gtk::Widget) -> Option<gtk::Widget> {
    if widget.is::<gtk::Button>() {
        return Some(widget.clone());
    }
    children(widget).find_map(|w| first_button(&w))
}

fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_in_order() {
        assert_eq!(Page::Welcome.step(-1), None);
        assert_eq!(Page::Welcome.step(1), Some(Page::Network));
        assert_eq!(Page::Network.step(1), Some(Page::Keyboard));
        assert_eq!(Page::Disk.step(1), Some(Page::Space));
        assert_eq!(Page::Space.step(1), Some(Page::User));
        assert_eq!(Page::User.step(1), Some(Page::Confirm));
        assert_eq!(Page::Confirm.step(1), None);
        for page in [Page::Installing, Page::Done, Page::Failed] {
            assert_eq!(
                (page.step(-1), page.step(0), page.step(1)),
                (None, None, None)
            );
        }
    }

    #[test]
    fn sizes_as_in_shops() {
        assert_eq!(size(512_110_190_592), "512 GB");
        assert_eq!(size(1_000_204_886_016), "1.0 TB");
        assert_eq!(size(2_000_398_934_016), "2.0 TB");
    }
}
