#!/usr/bin/env bash
# Tests for scripts/platform-cfg.sh on sample diffs. Run: scripts/platform-cfg.test.sh (CI runs it in the `changelog` job.)
set -euo pipefail

script="$(cd "$(dirname "$0")" && pwd)/platform-cfg.sh"
failed=0

fail() { printf 'FAIL: %s\n' "$*" >&2; failed=1; }

# A one-file diff of `path` with the given changed lines (each starting with + or -).
diff_of() { # path, lines…
  local path="$1"; shift
  printf 'diff --git a/%s b/%s\nindex 1111111..2222222 100644\n--- a/%s\n+++ b/%s\n@@ -1,3 +1,3 @@\n context\n' \
    "$path" "$path" "$path" "$path"
  printf '%s\n' "$@"
}
expect() { # name, expected output (lines joined by spaces), diff
  local got
  got="$(printf '%s' "$3" | "$script" | tr '\n' ' ' | sed 's/ $//')"
  [ "$got" = "$2" ] || fail "$1: expected '$2', got '$got'"
}

# --- Windows: cfg(unix) / cfg(windows) and the other platform switches, added or removed
expect "cfg(unix) added" windows "$(diff_of crates/pdt-git/src/lib.rs '+    #[cfg(unix)]')"
expect "cfg(windows) removed" windows "$(diff_of crates/pdt-agents/src/pty.rs '-#[cfg(windows)]')"
expect "cfg(not(unix))" windows "$(diff_of src/a.rs '+#[cfg(not(unix))]')"
expect "cfg(not(windows))" windows "$(diff_of src/a.rs '+#[cfg(not(windows))]')"
expect "target_family" windows "$(diff_of src/a.rs '+#[cfg(target_family = "unix")]')"
expect "cfg! macro" windows "$(diff_of src/a.rs '+    if cfg!(test) { return; }')"
expect "target_os linux" windows "$(diff_of src/a.rs '+#[cfg(target_os = "linux")]')"

# --- macOS too: target_os = "macos"
expect "target_os macos" "windows macos" "$(diff_of src/a.rs '+#[cfg(target_os = "macos")]')"
expect "cfg! macos" "windows macos" "$(diff_of src/a.rs '-    if cfg!(target_os="macos") {')"

# --- nothing: other changes, context lines, other files, and the file headers
expect "plain change" "" "$(diff_of src/a.rs '+let x = 1;' '-let x = 2;')"
expect "context line" "" "$(printf 'diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n #[cfg(unix)]\n+let x = 1;\n')"
expect "not Rust" "" "$(diff_of docs/dev/testing.md '+Tests behind #[cfg(unix)] skip on Windows.')"
expect "empty" "" ""

# --- several files: only the Rust one counts
expect "mixed files" windows "$(diff_of README.md '+cfg(windows)'; diff_of crates/x/src/lib.rs '+#[cfg(windows)]')"
expect "Rust then Markdown" "" "$(diff_of crates/x/src/lib.rs '+let a = 1;'; diff_of notes.md '+cfg(unix)')"

[ "$failed" = 0 ] || exit 1
echo "platform-cfg tests: ok"
