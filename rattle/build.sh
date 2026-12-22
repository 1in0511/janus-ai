#!/bin/bash
# Builds the Rattle crates and their program, janus-documents.
#
#   RATTLE=/path/to/rattle/rattle ./build.sh [test]
#
# RATTLE is the `rattle/` folder of a checkout of github.com/anthropics/rattle whose
# compiler is built. With `test`, it also builds and runs every crate's tests. All that it
# makes goes in OUT, which is build/ here unless it is set.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
app=$here/..
: "${RATTLE:?set RATTLE to the rattle/ folder of a built Rattle checkout}"
OUT=${OUT:-$here/build}
compiler=$RATTLE/build/rattle
library=core,os,access,heap,global,alloc,std
threads=$(nproc)
mkdir -p "$OUT"

# The app's own sources that the crates are made of, next to what is only here.
stage() {
  local to=$OUT/src
  mkdir -p "$to"
  cp -r "$here/crates" "$here/documents" "$here/reader" "$to/"

  mkdir -p "$to/crates/janus/src/core"
  cp "$app/src/core/lock.rs" "$to/crates/janus/src/core/"

  to=$to/documents/src
  mkdir -p "$to/platform" "$to/domain" "$to/workspace"
  cp -r "$app/src/office" "$app/src/pdf" "$to/"
  # Two tests list a file that they have compressed, with its size: 205 bytes as the real
  # flate2 packs it, and 189 as this one does. Nothing else in the tests is changed.
  sed -i 's/报告\.docx (205 B)/报告.docx (189 B)/; s/report\.docx (205 B)/report.docx (189 B)/' "$to/office/tests.rs"
  cp "$app/src/platform/encoding.rs" "$to/platform/"
  cp "$app/src/domain/date.rs" "$to/domain/"
  # What turns HTML into text is the last part of the file that fetches web pages.
  local first='/// Elements whose content is never text to read.' last='#[cfg(test)]'
  { echo 'use url::Url;'
    awk -v first="$first" -v last="$last" '$0 == first { on = 1 } on && $0 == last { exit } on' \
      "$app/src/workspace/tools/web.rs"
  } > "$to/workspace/tools.rs"
  grep -q 'fn html_text' "$to/workspace/tools.rs" || { echo "web.rs has changed: its HTML part was not found" >&2; exit 1; }
}

declare -A below=()   # each crate's dependencies, itself included, lowest first

# A function that is called before `||`, as `tests` is, goes on after a failure whatever
# `set -e` says, so these return at the first one themselves.

# crate KEY ROOT DEPENDENCY... : compiles one crate, whose files are named after KEY. That is
# its name, or for a build that keeps its tests, its name and `.tests`.
crate() {
  local key=$1 root=$2; shift 2
  local name=${key%.tests} all=() interfaces=() exports=() it dep
  for dep in "$@"; do
    interfaces+=(--interface "$OUT/$dep.rti" --codegen-interface "$OUT/$dep.rtc")
    for it in ${below[$dep]}; do
      [[ " ${all[*]-} " == *" $it "* ]] || all+=("$it")
    done
  done
  for it in "${all[@]}"; do exports+=("$OUT/$it.rtg"); done
  below[$key]="${all[*]-} $key"

  local common=(--crate-name "$name" --library-crates "$library" --threads "$threads") source=()
  [ "$key" = "$name" ] || source+=(--tests)
  source+=("${interfaces[@]}" "$root")
  "$compiler" interface "${common[@]}" --output "$OUT/$key.rti" --codegen-output "$OUT/$key.rtc" "${source[@]}" || return
  "$compiler" bodies "${common[@]}" --output "$OUT/$key.rtb" --export-output "$OUT/$key.rtg" "${source[@]}" || return
  "$compiler" object "${common[@]}" --output "$OUT/$key.rts" "$OUT/$key.rtb" "${exports[@]}" || return
  [ "$key" = "$name" ] ||
    "$compiler" test-list "${common[@]}" --output "$OUT/$key.list" "${source[@]}"
}

# program NAME FILE : links the crate NAME with the C library, whose iconv and clock the
# readers call.
program() {
  local name=$1 file=$2 objects=() it
  for it in ${below[$name]}; do objects+=("$OUT/$it.rts"); done
  "$compiler" imports --crate-name "$name" --output "$OUT/$name.imports.o" "${objects[@]}" || return
  cc "$OUT/$name.imports.o" -o "$OUT/$name.image" || return
  "$compiler" link --unproved --crate-name "$name" --image "$OUT/$name.image" --output "$file" "${objects[@]}"
}

# tests NAME ROOT DEPENDENCY... : builds a crate again with its #[test] functions and runs
# each in a process of its own, with Rattle's own harness.
tests() {
  local name=$1 harness=$RATTLE/bazel/harness/plain.rt; shift
  echo "testing $name"
  crate "$name.tests" "$@" || return
  crate "${name}_harness" "$harness" core std "$name.tests" || return
  program "${name}_harness" "$OUT/${name}_harness" || return
  JANUS_SRC=$app/src bash "$RATTLE/bazel/run_tests.sh" "$OUT/${name}_harness" "$OUT/${name}_harness" "$OUT/$name.tests.list" "${SECONDS_EACH:-60}"
}

all() {
  local at=$OUT/src
  local std=(core std)
  crate core "$RATTLE/library/core/src/lib.rt"
  crate os "$RATTLE/library/os/src/lib.rt" core
  crate access "$RATTLE/library/access/src/lib.rt" core os
  crate global "$RATTLE/library/global/src/lib.rt" core
  crate heap "$RATTLE/library/heap/src/lib.rt" core access os
  crate alloc "$RATTLE/library/alloc/src/lib.rt" core global
  crate std "$RATTLE/library/std/src/lib.rt" core access alloc global heap os
  crate base64 "$at/crates/base64/src/lib.rt" "${std[@]}"
  crate flate2 "$at/crates/flate2/src/lib.rt" "${std[@]}"
  crate image "$at/crates/image/src/lib.rt" "${std[@]}"
  crate janus "$at/crates/janus/src/lib.rt" "${std[@]}"
  crate libc "$at/crates/libc/src/lib.rt" "${std[@]}"
  crate regex "$at/crates/regex/src/lib.rt" "${std[@]}"
  crate sha2 "$at/crates/sha2/src/lib.rt" "${std[@]}"
  crate url "$at/crates/url/src/lib.rt" "${std[@]}"
  crate documents "$at/documents/src/lib.rs" "${std[@]}" base64 flate2 image janus libc regex sha2 url
  crate reader "$at/reader/src/main.rt" "${std[@]}" documents
  program reader "$OUT/janus-documents"
  echo "built $OUT/janus-documents"

  [ "${1-}" = test ] || return 0
  local failed=0
  tests base64 "$at/crates/base64/src/lib.rt" "${std[@]}" || failed=1
  tests flate2 "$at/crates/flate2/src/lib.rt" "${std[@]}" || failed=1
  tests image "$at/crates/image/src/lib.rt" "${std[@]}" || failed=1
  tests regex "$at/crates/regex/src/lib.rt" "${std[@]}" || failed=1
  tests sha2 "$at/crates/sha2/src/lib.rt" "${std[@]}" || failed=1
  tests url "$at/crates/url/src/lib.rt" "${std[@]}" || failed=1
  tests documents "$at/documents/src/lib.rs" "${std[@]}" base64 flate2 image janus libc regex sha2 url || failed=1
  return $failed
}

stage
all "$@"
