"""Deterministic seeds: archives, and the fixtures of the lock and `gripsack.toml` readers.

Archive seeds are REAL archives (gzip/xz/zip/tar through Python's own
encoders with pinned metadata: mtime/uid/gid 0, fixed timestamps) so the
fuzz corpus exercises the production decoder, never a shadow format.
Every seed is under the 64 KiB download cap.
"""
import gzip
import io
import lzma
import struct
import tarfile
import zipfile
from pathlib import Path


def build(root: Path) -> None:
    archive_seeds(root / "archive")
    elf_seeds(root / "elf")
    lock_seeds(root / "lock")
    manifest_seeds(root / "manifest")
    relocate_seeds(root / "relocate")


def manifest_seeds(out: Path) -> None:
    """The `gripsack.toml` reader's fixtures: files that read and files that are refused."""
    out.mkdir(parents=True, exist_ok=True)
    fixtures = Path(__file__).resolve().parent.parent / "crates/gripsack-manifest/tests/fixtures"
    for path in sorted([*fixtures.glob("ok/*.toml"), *fixtures.glob("errors/*.toml")]):
        (out / f"{path.parent.name}-{path.name}").write_bytes(path.read_bytes())


def lock_seeds(out: Path) -> None:
    """The lock reader's fixtures: files that read and files that are refused."""
    out.mkdir(parents=True, exist_ok=True)
    fixtures = Path(__file__).resolve().parent.parent / "crates/gripsack-manifest/tests/fixtures/lock"
    for path in sorted(fixtures.glob("*/*.lock")):
        (out / f"{path.parent.name}-{path.name}").write_bytes(path.read_bytes())


def archive_seeds(out: Path) -> None:
    out.mkdir(parents=True, exist_ok=True)

    def info(name, mode=0o644, size=0, kind=tarfile.REGTYPE, link=""):
        entry = tarfile.TarInfo(name)
        entry.mode, entry.size, entry.type, entry.linkname = mode, size, kind, link
        entry.mtime = entry.uid = entry.gid = 0
        entry.uname = entry.gname = ""
        return entry

    def tar_bytes(entries, fmt=tarfile.GNU_FORMAT):
        buffer = io.BytesIO()
        with tarfile.open(fileobj=buffer, mode="w", format=fmt) as tf:
            for meta, *content in entries:
                tf.addfile(meta, io.BytesIO(content[0]) if content else None)
        return buffer.getvalue()

    def zip_bytes(entries):
        buffer = io.BytesIO()
        with zipfile.ZipFile(buffer, "w") as zf:
            for name, data, mode, method in entries:
                zi = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
                zi.compress_type = method
                zi.create_system = 3
                zi.external_attr = (mode & 0xFFFF) << 16
                zf.writestr(zi, data)
        return buffer.getvalue()

    safe = [
        (info("bin/tool", 0o755, 13), b"#!/bin/sh\nid\n"),
        (info("share/doc/readme.txt", 0o644, 6), b"hello\n"),
        (info("share/link", 0o777, 0, tarfile.SYMTYPE, "../bin/tool"),),
        (info("share", 0o755, 0, tarfile.DIRTYPE),),
    ]
    hostile = safe + [
        (info("../escape.txt", 0o644, 4), b"out\n"),
        (info("/abs.txt", 0o644, 4), b"abs\n"),
    ]
    # 129 chars: past the 100-char ustar name field, forcing a GNU
    # long-name (L) metadata entry through the bounded admission pass.
    long_name = "n/" * 60 + "leaf.txt"
    (out / "safe.tar.gz").write_bytes(gzip.compress(tar_bytes(safe), compresslevel=9, mtime=0))
    (out / "hostile.tar.gz").write_bytes(gzip.compress(tar_bytes(hostile), compresslevel=9, mtime=0))
    (out / "safe.tar").write_bytes(tar_bytes(safe, tarfile.USTAR_FORMAT))
    (out / "safe.tar.xz").write_bytes(lzma.compress(tar_bytes(safe), format=lzma.FORMAT_XZ, preset=6))
    (out / "longname.tar").write_bytes(
        tar_bytes([(info(long_name, 0o644, 4), b"deep"), (info("hostile-" + "../" * 30 + "escape", 0o644, 4), b"bad\n")])
    )
    (out / "many.zip").write_bytes(zip_bytes([(f"e/{i:03d}.txt", b"x", 0o644, zipfile.ZIP_STORED) for i in range(200)]))
    (out / "safe.zip").write_bytes(
        zip_bytes([("bin/tool", b"#!/bin/sh\nid\n", 0o755, zipfile.ZIP_DEFLATED), ("empty/", b"", 0o755, zipfile.ZIP_STORED)])
    )
    # Decoder amplification under the 1 MiB expanded cap: a ~2 KB seed.
    (out / "bomb.zip").write_bytes(zip_bytes([("zeros", b"\0" * (4 * 1024 * 1024), 0o644, zipfile.ZIP_DEFLATED)]))
    (out / "bare.gz").write_bytes(gzip.compress(b"#!/bin/sh\necho hi\n", compresslevel=9, mtime=0))
    # Truncated magics and torn headers: parse-failure paths, no valid archive.
    (out / "truncated-pk.bin").write_bytes(b"PK\x03\x04" + b"\xde\xad\xbe\xef" * 8)
    (out / "truncated-gz.bin").write_bytes(b"\x1f\x8b" + b"\x99" * 24)
    (out / "truncated-xz.bin").write_bytes(b"\xfd7zXZ\x00" + b"\x00" * 16)
    (out / "ustar-garbage.bin").write_bytes(b"\0" * 257 + b"ustar" + b"\xff" * 200)


