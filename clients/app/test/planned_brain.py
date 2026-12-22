"""`opendive serve` with a fixed plan instead of a model, for tests/wired.rs.

Takes the arguments the app gives the real brain. No network, no key.
"""

import sys

from opendive import cli
from opendive.providers.fake import FakeProvider

FINISH = 'done "Deleted the old report"\n'
PLAN = ["click 640 315\n", "click 740 315\n" + FINISH, FINISH]


class Planner(FakeProvider):
    async def stream(self, *args, **kwargs):
        async for chunk in super().stream(*args, **kwargs):
            yield chunk
        self.timing.input_tokens, self.timing.output_tokens = 1000, 20
        self.timing.cost_usd = 0.002


planner = Planner(script=PLAN)
for module in ("opendive.server.session", "opendive.providers"):
    __import__(module)
    sys.modules[module].get_provider = lambda *_args, **_kw: planner

if __name__ == "__main__":
    sys.exit(cli.main(sys.argv[1:]))
