#!/bin/sh
# Install or update CNCDrive on a Raspberry Pi, from an unpacked release:
#   sudo ./install.sh
set -eu
die() { echo "error: $*" >&2; exit 1; }
cd "$(dirname "$0")"

[ "$(id -u)" = 0 ] || die "run this with sudo"
[ "$(uname -m)" = aarch64 ] || die "this build needs a 64-bit Raspberry Pi OS (this system is $(uname -m))"
[ -f cncdrive ] && [ -f cncdrive.service ] || die "run this from the unpacked release folder"

if [ ! -s /etc/cncdrive/password ]; then
    echo "Choose a password for the web page (at least 8 characters; any user name will do)."
    trap 'stty echo' EXIT
    stty -echo
    printf 'Password: '; read -r first; echo
    printf 'Again: '; read -r second; echo
    stty echo
    [ "$first" = "$second" ] || die "the passwords differ"
    [ "${#first}" -ge 8 ] || die "the password is too short"
    install -d -m 700 /etc/cncdrive
    (umask 077; printf '%s' "$first" > /etc/cncdrive/password)
fi

# Restarting stops any job: do not run this while the machine is working.
install -m 755 cncdrive /usr/local/bin/cncdrive
install -m 644 cncdrive.service /etc/systemd/system/cncdrive.service
systemctl daemon-reload
systemctl enable cncdrive
systemctl restart cncdrive
sleep 2
systemctl is-active --quiet cncdrive || die "it did not start; see: journalctl -u cncdrive"
echo "CNCDrive is running at http://$(hostname).local/"
