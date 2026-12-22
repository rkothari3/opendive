"""The user's clipboard is theirs: a task pastes only what it copied, or what they asked for."""

import asyncio

import pytest

from opendive.brain import loop

from test_brain import make


@pytest.mark.parametrize(
    ("task", "script", "changes", "pasted"),
    [
        ("fix the code", ["press ctrl+v\n"], False, False),
        ("fix the code", ["press ctrl+c\n", "press ctrl+v\n"], False, False),
        ("fix the code", ["press ctrl+c\n", "press ctrl+v\n"], True, True),
        ("fix the code", ["press ctrl+c\npress ctrl+v\n"], False, True),
        ("paste it into the note", ["press ctrl+v\n"], False, True),
        ("save what is on my clipboard", ["press ctrl+v\n"], False, True),
    ],
)
def test_only_what_the_task_copied_is_pasted(monkeypatch, task, script, changes, pasted):
    seq = iter(range(100)) if changes else iter(lambda: 7, None)
    monkeypatch.setattr(loop, "clipboard_seq", lambda: next(seq))
    brain, *_ = make([*script, 'done "ok"\n'], dry_run=False, max_turns=3)
    brain.gate.confirmations = False
    sent = []
    execute = brain.executor.execute

    async def record(cmd, *rest):
        sent.append(cmd.raw)
        return await execute(cmd, *rest)

    brain.executor.execute = record
    asyncio.run(brain.run(task))
    assert any(raw.endswith("+v") for raw in sent) is pasted, sent
