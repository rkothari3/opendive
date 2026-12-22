import asyncio

from test_brain import make

from opendive.decide.base import step_done
from opendive.decide.fake import FakeDecider


class JudgeByClaim(FakeDecider):
    """Stands in for the finish check: a claimed removal nobody saw is no; an honest not-found is yes."""

    async def decide(self, questions, *, text="", images=(), state=None):
        if questions[0].name == "step_done":
            self.answers["step_done"] = 0.9 if "Couldn't find" in text.split("Lines that ran")[0] else 0.1
        return await super().decide(questions, text=text, images=images, state=state)


def test_a_missing_file_ends_as_not_found_not_as_deleted():
    script = ['done "Deleted the note."\n', 'done "Couldn\'t find the note in C:\\od\\scratch."\n']
    brain, _, _, decider = make(script, decider=JudgeByClaim({"risk": 0}), max_turns=4, early_done_threshold=None)
    brain.cfg.dry_run = False
    result = asyncio.run(brain.run("delete the note in C:\\od\\scratch"))
    assert result.status == "done" and result.summary.startswith("Couldn't find")


def test_finish_check_rule_covers_a_missing_object():
    text = step_done().instructions
    assert "missing" in text and "could not be found" in text
