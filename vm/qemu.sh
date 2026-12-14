# Runs inside the QEMU container. See vm.sh.
set -eu
rm -f /w/*.sock
fw=/usr/share/edk2/ovmf
if [ -n "$SECBOOT" ]; then sb=.secboot; else sb=; fi
vars=/w/vars$sb.qcow2
[ -f "$vars" ] || cp "$fw/OVMF_VARS_4M$sb.qcow2" "$vars"
swtpm socket --tpm2 --tpmstate dir=/w/tpm --ctrl type=unixio,path=/tmp/tpm.sock --daemon

usb() { echo "-device usb-storage,drive=iso${2:-} -drive if=none,id=iso,format=raw,readonly=on,file=/w/$1"; }
# These credentials open a root shell on the second serial port, without changing the system.
dropin() { printf '[%s]\n%s\n' "$2" "$3" | base64 -w0 | sed "s/^/type=11,value=io.systemd.credential.binary:systemd.unit-dropin.$1=/"; }
shell="-smbios $(dropin debug-shell.service Service TTYPath=/dev/ttyS1) \
    -smbios $(dropin basic.target Unit Wants=debug-shell.service)"
case $MODE in
installer)
    set -- $(usb adamite.iso) -kernel /w/boot/vmlinuz -initrd /w/boot/initrd.img \
        -append "inst.stage2=hd:LABEL=$LABEL systemd.unit=multi-user.target systemd.debug_shell=ttyS1 console=tty0 console=ttyS0"
    ;;
iso) set -- $(usb touch.iso ,bootindex=1) $shell ;;
installed) set -- $shell ;;
esac
if [ -f /w/share.tar ]; then
    set -- "$@" -drive if=none,id=share,format=raw,readonly=on,file=/w/share.tar \
        -device virtio-blk-pci,drive=share,serial=share
fi
exec qemu-system-x86_64 -machine q35,accel=kvm,smm=on -cpu host -smp 6 -m "$MEM" \
    -global driver=cfi.pflash01,property=secure,value=on \
    -drive if=pflash,format=qcow2,readonly=on,file="$fw/OVMF_CODE_4M.secboot.qcow2" \
    -drive if=pflash,format=qcow2,file="$vars" \
    -chardev socket,id=tpm,path=/tmp/tpm.sock -tpmdev emulator,id=tpm0,chardev=tpm -device tpm-crb,tpmdev=tpm0 \
    -drive if=none,id=target,format=raw,cache=unsafe,discard=unmap,file=/w/target.raw \
    -device nvme,drive=target,serial=target \
    -drive if=none,id=other,format=raw,cache=unsafe,file=/w/other.raw -device nvme,drive=other,serial=other \
    -device qemu-xhci "$@" -device usb-tablet -device virtio-multitouch-pci -vga none -device virtio-vga,xres=1920,yres=1080 -display none \
    -nic none -monitor none -serial file:/w/serial.log -serial unix:/w/guest.sock,server=on,wait=off \
    -qmp unix:/w/qmp.sock,server=on,wait=off
