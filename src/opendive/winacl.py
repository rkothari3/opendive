"""Windows file permissions. Windows ignores 0600/0700, so private files get a
protected DACL, and trust in a program is read from its owner and DACL."""

from __future__ import annotations

import ctypes
import os
import sys
from pathlib import Path

_SYSTEM = "S-1-5-18"
_ADMINS = "S-1-5-32-544"
_TRUSTED_INSTALLER = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464"
_OWNER_RIGHTS = "S-1-3-4"
_WRITE = 0x2 | 0x4 | 0x40 | 0x10000 | 0x40000 | 0x80000 | 0x40000000 | 0x10000000


def _api():
    from ctypes import wintypes as w

    adv = ctypes.WinDLL("advapi32", use_last_error=True)
    k32 = ctypes.WinDLL("kernel32", use_last_error=True)
    p, pp = ctypes.c_void_p, ctypes.POINTER(ctypes.c_void_p)
    for dll, name, res, args in (
        (adv, "GetNamedSecurityInfoW", w.DWORD, [w.LPCWSTR, ctypes.c_int, w.DWORD, pp, pp, pp, pp, pp]),
        (adv, "SetNamedSecurityInfoW", w.DWORD, [w.LPWSTR, ctypes.c_int, w.DWORD, p, p, p, p]),
        (adv, "GetAce", w.BOOL, [p, w.DWORD, pp]),
        (adv, "GetAclInformation", w.BOOL, [p, p, w.DWORD, ctypes.c_int]),
        (adv, "ConvertSidToStringSidW", w.BOOL, [p, pp]),
        (adv, "ConvertStringSecurityDescriptorToSecurityDescriptorW", w.BOOL, [w.LPCWSTR, w.DWORD, pp, p]),
        (adv, "GetSecurityDescriptorDacl", w.BOOL, [p, ctypes.POINTER(w.BOOL), pp, ctypes.POINTER(w.BOOL)]),
        (adv, "OpenProcessToken", w.BOOL, [w.HANDLE, w.DWORD, ctypes.POINTER(w.HANDLE)]),
        (adv, "GetTokenInformation", w.BOOL, [w.HANDLE, ctypes.c_int, p, w.DWORD, ctypes.POINTER(w.DWORD)]),
        (k32, "GetCurrentProcess", w.HANDLE, []),
        (k32, "CloseHandle", w.BOOL, [w.HANDLE]),
        (k32, "LocalFree", p, [p]),
        (k32, "GetDriveTypeW", w.UINT, [w.LPCWSTR]),
    ):
        fn = getattr(dll, name)
        fn.restype, fn.argtypes = res, args
    return adv, k32


def _check(ok) -> None:
    if not ok:
        raise ctypes.WinError(ctypes.get_last_error())


def _sid_text(adv, k32, sid) -> str:
    out = ctypes.c_void_p()
    _check(adv.ConvertSidToStringSidW(sid, ctypes.byref(out)))
    try:
        return ctypes.wstring_at(out.value)
    finally:
        k32.LocalFree(out)


def _user_sid(adv, k32) -> str:
    token = ctypes.c_void_p()
    _check(adv.OpenProcessToken(k32.GetCurrentProcess(), 0x8, ctypes.byref(token)))
    try:
        size = ctypes.c_ulong()
        buf = ctypes.create_string_buffer(256)
        _check(adv.GetTokenInformation(token, 1, buf, len(buf), ctypes.byref(size)))
        return _sid_text(adv, k32, ctypes.c_void_p.from_buffer(buf))
    finally:
        k32.CloseHandle(token)


def _read(adv, k32, path: str) -> tuple[str, list[tuple[int, int, int, str]] | None]:
    """(owner SID, [(ACE type, flags, mask, SID)] or None for a NULL DACL)."""
    owner, dacl, sd = ctypes.c_void_p(), ctypes.c_void_p(), ctypes.c_void_p()
    err = adv.GetNamedSecurityInfoW(
        path, 1, 0x1 | 0x4, ctypes.byref(owner), None, ctypes.byref(dacl), None, ctypes.byref(sd)
    )
    if err:
        raise ctypes.WinError(err)
    try:
        if not dacl:
            return _sid_text(adv, k32, owner), None
        info = (ctypes.c_ulong * 3)()
        _check(adv.GetAclInformation(dacl, info, ctypes.sizeof(info), 2))
        aces = []
        for i in range(info[0]):
            ace = ctypes.c_void_p()
            _check(adv.GetAce(dacl, i, ctypes.byref(ace)))
            kind, flags = ctypes.string_at(ace.value, 2)
            mask, sid = 0, ""
            if kind in (0, 1):
                mask = ctypes.c_ulong.from_address(ace.value + 4).value
                sid = _sid_text(adv, k32, ctypes.c_void_p(ace.value + 8))
            aces.append((kind, flags, mask, sid))
        return _sid_text(adv, k32, owner), aces
    finally:
        k32.LocalFree(sd)


def untrusted_reason(path: str | Path) -> str | None:
    """Why someone other than this user, SYSTEM, Administrators or
    TrustedInstaller could change `path`, or None when nobody else can.
    Fails closed: anything it cannot read or understand is a reason."""
    try:
        adv, k32 = _api()
        full = os.path.abspath(path)
        if full.startswith("\\\\") or k32.GetDriveTypeW(os.path.splitdrive(full)[0] + "\\") == 4:
            return "it is on a network drive"
        trusted = {_user_sid(adv, k32), _SYSTEM, _ADMINS, _TRUSTED_INSTALLER}
        owner, aces = _read(adv, k32, full)
    except (OSError, ValueError, AttributeError) as exc:
        return f"its permissions could not be read ({exc})"
    if owner not in trusted:
        return "another account owns it"
    if aces is None:
        return "anyone can change it"
    for kind, flags, mask, sid in aces:
        if kind == 1 or flags & 0x8:
            continue
        if kind != 0:
            return "it has a permission entry OpenDive does not understand"
        if mask & _WRITE and sid not in trusted and sid != _OWNER_RIGHTS:
            return "another account can change it"
    return None


def protect(path: str | Path) -> None:
    """Only this user, SYSTEM and Administrators may open `path`; a folder
    passes that on to what it holds. Does nothing outside Windows, where the
    caller's 0600/0700 applies. Raises OSError when it cannot."""
    if sys.platform != "win32":
        return
    adv, k32 = _api()
    path = os.path.abspath(path)
    inherit = "OICI" if os.path.isdir(path) else ""
    sddl = "D:P" + "".join(f"(A;{inherit};FA;;;{who})" for who in (_user_sid(adv, k32), "SY", "BA"))
    sd, dacl = ctypes.c_void_p(), ctypes.c_void_p()
    present, defaulted = ctypes.c_int(), ctypes.c_int()
    _check(adv.ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl, 1, ctypes.byref(sd), None))
    try:
        _check(adv.GetSecurityDescriptorDacl(sd, ctypes.byref(present), ctypes.byref(dacl), ctypes.byref(defaulted)))
        err = adv.SetNamedSecurityInfoW(path, 1, 0x4 | 0x80000000, None, None, dacl, None)
        if err:
            raise ctypes.WinError(err)
    finally:
        k32.LocalFree(sd)


def private_dir(path: str | Path) -> None:
    """mkdir -p a private folder. A folder that already existed keeps the
    permissions its owner gave it."""
    path = Path(path).absolute()
    top, probe = None, path
    while not probe.exists() and probe != probe.parent:
        top, probe = probe, probe.parent
    path.mkdir(mode=0o777 if sys.platform == "win32" else 0o700, parents=True, exist_ok=True)
    if top is not None:
        protect(top)
