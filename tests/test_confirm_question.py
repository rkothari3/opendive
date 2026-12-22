"""The confirm card asks in words a person would use, never a log line."""

import pytest

from opendive.commands import Command, confirm_question, friendly_app, parse_line

ROW = dict(
    n=30,
    role="row",
    title="Turn on dark mode systemwide",
    dialog="Popup Contrast theme settings Choose your accent color Change lighting colors, b",
)


def press(el, n=30):
    return Command("el_press", {"el": n, "element": el, "table": "t1"}, f"press #{n}")


def test_an_element_press_names_the_element_and_the_app_only():
    q = confirm_question(press(ROW), "Settings")
    assert q == "Press \u201cTurn on dark mode systemwide\u201d in Settings?"
    assert "Popup" not in q and "#30" not in q and "dialog" not in q


def test_a_long_name_is_cut_with_an_ellipsis():
    q = confirm_question(press(dict(ROW, title="Delete " + "everything " * 20)), None)
    assert len(q) < 70 and "\u2026\u201d?" in q


def test_a_key_press_names_the_focused_element():
    assert confirm_question(parse_line("press return"), "Mail", "Send") == "Press Enter on \u201cSend\u201d in Mail?"
    assert confirm_question(parse_line("press return"), None) == "Press Enter?"




@pytest.mark.parametrize(
    "line, app, want",
    [
        ('open "C:\\od\\scratch"', "msedge", "Open the folder \u201cC:\\od\\scratch\u201d?"),
        ('open "C:\\od\\a.txt"', None, "Open the file \u201cC:\\od\\a.txt\u201d?"),
        ('open "Notepad"', "msedge", "Open Notepad?"),
        ('open "https://www.example.com/x?y=1"', "msedge", "Open \u201cexample.com\u201d?"),
        ("open mailto:a@b.co", None, "Write an email to a@b.co?"),
        ("press ctrl+w", "notepad", "Press Ctrl+W in Notepad?"),
        ('type "hello"', "msedge", "Type \u201chello\u201d in Edge?"),
        ("click 10 20", "explorer", "Click in File Explorer?"),
        ("click 10 20", None, "Click here?"),
        ("rightclick 10 20", "msedge", "Right-click in Edge?"),
        ("double 10 20", "msedge", "Double-click in Edge?"),
        ("drag 1 2 3 4", "msedge", "Drag in Edge?"),
        ("scroll 10 20 0 5", "ApplicationFrameHost", "Scroll in this app?"),
        ("hold shift", "msedge", "Hold Shift in Edge?"),
    ],
)
def test_every_confirmable_verb_gets_a_plain_question(line, app, want):
    cmd = parse_line(line)
    assert cmd is not None and not hasattr(cmd, "reason"), line
    q = confirm_question(cmd, app)
    assert q == want
    assert "open \"" not in q and "click 10" not in q


def test_friendly_app_names():
    assert friendly_app("msedge") == "Edge"
    assert friendly_app("explorer.exe") == "File Explorer"
    assert friendly_app("ApplicationFrameHost") == "this app"
    assert friendly_app("slack") == "Slack"
    assert friendly_app("MyApp") == "MyApp"
    assert friendly_app(None) == ""


def test_keys_are_named_as_on_the_keyboard():
    assert confirm_question(parse_line("press del"), "notepad") == "Press Delete in Notepad?"
    assert confirm_question(parse_line("press shift+backspace"), None) == "Press Shift+Backspace?"
