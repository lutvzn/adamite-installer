#!/bin/sh
# Stands in for the programs that change a disk, in try.sh's container. Called by the name of one of them.
# PRETEND=fail makes the installation fail, PRETEND=none leaves no disk, PRETEND=key has Secure Boot on,
# PRETEND=hibernated has a Windows that didn't shut down fully.
set -e
system=/run/adamite-target/ostree/deploy/default
case ${0##*/} in
setup)
    for name in lsblk bootc mount umount chroot mokutil systemctl systemd-inhibit nm-online nmcli ntfsresize sfdisk mkfs.btrfs udevadm wipefs partx e2fsck resize2fs dumpe2fs btrfs mkfs.vfat mkfs.ext4 mkfs.ntfs; do
        ln -sf /w/pretend.sh "/usr/local/bin/$name"
    done
    # So that installing from the USB stick is offered too.
    ln -sf /w/pretend.sh /usr/libexec/adamite-live-image
    mkdir -p /run/rootfsbase/usr /etc/ostree
    ;;
lsblk)
    disk() {
        printf '{"path":"/dev/%s","type":"disk","size":%s,"model":"%s","serial":"%s","tran":"%s","ro":false,' "$1" "$2" "$3" "$4" "$5"
        printf '"disk-seq":%s,"fstype":null,"parttypename":null,"mountpoints":[],"children":[%s]}' "$6" "$7"
    }
    # Windows 11 as it comes on a 512 GB disk. Sizes in bytes, starts in sectors of 512 bytes.
    p() { printf '{"path":"/dev/x","type":"part","partn":%s,"start":%s,"size":%s,"fstype":"%s","parttypename":"%s","label":"%s","mountpoints":[]}' "$1" "$2" "$3" "$4" "$5" "${6:-}"; }
    part="$(p 1 2048 104857600 vfat 'EFI System'),$(p 2 206848 16777216 '' 'Microsoft reserved')"
    part="$part,$(p 3 239616 510909988864 ntfs 'Microsoft basic data' Windows)"
    part="$part,$(p 4 998115328 1073741824 ntfs 'Windows recovery environment')"
    # The partitions sfdisk made, by where they start in MiB.
    n=5
    for start in $(cat /run/pretend-new 2>/dev/null); do
        part="$part,$(p $n $((start * 2048)) 1 btrfs 'Linux filesystem')"
        n=$((n + 1))
    done
    printf '{"blockdevices":['
    if [ "$PRETEND" != none ]; then
        disk nvme0n1 512110190592 'SAMSUNG MZVL8512HELU-00BTW' S7B2NX0W512345 nvme 1 "$part"
        printf ,
        disk sda 1000204886016 'SanDisk Extreme Pro <b>1TB</b>' 32343130AB usb 2 ''
    else
        disk sda 8004886016 'Small stick' 1 usb 2 ''
    fi
    printf ']}'
    ;;
bootc)
    echo "Installing image: $6"
    sleep "${PRETEND_SECONDS:-6}"
    if [ "$PRETEND" = fail ]; then
        echo 'error: Installing to disk: Creating rootfs: Input/output error (os error 5)'
        exit 1
    fi
    echo 'Installation complete!'
    ;;
mount)
    # Only Adamite's partition, not the EFI one mounted in it.
    if [ "$1" != --bind ] && [ "$2" = /run/adamite-target ]; then
        rm -rf /run/adamite-target
        mkdir -p "$system/deploy/abc.0/etc" "$system/deploy/abc.0/var" "$system/var" /run/adamite-target/boot/grub2
        ln -s /usr "$system/deploy/abc.0/usr"
    fi
    ;;
chroot) if [ "$2" = chpasswd ]; then cat >/run/pretend-password; fi ;;
mokutil)
    [ "$PRETEND" = key ] || { echo 'SecureBoot disabled'; exit 0; }
    [ "$1" = --sb-state ] && echo 'SecureBoot enabled' || echo "$2 is not enrolled"
    ;;
systemctl) echo "pretending to $*" >&2 ;;
systemd-inhibit) exec cat ;;
ntfsresize)
    [ "$PRETEND" != hibernated ] || { echo 'Windows is hibernated, refused to mount.'; exit 1; }
    echo 'You might resize at 150000000000 bytes or 150000 MB (freeing 360000 MB).'
    ;;
sfdisk)
    # Remembers where new partitions start, so lsblk shows them.
    case $* in *--append* | *--wipe*) sed -n 's/^start=\([0-9]*\)MiB.*/\1/p' >>/run/pretend-new ;; *) cat >/dev/null 2>&1 || true ;; esac
    ;;
mkfs.btrfs | udevadm | wipefs | partx | e2fsck | resize2fs | dumpe2fs | btrfs | mkfs.vfat | mkfs.ext4 | mkfs.ntfs) ;;
nmcli)
    # PRETEND_WIFI=wrong refuses every password.
    case $* in
    *general*) [ -e /run/pretend-wifi ] && echo full || echo none ;;
    *--active*) [ -e /run/pretend-wifi ] && echo 'Cafe:802-11-wireless' ;;
    # Cafe's signal goes up and down every few seconds, as real ones do, so the order of the list changes.
    *list*) printf 'Home\\:5G:82:WPA2\nCafe:%s:\nNeighbour:30:WPA2 WPA3\n' "$(($(date +%s) / 3 % 2 * 30 + 61))" ;;
    *connect*)
        sleep 2
        [ "$PRETEND_WIFI" != wrong ] || { echo 'Error: Secrets were required, but not provided.' >&2; exit 4; }
        touch /run/pretend-wifi
        ;;
    esac
    ;;
esac
