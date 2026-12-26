#!/bin/sh
# Install or update CNCDrive as a service (any 64-bit ARM or x86 Linux with systemd):
#   sudo ./install.sh
set -eu
die() { echo "error: $*" >&2; exit 1; }
cd "$(dirname "$0")"

[ "$(id -u)" = 0 ] || die "run this with sudo"
[ -f cncdrive ] && [ -f cncdrive.service ] || die "run this from the unpacked release folder"
./cncdrive --help >/dev/null 2>&1 || die "this download is for another kind of processor (this system is $(uname -m))"
command -v systemctl >/dev/null || die "this system has no systemd; run ./cncdrive by hand instead"
for group in dialout video; do
    getent group "$group" >/dev/null || die "there is no '$group' group; edit SupplementaryGroups in cncdrive.service"
done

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
