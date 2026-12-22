#!/bin/sh
# Compares the GTK, Rune, Qt and Blood versions of the installer's window, in a container without disks, where
# pretend.sh stands in for everything that could change one. Nothing shows up on the screen. Close other
# programs first, since they change the numbers. GPU=/dev/dri/renderD129 uses another graphics card,
# and SHOTS=/w/target saves pictures there of where it measured.
# HZ=1000 makes the screen so fast that the toolkits are what limits the pictures a second.
set -e
cd "$(dirname "$0")"
podman build -q -t adamite-installer-dev -f Containerfile.dev . >/dev/null
podman build -q -t adamite-installer-bench -f Containerfile.bench . >/dev/null
podman build -q -t adamite-installer-blood -f Containerfile.blood . >/dev/null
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
podman run --rm --security-opt label=disable -v "$PWD/blood:/blood/pkg/adamite" -v "$PWD/data:/blood/pkg/data:ro" \
    -v adamite-installer-ui-target:/t adamite-installer-blood \
    sh -ec 'mkdir -p /t/blood && blood build . --release -o /t/blood/adamite-installer-blood'
measure='ln -s /w/pretend.sh /tmp/setup && /tmp/setup && exec dbus-run-session python3 -I bench.py'
echo "Without a graphics card"
run adamite-installer-blood sh -c "$measure"
gpu=${GPU:-/dev/dri/renderD128}
if [ -e "$gpu" ]; then
    echo "With $gpu"
    set -- --device "$gpu"
    # NVIDIA's driver isn't in the container, so it gets the one from here, which has to be for Fedora too.
    case $(readlink "/sys/class/drm/${gpu##*/}/device/driver") in */nvidia)
        for file in /dev/nvidia0 /dev/nvidiactl /dev/nvidia-modeset /dev/nvidia-uvm; do set -- "$@" --device "$file"; done
        for file in /usr/lib64/lib*nvidia*.so* /usr/lib64/gbm/nvidia* /usr/share/nvidia /usr/share/vulkan/icd.d/nvidia* \
            /usr/share/glvnd/egl_vendor.d/*nvidia* /usr/share/egl/egl_external_platform.d/*nvidia*; do
            if [ -e "$file" ]; then set -- "$@" -v "$file:$file:ro"; fi
        done ;;
    esac
    run "$@" -e WLR_RENDER_DRM_DEVICE="$gpu" adamite-installer-blood sh -c "$measure"
fi
