#!/bin/sh
set -eu
mkdir -p .tia
mkdir .tia/active
trap 'rmdir .tia/active' EXIT
printf '%s\n' "$1" >> .tia/k6.log
if [ "${1##*/}" = "${FAIL_FILE:-}" ]; then exit 7; fi