def elf_seeds(out: Path) -> None:
    """Real x86_64 ELF, ELF32, Mach-O, script, and malformed boundary seeds."""
    out.mkdir(parents=True, exist_ok=True)

    def elf64(phdrs: list[tuple[int, int, int, int]], dynamic: bytes = b"") -> bytearray:
        buf = bytearray(0x40)
        buf[0:4] = b"\x7fELF"
        buf[4] = 2  # ELFCLASS64
        buf[5] = 1  # ELFDATA2LSB
        struct.pack_into("<HHI", buf, 16, 3, 62, 1)  # ET_DYN, EM_X86_64, EV_CURRENT
        struct.pack_into("<QQ", buf, 0x18, 0x400, 0x40)  # e_entry, e_phoff
        struct.pack_into("<HH", buf, 0x36, 56, len(phdrs))  # e_phentsize, e_phnum
        for p_type, p_offset, p_vaddr, p_filesz in phdrs:
            buf += struct.pack("<IIQQQQQQ", p_type, 0, p_offset, p_vaddr, p_vaddr, p_filesz, p_filesz, 0)
        buf += dynamic
        return buf

    # Static ELF64 x86_64 executable.
    (out / "static-x86_64.elf").write_bytes(bytes(elf64([(1, 0, 0x1000, 0x40)])))

    # Dynamic ELF64 x86_64 with PT_INTERP, DT_NEEDED, DT_RUNPATH, DF_1_PIE, DT_VERNEED.
    dyn = bytearray()
    dyn += struct.pack("<qQ", 5, 0x800)  # DT_STRTAB
    dyn += struct.pack("<qQ", 1, 1)  # DT_NEEDED ("libc.so.6")
    dyn += struct.pack("<qQ", 29, 11)  # DT_RUNPATH ("$ORIGIN/../lib")
    dyn += struct.pack("<qQ", 0x6FFFFFFB, 0x0800_0000)  # DT_FLAGS_1 (DF_1_PIE)
    dyn += struct.pack("<qQ", 0x6FFFFFFE, 0x980)  # DT_VERNEED
    dyn += struct.pack("<qQ", 0x6FFFFFFF, 1)  # DT_VERNEEDNUM
    dyn += struct.pack("<qQ", 0, 0)  # DT_NULL
    dyn_off = 0x40 + 56 * 3
    img = elf64([(1, 0, 0, 0x1000), (3, 0x900, 0, 28), (2, dyn_off, 0, len(dyn))], bytes(dyn))
    img.extend(b"\0" * (0x800 - len(img)))
    img.extend(b"\0libc.so.6\0$ORIGIN/../lib\0GLIBC_2.34\0")
    img.extend(b"\0" * (0x900 - len(img)))
    img.extend(b"/lib64/ld-linux-x86-64.so.2\0")
    img.extend(b"\0" * (0x980 - len(img)))
    # Elf64_Verneed (16 bytes) + Elf64_Vernaux (16 bytes) naming GLIBC_2.34 at strtab offset 26.
    img.extend(struct.pack("<HHIII", 1, 1, 1, 16, 0))
    img.extend(struct.pack("<IHHII", 0, 0, 0, 26, 0))
    (out / "dynamic-glibc.elf").write_bytes(bytes(img))

    # Script, foreign Mach-O, ELF32, truncated/overflowing headers, and origin path strings.
    (out / "script.sh").write_bytes(b"#!/usr/bin/env sh\necho hi\n")
    (out / "macho-64.bin").write_bytes(b"\xcf\xfa\xed\xfe" + b"\0" * 28)
    elf32 = bytearray(52)
    elf32[0:4] = b"\x7fELF"
    elf32[4] = 1  # ELFCLASS32
    elf32[5] = 2  # ELFDATA2MSB
    (out / "elf32-be.elf").write_bytes(bytes(elf32))
    overflow = bytearray(0x40)
    overflow[0:4] = b"\x7fELF"
    overflow[4] = 2
    overflow[5] = 1
    struct.pack_into("<QQ", overflow, 0x18, 1, 0xFFFF_FFFF_FFFF_FFF0)
    struct.pack_into("<HH", overflow, 0x36, 0xFFFF, 0xFFFF)
    (out / "overflow-phdr.elf").write_bytes(bytes(overflow))
    (out / "origin-paths.bin").write_bytes(b"$ORIGIN/lib:${ORIGIN}/../lib64\0/usr/lib:$BAD\0")


