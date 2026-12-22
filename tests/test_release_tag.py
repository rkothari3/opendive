"""A release is built only under the tag of the version the app itself reports."""

import os
import shutil
import subprocess
import sys
import textwrap
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]


@pytest.mark.skipif(sys.platform != "win32" and not shutil.which("pwsh"), reason="needs PowerShell")
def test_a_tag_other_than_the_apps_version_is_refused():
    workflow = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
    start = workflow.index("run: |\n", workflow.index("Check the tag")) + len("run: |\n")
    check = textwrap.dedent(workflow[start : workflow.index("      - name: Build the setup exe")])
    shell = shutil.which("pwsh") or shutil.which("powershell")

    def run(tag):
        return subprocess.run(
            [shell, "-NoProfile", "-Command", "$ErrorActionPreference = 'Stop'\n" + check],
            cwd=ROOT,
            env={**os.environ, "GITHUB_REF_NAME": tag},
            capture_output=True,
        ).returncode

    app = (ROOT / "clients/Cargo.toml").read_text(encoding="utf-8").split('\nversion = "')[1].split('"')[0]
    assert run(f"v{app}") == 0
    assert run("v99.0.0") != 0
