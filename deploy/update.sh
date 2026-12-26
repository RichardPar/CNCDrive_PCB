#!/bin/sh
# Rebuild and install the app on a running Pi over SSH.
#   deploy/update.sh [user@host]      (default: the Pi at 192.168.10.211)
set -eu
cd "$(dirname "$0")/.."
HOST=${1:-$USER@192.168.10.211}
deploy/build-pi.sh
scp target/aarch64-unknown-linux-musl/release/cncdrive deploy/cncdrive.service "$HOST:/tmp/"
# Restarting stops any job: do not run this while the machine is working.
ssh -t "$HOST" 'sudo install -m 755 /tmp/cncdrive /usr/local/bin/cncdrive &&
    sudo install -m 644 /tmp/cncdrive.service /etc/systemd/system/cncdrive.service &&
    sudo systemctl daemon-reload && sudo systemctl restart cncdrive &&
    systemctl --no-pager --lines=3 status cncdrive'
