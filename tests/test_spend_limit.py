"""J2: at the spending limit the run asks before it goes on."""

import asyncio

import pytest

from opendive.pricing import METER, UsageMeter
from opendive.providers.fake import FakeProvider

from test_brain import make
from test_drive_draw_and_turns import _session

pytestmark = pytest.mark.usefixtures("logged_confirm_text")


@pytest.fixture(autouse=True)
def spent(monkeypatch):
    monkeypatch.setattr(METER, "budget_usd", 1.0)
    monkeypatch.setattr(METER, "session_cost_usd", 1.2)
    monkeypatch.setattr(METER, "approved_usd", 0.0)


def run(answer, test_run=False):
    brain, provider, *_ = make('done "ok"\n')
    asked = []

    async def confirm(cmd, verdict):
        asked.append(cmd.raw)
        return answer

    brain.gate.confirm = None if answer is None else confirm
    brain.gate.test_run = test_run
    brain.gate.confirmations = False
    return asyncio.run(brain.run("t")), provider, asked


def test_a_yes_goes_on_and_is_not_asked_again_at_once():
    result, provider, asked = run(True)
    assert result.status == "done" and len(provider.calls) == 1
    assert asked == ["Spent $1.20, over your $1.00 limit. Keep going?"]
    assert not METER.over_budget()


@pytest.mark.parametrize(("answer", "test_run", "questions"), [(False, False, 1), (None, False, 0), (True, True, 0)])
def test_no_answer_a_test_run_or_nobody_to_ask_stops(answer, test_run, questions):
    result, provider, asked = run(answer, test_run)
    assert result.status == "stopped" and "$1.00 spending limit" in result.summary
    assert not provider.calls and len(asked) == questions


def test_the_next_question_comes_a_whole_limit_later():
    meter = UsageMeter(budget_usd=1.0)
    meter.session_cost_usd = 1.5
    meter.allow_more()
    meter.session_cost_usd = 2.4
    assert not meter.over_budget()
    meter.session_cost_usd = 2.5
    assert meter.over_budget()


def test_the_app_is_asked_before_the_first_command():
    async def go():
        s = _session("background")
        brain = s.brain(model=FakeProvider(script='done "x"\n'))
        sent = []

        async def request(key, kind, timeout, **data):
            sent.append((kind, data["cmd_id"], data["summary"]))
            return True

        s.request = request
        return await brain._may_spend(), sent

    yes, sent = asyncio.run(go())
    assert yes and sent == [("confirm.request", None, "Spent $1.20, over your $1.00 limit. Keep going?")]
