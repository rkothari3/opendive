"""The first real run on Windows opened Calculator through Start: the prompt
offered `open` on macOS only."""

from opendive.brain.prompt import system_prompt


def test_the_windows_client_is_told_to_open_apps_by_name():
    prompt = system_prompt(platform="windows", app_client=True)
    assert 'open "Calculator"' in prompt and 'open "https://example.com"' in prompt
    assert "Press win to open Start" not in prompt
    for absent in ("Safari", "cmd+v"):
        assert absent not in prompt


def test_the_terminal_runner_has_no_open_and_keeps_start():
    prompt = system_prompt(platform="windows")
    assert "Press win to open Start" in prompt and 'open "Name"' not in prompt
