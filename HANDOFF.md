# adamite-installer: handoff

## Rune installer

- The default `adamite-installer` binary now uses Rune. `./try.sh` and `./build-iso.sh`
  build it under the same executable name and Wayland app ID used by Adamite's live session.
- GTK and Qt are still available for `./bench.sh`. The installer backend is shared; Rune
  and Qt also use the toolkit-independent screen and input model in `src/model.rs`.
- On December 21, Rune completed an offline installation on the Adamite live ISO under
  niri in QEMU. The run used the touchscreen, including the on-screen keyboard. A short
  hold left both disks blank; a full hold installed to the selected disk and left the
  second disk blank.
- Adamite's live ISO gets the installer from `adamite-pkgs`. Version 0.6.0 is published there
  with the vendor archive from the root `Cargo.lock` and a Cargo source replacement for the pinned
  Rune Git dependency.

## Changes since 0.5

- In UEFI mode, installation checks that EFI variables are mounted read-write and that `efibootmgr`
  can read them before changing any partitions. Restoring a firmware entry checks this too. The
  check never creates a probe variable or changes the boot order.
- The manual partition editor can reuse an existing ext4 or single-device Btrfs partition as `/home`.
  It keeps the partition and existing file ownership, and records the mount at `/var/home` by UUID.
  For Btrfs it uses the current default subvolume and records its ID. Use the existing username,
  UID and GID. This option can't be combined with encryption of the new system.
- QEMU verified that read-only EFI variables and a mismatched home UID stop installation before
  partition changes. Both ext4 and Btrfs home volumes mounted after reboot with SELinux enforcing
  and the original file contents and ownership.

## Changes for 0.5

- **Installation and recovery** shows the available actions after you choose a disk. Recovery skips
  user setup and still requires the two-second hold on Confirm.
- **Restore a boot entry** adds a missing Fedora/Adamite, Windows, or Ubuntu entry when its loader
  is still on an EFI partition. The restored entry goes first; existing entries are kept.
- **Repair an interrupted installation** restores the original EFI partition's type after an
  interrupted installation beside Fedora. New installs write and sync a marker with both partition
  IDs before switching the type. Recovery clears it after verifying the repair.
- **Reinstall Adamite and keep your files** uses the installer USB to create a fresh OSTree
  deployment. It preserves the update channel, merges local configuration, and checks the existing
  home accounts before making the new deployment the default. Previous deployments and the EFI
  partition are kept. This requires an unencrypted, single-partition Btrfs Adamite system with
  its existing OSTree repository and GRUB configuration readable. Older installer ISOs can use
  the OCI image already on the stick; it goes through the same size and checksum checks.
- QEMU/OVMF tests restored a missing Fedora entry and completed an interrupted EFI switch.
  Offline reinstall from the Adamite live ISO booted the new deployment with SELinux enforcing,
  the same account and home file ownership, and the same EFI partition contents.

## Changes for 0.4

- `src/source.rs` checks the image before any partition changes. For a download, Skopeo checks
  Linux/amd64 and resolves `latest` to a digest. Updates still follow `latest`. For an offline
  install, the live system is packed first and `sha256sum` checks every referenced OCI blob.
  The target disk is checked again after preparation. Use `PRETEND=source ./try.sh` to simulate
  a failure before the disk is changed.
- When the compressed image fits in `/dev/shm` with 128 MiB to spare and leaves 3 GiB of RAM
  available, `src/progress.rs` downloads it there with `skopeo copy --preserve-digests`.
  The progress bar shows bytes saved, average speed and estimated download time. On smaller
  devices, `bootc` streams the pinned image during installation. Its install commands have no
  progress fd on this ISO, so the bar pulses and a later network failure can interrupt installation.
- Confirm offers to keep the active Wi-Fi profile. The box starts unchecked. Changing networks
  clears it. `src/network.rs` snapshots only that NetworkManager keyfile and installs it with
  mode 0600 before SELinux relabeling. Secrets held by a desktop agent and external certificate
  files aren't transferred.
- On failure, **Save log to USB** exports a summary of recent commands, the failure stage
  and recognized errors. Only fixed diagnostic strings leave the device. On encrypted installs,
  **Save recovery key to USB** writes the key in plain text. Restart requires confirmation that
  the key was saved, whether on USB or by hand.
- Both exports require one separate, unmounted FAT USB volume. `src/export.rs` checks the
  confirmed destination again before writing, creates a new file, syncs and unmounts it.
  Keep the recovery drive separate from the computer.

## Earlier handoff

