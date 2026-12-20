#!/usr/bin/env python3
"""Check an ELF64 x86-64 binary for portability (the CT has no readelf/objdump).

Prints the DT_NEEDED list and the highest GLIBC_x.y symbol version the binary requires, then
fails (exit 1) when
  * a NEEDED library is not in the allow-list (glibc libs, optionally libgcc_s), or
  * the highest GLIBC_ version exceeds --max-glibc (default 2.28).

Usage: python3 -I scripts/elf_needed.py [--max-glibc 2.28] [--allow LIB ...] BINARY
Standard library only.
"""
import argparse
import struct
import sys

ALLOWED = {
    "libc.so.6",
    "libm.so.6",
    "libdl.so.2",
    "libpthread.so.0",
    "librt.so.1",
    "ld-linux-x86-64.so.2",
    "libgcc_s.so.1",  # optional
}

SHT_DYNAMIC = 6
SHT_GNU_VERNEED = 0x6FFFFFFE
DT_NEEDED = 1


def cstr(buf, off):
    end = buf.index(b"\0", off)
    return buf[off:end].decode("ascii", "replace")


def parse(path):
    with open(path, "rb") as f:
        data = f.read()
    if data[:4] != b"\x7fELF":
        raise SystemExit(f"{path}: not an ELF file")
    if data[4] != 2 or data[5] != 1:
        raise SystemExit(f"{path}: only little-endian ELF64 is supported")
    (shoff,) = struct.unpack_from("<Q", data, 0x28)
    shentsize, shnum = struct.unpack_from("<HH", data, 0x3A)
    if shoff == 0 or shnum == 0:
        raise SystemExit(f"{path}: no section headers (fully stripped?)")
    sections = []
    for i in range(shnum):
        # name, type, flags, addr, offset, size, link, info, addralign, entsize
        sections.append(struct.unpack_from("<IIQQQQIIQQ", data, shoff + i * shentsize))

    def body(sec):
        return sec[4], sec[5]

    needed = []
    glibc = set()
    for sec in sections:
        stype, link = sec[1], sec[6]
        off, size = body(sec)
        stroff, _ = body(sections[link])
        if stype == SHT_DYNAMIC:
            for pos in range(off, off + size, 16):
                tag, val = struct.unpack_from("<qQ", data, pos)
                if tag == DT_NEEDED:
                    needed.append(cstr(data, stroff + val))
                elif tag == 0:
                    break
        elif stype == SHT_GNU_VERNEED:
            pos = off
            while True:
                _ver, cnt, _file, aux, nxt = struct.unpack_from("<HHIII", data, pos)
                apos = pos + aux
                for _ in range(cnt):
                    _hash, _flags, _other, name, anext = struct.unpack_from("<IHHII", data, apos)
                    n = cstr(data, stroff + name)
                    if n.startswith("GLIBC_"):
                        glibc.add(n[len("GLIBC_"):])
                    if anext == 0:
                        break
                    apos += anext
                if nxt == 0:
                    break
                pos += nxt
    return needed, glibc


def vkey(v):
    return tuple(int(p) if p.isdigit() else 0 for p in v.split("."))


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("binary")
    ap.add_argument("--max-glibc", default="2.28")
    ap.add_argument("--allow", action="append", default=[], help="extra allowed NEEDED library")
    args = ap.parse_args()

    needed, glibc = parse(args.binary)
    allowed = ALLOWED | set(args.allow)
    print("NEEDED:")
    for n in needed:
        print(f"  {n}" + ("" if n in allowed else "   <-- NOT ALLOWED"))
    top = max(glibc, key=vkey) if glibc else None
    print(f"max GLIBC version: {top or '(none)'} (limit {args.max_glibc})")

    ok = True
    bad = [n for n in needed if n not in allowed]
    if bad:
        print("FAIL: unexpected NEEDED libraries: " + ", ".join(bad), file=sys.stderr)
        ok = False
    if top and vkey(top) > vkey(args.max_glibc):
        print(f"FAIL: GLIBC_{top} is newer than GLIBC_{args.max_glibc}", file=sys.stderr)
        ok = False
    if ok:
        print("OK: portable")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
