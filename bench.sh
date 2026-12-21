#!/bin/sh
# Compares the GTK, Rune and Qt versions of the installer's window, in a container without disks, where
# pretend.sh stands in for everything that could change one. Nothing shows up on the screen. Close other
# programs first, since they change the numbers. GPU=/dev/dri/renderD129 uses another graphics card,
# and SHOTS=/w/target saves pictures there of where it measured.
# HZ=1000 makes the screen so fast that the toolkits are what limits the pictures a second.
set -e
cd "$(dirname "$0")"
podman build -q -t adamite-installer-dev -f Containerfile.dev . >/dev/null
podman build -q -t adamite-installer-bench -f Containerfile.bench . >/dev/null
run() {
    podman run --rm --init --security-opt label=disable --security-opt seccomp=unconfined \
        --security-opt unmask=ALL --security-opt mask=/sys/firmware/efi \
        -v "$PWD:/w" -w /w -v adamite-installer-ui-cargo:/root/.cargo \
        -v adamite-installer-ui-target:/t -e HZ -e ROUNDS -e SHOTS "$@"
}
run adamite-installer-bench sh -ec '
    CARGO_TARGET_DIR=/t/gtk cargo build --release --locked --no-default-features --features gtk
    CARGO_TARGET_DIR=/t/rune cargo build --release --locked
    cd qt && CARGO_TARGET_DIR=/t/qt cargo build --release --locked'
measure='ln -s /w/pretend.sh /tmp/setup && /tmp/setup && exec dbus-run-session python3 -I bench.py'
echo "Without a graphics card"
run adamite-installer-bench sh -c "$measure"
gpu=${GPU:-/dev/dri/renderD128}
if [ -e "$gpu" ]; then
    echo "With $gpu"
    device=$gpu
    # NVIDIA's driver isn't in the container. nvidia-container-toolkit brings it in from outside.
    case $(readlink "/sys/class/drm/${gpu##*/}/device/driver") in */nvidia) device=nvidia.com/gpu=all ;; esac
    run --device "$device" -e WLR_RENDER_DRM_DEVICE="$gpu" adamite-installer-bench sh -c "$measure"
fi
