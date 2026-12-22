"""--exclude-app by exe name (G15), the UIPI check (D4) and the stepped drag (D3). No input is sent."""

import sys

import pytest

from opendive.act.events import HeldState, plan_events
from opendive.commands import parse_line
from opendive.types import DisplayGeometry

pytestmark = pytest.mark.skipif(sys.platform != "win32", reason="Windows-only")


def test_excluded_exe_windows_are_blacked_out(monkeypatch):
    from PIL import Image

    from opendive.capture import backends

    class Shot:
        size = (100, 50)
        raw = b"\xff" * (100 * 50 * 4)

    class Sct:
        def __enter__(self):
            return self

        def __exit__(self, *_):
            pass

        def grab(self, region):
            return Shot()

    asked = []
    monkeypatch.setattr(backends, "windows_of", lambda names: asked.append(names) or [(110, 10, 130, 90)])
    backend = backends.make_backend("auto", ["C:\\Apps\\KeePass.EXE"])
    backend._mss = Sct
    img: Image.Image = backend.grab(DisplayGeometry(1, x=100, y=0, width_pt=100, height_pt=50), 100)
    assert asked[0] == {"keepass"}
    assert img.getpixel((15, 30)) == (0, 0, 0)
    assert img.getpixel((5, 30)) == (255, 255, 255) == img.getpixel((15, 5))


def test_window_listing_runs():
    from opendive.capture.backends import windows_of

    assert windows_of({"no-such-exe-anywhere"}) == []


def test_input_to_an_elevated_window_is_refused_but_releases_go(monkeypatch):
    from opendive.act import windows
    from opendive.act.events import OSEvent

    backend = windows.WindowsBackend()
    sent = []
    monkeypatch.setattr(backend, "_dispatch", sent.append)
    monkeypatch.setattr(backend, "_user32", FakeUser32())
    monkeypatch.setattr(windows, "integrity_level", lambda pid: 0x3000 if pid == 4242 else 0x2000)
    for event in (OSEvent("key_down", key="a"), OSEvent("unicode", text="a"), OSEvent("mouse_down", 1, 1)):
        with pytest.raises(OSError, match="administrator"):
            backend.post(event)
    assert not sent
    backend.post(OSEvent("key_up", key="a"))
    assert len(sent) == 1


class FakeUser32:
    def GetForegroundWindow(self):
        return 1

    def WindowFromPoint(self, point):
        return 1

    def GetWindowThreadProcessId(self, hwnd, pid):
        pid._obj.value = 4242

    def MapVirtualKeyW(self, vk, kind):
        return 0


def test_own_integrity_level_is_readable():
    import os

    from opendive.act.windows import integrity_level

    assert 0x1000 <= integrity_level(os.getpid()) <= 0x4000


def test_drag_presses_moves_in_steps_then_releases():
    class Same:
        def to_global(self, x, y):
            return x, y

    kinds = [e.kind for e in plan_events(parse_line("drag 0 0 80 0"), Same(), HeldState())]
    assert kinds.index("mouse_down") < kinds.index("mouse_drag") and kinds[-1] == "mouse_up"
    assert kinds.count("mouse_drag") >= 8
