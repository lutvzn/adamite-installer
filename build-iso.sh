#!/usr/bin/env bash
# Puts the installer on an ISO made by Adamite's .github/scripts/build-iso.sh:
#   ./build-iso.sh adamite.iso adamite-touch.iso
# The program goes in images/product.img, which Fedora's ISO copies over its own system when it starts. The
# boot menu starts it, and keeps Fedora's installer as the second choice. The signed boot files stay untouched.
set -Eeuo pipefail

if [[ $# != 2 ]]; then
    echo 'Usage: ./build-iso.sh IN.iso OUT.iso' >&2
    exit 2
fi
input=$(realpath -- "$1")
output=$(realpath -m -- "$2")
cd -- "$(dirname -- "$(realpath -- "${BASH_SOURCE[0]}")")"

# The driver for Xbox controllers, which also runs the ROG Ally's. It only loads in exactly this kernel,
# the one on Fedora's ISO. The checksum is of a package whose signature was checked.
kernel=7.2.11-300.fc45.x86_64
rpm=kernel-modules-extra-$kernel.rpm
rpm_url=https://dl.fedoraproject.org/pub/fedora/linux/releases/45/Everything/x86_64/os/Packages/k/$rpm
rpm_sha256=ef56643dff4a34ff14b594a62b8c433a8ea663438f32254d2da2e7f5199bf0f4

podman build -q -t adamite-installer-dev -f Containerfile.dev . >/dev/null
work=$(mktemp -d -- "${output%/*}/adamite-installer.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
ln -- "$input" "$work/in.iso" 2>/dev/null || cp --reflink=auto -- "$input" "$work/in.iso"

podman run --rm -i --security-opt label=disable -v "$PWD:/w:ro" -v "$work:/work" \
    -v adamite-installer-ui-cargo:/root/.cargo -v adamite-installer-release:/target \
    -e CARGO_TARGET_DIR=/target -e kernel="$kernel" -e rpm="$rpm" -e rpm_url="$rpm_url" -e rpm_sha256="$rpm_sha256" \
    adamite-installer-dev bash -euo pipefail <<'TOOLS'
cd /w
cargo build --release --locked
root=/work/root
install -Dm755 /target/release/adamite-installer "$root/usr/bin/adamite-installer"
install -Dm644 -t "$root/usr/lib/systemd/system" data/adamite-installer.{service,target}
install -Dm644 data/ublue.der "$root/usr/share/adamite-installer/ublue.der"

cd /work
curl -fsSLO --retry 3 "$rpm_url"
sha256sum -c --quiet <<<"$rpm_sha256  $rpm"
rpm2cpio "$rpm" | cpio -id --quiet "./lib/modules/$kernel/kernel/drivers/input/joystick/xpad.ko.xz"
install -Dm644 -t "$root/usr/lib/adamite-installer/$kernel" lib/modules/*/kernel/drivers/input/joystick/xpad.ko.xz
(cd "$root" && find . -mindepth 1 | cpio -o -H newc --quiet | gzip -9) >product.img

xorriso -osirrox on -indev in.iso -extract_boot_images boot -extract /images/pxeboot/vmlinuz vmlinuz \
    -extract /EFI/BOOT/grub.cfg uefi.cfg -extract /boot/grub2/grub.cfg bios.cfg
chmod u+w uefi.cfg bios.cfg boot/*
# The controller's driver would silently not load in another kernel.
file -b vmlinuz | grep -qF "version $kernel " || { echo "The ISO's kernel isn't $kernel: $(file -b vmlinuz)" >&2; exit 1; }
python3 /w/boot-menu.py uefi.cfg bios.cfg
mcopy -o -i boot/gpt_part2_efi.img uefi.cfg ::/EFI/BOOT/grub.cfg
xorriso -indev in.iso -outdev out.iso -boot_image any replay \
    -append_partition 2 C12A7328-F81F-11D2-BA4B-00A0C93EC93B boot/gpt_part2_efi.img \
    -update uefi.cfg /EFI/BOOT/grub.cfg -update bios.cfg /boot/grub2/grub.cfg \
    -map product.img /images/product.img
implantisomd5 --force out.iso
checkisomd5 out.iso
TOOLS
mv -- "$work/out.iso" "$output"
echo "$output"
