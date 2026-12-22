"""P6: the planner's `expect` lines are checked on the next element table."""

import asyncio

import pytest

from opendive.act.executor import ExecResult
from opendive.brain.loop import Brain, unmet
from opendive.commands import Command, Rejected, parse_line
from opendive.decide.fake import FakeDecider
from opendive.elements import ElementStore, parse_table
from opendive.types import Frame

from test_brain import make

FIELD = dict(n=1, role="field", title="Name", x=10, y=10, w=200, h=20)
SAVE = dict(n=2, role="button", title="Save", x=10, y=50, w=60, h=20)
BOX = dict(n=3, role="checkbox", title="Bold", x=10, y=90, w=20, h=20)


def table(*elements, **extra):
    return parse_table(dict(table="t1", frame_seq=1, frame=[1280, 831], elements=list(elements), **extra))


BEFORE = table(FIELD, SAVE, BOX)


@pytest.mark.parametrize(
    ("line", "after", "why"),
    [
        ('expect #1 "Ann"', table({**FIELD, "value": "Ann"}), ""),
        ('expect #1 = "Ann"', table({**FIELD, "value": "Bob"}), 'its value is "Bob"'),
        ('expect #1 "Ann"', table(FIELD), 'its value is ""'),
        ('expect #1 ""', table(FIELD), ""),
        ('expect #1 "Ann"', table(SAVE), "the element is not there any more"),
        ('expect #3 "on"', table(BOX), None),
        ('expect #1 "Ann"', table(SAVE, truncated=True), None),
        ("expect gone #2", table(FIELD, truncated=True), None),
        ("expect gone #2", table(FIELD), ""),
        ("expect gone #2", table(FIELD, SAVE), "it is still there"),
        ('expect "saved  ok"', table({**FIELD, "value": "Saved OK"}), ""),
        ('expect "Saved"', table(FIELD), "no element shows it"),
        ('expect "Saved"', table(FIELD, truncated=True), None),
        ('expect gone "Save"', table(SAVE), "it is still shown"),
    ],
)
def test_unmet(line, after, why):
    expect = parse_line(line, elements=BEFORE)
    assert isinstance(expect, Command), expect
    assert unmet(expect, after) == why


@pytest.mark.parametrize("line", ["expect", "expect #1", "expect gone", "expect saved", 'expect #9 "x"', 'expect ""'])
def test_malformed_expects_are_rejected(line):
    assert isinstance(parse_line(line, elements=BEFORE), Rejected)


def test_prose_is_not_an_expect():
    assert parse_line("Expect the page to load", elements=BEFORE) is None


def run(script, shows, decider_risk=0, before=(FIELD, SAVE), **cfg):
    """A live run whose element table after every action is `shows`."""
    brain, provider, *_ = make(
        script,
        decider=FakeDecider({"risk": decider_risk, "step_done": 0.9}),
        dry_run=False,
        app_response_timeout_s=0.01,
        early_done_threshold=None,
        **{"max_turns": len(script), **cfg},
    )
    brain.gate.confirmations = False
    brain.elements = ElementStore()
    frame = brain.ring.newest()

    def send(elements):
        seq = brain.ring.newest().seq
        brain.elements.receive(dict(table="t1", frame_seq=seq, frame=[1280, 831], elements=elements))

    send(list(before))

    async def execute(cmd, _):
        brain.ring.push(Frame(b"moved" + bytes([brain.ring.seq]), 1280, 831, frame.t))
        send(shows)
        return ExecResult(cmd)

    brain.executor.execute = execute
    result = asyncio.run(brain.run("fill in the name and save"))
    return result, provider, [c["messages"][1].content for c in provider.calls]


def test_a_missed_expect_is_fed_back_and_nothing_else_is_asked():
    result, provider, contexts = run(['type #1 "Ann"\nexpect #1 "Ann"\n', 'say "it did not take"\n'], [FIELD])
    assert 'Expected result not seen (expect #1 "Ann"): its value is ""' in contexts[1]
    assert provider.calls[1]["images"] == 1
    assert len(provider.calls) == 2 and result.commands == 2


def test_a_met_expect_tells_the_planner_not_to_redo_it():
    _, _, contexts = run(['type #1 "Ann"\nexpect #1 "Ann"\n', 'say "ok?"\n'], [{**FIELD, "value": "Ann"}])
    assert "Expected result is on screen" in contexts[1] and "not seen" not in contexts[1]


