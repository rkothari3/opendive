"""API keys in Windows Credential Manager, as generic credentials `OpenDive/<ENV_NAME>`.

`read` returns None off Windows, so callers need no platform check. Errors
never carry the secret.
"""

from __future__ import annotations

import ctypes
import sys
from ctypes import wintypes

PREFIX = "OpenDive/"
MAX_BYTES = 2560
_GENERIC = 1
_LOCAL_MACHINE = 2
_NOT_FOUND = 1168


class _Credential(ctypes.Structure):
    _fields_ = [
        ("Flags", wintypes.DWORD),
        ("Type", wintypes.DWORD),
        ("TargetName", wintypes.LPWSTR),
        ("Comment", wintypes.LPWSTR),
        ("LastWritten", wintypes.FILETIME),
        ("CredentialBlobSize", wintypes.DWORD),
        ("CredentialBlob", ctypes.POINTER(ctypes.c_ubyte)),
        ("Persist", wintypes.DWORD),
        ("AttributeCount", wintypes.DWORD),
        ("Attributes", ctypes.c_void_p),
        ("TargetAlias", wintypes.LPWSTR),
        ("UserName", wintypes.LPWSTR),
    ]


def _advapi():
    if sys.platform != "win32":
        raise OSError("Windows Credential Manager is only on Windows; set the environment variable instead")
    api = ctypes.WinDLL("advapi32", use_last_error=True)
    pointer = ctypes.POINTER(_Credential)
    api.CredReadW.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, ctypes.POINTER(pointer)]
    api.CredWriteW.argtypes = [pointer, wintypes.DWORD]
    api.CredDeleteW.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD]
    api.CredFree.argtypes = [ctypes.c_void_p]
    api.CredFree.restype = None
    return api


def read(name: str) -> str | None:
    if sys.platform != "win32":
        return None
    api = _advapi()
    found = ctypes.POINTER(_Credential)()
    if not api.CredReadW(PREFIX + name, _GENERIC, 0, ctypes.byref(found)):
        return None
    try:
        blob = ctypes.string_at(found.contents.CredentialBlob, found.contents.CredentialBlobSize)
    finally:
        api.CredFree(found)
    return blob.decode("utf-16-le", errors="replace") or None


def write(name: str, value: str) -> None:
    blob = value.encode("utf-16-le")
    if not blob or len(blob) > MAX_BYTES:
        raise ValueError(f"a key must be 1 to {MAX_BYTES // 2} characters")
    api = _advapi()
    buffer = (ctypes.c_ubyte * len(blob)).from_buffer_copy(blob)
    credential = _Credential(
        Type=_GENERIC,
        TargetName=PREFIX + name,
        CredentialBlobSize=len(blob),
        CredentialBlob=buffer,
        Persist=_LOCAL_MACHINE,
        UserName=name,
    )
    if not api.CredWriteW(ctypes.byref(credential), 0):
        raise ctypes.WinError(ctypes.get_last_error())


def delete(name: str) -> bool:
    """False when there was nothing to delete."""
    api = _advapi()
    if api.CredDeleteW(PREFIX + name, _GENERIC, 0):
        return True
    error = ctypes.get_last_error()
    if error == _NOT_FOUND:
        return False
    raise ctypes.WinError(error)
