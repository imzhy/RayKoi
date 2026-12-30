#!/usr/bin/env python3
"""Compare the installed PE files with a local Microsoft x64 SDK NuGet package.

This checks named imports, not runtime behavior. Requires Python 3 and pefile.
"""
from collections import defaultdict
from pathlib import Path
import argparse
import hashlib
import struct
import zipfile

import pefile


def import_records(lib):
    # COFF archives use fixed-width headers and even-byte member offsets.
    if not lib.startswith(b"!<arch>\n"):
        return
    offset = 8
    while offset + 60 <= len(lib):
        size = int(lib[offset + 48:offset + 58])
        offset += 60
        data = lib[offset:offset + size]
        offset += size + size % 2
        if len(data) < 20 or data[:8] != b"\0\0\xff\xff\0\0\x64\x86":
            continue
        length, ordinal, flags = struct.unpack_from("<IHH", data, 12)
        name, dll, *_ = data[20:20 + length].split(b"\0")
        # An ordinal record still contains the public linker symbol. Keep it
        # separate, as it does not prove that the DLL exports that name.
        dll = dll.decode("ascii").lower()
        by_ordinal = ((flags >> 2) & 7) == 0
        if by_ordinal:
            yield (dll, f"#{ordinal}"), False
        yield (dll, name.decode("ascii")), by_ordinal


def sdk_imports(path):
    imports, ordinal_symbols = set(), set()
    with zipfile.ZipFile(path) as archive:
        for file in archive.namelist():
            if file.lower().endswith(".lib"):
                for entry, by_ordinal in import_records(archive.read(file)):
                    (ordinal_symbols if by_ordinal else imports).add(entry)
    if ("kernel32.dll", "GetCurrentProcess") not in imports:
        raise ValueError("Not a usable x64 Windows SDK import library set")
    return imports, ordinal_symbols - imports


def check(binary, sdk, ordinal_symbols):
    print(binary.name, hashlib.sha256(binary.read_bytes()).hexdigest())
    with pefile.PE(str(binary), fast_load=True) as pe:
        if pe.FILE_HEADER.Machine != 0x8664:
            raise ValueError(f"{binary.name} must be an x64 image")
        for table in ("IMPORT", "DELAY_IMPORT"):
            key = "IMAGE_DIRECTORY_ENTRY_" + table
            pe.parse_data_directories(directories=[pefile.DIRECTORY_ENTRY[key]])
            symbols = set()
            for module in getattr(pe, "DIRECTORY_ENTRY_" + table, []):
                dll = module.dll.decode().lower()
                for item in module.imports:
                    name = item.name.decode() if item.name else f"#{item.ordinal}"
                    symbols.add((dll, name))
            if not symbols:
                continue
            ordinal = symbols & ordinal_symbols
            print(f"{table}  {len({d for d, _ in symbols})} DLLs  {len(symbols)} unique imports"
                  f"  {len(symbols & sdk)} exact SDK matches  {len(ordinal)} ordinal-only symbols")
            for dll in sorted({d for d, _ in ordinal}):
                print(f"  SDK imports by ordinal in {dll}:",
                      ", ".join(sorted(n for d, n in ordinal if d == dll)))
            missing = defaultdict(list)
            for dll, name in sorted(symbols - sdk - ordinal):
                missing[dll].append(name)
            for dll, names in missing.items():
                print(f"  Not indexed under {dll} ({len(names)}): {', '.join(names)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sdk", type=Path, help="Microsoft.Windows.SDK.CPP.x64 .nupkg")
    parser.add_argument("folder", type=Path, help="RayKoi installation directory")
    args = parser.parse_args()
    print("SDK SHA256", hashlib.sha256(args.sdk.read_bytes()).hexdigest())
    sdk, ordinal_symbols = sdk_imports(args.sdk)
    print(len(sdk), "unique SDK imports")
    for binary in ("raykoi.exe", "xray.exe", "sing-box.exe", "wintun.dll"):
        check(args.folder / binary, sdk, ordinal_symbols)


if __name__ == "__main__":
    main()
