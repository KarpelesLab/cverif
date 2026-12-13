#!/bin/sh
# Verify MicroPython's minimal port (Cortex-M4) with cverif and print a scoreboard.
#
#   scripts/micropython.sh [WORKDIR]
#
# Fetches the pinned MicroPython release into WORKDIR (default: ./micropython-work, outside
# the cverif sources; nothing is fetched if the checkout is already there), builds
# ports/minimal with its own Makefile and flags, and runs cverif on build/firmware.elf with
# every source file the build compiled.  The report is WORKDIR/report.json.
#
# Environment:
#   CVERIF        the cverif binary (default: target/release/cverif, built if missing)
#   CROSS_COMPILE toolchain prefix (default: arm-none-eabi-)
#   MIXED_CLANG   optional Clang executable, e.g. MIXED_CLANG=clang. Uses GCC for main.c
#                 and links newlib. Reports go under WORKDIR/clang (plus any OPT suffix).
#   NEWLIB_INCLUDE  optional path to newlib headers for Clang
#   WORK_LIMIT    per-function budget (default: cverif's own)
#   TIME_LIMIT    per-function time limit in seconds (default: cverif's own)
#   CVERIF_CERTIFY=1 checks UNSAT answers with the independent checker
#   JOBS          parallel jobs (default: 8)
#   OPT           flags appended to every compiler command, e.g. OPT=-O2 (the port's own
#                 choice is -Os); each value gets a build directory of its own
#
# Needs: git, make, python3 and an arm-none-eabi GCC with newlib headers.
set -eu

TAG=v1.29.0
COMMIT=0fd6c573ea815774668bbb16b8e197c8822368b2
here=$(cd "$(dirname "$0")/.." && pwd)
work=${1:-$here/micropython-work}
cross=${CROSS_COMPILE:-arm-none-eabi-}
mkdir -p "$work"
work=$(cd "$work" && pwd)
upy=$work/micropython

if [ ! -d "$upy/.git" ]; then
    git clone --quiet --depth 1 --branch "$TAG" https://github.com/micropython/micropython.git "$upy"
fi
got=$(git -C "$upy" rev-parse HEAD)
if [ "$got" != "$COMMIT" ]; then
    echo "micropython.sh: $upy is at $got, expected $TAG ($COMMIT)" >&2
    exit 1
fi

cverif=${CVERIF:-$here/target/release/cverif}
if [ ! -x "$cverif" ]; then
    (cd "$here" && cargo build --release)
fi

port=$upy/ports/minimal
build=build
cc=${cross}gcc
set --
if [ -n "${MIXED_CLANG:-}" ]; then
    suffix=$(printf %s "${OPT:-}" | tr -c 'A-Za-z0-9' _)
    work=$work/clang$suffix
    build=build-clang$suffix
    mkdir -p "$work"
    NEWLIB_INCLUDE=${NEWLIB_INCLUDE:-$("${cross}gcc" -print-sysroot)/include}
    if [ ! -f "$NEWLIB_INCLUDE/newlib.h" ]; then
        echo "micropython.sh: set NEWLIB_INCLUDE to the target's newlib headers" >&2
        exit 1
    fi
    PP_DIR=$work/pp
    export NEWLIB_INCLUDE PP_DIR
    cc="python3 -I $here/scripts/micropython-clang.py"
    # Clang emits calls to the AEABI memory helpers. Rebuild the objects and
    # their preprocessed sources together even when changing the Clang version.
    libc=$("${cross}gcc" -mthumb -mcpu=cortex-m4 -msoft-float -print-file-name=libc.a)
    set -- -B "LIBS=$libc"
elif [ -n "${OPT:-}" ]; then
    # The port's Makefile ends its flags with -Os: a wrapper has the last word.
    build=build$(printf %s "$OPT" | tr -c 'A-Za-z0-9' _)
    cc=$work/cc$(printf %s "$OPT" | tr -c 'A-Za-z0-9' _)
    printf '#!/bin/sh\nexec %sgcc "$@" %s\n' "$cross" "$OPT" >"$cc"
    chmod +x "$cc"
fi
make -C "$port" CROSS=1 V=1 CROSS_COMPILE="$cross" CC="$cc" BUILD="$build" "$@" >"$work/$build.log" 2>&1

# The sources the build compiled, from its dependency files ("x.o: path/x.c ...").
find "$port/$build" -name '*.P' | LC_ALL=C sort | while read -r d; do
    if [ -n "${MIXED_CLANG:-}" ]; then
        rel=${d#"$port/"}
        echo "$PP_DIR/${rel%.P}.c"
        continue
    fi
    src=$(tr ' \\' '\n\n' <"$d" | grep '\.c$' | head -n 1)
    [ -n "$src" ] && echo "$src"
done >"$work/sources.txt"

set --
if [ -z "${MIXED_CLANG:-}" ]; then
    # The compiler's own header directories and the macros it defines by itself that are not a
    # property of the target (cverif derives those from the binary).
    incs=$("$cc" -E -Wp,-v -xc /dev/null 2>&1 >/dev/null |
        sed -n '/^#include <...>/,/^End of search/p' | grep '^ ' | sed 's/^ */-I/')
    fortify=$("$cc" -Os -dM -E -xc /dev/null | sed -n 's/^#define _FORTIFY_SOURCE \(.*\)$/-D_FORTIFY_SOURCE=\1/p')
    # shellcheck disable=SC2086
    set -- -I. -I../.. -I"$build" $incs -DNDEBUG -DMICROPY_ROM_TEXT_COMPRESSION=1 $fortify
fi

# The port's own options (its Makefile's, then OPT): for the files the link left out, whose
# options the image does not record (cverif reads each linked file with the options its
# debug information records).
options="-std=c99 -Os${OPT:+ $OPT}"

cd "$port"
status=0
# shellcheck disable=SC2046,SC2086
"$cverif" "$build/firmware.elf" $(cat "$work/sources.txt") \
    "$@" --options "$options" \
    --json "$work/report.json" --list-unsupported -j "${JOBS:-8}" \
    ${TIME_LIMIT:+--time-limit "$TIME_LIMIT"} \
    ${WORK_LIMIT:+--work-limit "$WORK_LIMIT"} >"$work/report.txt" 2>"$work/report.err" || status=$?
if [ "$status" -ge 2 ]; then
    cat "$work/report.err" >&2
    exit "$status"
fi
python3 -I "$here/scripts/scoreboard.py" "$work/report.json"
echo
echo "full report: $work/report.txt and $work/report.json"
exit "$status"
