"""Makes "Install Adamite" the first and default entry of the ISO's boot menus. See build-iso.sh."""
import re
import sys


def change(menu):
    """Fails if Fedora's menu doesn't look as expected, instead of making an ISO that doesn't start."""

    def replace(pattern, new, text):
        text, count = re.subn(pattern, new, text, count=1, flags=re.M)
        if count != 1:
            sys.exit(f"not in the boot menu: {pattern}")
        return text

    first = re.search(r"^menuentry 'Install Fedora \d+'.*?^}\n", menu, re.M | re.S)
    if not first:
        sys.exit("no entry for Fedora's installer in the boot menu")
    ours = replace(r"^menuentry '[^']*'", "menuentry 'Install Adamite'", first[0])
    ours = replace(r"^(\s+linux \S+)", r"\1 systemd.unit=adamite-installer.target", ours)
    menu = menu.replace(first[0], ours + first[0])
    menu = replace(r"^menuentry 'Install Fedora \d+'", 'menuentry "Fedora\'s installer"', menu)
    menu = replace(r"^menuentry 'Test this media & install Fedora \d+'",
                   'menuentry "Test this media & start Fedora\'s installer"', menu)
    menu = replace(r'^set default=.*', 'set default="0"', menu)
    return replace(r"^set timeout=.*", "set timeout=5", menu)


for path in sys.argv[1:]:
    with open(path) as file:
        changed = change(file.read())
    with open(path, "w") as file:
        file.write(changed)
