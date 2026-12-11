#!/bin/sh
set -eu
mkdir -p .tia
mkdir .tia/active
trap 'rmdir .tia/active' EXIT
printf '%s\n' "$1" >> .tia/maestro.log
if [ "${1##*/}" = "${FAIL_FILE:-}" ]; then exit 7; fi
