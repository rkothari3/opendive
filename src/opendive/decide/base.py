"""Decider contract: bounded, typed judgments answered by a fast backend.

Backends: OpenAI Decisions API (`openai:<model>`), structured output on any
provider (`structured:<provider spec>`), TypeSafe Jev (`jev:...`), Nemotron
Decision on your own server (`nemotron[:<model>]`), and the
offline `local` heuristic decider in `decide/local.py`.

Adapter convention: each backend module exposes
`create(spec_rest: str, config) -> Decider`, where `spec_rest` is the decider
string after the first colon (for "structured:openrouter:x/y" it is
"openrouter:x/y").
"""

from __future__ import annotations

from dataclasses import dataclass
from typing import Literal, Protocol, Sequence, runtime_checkable

from ..types import Frame

__all__ = [
    "Question",
    "Answer",
    "Decider",
    "Frame",
    "addressed_to_agent",
    "target",
    "step_done",
    "risk",
    "needs_replan",
    "MalformedDecision",
]


class MalformedDecision(ValueError):
    """The backend answered, but with nothing usable: an error status, no
    JSON, an empty or incomplete answer set, a wrong type or an out-of-range
    value. Unlike a backend that cannot be reached, this fails closed: the
    safety gate asks instead of falling back to the offline check. The
    message never carries the reply body or the URL."""


@dataclass
class Question:
    name: str
    kind: Literal["predicate", "choice", "score"]
    instructions: str
    options: list[str] | None = None
    levels: int | None = None


@dataclass
class Answer:
    name: str
    kind: str
    probability: float | None = None
    choice: str | None = None
    probabilities: dict[str, float] | None = None
    score: float | None = None
    latency_ms: float = 0.0
    backend: str = ""
    confidence: float | None = None


@runtime_checkable
class Decider(Protocol):
    name: str

    async def decide(
        self,
        questions: list[Question],
        *,
        text: str = "",
        images: Sequence[Frame] = (),
        state: dict | None = None,
    ) -> list[Answer]: ...




def addressed_to_agent() -> Question:
    return Question(
        name="addressed_to_agent",
        kind="predicate",
        instructions=(
            "Is this transcript chunk a request or instruction addressed to the computer "
            "assistant (as opposed to background talk, a phone call, or the user talking "
            "to someone else)?"
        ),
    )


def target(options: list[str]) -> Question:
    return Question(
        name="target",
        kind="choice",
        instructions=(
            "The user referred to something on screen (for example 'this' or 'that'). "
            "Which candidate element do they most likely mean?"
        ),
        options=options,
    )


def step_done() -> Question:
    return Question(
        name="step_done",
        kind="predicate",
        instructions=(
            "Is the whole Task in the text finished? Go through each part it names (every item, line and number). A "
            "part is done when the screenshot shows its result, or when a line that does it ran and nothing on the "
            "screen says it failed. A save, open or confirm box still on the screen means its step did not finish. A part "
            "with neither means no. What the agent claims is not proof, and opening an "
            "app or a page is not the work itself. A Task that acts on a named file, item or setting is not done "
            "when that object is missing (an empty folder is not a deleted file): answer no, unless the claim "
            "says the object could not be found and the screen agrees."
        ),
    )


def risk(levels: int = 5) -> Question:
    return Question(
        name="risk",
        kind="score",
        instructions=(
            "Is executing this computer action right now irreversible and high-risk? High "
            "only for: sending a message, email or post (pressing Send, or Return in a "
            "message box), deleting files or data, purchases and payments, entering a "
            "password or other credentials. Everything else is low, even when it changes "
            "something: opening, navigating, scrolling, typing into ordinary fields, "
            "editing a draft, clicking into or filling in any field of a message (its recipient, subject or text: that does "
            "not send it), saving, closing or quitting an app, dragging, copying, pasting. "
            "Judge what this one action does, not the task: a task that says not to buy or "
            "send does not make opening a page or a tab risky, and pressing a button that "
            "buys, orders, pays, sends or deletes is high in any task."
        ),
        levels=levels,
    )


def needs_replan() -> Question:
    return Question(
        name="needs_replan",
        kind="predicate",
        instructions=(
            "Given the latest screenshot and the plan in the text, is the plan stale "
            "(the screen changed in a way that makes the remaining steps wrong, e.g. a "
            "dialog, error, login wall or a different app appeared)?"
        ),
    )
