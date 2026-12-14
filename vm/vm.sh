#!/usr/bin/env bash
# Test VM for the installer. No network card, 6 GB of memory, and UEFI.
#   vm.sh installer          boot Adamite's ISO to a root shell, without starting Anaconda
#   vm.sh iso                boot touch.iso, made by build-iso.sh, through its boot menu
#   vm.sh installed          boot what was installed on the disk
#   vm.sh share FILE...        put files in the VM started next, where `tar -xf /dev/disk/by-id/virtio-share` gets them
#   vm.sh run FILE [SECONDS] run a script as root in the VM, and print its output
#   vm.sh shot NAME | key a-b c | type TEXT | tap X Y | stop
# DIR holds adamite.iso and the disks. SECBOOT=1 turns Secure Boot on, and MEM sets the memory in MB.
set -Eeuo pipefail
dir=${DIR:-$HOME/.cache/adamite-installer-vm}
here=$(dirname -- "$(realpath -- "${BASH_SOURCE[0]}")")
name=adamite-installer-vm
label=Fedora-E-dvd-x86_64-45

case ${1:-} in
installer | iso | installed)
    mkdir -p "$dir/boot" "$dir/tpm"
    if [[ ! -f $dir/boot/vmlinuz || $dir/adamite.iso -nt $dir/boot/vmlinuz ]]; then
        xorriso -osirrox on -indev "$dir/adamite.iso" -extract /images/pxeboot "$dir/boot" 2>/dev/null
        chmod -R u+w "$dir/boot"
        touch "$dir"/boot/*
    fi
    # Two disks: the one to install on, and one that has to stay the same.
    [[ -f $dir/target.raw ]] || truncate -s 32G "$dir/target.raw"
    [[ -f $dir/other.raw ]] || truncate -s 33G "$dir/other.raw"
    podman run -d --rm --name "$name" --network=none --security-opt label=disable --device /dev/kvm \
        -v "$dir:/w" -v "$here:/vm:ro" -e MODE="$1" -e LABEL="$label" -e SECBOOT="${SECBOOT:-}" \
        -e MEM="${MEM:-6144}" localhost/adamite-qemu-tpm bash /vm/qemu.sh >/dev/null
    ;;
share) shift; tar -chf "$dir/share.tar" --transform 's|.*/||' -- "$@" ;;
run) podman exec -i "$name" python3 -I /vm/vm.py run "${3:-60}" < "$2" ;;
shot | key | type | tap | hold) podman exec "$name" python3 -I /vm/vm.py "$@" ;;
stop) podman exec "$name" python3 -I /vm/vm.py quit ;;
*) sed -n '2,10s/^# \?//p' "${BASH_SOURCE[0]}"; exit 2 ;;
esac
