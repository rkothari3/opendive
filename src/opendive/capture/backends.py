"""Screen grab backends. Each returns a PIL image already at the target size.

mss: scans the display; on Windows, excluded apps (exe names) have their
windows painted black.
"""

from __future__ import annotations

from PIL import Image

from ..types import DisplayGeometry
from .gate import downscale


class CaptureError(RuntimeError):
    pass


def _exe_key(name: str) -> str:
    return name.replace("\\", "/").rsplit("/", 1)[-1].casefold().removesuffix(".exe")


def windows_of(names: set[str]) -> list[tuple[int, int, int, int]]:
    """Screen rects of the visible windows of these exes (keys from `_exe_key`)."""
    import ctypes
    from ctypes import wintypes

    from .._win32 import ensure_dpi_aware

    ensure_dpi_aware()
    user32 = ctypes.WinDLL("user32", use_last_error=True)
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    dwm = ctypes.WinDLL("dwmapi")
    proc_type = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    user32.EnumWindows.argtypes = [proc_type, wintypes.LPARAM]
    user32.EnumChildWindows.argtypes = [wintypes.HWND, proc_type, wintypes.LPARAM]
    user32.IsWindowVisible.argtypes = [wintypes.HWND]
    user32.IsIconic.argtypes = [wintypes.HWND]
    user32.GetWindowRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT)]
    user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
    dwm.DwmGetWindowAttribute.argtypes = [wintypes.HWND, wintypes.DWORD, ctypes.c_void_p, wintypes.DWORD]
    kernel32.OpenProcess.restype = wintypes.HANDLE
    kernel32.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    kernel32.QueryFullProcessImageNameW.argtypes = [
        wintypes.HANDLE,
        wintypes.DWORD,
        wintypes.LPWSTR,
        ctypes.POINTER(wintypes.DWORD),
    ]
    kernel32.CloseHandle.argtypes = [wintypes.HANDLE]

    def excluded(hwnd) -> bool:
        pid = wintypes.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
        handle = kernel32.OpenProcess(0x1000, False, pid.value)
        if not handle:
            return True
        try:
            path = ctypes.create_unicode_buffer(32768)
            size = wintypes.DWORD(len(path))
            ok = kernel32.QueryFullProcessImageNameW(handle, 0, path, ctypes.byref(size))
            return not ok or _exe_key(path.value) in names
        finally:
            kernel32.CloseHandle(handle)

    rects: list[tuple[int, int, int, int]] = []

    def visit(hwnd, _):
        if not user32.IsWindowVisible(hwnd) or user32.IsIconic(hwnd):
            return True
        cloaked = wintypes.DWORD()
        dwm.DwmGetWindowAttribute(hwnd, 14, ctypes.byref(cloaked), ctypes.sizeof(cloaked))
        if cloaked.value:
            return True
        hit = [excluded(hwnd)]

        def child(c, _):
            hit[0] = hit[0] or excluded(c)
            return not hit[0]

        if not hit[0]:
            user32.EnumChildWindows(hwnd, proc_type(child), 0)
        rect = wintypes.RECT()
        if hit[0] and user32.GetWindowRect(hwnd, ctypes.byref(rect)):
            rects.append((rect.left, rect.top, rect.right, rect.bottom))
        return True

    if not user32.EnumWindows(proc_type(visit), 0):
        raise CaptureError("could not list windows, so excluded apps cannot be hidden")
    return rects


class MSSBackend:
    name = "mss"

    def __init__(self, exclude: list[str] | None = None) -> None:
        import mss

        self.exclude = {_exe_key(n) for n in exclude or []}
        self._mss = mss.MSS

    def grab(self, display: DisplayGeometry, max_edge: int) -> Image.Image:
        region = {
            "left": int(display.x),
            "top": int(display.y),
            "width": int(display.width_pt),
            "height": int(display.height_pt),
        }
        hidden = windows_of(self.exclude) if self.exclude else []
        with self._mss() as sct:
            shot = sct.grab(region)
        if self.exclude:
            hidden += windows_of(self.exclude)
        pixels = getattr(shot, "raw", None)
        if pixels is None:
            pixels = shot.bgra
        img = Image.frombytes("RGB", shot.size, pixels, "raw", "BGRX")
        sx, sy = img.width / region["width"], img.height / region["height"]
        for left, top, right, bottom in hidden:
            x0, y0 = max(0, int((left - region["left"]) * sx)), max(0, int((top - region["top"]) * sy))
            x1 = min(img.width, int((right - region["left"]) * sx))
            y1 = min(img.height, int((bottom - region["top"]) * sy))
            if x0 < x1 and y0 < y1:
                img.paste((0, 0, 0), (x0, y0, x1, y1))
        return downscale(img, max_edge)


def make_backend(prefer: str = "auto", exclude: list[str] | None = None) -> MSSBackend:
    if prefer not in ("auto", "mss"):
        raise CaptureError(f"{prefer} is macOS-only; use --capture-backend mss on Windows")
    return MSSBackend(exclude)
