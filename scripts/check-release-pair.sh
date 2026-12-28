#!/usr/bin/env bash
# Only run these binaries in the unprivileged build job, before signing.
set -euo pipefail
cd "$1"
tag=$2
for bin in drovx drovx-agent-host; do
    version=$("./$bin" --version)
    if [[ $version != "$bin ${tag#v} ($tag)" ]]; then
        echo "unexpected $bin version: $version" >&2
        exit 1
    fi
done
elf=$(LC_ALL=C readelf -l -d drovx-agent-host)
if [[ $elf == *INTERP* || $elf == *NEEDED* ]]; then
    echo 'drovx-agent-host is dynamically linked' >&2
    exit 1
fi
