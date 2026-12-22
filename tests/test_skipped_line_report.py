"""A line skipped before it got a command id must not fail the task's clock report."""

import asyncio
from types import SimpleNamespace

from opendive.server.dispatch import SessionBrain


def test_only_lines_with_a_command_id_are_reported_again():
    skipped = SimpleNamespace(app_response_t=1.0, feedback_t=None, extra={"stroke_limit": True})
    ran = SimpleNamespace(app_response_t=1.0, feedback_t=None, extra={"cmd_id": "c_1"})
    brain = SessionBrain.__new__(SessionBrain)
    brain.timings = [skipped, ran]
    sent = []

    async def report(timing):
        sent.append(timing.extra["cmd_id"])

    brain.report = report
    asyncio.run(brain.report_updates())
    assert sent == ["c_1"]
