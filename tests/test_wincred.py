import io
import sys
import uuid

import pytest

from opendive import cli, wincred
from opendive.config import Config
from opendive.redact import redact

pytestmark = pytest.mark.skipif(sys.platform != "win32", reason="Windows Credential Manager")


@pytest.fixture
def name():
    name = f"TEST_{uuid.uuid4().hex.upper()}_API_KEY"
    yield name
    wincred.delete(name)


def test_write_read_delete(name):
    assert wincred.read(name) is None
    wincred.write(name, "first-value-\u00e9")
    wincred.write(name, "second-value-123")
    assert wincred.read(name) == "second-value-123"
    assert wincred.delete(name) is True
    assert wincred.delete(name) is False
    assert wincred.read(name) is None


def test_empty_or_oversized_value_is_refused(name):
    for value in ("", "x" * 1281):
        with pytest.raises(ValueError):
            wincred.write(name, value)


def test_config_reads_env_first_then_the_store_and_redacts(name, monkeypatch):
    cfg = Config(key_envs={"gemini": [name]})
    wincred.write(name, "stored-secret-value")
    assert cfg.api_key("gemini") == "stored-secret-value"
    assert cfg.api_key_source("gemini") == f"Credential Manager (OpenDive/{name})"
    assert "stored-secret-value" not in redact("echo stored-secret-value back")
    monkeypatch.setenv(name, "env-secret-value")
    assert cfg.api_key("gemini") == "env-secret-value"
    assert cfg.api_key_source("gemini") == name


def test_key_set_list_remove_never_print_the_value(name, monkeypatch, capsys):
    monkeypatch.setattr(cli, "DEFAULT_KEY_ENVS", {"gemini": [name]})
    monkeypatch.setattr(sys, "stdin", io.StringIO("  cli-secret-value  \n"))
    assert cli.main(["key", "set", "gemini"]) == 0
    assert wincred.read(name) == "cli-secret-value"
    assert cli.main(["key", "list"]) == 0
    assert cli.main(["key", "remove", name]) == 0
    out = capsys.readouterr()
    assert name in out.out and "Credential Manager" in out.out
    assert "cli-secret-value" not in out.out + out.err
    assert wincred.read(name) is None


def test_a_key_given_as_a_name_is_not_echoed(capsys):
    with pytest.raises(SystemExit) as exc:
        cli.main(["key", "set", "sk-pasted-by-mistake"])
    assert "sk-pasted" not in str(exc.value) + capsys.readouterr().err