def test_a_done_with_a_missed_expect_is_refused():
    result, _, contexts = run(['press #2\nexpect "Saved"\ndone "saved"\n', 'done "gave up"\n'], [FIELD])
    assert "Expected result not seen" in contexts[1] and result.summary == "gave up"


def test_a_done_with_a_missed_expect_and_no_turns_left_is_unverified():
    result, _, _ = run(['press #2\nexpect "Saved"\ndone "saved"\n'], [FIELD])
    assert result.status == "unverified" and "expected" in result.error


def test_rows_wait_for_a_look_when_the_focus_a_click_gave_is_not_known_yet(monkeypatch):
    monkeypatch.setattr("opendive.brain.loop.FOCUS_WAIT_S", 0)
    rows = 'type "a\\tb\\nc\\td\\n"\n'
    _, provider, contexts = run([f"click 30 20\n{rows}", 'say "ok?"\n'], [FIELD])
    assert "has not run yet" in contexts[1] and len(provider.calls) == 2


def test_a_risky_return_after_typing_is_offered_tab_first():
    script = ['type #1 "ann@example.com"\npress return\ntype "never"\n', 'press tab\nsay "ok?"\n']
    _, _, contexts = run(script, [FIELD], decider_risk=4)
    assert "use press tab" in contexts[1] and 'type "never" (ok)' not in contexts[1]



def test_line_breaks_in_an_unknown_app_are_typed_line_by_line_not_stopped():
    script = ['type #1 "Sunny\\nWindy"\n', 'type #1 "Sunny"\npress return\nsay "ok?"\n']
    result, provider, contexts = run(script, [FIELD])
    assert "press return as its own line" in contexts[1] and len(provider.calls) == 2
    assert result.status != "stopped"

@pytest.mark.parametrize(("role", "ran"), [("link", False), ("field", True)])
def test_text_is_not_typed_into_a_link(monkeypatch, role, ran):
    monkeypatch.setattr(Brain, "client_focus", lambda self: dict(role=role, title="To"))
    _, _, contexts = run(['click 20 20\ntype "my subject"\n', 'say "ok?"\n'], [FIELD])
    assert ("takes no text" in contexts[1]) is not ran
    assert ('type "my subject" (ok)' in contexts[1]) is ran


@pytest.mark.parametrize(
    ("lines", "looks"),
    [('type "Ann\\t"\ntype "Hello"', True), ('type "Ann"\npress tab\ntype "Hi"', True), ('type "Ann"\ntype " Lee"', False)],
)
def test_several_fields_filled_in_one_turn_are_read_before_done(lines, looks):
    _, provider, _ = run([f'{lines}\ndone "filled"\n', 'done "filled"\n'], [{**FIELD, "value": "Ann"}])
    assert (len(provider.calls) == 2) is looks


def test_the_finish_check_reads_filled_fields_first():
    many = [dict(SAVE, n=i, title=f"b{i}") for i in range(1, 80)] + [{**FIELD, "n": 90, "value": "Ann"}]
    assert table(*many).state_text().startswith('field "Name" = "Ann"')


def test_closing_the_runs_own_task_does_not_skip_the_finish_check():
    result, provider, contexts = run(['press #2\ntask done 1\n', 'done "saved"\n'], [SAVE])
    assert 'write done "summary"' in contexts[1] and result.status == "done"


def test_a_blind_selection_is_looked_at_before_done():
    lines = "press home\nhold shift\npress down 3\nrelease shift\npress ctrl+b\n"
    brain, provider, _, _ = make([lines + 'done "x"\n', 'done "x"\n'])
    brain.cfg.dry_run, brain.cfg.verify_done = False, True
    asyncio.run(brain.run("t"))
    assert "a selection you made with the arrow keys" in provider.calls[1]["messages"][1].content


def test_the_prompt_list_keeps_fields_and_the_checks_see_every_element():
    buttons = [{**SAVE, "n": i} for i in range(1, 200)]
    t = table(*buttons, {**FIELD, "n": 200})
    lines = t.lines()
    assert len(lines) == 150 and lines[-1].startswith('#200 field "Name"')
    assert t.get(199) is not None
