#!/usr/bin/env python3
"""Écrit la fiche de mise à jour signée qui accompagne chaque version publiée.

La clé privée vient de la variable UPDATE_SIGNING_KEY (secret du dépôt GitHub).
Elle doit correspondre à la clé publique écrite dans src/update.rs.
"""
import argparse
import hashlib
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile


def openssl(*args, data=None):
    tool = shutil.which("openssl") or r"C:\Program Files\Git\usr\bin\openssl.exe"
    return subprocess.run([tool, *args], input=data, capture_output=True, check=True).stdout


def rs(der):
    """Signature DER (SEQUENCE de deux entiers) vers r puis s sur 32 octets chacun."""
    at = 3 if der[1] & 0x80 else 2
    out = b""
    for _ in range(2):
        size = der[at + 1]
        out += der[at + 2:at + 2 + size].lstrip(b"\0").rjust(32, b"\0")
        at += 2 + size
    return out


def main():
    a = argparse.ArgumentParser()
    a.add_argument("installateur")
    a.add_argument("version")
    a.add_argument("fiche")
    a.add_argument("--essai", action="store_true", help="clé jetable : pas de comparaison avec src/update.rs")
    args = a.parse_args()

    key = os.environ.get("UPDATE_SIGNING_KEY", "").strip()
    if "BEGIN" not in key:
        sys.exit("Le secret UPDATE_SIGNING_KEY est vide ou ne contient pas la clé.")
    with tempfile.TemporaryDirectory() as tmp:
        pem = pathlib.Path(tmp, "cle.pem")
        pem.write_text(key + "\n", encoding="ascii")
        public = openssl("pkey", "-in", str(pem), "-pubout", "-outform", "DER")[-64:].hex()
        if not args.essai:
            source = pathlib.Path(__file__).resolve().parent.parent / "src" / "update.rs"
            expected = re.search(r'PUBLIC_KEY: &str = "([0-9a-f]{128})"', source.read_text(encoding="utf-8")).group(1)
            if public != expected:
                sys.exit("Le secret UPDATE_SIGNING_KEY ne correspond pas à la clé publique de src/update.rs.")
        data = pathlib.Path(args.installateur).read_bytes()
        size, sha = len(data), hashlib.sha256(data).hexdigest()
        signed = f"zonshot\n{args.version}\n{size}\n{sha}\n".encode()
        signature = rs(openssl("dgst", "-sha256", "-sign", str(pem), data=signed)).hex()
    text = f"version={args.version}\nsize={size}\nsha256={sha}\nsignature={signature}\n"
    pathlib.Path(args.fiche).write_bytes(text.encode("ascii"))
    print(public)


if __name__ == "__main__":
    main()
