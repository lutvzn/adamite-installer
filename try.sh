#!/bin/sh
# Builds the installer and opens it in a window, in a container without disks, where pretend.sh stands in
# for everything that could change one. PRETEND=fail, none or key shows what happens if something is wrong.
set -e
cd "$(dirname "$0")"
podman build -q -t adamite-installer-dev -f Containerfile.dev . >/dev/null
podman run --rm --init --tz=local \
    --security-opt label=disable \
    --security-opt mask=/sys/firmware/efi \
    -v "$PWD:/w" -w /w -v adamite-installer-ui-cargo:/root/.cargo \
    -v "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY:/run/desktop" -e PRETEND \
    adamite-installer-dev sh -ec '
        cargo build --release --locked
        ln -s /w/pretend.sh /tmp/setup && /tmp/setup
        WAYLAND_DISPLAY=/run/desktop XDG_RUNTIME_DIR=/run exec target/release/adamite-installer'
