"""Exercise the installer staging step without a toolchain or downloads."""

import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

SCRIPT = Path("clients/windows/packaging/build-installer.ps1")


@pytest.mark.skipif(sys.platform != "win32" and not shutil.which("pwsh"), reason="needs PowerShell")
@pytest.mark.parametrize("checkout", ["plain", "build[2026]"])
def test_installer_uses_literal_checkout_paths(tmp_path, checkout):
    root = tmp_path / checkout
    script = root / SCRIPT
    script.parent.mkdir(parents=True)
    shutil.copyfile(Path(__file__).resolve().parents[1] / SCRIPT, script)
    exe = root / "clients/target/release/OpenDive.exe"
    exe.parent.mkdir(parents=True)
    exe.write_bytes(b"fixture")
    stage = tmp_path / "temp/od-setup"
    stage.mkdir(parents=True)
    stale = stage / "stale.txt"
    stale.touch()

    env = {**os.environ, "CHECKOUT": str(root), "TEMP": str(tmp_path / "temp"), "TMP": str(tmp_path / "temp")}
    env.pop("CARGO_TARGET_DIR", None)

    command = r"""
    $ErrorActionPreference = 'Stop'
    function cargo {
        $global:LASTEXITCODE = 0
        $exe = Join-Path $env:CHECKOUT 'clients\target\release\OpenDive.exe'
        @{ reason = 'compiler-artifact'; target = @{ name = 'OpenDive' }; executable = $exe } |
            ConvertTo-Json -Compress
    }
    function Invoke-WebRequest { throw 'stopped before download' }
    try {
        $script = Join-Path $env:CHECKOUT 'clients\windows\packaging\build-installer.ps1'
        & $script -PythonUrl offline -PythonSha256 ('0' * 64)
    } catch {
        if ($_.Exception.Message -ne 'stopped before download') { throw }
        exit 0
    }
    exit 1
    """
    subprocess.run(
        [shutil.which("pwsh") or "powershell.exe", "-NoProfile", "-NonInteractive", "-Command", command],
        cwd=tmp_path,
        env=env,
        check=True,
        timeout=30,
    )
    assert not stale.exists()
    assert (stage / exe.name).read_bytes() == b"fixture"
