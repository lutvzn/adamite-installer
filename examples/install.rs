//! Installs without a window, to test in a VM. ERASES THE DISK WITHOUT ASKING. Not on the ISO.
//!   install                                              lists the disks
//!   install SERIAL USERNAME FULL_NAME LAYOUT TIME_ZONE   installs, and reads the password from its input

use adamite_installer::{
    disk,
    install::{Choices, install},
    user::User,
};
use std::{env, io, process::exit};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let disks = disk::list().expect("no list of disks");
    let [serial, name, full_name, layout, time_zone] = &args[..] else {
        println!("{disks:#?}");
        return;
    };
    let mut matching = disks.into_iter().filter(|disk| disk.serial == *serial);
    let (Some(disk), None) = (matching.next(), matching.next()) else {
        eprintln!("There isn't exactly one disk with this serial number.");
        exit(1);
    };
    let mut password = String::new();
    io::stdin().read_line(&mut password).expect("no password");
    let user = User {
        full_name: full_name.clone(),
        name: name.clone(),
        password: password.trim_end_matches('\n').to_owned(),
        uid: 1000,
        gid: 1000,
    };
    let choices = Choices {
        disk,
        user,
        layout: layout.clone(),
        variant: String::new(),
        time_zone: time_zone.clone(),
        hostname: "adamite".into(),
    };
    if let Err(failure) = install(&choices, |step| println!("{step:?}")) {
        eprintln!("{failure:?}");
        exit(1);
    }
}
