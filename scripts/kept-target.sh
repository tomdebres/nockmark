#!/bin/bash
# kept-target.sh take|keep: one compiled copy of the dependencies for every checkout
# on this Mac, so that a fresh worktree doesn't compile the nockchain prover stack
# again (about 30 minutes of CPU).
#
#   take   Start this checkout's target/ from the copy, if target/ isn't there yet.
#   keep   After a good build, make target/ the copy, if the lock files or the
#          compiler have changed since the last one.
#
# The copy is an APFS clone: made in seconds, and it takes disk only for what a build
# then changes. Cargo decides what in it is still good, as it does in any target/:
# at worst a wrong copy is compiled again. There is one copy, in
# ~/Library/Caches/nockmark, and it is safe to delete. Elsewhere than on macOS this
# does nothing.
set -eu
cd "$(dirname "$0")/.."
case "${1-}" in take | keep) ;; *) echo "usage: kept-target.sh take|keep" >&2; exit 2 ;; esac
[ "$(uname)" = Darwin ] || exit 0

target=${CARGO_TARGET_DIR:-$PWD/target}
caches=${NOCKMARK_CACHES:-$HOME/Library/Caches/nockmark}
kept=$caches/target
key=$({ rustc -V; cat tock/Cargo.lock registry/Cargo.lock; } | shasum -a 256 | cut -c1-16)

if [ "$1" = take ]; then
  if [ ! -e "$target" ] && [ -d "$kept" ]; then
    # Into place in one step: a copy cut short is never taken for a target/.
    # -p keeps the times cargo compares.
    trap 'rm -rf "$target.new.$$"' EXIT
    cp -cRp "$kept" "$target.new.$$"
    mv "$target.new.$$" "$target"
    echo "target/ starts from the kept build"
  fi
elif [ "$(cat "$kept/.nockmark-key" 2>/dev/null)" != "$key" ]; then
  mkdir -p "$caches"
  trap 'rm -rf "$kept.new.$$" "$kept.old.$$"' EXIT
  # Each lock file change leaves the old versions behind. Past 12 GB (a clean build is
  # about 5) the copy goes, and the next checkout builds from nothing and keeps that.
  if [ "$(du -sk "$target" | cut -f1)" -gt "${NOCKMARK_KEPT_MAX_KB:-12000000}" ]; then
    [ ! -d "$kept" ] || mv "$kept" "$kept.old.$$"
    echo "target/ is over 12 GB: kept nothing, so the next checkout starts clean"
    exit 0
  fi
  cp -cRp "$target" "$kept.new.$$"
  # All of it. `cargo clean -p nockmark-registry` would save a gigabyte, but a test file
  # here is called http, and it takes the http crate too, and all that is built on that.
  echo "$key" > "$kept.new.$$/.nockmark-key"
  [ ! -d "$kept" ] || mv "$kept" "$kept.old.$$"
  mv "$kept.new.$$" "$kept"
  echo "kept this build for the next checkout: $(du -sh "$kept" | cut -f1)"
fi
