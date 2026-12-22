"""The measuring part of bench.sh. Cage draws to a pretend screen at 120 Hz (HZ=), and WAYLAND_DEBUG makes it
write down when it sends a key and when it gets a picture. It's the same for every toolkit, and slows none down."""

import datetime
import glob
import os
import re
import statistics
import subprocess
import sys
import time

APPS = {
    "GTK": "/t/gtk/release/adamite-installer-gtk",
    "Rune": "/t/rune/release/adamite-installer",
    "Qt": "/t/qt/release/adamite-installer-qt",
    "Blood": "/t/blood/adamite-installer-blood",
}
ROUNDS = int(os.environ.get("ROUNDS", 10))
HZ = int(os.environ.get("HZ", 120))  # At most 1000: Cage waits whole milliseconds between pictures.
RUN = "/run/bench"
LOG = f"{RUN}/log"
ENV = os.environ | {
    "LANG": "C.UTF-8",
    "PRETEND_SECONDS": "60",  # So that it's still installing while that is measured.
    "WAYLAND_DEBUG": "server",
    "WLR_BACKENDS": "headless",
    "WLR_LIBINPUT_NO_DEVICES": "1",
    "WLR_RENDERER": "gles2" if "WLR_RENDER_DRM_DEVICE" in os.environ else "pixman",
    "XDG_RUNTIME_DIR": RUN,
}
TICKS = os.sysconf("SC_CLK_TCK")


def events(what, since=0.0):
    """When Cage wrote this down, in seconds since 1970."""
    found = []
    with open(LOG, errors="replace") as log:
        for line in log:
            if re.search(what, line) and (clock := re.match(r"\[(\d+):(\d+):(\d+)\.(\d+)\]", line)):
                at = datetime.datetime.now().replace(**dict(zip(
                    ("hour", "minute", "second", "microsecond"), map(int, clock.groups())
                ))).timestamp()
                if at >= since:
                    found.append(at)
    return found


def pictures(since=0.0):
    return events(r"wl_surface[@#]\d+\.attach\(wl_buffer", since)


def start(app):
    """Gives Cage, the installer's process ID, and the milliseconds to its first picture."""
    for path in glob.glob("/run/pretend-*"):  # The Wi-Fi and partitions of the one before.
        os.remove(path)
    with open(LOG, "w") as log:
        cage = subprocess.Popen(
            ["cage", "--", "sh", "-c", "unset WAYLAND_DEBUG\n"
             f"wlr-randr --output HEADLESS-1 --custom-mode 1920x1080@{HZ}\n"
             f"date '+%s.%N begun' >{RUN}/begun\n"
             f"exec {APPS[app]} 2>{RUN}/errors"],
            env=ENV, stderr=log, stdout=subprocess.DEVNULL,
        )
    late = time.time() + 20
    while not (shown := pictures()):
        if time.time() > late or cage.poll() is not None:
            sys.exit(f"{app} didn't start:\n{open(f'{RUN}/errors').read()}")
        time.sleep(0.02)
    time.sleep(1)
    with open(f"{RUN}/begun") as file:
        begun = float(file.read().split()[0])
    name = os.path.basename(APPS[app])[:15]  # The kernel keeps no more of it.
    pid = subprocess.run(["pgrep", "-x", name], capture_output=True, text=True, check=True).stdout
    return cage, int(pid), (shown[0] - begun) * 1000


def stop(cage):
    cage.terminate()
    cage.wait(10)


def forget_files():
    """Makes the next start read everything from the disk, as after turning the computer on."""
    for top in ("/usr/bin", "/usr/lib64", "/usr/share", "/etc", *map(os.path.dirname, APPS.values())):
        for folder, _, names in os.walk(top):
            for path in (os.path.join(folder, name) for name in names):
                if os.path.isfile(path):
                    with open(path, "rb") as file:
                        os.posix_fadvise(file.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)


def wtype(*what):
    """wtype's first key can get lost, so that one is Shift."""
    command = ["wtype", "-k", "Shift_L", "-s", "20", *what]
    subprocess.run(command, env=ENV | {"WAYLAND_DISPLAY": "wayland-0", "WAYLAND_DEBUG": ""}, check=True)


def press(*keys):
    """Gives the time the installer was sent the last one."""
    for key in keys:
        begun = time.time()
        wtype(*(["-M", "shift", "-k", "ISO_Left_Tab", "-m", "shift"] if key == "Back" else ["-k", key]))
        time.sleep(0.4)
    return events(r"-> wl_keyboard[@#]\d+\.key\(", begun)[-2]  # The last one is letting go.


