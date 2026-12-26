#!/bin/bash
# Write Raspberry Pi OS Lite with CNCDrive installed to an SD card.
#
#   deploy/make-card.sh [--dry-run] [IMAGE.img.xz]
#
# Run as yourself; only the write itself uses sudo. --dry-run prepares the
# image and keeps it, without touching any device.
set -euo pipefail

DEVICE=/dev/mmcblk0
HOSTNAME_PI=cnc
USER_PI=${USER_PI:-$USER}
KEY=${KEY:-$HOME/.ssh/id_ed25519.pub}
CACHE=${CACHE:-$HOME/Downloads/cncdrive-pi}
HERE=$(cd "$(dirname "$0")" && pwd)
BINARY=$HERE/../target/aarch64-unknown-linux-musl/release/cncdrive

die() { echo "error: $*" >&2; exit 1; }

DRY=0
[ "${1:-}" = "--dry-run" ] && { DRY=1; shift; }
IMAGE=${1:-$(ls -1 "$CACHE"/*-raspios-*-arm64-lite.img.xz 2>/dev/null | sort | tail -1)}
[ -f "${IMAGE:-}" ] || die "no Raspberry Pi OS image found in $CACHE"
[ -f "$BINARY" ] || die "build the app first: deploy/build-pi.sh"
[ -f "$KEY" ] || die "no SSH public key at $KEY"
[[ $USER_PI =~ ^[a-z][a-z0-9-]*$ && $USER_PI != root ]] || die "'$USER_PI' is not a valid user name"
for tool in mcopy mmd openssl xz sfdisk; do
    command -v "$tool" >/dev/null || PATH=$PATH:/sbin:/usr/sbin command -v "$tool" >/dev/null || die "missing $tool"
done

# The card must be an SD card and must not hold this computer's system.
check_device() {
    [ -b "$DEVICE" ] || die "$DEVICE is not there"
    local name=${DEVICE#/dev/}
    [ "$(cat /sys/block/"$name"/device/type)" = SD ] || die "$DEVICE is not an SD card"
    [ "$(cat /sys/block/"$name"/size)" -lt $((130 * 1000 * 1000 * 1000 / 512)) ] || die "$DEVICE is over 130 GB; refusing"
    if lsblk -nro MOUNTPOINTS "$DEVICE" | grep -qxE '/|/boot|/boot/efi|/home'; then
        die "$DEVICE holds part of this system"
    fi
}
[ $DRY = 1 ] || check_device

ask_password() { # prompt, minimum length
    local a b
    while true; do
        read -rsp "$1 (at least $2 characters): " a; echo >&2
        read -rsp "Again: " b; echo >&2
        [ "$a" = "$b" ] && [ ${#a} -ge "$2" ] && break
        echo "They differ or are too short." >&2
        [ -t 0 ] || die "bad password"
    done
    printf '%s' "$a"
}

umask 077
WORK=$(mktemp -d "$CACHE/work.XXXXXX")
AUTOMOUNT=
cleanup() {
    # The prepared image holds the web password: never leave it behind.
    [ $DRY = 1 ] || rm -rf "$WORK"
    [ -z "$AUTOMOUNT" ] || gsettings set org.gnome.desktop.media-handling automount "$AUTOMOUNT"
}
trap cleanup EXIT

echo "Login '$USER_PI' on the Pi. This password is for SSH, sudo and the console (your SSH key works too)."
LOGIN_HASH=$(ask_password "Pi login password" 8 | openssl passwd -6 -stdin)
echo "Password for the CNCDrive web page (any user name will do)."
ask_password "Web password" 8 > "$WORK/password"

echo "Preparing the image from $(basename "$IMAGE")…"
IMG=$WORK/card.img
xz -dc "$IMAGE" > "$IMG"
START=$(PATH=$PATH:/sbin:/usr/sbin sfdisk -d "$IMG" | awk -F'[=,]' '/start=/{gsub(/ /,"",$2); print $2; exit}')
BOOT="$IMG@@$((START * 512))"

cat > "$WORK/user-data" <<YAML
#cloud-config
hostname: $HOSTNAME_PI
manage_etc_hosts: true
users:
  - name: $USER_PI
    groups: [adm, dialout, sudo, plugdev, netdev, video, gpio]
    shell: /bin/bash
    lock_passwd: false
    passwd: '$LOGIN_HASH'
    ssh_authorized_keys:
      - $(cat "$KEY")
ssh_pwauth: true
runcmd:
  # Skip Raspberry Pi OS's own "create a user" wizard.
  - [/usr/bin/cancel-rename, $USER_PI]
  - [systemctl, stop, userconfig.service]
  - [install, -m, '755', /boot/firmware/cncdrive/cncdrive, /usr/local/bin/cncdrive]
  - [install, -m, '644', /boot/firmware/cncdrive/cncdrive.service, /etc/systemd/system/cncdrive.service]
  - [install, -D, -m, '600', /boot/firmware/cncdrive/password, /etc/cncdrive/password]
  - [rm, -rf, /boot/firmware/cncdrive]
  - [systemctl, daemon-reload]
  - [systemctl, enable, --now, ssh.service]
  - [systemctl, enable, --now, cncdrive.service]
YAML

mmd -i "$BOOT" ::cncdrive
mcopy -i "$BOOT" "$BINARY" "$HERE/cncdrive.service" "$WORK/password" ::cncdrive/
mcopy -o -i "$BOOT" "$WORK/user-data" ::user-data
: > "$WORK/ssh"
mcopy -o -i "$BOOT" "$WORK/ssh" ::ssh
rm "$WORK/password"

if [ $DRY = 1 ]; then
    echo "Dry run: prepared image left at $IMG (it contains the web password)."
    exit 0
fi

check_device
echo
lsblk -o NAME,SIZE,FSTYPE,LABEL "$DEVICE"
echo "Everything on $DEVICE will be erased."
read -rp "Type 'erase' to go ahead: " answer
[ "$answer" = erase ] || die "cancelled; the card is unchanged"

sudo -v
# Stop the desktop mounting the card half-way through.
if command -v gsettings >/dev/null && AUTOMOUNT=$(gsettings get org.gnome.desktop.media-handling automount 2>/dev/null); then
    gsettings set org.gnome.desktop.media-handling automount false
fi
for part in "$DEVICE"p*; do
    [ -b "$part" ] && findmnt -n "$part" >/dev/null && sudo umount "$part"
done

echo "Writing…"
sudo dd if="$IMG" of="$DEVICE" bs=4M oflag=direct conv=fsync status=progress
echo "Verifying…"
SIZE=$(stat -c %s "$IMG")
if sudo dd if="$DEVICE" bs=4M iflag=direct,count_bytes count="$SIZE" status=none | cmp - "$IMG"; then
    echo "Verified."
else
    die "the card does not match the image; try again or use another card"
fi
sync
echo
echo "Done. Put the card in the Pi, connect Ethernet and power it up."
echo "First boot takes a few minutes. Then:"
echo "    http://$HOSTNAME_PI.local/            (web password)"
echo "    ssh $USER_PI@$HOSTNAME_PI.local    (login password, or your key)"
