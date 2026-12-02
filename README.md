# cverif

cverif verifies the work performed by compilers: given a C source tree and a
compiled bytestream (an ELF file with symbols, or a raw binary plus a symbol
table), it checks that the machine code faithfully matches the C source and
reports coverage (of both the source and the binary) and a score.

Status: early scaffold.
