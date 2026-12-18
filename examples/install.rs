//! Installs without a window, to test in a VM. ERASES THE DISK WITHOUT ASKING. Not on the ISO.
//!   install                                              lists the disks
//!   install SERIAL USERNAME FULL_NAME LAYOUT TIME_ZONE   installs, and reads the password from its input.
//!   It installs from the USB stick where it can, and downloads otherwise. BESIDE=1 installs next to
//!   what's on the disk, in the most room there is, and BESIDE=Ubuntu next to Ubuntu. MANUAL=1 shrinks Windows as far as it goes, deletes
//!   its recovery partition, and makes a 2 GB ext4 partition and Adamite's. MANUAL=new starts with an
//!   empty partition table, and makes an EFI partition and Adamite's.

use adamite_installer::{
    beside::{self, MIB},
    disk::{self, Disk},
    editor::{self, Fs, Item, Layout},
    install::{Choices, How, Source, can_install_offline, install, recovery_key},
    user::User,
};
use std::{collections::HashMap, env, io, process::exit};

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
    // UNLOCK=<passphrase> unlocks the disk's encrypted partitions.
    let unlock = env::var("UNLOCK").ok();
    let unlocked: HashMap<String, String> = disk
        .parts
        .iter()
        .filter(|p| p.fstype == "crypto_LUKS")
        .filter_map(|p| Some((disk.partition(p.number), unlock.clone()?)))
        .collect();
    let choices = Choices {
        disk: disk.clone(),
        unlock,
        user,
        layout: layout.clone(),
        variant: String::new(),
        time_zone: time_zone.clone(),
        hostname: "adamite".into(),
        wifi: None,
        // ENCRYPT=1 encrypts it, with a TPM if the VM has one.
        recovery_key: env::var_os("ENCRYPT").map(|_| recovery_key()),
        // The test VM has no network.
        how: match env::var_os("BESIDE") {
            _ if env::var_os("MANUAL").is_some() => How::Manual(manual(&disk)),
            Some(_) => {
                let ways = beside::look(&disk, &unlocked).unwrap_or_else(|why| panic!("{why}"));
                // BESIDE=Ubuntu goes next to the system with Ubuntu in its name.
                let wanted = env::var("BESIDE").unwrap_or_default();
                let way = ways
                    .iter()
                    .find(|w| w.next_to.as_deref().is_some_and(|n| n.contains(&wanted)))
                    .unwrap_or(&ways[0]);
                println!("next to {:?}", way.next_to);
                How::Beside(way.clone())
            }
            None => How::Erase,
        },
        source: if can_install_offline() {
            Source::ThisStick
        } else {
            Source::Download
        },
    };
    if let Err(failure) = install(&choices, |step| println!("{step:?}")) {
        eprintln!("{failure:?}");
        exit(1);
    }
    if let Some(key) = &choices.recovery_key {
        println!("recovery key: {key}");
    }
}

fn manual(disk: &Disk) -> Layout {
    let mut layout = Layout::new(disk);
    let free = |l: &Layout| {
        l.items()
            .into_iter()
            .filter_map(|i| match i {
                Item::Free { start, size } => Some((start, size)),
                Item::Slot(_) => None,
            })
            .max_by_key(|f| f.1)
            .expect("free space")
    };
    let find = |l: &Layout, kind: &str| {
        l.slots
            .iter()
            .position(|s| l.part(s).is_some_and(|p| p.kind == kind))
            .unwrap_or_else(|| panic!("no {kind}"))
    };
    if env::var("MANUAL").as_deref() == Ok("new") {
        layout.new_table();
        layout.create(MIB, 512 * MIB, Some(Fs::Fat), true);
    } else {
        let windows = find(&layout, "Microsoft basic data");
        let number = layout.slots[windows].number.unwrap();
        let min =
            editor::min_size(&disk.partition(number), "ntfs").expect("how small Windows gets");
        layout.resize(windows, min);
        layout.delete(find(&layout, "Windows recovery environment"));
        let (start, _) = free(&layout);
        layout.create(start, 2_000_000_000, Some(Fs::Ext4), false);
    }
    let (start, size) = free(&layout);
    layout.create(start, size, None, false);
    layout.check().expect("a layout that works");
    for change in layout.describe() {
        println!("{change}");
    }
    layout
}