def relocate_seeds(out: Path) -> None:
    """Conda paths.json, has_prefix, and binary/text prefix rewrite payloads."""
    out.mkdir(parents=True, exist_ok=True)
    (out / "paths.json").write_bytes(
        b'{"paths_version":1,"paths":['
        b'{"_path":"bin/tool","prefix_placeholder":"/opt/anaconda1anaconda2anaconda3","file_mode":"text"},'
        b'{"_path":"lib/libx.so","prefix_placeholder":"/opt/anaconda1anaconda2anaconda3","file_mode":"binary"}'
        b"]}"
    )
    (out / "has_prefix.txt").write_bytes(
        b'/opt/build/prefix text bin/tool\n"/opt/build/prefix" binary "lib/libx.so"\nshare/doc\n'
    )
    placeholder = b"/build/placehold_placehold"
    short_prefix = b"/s/store/ab"
    long_prefix = b"/s/store/" + b"x" * 30
    binary_payload = b"\x7fELF\0" + placeholder + b"/lib:" + placeholder + b"/lib64\0tail\x01\x02\x03"
    (out / "binary-ok.bin").write_bytes(
        bytes([0, len(placeholder), len(short_prefix)]) + placeholder + short_prefix + binary_payload
    )
    (out / "binary-toolong.bin").write_bytes(
        bytes([0, len(placeholder), len(long_prefix)]) + placeholder + long_prefix + binary_payload
    )
    text_payload = b"#!" + placeholder + b"/bin/sh\nexec " + placeholder + b"/libexec/x\n"
    (out / "text-grow.bin").write_bytes(
        bytes([1, len(placeholder), len(long_prefix)]) + placeholder + long_prefix + text_payload
    )
