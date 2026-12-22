r"""Make the update key, and the signed manifest for one release.

    python scripts/sign_update.py keygen --key C:\secure\opendive-update.key
    python scripts/sign_update.py sign --key C:\secure\opendive-update.key --installer OpenDive-2.0.0-x64-setup.exe

`keygen` writes the private key to a new file and prints the public entry for
src/opendive/update_keys.json. `sign` writes opendive-update.json and its .sig
next to the installer; upload all three to the GitHub release v<version>.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import sys
from datetime import UTC, datetime
from pathlib import Path

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives.serialization import Encoding, NoEncryption, PrivateFormat, PublicFormat

from opendive import __version__, update, winacl


def keygen(path: Path) -> str:
    """Write a new private key to `path` (never over a file); return the public entry."""
    key = Ed25519PrivateKey.generate()
    with open(path, "xb") as fh:
        winacl.protect(path)
        fh.write(base64.b64encode(key.private_bytes(Encoding.Raw, PrivateFormat.Raw, NoEncryption())))
    public = base64.b64encode(key.public_key().public_bytes(Encoding.Raw, PublicFormat.Raw)).decode()
    return json.dumps({"id": datetime.now(UTC).strftime("%Y-%m"), "ed25519": public})


def sign(key_file: Path, installer: Path, version: str, publisher: str | None) -> tuple[Path, Path]:
    key = Ed25519PrivateKey.from_private_bytes(base64.b64decode(key_file.read_bytes()))
    data = installer.read_bytes()
    manifest = json.dumps(
        {
            "schema": 1,
            "version": version,
            "tag": f"v{version}",
            "published": datetime.now(UTC).strftime("%Y-%m-%dT%H:%M:%SZ"),
            "notes_url": f"https://github.com/{update.FEED_REPO}/releases/tag/v{version}",
            "assets": {
                "windows-x64": {
                    "name": installer.name,
                    "sha256": hashlib.sha256(data).hexdigest(),
                    "size": len(data),
                    "publisher": publisher,
                }
            },
        },
        indent=2,
    ).encode()
    update.parse_manifest(manifest)
    out = installer.parent / update.MANIFEST_NAME
    sig = installer.parent / update.SIGNATURE_NAME
    out.write_bytes(manifest)
    sig.write_bytes(base64.b64encode(key.sign(manifest)) + b"\n")
    return out, sig


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    k = sub.add_parser("keygen")
    k.add_argument("--key", type=Path, required=True, help="new private key file, kept outside the repository")
    s = sub.add_parser("sign")
    s.add_argument("--key", type=Path, required=True)
    s.add_argument("--installer", type=Path, required=True)
    s.add_argument("--version", default=__version__)
    s.add_argument("--publisher", help="the installer's code-signing publisher name, if it is signed")
    a = p.parse_args(argv)
    if a.cmd == "keygen":
        print(keygen(a.key))
    else:
        for path in sign(a.key, a.installer, a.version, a.publisher):
            print(path)
    return 0


if __name__ == "__main__":
    sys.exit(main())