def memory(pid):
    """In MB, with its part of what it shares with other programs."""
    with open(f"/proc/{pid}/smaps_rollup") as file:
        return int(re.search(r"^Pss:\s+(\d+)", file.read(), re.M)[1]) * 1024 / 1e6


def busy(pid, seconds):
    """How much of one processor core it used, in percent."""
    def used():
        with open(f"/proc/{pid}/stat") as file:
            return sum(map(int, file.read().rsplit(")", 1)[1].split()[11:13])) / TICKS

    before, begun = used(), time.time()
    time.sleep(seconds)
    return (used() - before) / (time.time() - begun) * 100


def libraries(pid):
    """The size of every library it has open, in MB."""
    with open(f"/proc/{pid}/maps") as file:
        paths = {line.split(maxsplit=5)[5].strip() for line in file if ".so" in line}
    return sum(os.path.getsize(path) for path in paths if os.path.isfile(path)) / 1e6


def rate(shown):
    return (len(shown) - 1) / (shown[-1] - shown[0]) if len(shown) > 1 else 0


def picture(name):
    """Saves what's on the screen with SHOTS=folder, to check that the steps below got where they should."""
    if folder := os.environ.get("SHOTS"):
        env = ENV | {"WAYLAND_DISPLAY": "wayland-0", "WAYLAND_DEBUG": ""}
        subprocess.run(["grim", f"{folder}/{name}.png"], env=env, check=True)


def visit(app):
    """Goes through all the pages once and measures on the way."""
    took = {}
    cage, pid, _ = start(app)
    time.sleep(2)
    took["Memory, first page (MB)"] = memory(pid)
    took["Processor, doing nothing (%)"] = busy(pid, 5)
    press("Return")  # The network page has several focusable controls in every frontend.
    time.sleep(1)
    delays = [(pictures(at)[0] - at) * 1000 for at in [press("Tab") for _ in range(11)][1:]]
    took["Key to picture (ms)"] = statistics.median(delays)
    press("Escape")
    stop(cage)

    cage, pid, _ = start(app)
    press("Return")
    time.sleep(1)
    press(*(["Back"] * (2 if app in ("Rune", "Blood") else 3)))
    rates = []
    for i in range(6):
        moving = pictures(press("space"))
        moving = [at for at in moving if at < moving[0] + 0.1]
        rates.append(rate(moving))
        if i == 0:
            picture(f"{app}-keyboard")
    took["Touch keyboard sliding (pictures/s)"] = statistics.median(rates)

    press("Tab", "Return")  # Next, then the pages for the keyboard, the time zone and the disk.
    press("Return", "Return", "Return", "Return", "Return", "Return")
    time.sleep(0.5)
    press("Return", "Return")
    time.sleep(1.5)
    press("Down", "Return", "Return")  # Erases the disk: pretend.sh can't finish the other ways.
    wtype("Ana Silva")
    press("Tab", "Tab")
    wtype("secret")
    press("Tab")
    wtype("secret")
    press("Return", "Return")
    picture(f"{app}-confirm")
    if app == "Blood":  # It has a button to close it, before the first one.
        press("Back")
    press("Back", "Back", "space", "Tab")  # Without encryption, which pretend.sh can't do either.
    picture(f"{app}-start")
    wtype("-P", "Return", "-s", "2600", "-p", "Return")
    time.sleep(2)
    picture(f"{app}-installing")
    since = time.time()
    took["Processor, installing (%)"] = busy(pid, 5)
    took["Progress bar (pictures/s)"] = rate(pictures(since))
    took["Memory, installing (MB)"] = memory(pid)
    took["Program (MB)"] = os.path.getsize(APPS[app]) / 1e6
    took["Libraries it opens (MB)"] = libraries(pid)
    stop(cage)
    return took


def main():
    os.makedirs(RUN, mode=0o700)
    for app in APPS:
        stop(start(app)[0])  # This one fills the caches.
    starts = {"Start (ms)": lambda: None, "Start, nothing cached (ms)": forget_files}
    times = {name: {app: [] for app in APPS} for name in starts}
    for name, prepare in starts.items():
        for _ in range(ROUNDS):  # In turns, so that a busy moment doesn't only hit one of them.
            for app in APPS:
                prepare()
                cage, _, ms = start(app)
                times[name][app].append(ms)
                stop(cage)
    rows = {name: {app: statistics.median(ms) for app, ms in apps.items()} for name, apps in times.items()}
    visits = {app: visit(app) for app in APPS}
    for name in visits["GTK"]:
        rows[name] = {app: visits[app][name] for app in APPS}

    print(f"{'':38}" + "".join(f"{app:>9}" for app in APPS))
    for name, values in rows.items():
        print(f"{name:38}" + "".join(f"{values[app]:9.1f}" for app in APPS))


if __name__ == "__main__":
    main()