This section documents the original GTK installer. On 2026-12-14, steps 1 to 4 of "Order of work" were done.
The installer from `build-iso.sh` installed Adamite in a VM with only touch, only a controller or only a
keyboard. "What the VM tests covered" has the details. Nothing had run on real hardware then.

adamite-installer is a graphical installer for [Adamite](https://github.com/AdamiteLinux/adamite) that works with
touch or a game controller alone, so handheld owners don't need a keyboard or mouse. It asks a few
questions, then runs `bootc install`, which does the partitioning and installing. It is written in
**Rust with GTK 4**.

Facts marked **(checked)** were confirmed on 2026-12-14 by reading the files of the Fedora 45 installer ISO
that Adamite uses, Adamite's experimental image, or bootc's source. Everything else is a decision or still
needs testing.

## Why build it

Adamite's experimental ISO opens Fedora's installer, Anaconda. It can do a lot, but it expects a keyboard
and mouse: no controller support, small controls, and every disk starts out selected.

| Option | Problem |
|---|---|
| Anaconda as it is | Needs a keyboard and mouse |
| Our window in front of Anaconda | Two installers to keep working together, and Anaconda's own progress and error screens |
| **Our window on top of `bootc install`** | **We have to create the user and set the keyboard layout and time zone ourselves** |

The main target is the 2023 ASUS ROG Ally. It must also work on a laptop with a keyboard, including one
with NVIDIA graphics. Screens range from 7-inch 1080p touchscreens to 27-inch 4K monitors, all 16:9.

## Decisions

- **Rust with GTK 4 and libadwaita**, through the gtk4-rs bindings, as in
  [adamite-greeter](https://github.com/AdamiteLinux/adamite-greeter). The ISO already has both libraries
  (checked: GTK 4.24.1), so the program adds little. Build it on Fedora 45, and don't use anything newer
  than the ISO's versions.
- **`bootc install to-disk` does the installing.** The ISO already has `bootc` (checked). With
  `--source-imgref` it installs the image that's on the ISO, without a container (checked in the source
  of 1.17.1, and in a VM), so no network is needed. The ISO has bootc 1.16.13, and the image 1.17.1, so check
  the older one's source.
- **Fedora's ISO stays the base.** Its signed boot files are untouched, so the USB stick starts with Secure
  Boot on. Adamite's `build-iso.sh` already adds files to it.
- **GNOME Kiosk is the compositor.** It's on the ISO, where Anaconda uses it (checked). Cage isn't
  (checked).
- **The touch keyboard and controller code are in [adamite-keyboard](https://github.com/AdamiteLinux/adamite-keyboard),**
  which adamite-greeter uses too. `Cargo.toml` names the version. To try a change there first, see its README.
- **The first version erases the whole disk.** `to-disk` can't do anything else (checked).
- **The first version doesn't encrypt.** See "Encryption".
- **Fedora's installer stays in the boot menu,** for dual boot, encryption and anything unusual.
- **License: AGPL 3.0 only,** like adamite-greeter, whose code it uses.
- **GTK and libadwaita** were already on the ISO. See "Toolkit comparison" for the Rune and Qt builds.

## First version

### Must have

**Screens**, in this order. Back works on all of them until the installation starts:

1. **Welcome:** Adamite's wordmark, what will happen, and a checklist of the controls that work. The
   wordmark is `res/branding/adamite-wordmark-dark.png` from Adamite's repository, copied to `data/`. Lists anything that would stop the
   installation, such as no suitable disk or too little memory, before asking any questions.
2. **Internet:** whether it's online, and the Wi-Fi networks in reach, through `nmcli` (`src/network.rs`).
   Choosing one asks for its password if it needs one. It says connecting is recommended but not necessary,
   and Next always works. Without the internet, Confirm ticks installing from the USB stick by itself. The
   list loads during Welcome already, so the page opens with it.
3. **Keyboard, then time zone:** two pages, each with a list that fills a second one, because both don't fit on a
   7-inch screen. The layout is for physical keyboards, and starts as US. It also applies to the installer itself,
   so a password typed there is the same later. The time zone isn't guessed from the network, so the user
   chooses it.
4. **Disk:** one card per disk, with its name, size, and whether it's internal, USB or an SD card. Says if
   it has Windows or other partitions on it. See "Choosing a disk safely".
5. **Where to install:** next to what's on the disk, or erase it all (`src/beside.rs`). Free space of 32 GB
   or more is used. Otherwise each system that can shrink gets a row: Windows' largest data partition, and
   every ext4 or btrfs partition with an os-release (mounted read-only, btrfs subvolumes `@` and `root`
   too), named after its PRETTY_NAME, such as "Next to Ubuntu 24.04 LTS". Each keeps what it uses (from
   `ntfsresize --info`, `resize2fs -P` or `btrfs inspect-internal min-dev-size`) plus 21 GB. Next opens
   **Room for Adamite** (counted as the same step), where a slider chooses Adamite's size from 32 GB to all
   the room, with a bar of the two. It starts in the middle. BitLocker, a Windows that didn't shut down
   fully, or no EFI partition each say why it can't. The resize is the editor's (`resize` in
   `src/install.rs`), Adamite gets a btrfs partition and `bootc install to-filesystem`, the EFI partition is
   shared, and `/boot/grub2/custom.cfg` gets an entry for each other system's folder on it (Windows, ubuntu,
   arch and so on) and shows GRUB's menu for 5 seconds. Fedora Atomic systems (Bazzite, Silverblue) are found
   by the os-release in their ostree deployments. When the EFI partition already has a `fedora` folder
   (Fedora, Bazzite), Adamite gets its own 512 MB EFI partition at the start of its room. bootupd only
   installs to the first EFI partition on the disk, so the other one is marked as Linux while `bootc` runs
   and as EFI again right after. bootupd also points the firmware's "Fedora" entry at Adamite, so the
   other system first gets an entry with its own name (efibootmgr), which ends up second. GRUB entries
   find each EFI partition by filesystem ID, since both have `/EFI/fedora`. Later bootloader updates,
   Adamite's and the other's, replace shim and GRUB on every EFI partition of the disk, but not their
   grub.cfg. In "Change the partitions yourself", choosing an EFI partition with a `fedora` folder is
   refused before anything is written.
   The old
   partition table is in the log (`sfdisk --dump`).
   The last row, "Change the partitions yourself", opens **Partitions** (counted as the same step): a bar
   of the disk, a list of partitions and free space, and New partition, Resize, Delete, Install Adamite
   here, Use for EFI, New partition table and Undo all changes. `src/editor.rs` only plans: nothing is
   written before installing, and the last page lists every change. Partitions only grow or shrink at
   their end. NTFS, ext4 and btrfs can be resized, down to what they use plus 1 GB. Adamite's partition
   is always formatted btrfs, and the EFI partition has to be FAT. When installing, the changes are made
   in the order deletes, shrinks, grows, type changes, new partitions, formatting, with `sfdisk`,
   `ntfsresize`, `resize2fs` and `btrfs filesystem resize`; then it's installed like next to Windows.
6. **User:** full name, username and password. The username is suggested from the full name. The password
   is typed twice and can be shown. Both IDs are 1000, unless a box is ticked that shows them. Then they can
   be any number from 1000 to 60000, which is the range `/etc/login.defs` gives people. The image uses none of those (checked). The user can use `sudo` (group `wheel`), and root is locked.
7. **Confirm:** repeats every choice, names the disk, and says that everything on it will be erased.
   Starting means holding the button or A for 2 seconds, so a stray tap can't do it.
8. **Progress:** the current step in plain words, with a moving bar. No percentage unless it's a real one.
9. **Done:** restart, and a reminder to take out the USB stick.

**On every screen:**

- **Touch alone is enough.** Nothing depends on hover, right-click or a physical keyboard. Every control is
  easy to hit with a finger on a 7-inch screen.
- **A controller alone is enough:** D-pad or left stick to move, A to choose, B to go back. Text is typed on
  the on-screen keyboard, with the same buttons as in adamite-greeter. The controls on screen show
  their buttons while a controller is connected. The selected control is always clearly visible.
- **A physical keyboard alone is enough:** Tab, arrow keys, Enter and Escape.
- **The touch keyboard** opens for text fields, reaches every printable ASCII character, and never covers the
  field being typed in.
- **Power button:** big, at the top right, as in adamite-greeter. It covers the window with Power off, Restart,
  Sleep and Cancel, which has the focus. It's there until the installation starts. During it, it isn't.
- **Look:** dark, with Adamite's turquoise, like adamite-greeter. Readable at every size in the range above.
- **Names on every control,** so a screen reader could use them.

**Behind the screens:**

- **Errors:** say in plain words what failed and whether the disk was already changed. Show the log, and
  offer to try again, go back or turn off. Never leave a black or frozen screen.
- **Secure Boot check:** if it's on, find out whether the PC trusts Universal Blue's key. If it doesn't, say
  so **before** anything is erased, because the installed system wouldn't start. See "Secure Boot".
- **No sleep or screen blanking** while installing.
- **No network needed,** from start to finish.
- **A way out:** if our window can't open, start Fedora's installer instead.

### Should have

- The battery level, and a warning before installing below 30% without a charger.
- A name for the device (hostname). Until then it's `adamite`.
- Saving the log to the USB stick, or showing it as a QR code.

### Second version

- Installing next to Windows, in free space. This needs `bootc install to-filesystem` and our own
  partitioning.
- Encryption that the device's TPM chip unlocks, with a recovery key.
- Reinstalling while keeping `/home`.

### Left out on purpose

Shrinking Windows, choosing packages or desktops, manual partitioning, themes, Wi-Fi setup, unattended
installs, and other languages. The image only has English (checked), so a language list would do nothing.

## Choosing a disk safely

A mistake here destroys someone's files, so these rules come before looks and convenience:

- Never offer the disk the installer runs from, read-only disks, or ones that are too small.
- Select nothing in advance, even if there's only one disk.
- Remember a disk by the kernel's number for it, and open it as `/dev/disk/by-diskseq/N`. Never use
  `/dev/sda` or `/dev/nvme0n1`: the VM's two disks swapped names between two boots (checked). Every disk that is
  plugged in gets a new number, even the same one again, and no two share one, unlike serial numbers. Check
  that everything about the disk is the same right before erasing. If not, go back to the list.
- Show enough to tell two equal disks apart: name, size, connection, and the end of the serial number.
- Erase only after the Confirm screen. Nothing before it may write to a disk.
- The smallest size is 32 GB for now (`MIN_SIZE`). A new system takes 6 GB (checked).

## Starting on the ISO

**Since 2026-12-15, Adamite's own ISO starts a live Adamite in niri instead** (`files/fedora-bootc/live/` and
`.github/scripts/build-iso.sh` in Adamite's repository). The installer comes from adamite-pkgs as an RPM, opens
at login as root through sudo, and finds the image through a link from `/run/install/repo` to the ISO. Fedora's
installer is the second boot entry. Two things differ from Fedora's ISO, and the code handles both:

- **SELinux is enforcing** there. `bootc` can only enter `install_t` when started from the user's session
  (`unconfined_t`), which is how the window starts it. `chpasswd` can only replace `/etc/shadow` after `/etc` has
  its labels again, so `configure` relabels `/etc` before it, and everything again at the end.
- **The window needs an app ID** (`adamite-installer`, set in `main.rs`), so Adamite's niri controller service can
  leave the controller to the installer.

Checked in a VM on 2026-12-15: the live ISO opens the installer, a virtual controller reaches it and not niri,
an installation from the live session (with `examples/install`, started as the live user) finishes, and the new
system lets the user log in, with no failed services or SELinux denials.

What follows describes the older way, this repository's `build-iso.sh`, which puts the installer on Fedora's ISO.

`build-iso.sh` does this to a finished ISO:

- Everything is in **`images/product.img`**. Fedora's ISO copies its contents over the installer's system at
  boot (checked).
- **The boot menu** starts "Install Adamite" after 5 seconds, with `systemd.unit=adamite-installer.target` on the
  kernel command line. "Fedora's installer" is the second entry. `boot-menu.py` stops the build if Fedora's menu
  looks different than expected. The menu is on the ISO twice, and the second one is inside the EFI partition.
- **`data/adamite-installer.service`** opens GNOME Kiosk with our program. If either can't start or crashes,
  systemd starts Fedora's installer (checked for both).

Three things that went wrong before, so don't undo them:

- Fedora's `run-in-new-session` never ends if the window crashes, so the screen stayed black. systemd opens
  the session itself now.
- It has to be console 7. On the first six, logind starts a root shell, which ends our window without an
  error.
- GTK needed `GSK_DEBUG=full-redraw` to clear lines from the previous page.

From a slow USB stick, the screen is grey for a few seconds before the window opens (checked with 12 MB/s).

### Controllers need one extra driver

Fedora leaves `xpad`, the driver for Xbox controllers, off the ISO (checked: it's neither in the
installer's system nor in its initramfs). The ROG Ally's controller needs it too.

- Take `xpad.ko.xz` (21 KB) from Fedora's `kernel-modules-extra` package of **exactly** the ISO's kernel, now
  `7.2.11-300.fc45`. Fedora signed it, and it loads with Secure Boot on (checked).
- It needs `ff-memless`, which is on the ISO (checked).
- The version has to change together with the ISO's. `build-iso.sh` has it, and stops if they differ.
- The drivers for touchscreens (`hid-multitouch`, `i2c-hid`), the Steam Deck, the Legion Go and PlayStation
  controllers are in the initramfs (checked). That they load on real devices isn't tested.

## Installing

```sh
bootc install to-disk --wipe --filesystem btrfs \
    --source-imgref oci:/run/install/repo/adamite:adamite \
    --target-imgref ghcr.io/adamitelinux/adamite:experimental \
    --skip-fetch-check /dev/...
```

This works (checked), from `src/install.rs`. It takes just under 2 minutes in a VM. The image names are the
ones in Adamite's `ks.cfg`. The image doesn't name a file system (checked), so the command has to.

- **Before it,** write `/etc/ostree/prepare-root.conf` on the ISO. bootc reads it from the system it runs on and
  stops without it. Fedora's installer does the same (checked).
- **After it,** unmount `/run/bootc/storage`, which bootc leaves mounted from the new disk (checked). If it fails,
  it also leaves `/run/bootc/mounts/rootfs`, and then trying again would find the disk in use (checked).

`to-disk` creates no user and sets no keyboard layout or time zone. The new system is in
`ostree/deploy/default/deploy/*.0` on partition 3, and its `/var` is in `ostree/deploy/default/var` (checked).
Mount the second on the `var` of the first, and then:

1. Write the keyboard layout to `/etc/vconsole.conf`, where adamite-greeter reads it, the language to
   `/etc/locale.conf`, the name to `/etc/hostname`, and link `/etc/localtime` to the time zone.
2. Create the user's group with the image's own `groupadd`, and then the user with its `useradd`, both
   through `chroot` and with the chosen IDs. `useradd` alone can only give the group the user's ID. It says that there is no mail folder, which
   doesn't matter. Names the image already uses are refused, so `data/reserved-names` has them, to find out
   before the disk is erased. The first lines of `src/user.rs` say where they come from.
3. Set the password with `chpasswd`, through its standard input.
4. Fix the SELinux labels of `/etc` and `/var`, with the **image's** `setfiles`, through `chroot`. The ISO's own
   fails, because the ISO's policy doesn't know all of the image's labels (checked). The ISO runs SELinux as
   permissive (checked), so wrong labels cause no error until the new system starts.
5. Unmount, and only then say it's done.

Good to know:

- **`/boot` is part of the system's partition,** so it can't fill up by itself. The 510 MB one only exists with
  `--block-setup tpm2-luks` (checked in the source, and in the VM). Each version of Adamite takes about 135 MB
  there (checked).
- `bootc install` has no option for reporting progress to another program (checked). Its normal output says
  `layers needed: 64 (2.6 GB)`, then `Deploying container image...done`, then `Installing bootloader`.
- **Memory:** with 6 GB, at least 4.7 GB stayed free (checked), so 8 GB is plenty.
- **The ISO lacks many small programs,** such as `base64`, `timeout`, `free`, `usermod`, `passwd` and `rpm`
  (checked). Look before using one.

## Secure Boot

Adamite's experimental kernel is signed with Universal Blue's key, which PCs don't trust by default. With Secure
Boot on, the installed system only starts after that key is enrolled. That happens on a blue screen before
any system starts, so our touch keyboard can't help there.

So the installer only warns about it, on the first screen and on Confirm. It asks `mokutil`, which is on the ISO,
whether the PC trusts `data/ublue.der`. This works with a PC's usual keys and with the key enrolled (checked).

## Encryption

A passphrase would have to be typed at every boot, before any touch keyboard exists. The TPM chip can unlock
the disk instead, but `to-disk --block-setup tpm2-luks` isn't enough (checked in its source):

- It removes every other way to unlock the disk, so there is no recovery key.
- It also tells the system never to ask for one. If the chip refuses, for example after a firmware update,
  the files are lost.
- It makes `/boot` only 510 MB, which can't be changed. An update can need room for three versions.

So the second version has to set up the encryption itself, with a recovery key the user has to save. Until
then, the Confirm screen says that the disk won't be encrypted.

## Security

- The installer runs as root, because `bootc` needs it. Treat disk names, partition labels and everything else
  read from disks as untrusted: show them as plain text, and never build a shell command from them.
- Start programs with a list of arguments, never through `sh -c`.
- Never log, save or print the password, and never pass it as an argument, where other programs can see it.
  Only its hash reaches the disk.
- The touch keyboard must not remember, suggest or log what was typed.
- Our window must not offer a way to a terminal. The ISO has its own, which is fine: nothing on it is secret.
- Don't weaken the installed system: SELinux enforcing, firewall on, root locked, no automatic login.
- Every file added to the ISO has a pinned version and a checksum, or a signature that is checked.

## Order of work

The risky parts came first:

1. **Install without a window.** Done, except for updates. Try a few once Adamite's image is published, also to
   see whether they fit in `/boot`.
2. **Open a window on the ISO.** Done.
3. **Build the screens.** Done.
4. **Put them together,** including errors. Done.
5. **Try it on a ROG Ally.** Next. Look at touch, the controller, the size and rotation of the picture, and
   whether the installed system starts.

## Building and testing

Everything builds in a container, from `Containerfile.dev`. Adamite itself has no Rust.

| Command | What it does |
|---|---|
| `./try.sh` | Opens the installer in a window, with pretend disks and a pretend `bootc` (`pretend.sh`). `PRETEND=fail`, `none` or `key` shows what happens if something is wrong |
| `./build-iso.sh IN.iso OUT.iso` | Puts the installer on an ISO made by Adamite's `build-iso.sh` |
| `./bench.sh` | Compares the GTK, Rune, Qt and Blood versions, with pretend disks. It takes about 15 minutes |
| `vm/vm.sh` | Starts an ISO or the installed system in a VM without a network, and presses, taps and looks. Its first lines explain it |

Build the development container, then run the checks:

```sh
podman build -t adamite-installer-dev -f Containerfile.dev .
podman run --rm --security-opt label=disable -v "$PWD:/w" -w /w -v adamite-installer-ui-cargo:/root/.cargo \
    adamite-installer-dev sh -c 'cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings && cargo test --locked'
```

The VM needs `adamite.iso` and `touch.iso` in `~/.cache/adamite-installer-vm`, and the container
`adamite-qemu-tpm`, which only exists on the developer's PC for now. To install without the window, for
example to try a change in `src/install.rs`:

```sh
vm/vm.sh share target/release/examples/install && vm/vm.sh installer
# In a script for `vm/vm.sh run`. This erases the VM's disk without asking:
mkdir /run/t && cd /run/t && tar -xf /dev/disk/by-id/virtio-share
echo 'a password' | ./install target ana 'Ana Souza' br America/Sao_Paulo
```

`build-iso.sh` should become part of the one in the Adamite repository, so that the ISO is only written once. The
installed system doesn't need the installer.

## Toolkit comparison

[`Rune`](https://github.com/anomalyco/rune) is the default. The GTK build is available with
`--no-default-features --features gtk` as `adamite-installer-gtk`. Qt 6 is a separate crate in `qt/`.

- **What they do is in `src/model.rs`,** which knows no toolkit: the pages, the focus, the keys, and when the
  installation starts. Both windows only draw it and pass on what's pressed. `src/ui.rs` still has its own version
  of that, but they share the words (`src/words.rs`) and everything that touches a disk.
- **Qt needs QML** for what it looks like (`qt/qml/`). The rest of it is Rust, through `cxx-qt`.
- **Rune has had no release,** so `Cargo.toml` names a commit.
- `src/pad.rs` and `src/keys.rs` repeat what `adamite-keyboard` does, because that one needs GTK.
- They keep passwords in normal memory, which can be swapped out. GTK's password fields use memory that can't.

`./bench.sh` builds and measures them, and the Blood port below. On 17 December 2026, on an i7-13620H with a
1920x1080 screen at 120 Hz, without a graphics card, with its Intel one, and with its NVIDIA one (RTX 4060 Laptop,
NVIDIA's own driver, `GPU=/dev/dri/renderD129`):

| | GTK | Rune | Qt |
|---|---|---|---|
| Start (ms) | 122 / 114 / 114 | 25 / 15 / 16 | 73 / 116 / 166 |
| Start, nothing cached (ms) | 254 / 238 / 237 | 53 / 53 / 51 | 230 / 269 / 313 |
| Start, no saved shaders (ms) | 120 / 117 / 112 | 29 / 22 / 15 | 82 / 147 / 239 |
| Key to picture (ms) | 22 / 10 / 12 | 0.7 / 0.4 / 0.7 | 1.9 / 2.9 / 4.2 |
| Memory on the first page (MB) | 67 / 53 / 53 | 48 / 35 / 36 | 83 / 105 / 130 |
| One processor core while installing (%) | 32 / 4 / 5 | 8 / 8 / 8 | 4 / 12 / 20 |
| Touch keyboard sliding (pictures a second) | 126 / 124 / 76 | 124 / 123 / 99 | 59 / 134 / 132 |
| The same on a 4K screen | 90 / 97 / 22 | 106 / 87 / 75 | 57 / 133 / 132 |
| Progress bar (pictures a second) | 124 / 124 / 124 | 114 / 114 / 114 | 63 / 124 / 124 |
| Program (MB) | 1.3 | 30.3 | 3.0 |

With `HZ=1000`, where the toolkits are the limit instead of the screen, measured once:

| Pictures a second | GTK | Rune | Qt |
|---|---|---|---|
| Touch keyboard sliding | 383 / 479 / 150 | 589 / 304 / 184 | 60 / 951 / 964 |
| Progress bar | 950 / 971 / 968 | 666 / 661 / 659 | 63 / 964 / 960 |

**What draws the windows:** GTK and Rune draw on the processor, also where there's a graphics card. Getting a
card ready took GTK 0.2 to 0.6 s longer, and Rune up to four times the memory. What it costs is that the touch
keyboard slides less smoothly on an NVIDIA card, most of all at 4K. `GSK_RENDERER=vulkan` and `RUNE_CPU_FIRST=auto`
bring the card back. Qt only draws on the processor without a card, because it stops at 60 pictures a second there.

The USB stick has no saved shaders when it starts. `bench.sh` doesn't measure that, nor 4K; the
first was done by deleting `~/.cache` before every start.

Rune's release build takes over 4 minutes after any change, GTK's and Qt's less than one.

The December 17 benchmark used a keyboard with pretend disks.

## Blood port

`blood/` is the whole installer in [Blood](https://blood-lang.org/) 0.0.19, to compare. It's an experiment: Rune stays
the default, and nothing ships it. Its files are named after those in `src/`, with the Rust tests carried over.
`work.blood` has the threads, `window.blood` and `view.blood` are what `src/main.rs` is.

`Containerfile.blood` has the pinned compiler and `wgpu-native`, and a copy of Blood's repository with `blood/host.patch`.
The build takes about 10 seconds. To check and test it:

```sh
podman build -t adamite-installer-blood -f Containerfile.blood .
podman run --rm --security-opt label=disable -v "$PWD/blood:/blood/pkg/adamite" -v "$PWD/data:/blood/pkg/data:ro" \
    adamite-installer-blood sh -c 'blood check . --all-errors && blood test .'
```

On 22 December 2026, on the same computer and screen, 5 starts each, without a graphics card and with the Intel one:

| | GTK | Rune | Qt | Blood |
|---|---|---|---|---|
| Start (ms) | 120 / 112 | 27 / 18 | 70 / 118 | 127 / 93 |
| Start, nothing cached (ms) | 207 / 204 | 46 / 48 | 181 / 208 | 302 / 195 |
| Key to picture (ms) | 16 / 12 | 0.4 / 0.3 | 2.4 / 2.8 | 13 / 2.3 |
| Memory on the first page (MB) | 67 / 54 | 48 / 36 | 83 / 107 | 171 / 66 |
| One processor core, doing nothing (%) | 0 / 0.4 | 0.4 / 0.4 | 0.6 / 0.4 | 21 / 0.6 |
| One processor core while installing (%) | 31 / 4 | 10 / 10 | 4 / 13 | **1244** / 10 |
| Touch keyboard sliding (pictures a second) | 127 / 121 | 126 / 121 | 59 / 134 | 62 / 133 |
| Progress bar (pictures a second) | 124 / 124 | 115 / 115 | 63 / 124 | 112 / 111 |
| Program (MB) | 1.6 | 30.5 | 3.2 | 3.0 |
| Libraries it opens (MB) | 81 / 81 | 13 / 13 | 126 / 339 | 257 / 283 |

With the NVIDIA one, later that day and with the close button in Blood's:

| | GTK | Rune | Qt | Blood |
|---|---|---|---|---|
| Start (ms) | 115 | 22 | 167 | 158 |
| Start, nothing cached (ms) | 205 | 42 | 278 | 308 |
| Key to picture (ms) | 10 | 9 | 4.9 | 3.9 |
| Memory on the first page (MB) | 54 | 36 | 135 | 118 |
| One processor core, doing nothing (%) | 0.2 | 0.4 | 0.6 | 0.6 |
| One processor core while installing (%) | 6 | 8 | 23 | 9 |
| Touch keyboard sliding (pictures a second) | 76 | 99 | 133 | 131 |
| Progress bar (pictures a second) | 124 | 114 | 124 | 113 |
| Libraries it opens (MB) | 81 | 13 | 504 | 472 |

Rune's key to picture was 0.7 ms on this card on 17 December. Now single presses take from 0.1 to 11 ms, also when
repeated. Why isn't known.

**Without a graphics card it isn't usable:** Blood only draws with Vulkan, so the processor pretends to be a card, and
the progress bar takes 12 cores.

**`host.patch`** adds what Blood's window lacks on Wayland: letting go of a key, without which a tap of Enter couldn't be
told from holding it; touch; and waking up for a file descriptor, without which it drew 60 pictures a second all the time.
If letting go of a key was never seen, Enter and Space don't start the installation.

**It can be closed,** which the others can't: with the button at the top right, or from outside as with Alt+F4. It asks
first. Not while installing or saving, nor before the recovery key is saved. On the ISO, `gnome-kiosk` would end with it
and leave a black screen, so that needs an answer before this could ship.

What's missing or untested:
- No screen reader: Blood tells it nothing on Linux.
- Touch and controllers were never tried. The keyboard and a simulated mouse were, with `pretend.sh`.
- It never touched a real or virtual disk. An erasing installation ran the same commands in the same order and wrote the
  same files as Rust's. Installing beside Windows, manual partitions, encryption, recovery and saving to a USB drive
  weren't compared.
- Pulling a page with a finger doesn't scroll it, only its lists.
- Blood calls itself an early preview that isn't for production.

## Tests it has to pass

1. **Automated:** picking out disks (the installer's own, too small, removed, two equal ones), checking
   usernames, the exact `bootc` arguments, and reading its output. These run without touching a disk.
2. **In a VM,** with Secure Boot on and off:
   - a whole installation with only a simulated touchscreen, then one with only a controller, then one with
     only a keyboard
   - the new system starts, and the user can log in, use `sudo` and has the chosen layout and time zone
   - a second disk is unchanged afterwards, byte for byte
   - the disk is pulled out on the Confirm screen, and during the installation
   - a full disk, a damaged image and a failing `bootc` each show an error that makes sense
   - no network card
   - no failed services and no SELinux denials in the new system
3. **On real hardware:** the 2023 ROG Ally without any keyboard, and a laptop with NVIDIA graphics.

### What the VM tests covered

All on 2026-12-14, with the window on an ISO from `build-iso.sh`, started from its boot menu, without a network:

- **Whole installations** with only a touchscreen, only an Xbox controller, and only a keyboard with a German
  layout. After the first and the last, the new system had no failed system services or SELinux denials, the user could
  log in and use `sudo`, and the second disk was the same byte for byte. After the one with the controller, the
  new system wasn't started.
- **Secure Boot:** the touch installation and its new system ran with it on and Universal Blue's key enrolled.
  With only a PC's usual keys, the ISO starts and the warning appears.
- **Holding the button:** a tap, or holding it for about a second, starts nothing.
- **The disk pulled out** on Confirm, where nothing was erased, and during the copying. Both say what happened.
  Plugged in again, it's back in the list, not selected.
- **A damaged image:** bootc notices, and "Try again" works once the image is right.
- **The window crashing or not starting:** Fedora's installer opens. Not tried during the copying.
- **Sizes:** all pages at 1920x1080 and twice the size, as on a 7-inch screen, but in Cage instead of GNOME
  Kiosk. Some at 4K.

Not tested: pulling out the USB stick while installing, a full disk, a low battery, sleep and the lid, and a
screen reader.

## Open questions

- **A failed user service,** `systemd-tmpfiles-setup`, after every login: systemd says "Operation not permitted"
  when it copies Noctalia's settings, though all files arrive. It happens with any folder from the image, so it
  isn't the installer (checked). It belongs in Adamite, but "no failed services" can't pass until it's fixed.
- **Secure Boot key:** can a handheld owner enroll it without a USB keyboard? If not, should the guide say to
  turn Secure Boot off?
- **Updates:** `ghcr.io/adamitelinux/adamite:experimental` isn't published, so on the installed system `bootc upgrade`
  says "manifest unknown" (checked). Publish it before anyone else uses this installer.
- **Starting from USB** on a handheld means holding a volume button. Who explains that, and where?
- **Screens built in sideways:** some handhelds have them. Does GNOME Kiosk turn the picture and the touch?
- **Scaling:** does GNOME Kiosk pick a good size on a 7-inch 1080p screen?
- **Other Adamite images:** should this later install the normal one as well?
