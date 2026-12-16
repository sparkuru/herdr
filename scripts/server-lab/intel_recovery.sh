#!/bin/bash
# Start only the verified Intel recovery environment on an Apple Silicon Mac.
# Usage: intel_recovery.sh PRIVATE_RUN (see README.md for preparation).
set -eu
umask 077
[[ $(uname -s) == Darwin && $(uname -m) == arm64 ]]
[[ $(sysctl -n hw.model) == Mac* && $(sw_vers -productVersion) == 14.* ]]
cd -P "${1:?private run directory required}"
[[ $PWD == "$HOME"/herdr-macvm.* && $(stat -f '%u:%Lp' .) == "$(id -u):700" ]]
app=$PWD/utmvol/UTM.app
codesign --verify --deep --strict "$app"
frameworks=$app/Contents/Frameworks
fw=$app/Contents/Resources/qemu
cd intel
[[ ! -e intel.pid && ! -L intel.pid ]]
echo '27afec028ab12244ddcd2893470a5f5c6c34c8a27df6ed69afe7883cdf4a0e0d  verbose.qcow2' | shasum -a 256 -c -
echo '591f07a9a4a58d855a2e53b86a5f5da854a250000a66a9382adaf106c20f839b  com.apple.recovery.boot/BaseSystem.dmg' | shasum -a 256 -c -
session=$(mktemp -d boot.XXXXXXXX)
echo "Session: $PWD/$session"
cd "$session"
cat >runner.c <<'C'
extern void qemu_init(int argc, char **argv);
extern int qemu_main_loop(void);
extern void qemu_cleanup(int);
int main(int argc, char **argv) {
    qemu_init(argc, argv);
    int status = qemu_main_loop();
    qemu_cleanup(status);
    return status;
}
C
clang -arch arm64 -F"$frameworks" -framework qemu-x86_64-softmmu \
  -Wl,-rpath,"$frameworks" runner.c -o qemu-system-x86_64
cp "$fw/edk2-i386-vars.fd" vars.fd
hdiutil convert ../com.apple.recovery.boot/BaseSystem.dmg -format UDRW -o recovery.dmg
exec ./qemu-system-x86_64 -L "$fw" -nodefaults -no-user-config -machine q35,accel=tcg \
  -cpu max,vendor=GenuineIntel,family=6,model=60,stepping=3,-la57,-x2apic,-monitor \
  -smp 1 -m 4096 -no-reboot -display none -nic none -serial file:serial.log \
  -device VGA -device qemu-xhci -device usb-kbd -device usb-tablet \
  -drive if=pflash,unit=0,format=raw,readonly=on,file="$fw/edk2-x86_64-code.fd" \
  -drive if=pflash,unit=1,format=qcow2,file=vars.fd \
  -drive if=none,id=loader,format=qcow2,snapshot=on,file=../verbose.qcow2 \
  -device ide-hd,drive=loader,bus=ide.0,bootindex=1 \
  -drive if=none,id=macrec,format=raw,snapshot=on,file=recovery.dmg \
  -device ide-hd,drive=macrec,bus=ide.1 \
  -monitor unix:monitor.sock,server=on,wait=off -pidfile ../intel.pid
