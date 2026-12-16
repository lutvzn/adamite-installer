#!/bin/sh
# Stands in for the programs that change a disk, in try.sh's container. Called by the name of one of them.
# PRETEND=fail makes the installation fail, PRETEND=none leaves no disk, PRETEND=key has Secure Boot on.
set -e
system=/run/adamite-target/ostree/deploy/default
case ${0##*/} in
setup)
    for name in lsblk bootc mount umount chroot mokutil systemctl systemd-inhibit nm-online nmcli; do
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
    part='{"path":"/dev/x","type":"part","fstype":"ntfs","parttypename":"Microsoft reserved","mountpoints":[]}'
    printf '{"blockdevices":['
    if [ "$PRETEND" != none ]; then
        disk nvme0n1 512110190592 'SAMSUNG MZVL8512HELU-00BTW' S7B2NX0W512345 nvme 1 "$part,$part"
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
    if [ "$1" != --bind ]; then
        rm -rf /run/adamite-target
        mkdir -p "$system/deploy/abc.0/etc" "$system/deploy/abc.0/var" "$system/var"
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
nmcli)
    # PRETEND_WIFI=wrong refuses every password.
    case $* in
    *general*) [ -e /run/pretend-wifi ] && echo full || echo none ;;
    *--active*) [ -e /run/pretend-wifi ] && echo 'Cafe:802-11-wireless' ;;
    *list*) printf 'Home\\:5G:82:WPA2\nCafe:61:\nNeighbour:30:WPA2 WPA3\n' ;;
    *connect*)
        sleep 2
        [ "$PRETEND_WIFI" != wrong ] || { echo 'Error: Secrets were required, but not provided.' >&2; exit 4; }
        touch /run/pretend-wifi
        ;;
    esac
    ;;
esac
