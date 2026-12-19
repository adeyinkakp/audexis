#!/usr/bin/env bash
set -euo pipefail

libraries=$(otool -arch all -L "$1")
printf '%s\n' "$libraries" | awk '
  $1 ~ /^\// && /\(compatibility version/ && $1 !~ /^\/(System\/Library|usr\/lib)\// {
    print "Unexpected external macOS library: " $1 > "/dev/stderr"
    failed = 1
  }
  END { exit failed }
'
