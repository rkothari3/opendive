"""After a delete the finish check sees the screen from before it: the thing itself is gone."""

import asyncio
from types import SimpleNamespace

from opendive.brain.loop import BEFORE_NOTE, Brain, deletes
from opendive.commands import parse_line


def test_what_counts_as_a_delete():
    assert deletes(parse_line("press del"))
    assert deletes(parse_line("press shift+del"))
    assert not deletes(parse_line("press backspace"))
    assert not deletes(parse_line("press enter"))


def test_the_check_gets_both_pictures_only_after_a_delete():
    before, now, asked = object(), object(), []
    brain = Brain.__new__(Brain)
    brain.task, brain.confirmed, brain.elements = "Delete the old draft", ["press del (ok)"], None
    brain.ring = SimpleNamespace(newest=lambda: now)
    brain._app_check = lambda: None
    brain.print = lambda *_: None

    async def decide(_, text, images):
        asked.append((text.startswith(BEFORE_NOTE), images))

    async def state(_):
        return ""

    brain._decide, brain._app_state = decide, state
    brain._before_delete = None
    asyncio.run(brain._verify_done("Deleted"))
    brain._before_delete = before
    asyncio.run(brain._verify_done("Deleted"))
    asyncio.run(brain._early_done())
    assert asked == [(False, [now]), (True, [before, now]), (True, [before, now])]
