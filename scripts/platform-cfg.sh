#!/usr/bin/env bash
# Which platforms' checks a diff needs beyond Linux, from the Rust lines it adds or removes: reads a unified diff
# (`git diff`, `gh pr diff`) on stdin and prints `windows` and/or `macos`, one per line (nothing when neither).
# - windows: a changed line in a `*.rs` file with `cfg(unix)`, `cfg(windows)`, `cfg(not(…))` of either, `target_os`,
#   `target_family` or `cfg!(`: code Linux compiles differently from Windows, which Linux clippy can't vouch for.
# - macos: a changed line with `target_os = "macos"`.
# CI's `changes` job runs it on a pull request's diff (docs/SDLC.md "CI"). Bash 3.2 compatible (macOS).
set -euo pipefail

awk '
  /^diff --git / { rs = ($NF ~ /\.rs$/); next }
  /^(\+\+\+|---) / { next }
  !rs || !/^[+-]/ { next }
  /cfg\((not\()?(unix|windows)|target_os|target_family|cfg!\(/ { windows = 1 }
  /target_os[[:space:]]*=[[:space:]]*"macos"/ { macos = 1 }
  END { if (windows) print "windows"; if (macos) print "macos" }
'
