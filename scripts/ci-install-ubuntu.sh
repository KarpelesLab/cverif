#!/usr/bin/env bash
# GitHub's runners also configure third-party feeds. Only the Ubuntu
# archives are needed for the cross compilers and QEMU. Use the runner's
# mirrors and signature settings without editing its APT configuration.
set -euo pipefail
sources=/etc/apt/sources.list.d/ubuntu.sources
if [[ ! -f $sources ]]; then
    sources=/etc/apt/sources.list
fi
apt_options=(-o "Dir::Etc::sourcelist=$sources" -o Dir::Etc::sourceparts=-)
sudo apt-get "${apt_options[@]}" update
sudo apt-get "${apt_options[@]}" install -y "$@"
