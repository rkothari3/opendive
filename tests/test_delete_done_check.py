"""After a delete the finish check sees the screen from before it: the thing itself is gone."""

import asyncio
from types import SimpleNamespace

from opendive.brain.loop import BEFORE_NOTE, Brain, deletes
from opendive.commands import parse_line

from test_expect import run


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


def delete_run(shows, script=('focus #1\npress del\ndone "deleted"\n',), before=None):
    return run(list(script), shows, before=before or [OLD, NEW])


OLD = dict(n=1, role="row", title="Old draft", x=10, y=10, w=200, h=20)
NEW = dict(n=2, role="row", title="New draft", x=10, y=40, w=200, h=20)


def test_a_deleted_row_that_is_still_listed_is_not_done():
    result, _, _ = delete_run([OLD, NEW])
    assert result.status == "unverified"
    _, _, contexts = delete_run([OLD, NEW], ('focus #1\npress del\ndone "deleted"\n', 'say "it stayed"\n'))
    assert 'row "Old draft" is still in the list after the delete' in contexts[1]


def test_an_error_banner_that_moves_the_row_does_not_hide_it():
    assert delete_run([{**OLD, "y": 60}, {**NEW, "y": 90}])[0].status == "unverified"


def test_a_deleted_row_that_left_the_list_is_done():
    assert delete_run([{**NEW, "y": 10}])[0].status == "done"


def test_a_twin_that_moves_up_into_its_place_is_not_the_deleted_row():
    twin = {**OLD, "n": 2, "y": 40}
    assert delete_run([OLD], before=[OLD, twin])[0].status == "done"


def test_only_a_selected_row_is_watched():
    field = {**OLD, "role": "field"}
    assert delete_run([field], before=[field])[0].status == "done"


def test_a_box_in_front_of_the_list_does_not_prove_the_delete():
    box = [dict(n=1, role="button", title="Try Again", x=10, y=10, w=60, h=20)]
    script = ['focus #1\npress del\nexpect gone #1\ndone "deleted"\n', 'done "deleted"\n']
    result, _, contexts = delete_run(box, script)
    assert "Something else is in front of the list" in contexts[1] and "Expected result is on screen" not in contexts[1]
    assert result.status == "done", "told once; then the finish check decides"


def test_a_question_after_a_failed_delete_ends_the_run():
    ask = 'press escape\nsay "It is open in another app. What should I do?"\ndone "not deleted"\n'
    result, provider, _ = delete_run([OLD, NEW], ['focus #1\npress del\ndone "deleted"\n', ask, 'done "never"\n'])
    assert result.status == "asked" and result.summary.startswith("It is open") and len(provider.calls) == 2
