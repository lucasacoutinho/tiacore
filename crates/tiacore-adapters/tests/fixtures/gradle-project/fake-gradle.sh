#!/bin/sh
set -eu
mkdir -p .tia
printf '%s\n' "$*" >> .tia/gradle.log
mode=${REPORT_MODE:-normal}
case "$mode" in
  exit) exit 7 ;;
  missing) exit 0 ;;
esac
report=${REPORT_FILE:-build/test-results/test/TEST-tiacore.xml}
mkdir -p "$(dirname "$report")"
{
  if [ "$mode" = suite-failure ]; then
    printf '<testsuites><testsuite failures="1">'
  else
    printf '<testsuites><testsuite>'
  fi
  while [ "$#" -gt 0 ]; do
    if [ "$1" = '--tests' ]; then
      shift
      name=$1
      case "$mode" in
        nested|nested-failure) name="$name"'$Inner$More' ;;
        prefix) name="${name}Extra" ;;
      esac
      printf '<testcase classname="%s" name="works" time="0.01">' "$name"
      case "$mode" in
        failed|nested-failure) printf '<failure/>' ;;
        error) printf '<error/>' ;;
        skip) printf '<skipped/>' ;;
      esac
      printf '</testcase>'
      if [ "$mode" = partial ]; then break; fi
    fi
    shift
  done
  printf '</testsuite></testsuites>'
} > "$report"
if [ "$mode" = stale ]; then touch -t 200001010000 "$report"; fi
if [ "$mode" = mutate ]; then echo changed > src/changed; fi
