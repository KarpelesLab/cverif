"""CC for the opt-in mixed Clang build of MicroPython's minimal port."""

import os
from pathlib import Path
import re
import shlex
import subprocess
import sys

args = sys.argv[1:]
# Reset_Handler has a C body inside a naked function. Clang rejects this.
if "main.c" in args:
    cc = [os.environ["CROSS_COMPILE"] + "gcc"]
else:
    cc = [os.environ["MIXED_CLANG"], "--target=arm-none-eabi",
          "-isystem", os.environ["NEWLIB_INCLUDE"], "-grecord-command-line"]
    args = [a for a in args if a != "-fsingle-precision-constant"]
extra = shlex.split(os.environ.get("OPT", ""))

if "-c" in args:
    # The pinned Makefile ends each compile with -c -MD -MF file.d -o file.o source.c.
    # Give cverif the very same headers, predefined macros and feature tests as the
    # compiler. Keep line markers for source locations.
    if args[-7:-4] != ["-c", "-MD", "-MF"] or args[-3] != "-o":
        sys.exit("micropython-clang: unexpected compilation command")
    pp = Path(os.environ["PP_DIR"]) / Path(args[-2]).with_suffix(".c")
    pp.parent.mkdir(parents=True, exist_ok=True)
    source = subprocess.check_output(cc + args[:-7] + extra + ["-E", args[-1]])
    # cverif uses #line for locations. Normalise numeric preprocessor
    # markers so a shared header is counted once across translation units.
    pp.write_bytes(re.sub(rb'^# ([0-9]+ ".*").*$', rb'#line \1', source, flags=re.MULTILINE))

os.execvp(cc[0], cc + args + extra)
