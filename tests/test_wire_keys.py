"""The client gets the key name the gate judged, never an alias it may not know."""

import pytest

from opendive.commands import parse_line
from opendive.server.dispatch import wire_line


@pytest.mark.parametrize(
    ("line", "sent"),
    [
        ("press del", "press forwarddelete"),
        ("press shift+del", "press shift+forwarddelete"),
        ("press enter", "press return"),
        ("press ctrl+c", "press control+c"),
        ("press ctrl++", "press control++"),
    ],
)
def test_keys_go_by_their_own_name(line, sent):
    assert wire_line(parse_line(line)) == sent
