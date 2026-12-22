"""The planner loop.

Per turn: take the newest frame, build context, stream the model, parse each
complete line and push it onto a dispatch queue while the model keeps
writing. A single dispatcher task runs safety -> executor in order. After the
stream ends, wait for the screen to react, then start the next turn with the
newest frame, held modifiers and confirmed commands.
"""

from __future__ import annotations

import asyncio
import ctypes
import re
import sys
import time
from dataclasses import dataclass, field, replace
from typing import Callable, TextIO, Protocol

from ..act.events import HeldState, OSEvent
from ..act.executor import ExecResult
from ..act.mapping import Mapping
from ..clock import ActionTiming, SessionClock
from .. import draw
from ..commands import (
    GUIDE_VERBS,
    MAX_LABEL_CHARS,
    MAX_STROKE_POINTS,
    MAX_STROKES_PER_TURN,
    MUTATING,
    NORM1000,
    Command,
    LineParser,
    Rejected,
    command_element,
    coordinate_space,
    element_name,
    element_describe,
    element_role,
    element_text,
    parse_line,
    quote,
)
from ..decide import base as dq
from ..decide.base import Decider
from ..elements import ACTIONABLE, MAX_ELEMENTS, ElementTable
from ..open_links import FOLDER_PATH, SCHEME
from ..providers.base import Message, Provider
from ..pricing import METER, OVER_BUDGET
from ..redact import error_text
from ..safety.gate import (
    AX_FOCUS_FAILED,
    FOCUS_KEYS,
    MODIFIER_KEYS,
    MULTILINE,
    TEXT_VERBS,
    UNKNOWN_FOCUS,
    SafetyGate,
    Verdict,
    has_line_break,
    leaves_field_at,
    mnemonic,
)
from ..safety.killswitch import KillSwitch
from ..tasks import TaskStore
from ..telemetry import Telemetry
from ..types import Frame
from ..platforms import resolve_platform
from .prompt import build_context, system_prompt

DEICTIC = re.compile(r"\b(this|that|these|those|here|there|it)\b", re.I)
LET_GO_TIMEOUT_S = 3.0
ANSWER_KEY = "user key_down"
ANSWER_GRACE_S = 0.1
RETURN_KEYCODES = frozenset({0x0D}) if sys.platform == "win32" else frozenset({36, 76})
STOPPED_BEFORE_SEND = "stopped_before_send"

NO_TEXT_ROLES = {"link", "button", "checkbox", "radio"}
TEXT_ROLES = {"AXTextField", "AXTextArea", "AXSearchField", "AXComboBox", "field", "combobox"}


CLIPBOARD_ASKED = re.compile(r"\b(clipboard|pasted?|copied)\b", re.I)


def clipboard_seq() -> int | None:
    """Windows' count of clipboard changes; None where there is none. It never reads the contents."""
    return ctypes.windll.user32.GetClipboardSequenceNumber() if sys.platform == "win32" else None


def moves_focus(cmd: Command) -> bool:
    """A line after which keyboard focus may be somewhere else: the client's
    last focus report no longer counts until a newer one arrives."""
    v, a = cmd.verb, cmd.args
    if v in ("el_focus", "el_type", "el_press", "click", "double", "drag", "open", "type"):
        return True
    if v in ("hold", "release"):
        return a.get("key") == "all" or a.get("key") not in MODIFIER_KEYS
    return v == "press" and not set(a["keys"]) <= MODIFIER_KEYS


CONTROL_ROLES = {r[2:].lower() for r in ACTIONABLE} | {"field", "radio", "terminal"}
MIN_CONTROLS = 8
SURFACE_ROLES = {"image", "canvas", "document"}
CANVAS_SHARE = 0.25


def poor_table(table: ElementTable) -> bool:
    """True when the element table is not enough to act without a screenshot."""
    els = list(table.elements.values())
    named = sum(
        element_role(el) in CONTROL_ROLES
        and el.get("enabled") is not False
        and bool(element_name(el) or el.get("value"))
        for el in els
    )
    if named < MIN_CONTROLS:
        return True
    for s in els:
        if element_role(s) not in SURFACE_ROLES or s["w"] * s["h"] < CANVAS_SHARE * table.width * table.height:
            continue
        if not any(
            o is not s
            and s["x"] <= o["x"] + o["w"] // 2 < s["x"] + s["w"]
            and s["y"] <= o["y"] + o["h"] // 2 < s["y"] + s["h"]
            for o in els
        ):
            return True
    return False


STUCK_AFTER = 3
LOOP_AFTER = 6
NAV_KEYS = {"up", "down", "left", "right", "tab", "return", "pageup", "pagedown", "escape", "delete", "forwarddelete"}
SELECTING_KEYS = {"up", "down", "left", "right", "home", "end", "pageup", "pagedown"}
DONE_LINES = 40
BEFORE_NOTE = (
    "The first screenshot is from before the lines ran; the last one is the screen now. If what should have been "
    "removed or changed looks the same in the last one, the step did not work.\n"
)
DELETE_NAME = re.compile(r"(delete|remove|move to (the )?(recycle bin|trash))\b", re.I)


def deletes(cmd: Command) -> bool:
    """Does this line delete something: the Delete key, or a control named for it?"""
    if cmd.verb == "press":
        return "forwarddelete" in cmd.args.get("keys", ())
    el = command_element(cmd) if cmd.verb == "el_press" else None
    return bool(el and DELETE_NAME.match(element_name(el) or ""))


@dataclass
class Deleted:
    """A list row a delete was aimed at, until it is seen to be gone."""

    row: dict
    before: ElementTable
    told: bool = False

    def state(self, now: ElementTable) -> str:
        """"there", "gone", or "hidden" when the list itself is not what `now` shows."""
        kind = _kind(self.row)
        left = [o for o in now.elements.values() if _kind(o) == kind]
        # Counted, because a twin with the same name may move up into its place, and a banner may move the row.
        # shortcut: a twin that scrolls in from below the window counts as the row, until tables list what is off screen.
        if left and len(left) >= sum(_kind(o) == kind for o in self.before.elements.values()):
            return "there"
        # No client says which window a table is from. A question box in front of the list takes the
        # row out of the table too, but everything around the row with it.
        around = {_kind(o) for o in self.before.elements.values() if element_name(o)} - {kind}
        kept = around & {_kind(o) for o in now.elements.values()}
        return "hidden" if 2 * len(kept) < len(around) or (now.truncated and not left) else "gone"


def _kind(el: dict) -> tuple[str, str]:
    return element_role(el), element_name(el)


DONE_TABLE_WAIT_S = 1.0
FOCUS_WAIT_S = 2.0
MAX_VERIFY = 2
ONE_ACTION = "Your last step failed. Write exactly one command this turn."


def _norm(text: object) -> str:
    return " ".join(str(text).split())


def _shown(table: ElementTable) -> str:
    """All the text the table shows, for a case-blind search."""
    keys = ("title", "label", "placeholder", "value", "help", "dialog")
    return _norm(" ".join(str(el[k]) for el in table.elements.values() for k in keys if el.get(k))).casefold()


VALUE_ROLES = {"field", "combobox", "cell", "textfield", "textarea", "searchfield"}


def unmet(expect: Command, table: ElementTable) -> str | None:
    """P6: how the table differs from what the planner expected, "" when it
    shows what was expected, None when it cannot tell (which proves nothing)."""
    gone, el, text = expect.args["gone"], expect.args["element"], expect.args["text"]
    if el is None:
        found = _norm(text).casefold() in _shown(table)
        if gone:
            return "it is still shown" if found else None
        return "" if found else None if table.truncated else "no element shows it"

    def away(other: dict) -> int:
        return abs(other["x"] - el["x"]) + abs(other["y"] - el["y"])

    kind = (element_role(el), element_name(el))
    now = min(
        (o for o in table.elements.values() if (element_role(o), element_name(o)) == kind), key=away, default=None
    )
    if now is None and table.truncated:
        return None
    if gone:
        return "it is still there" if now is not None and away(now) <= 10 else ""
    if now is None:
        return "the element is not there any more"
    value, want = _norm(now.get("value", "")), _norm(text)
    if not value and element_role(now) not in VALUE_ROLES:
        return None
    if value == want or (len(value) >= 100 and want.startswith(value)):
        return ""
    return f"its value is {quote(value[:80])}"


def on_screen(quoted: str, table: ElementTable | None) -> bool:
    """G8: is the text the planner flagged as orders really on screen? True
    when the element table cannot rule it out."""
    if table is None or table.truncated or poor_table(table):
        return True

    return _norm(quoted).casefold()[:150] in _shown(table)


@dataclass
class BrainConfig:
    max_turns: int = 6
    max_seconds: float = 120.0
    max_tokens: int = 600
    frames_per_turn: int = 1
    app_response_timeout_s: float = 1.5
    dry_run: bool = True
    verify_done: bool = True
    done_threshold: float = 0.5
    early_done_threshold: float | None = None
    replan_check: bool | None = None
    replan_min_area: float = 0.02
    show_events: bool = True
    coordinate_space: str = "auto"
    language: str = ""
    guide: bool = False
    platform: str | None = None
    draw: bool = True
    draw_visible: bool = False
    careful: bool = False
    app_client: bool = False
    background: bool = False


GLOBAL_COMBOS = {
    "macos": [{"cmd", "space"}, {"cmd", "option", "space"}, {"cmd", "tab"}, {"cmd", "shift", "tab"}],
    "windows": [
        {"cmd"},
        {"cmd", "s"},
        {"cmd", "r"},
        {"cmd", "tab"},
        {"control", "escape"},
        {"option", "tab"},
        {"option", "shift", "tab"},
    ],
    "linux": [
        {"cmd"},
        {"cmd", "space"},
        {"cmd", "tab"},
        {"option", "tab"},
        {"option", "shift", "tab"},
        {"option", "f2"},
    ],
}


def global_shortcut(cmd: Command, platform: str | None = None) -> bool:
    """True for a `press` of a system-wide shortcut on this platform, such as
    cmd+space on macOS or win or alt+tab on Windows."""
    if cmd.verb != "press":
        return False
    keys = {k.removeprefix("right") if k.startswith("right") and k != "right" else k for k in cmd.args["keys"]}
    return keys in GLOBAL_COMBOS[resolve_platform(platform)]


def same_app(opened: str, front: str) -> bool:
    """Is `front` (the frontmost app's name) what `open "opened"` asked for?
    Loose: "Chrome" matches "Google Chrome"; a folder opens in Finder."""
    a = opened.strip().lower().removesuffix(".app").strip()
    b = front.strip().lower().removesuffix(".app").strip()
    return bool(a and b) and (a in b or b in a or b == "finder")


@dataclass
class RunResult:
    status: str
    summary: str = ""
    turns: int = 0
    commands: int = 0
    timings: list[ActionTiming] = field(default_factory=list)
    error: str | None = None
    verified_p: float | None = None
    failed_model: str = ""


class Printer:
    def __init__(self, clock: SessionClock, out: TextIO | None = None):
        self.clock = clock
        self.out = out or sys.stdout

    def __call__(self, msg: str) -> None:
        self.out.write(f"[{self.clock.now():7.3f}] {msg}\n")
        self.out.flush()

    def raw(self, msg: str) -> None:
        self.out.write(msg + "\n")
        self.out.flush()


def _mono_to_session(clock: SessionClock, mono: float | None) -> float | None:
    return None if mono is None else clock.from_mono(mono)


class FrameSource(Protocol):
    def latest(self, n: int = 1) -> list[Frame]: ...
    def newest(self) -> Frame | None: ...
    async def wait_first(self, timeout: float = 5) -> Frame | None: ...
    async def wait_change_after(self, t: float, timeout: float, client_t: float | None = None) -> Frame | None: ...


class CommandSink(Protocol):
    held: HeldState
    killswitch: KillSwitch

    async def execute(self, cmd: Command, frame: Frame | None) -> ExecResult: ...
    def release_all(self) -> list[OSEvent]: ...


class Brain:
    stops_on_refused_line = True

    def __init__(
        self,
        *,
        provider: Provider,
        decider: Decider | None,
        ring: FrameSource,
        executor: CommandSink,
        gate: SafetyGate,
        clock: SessionClock,
        telemetry: Telemetry | None = None,
        tasks: TaskStore | None = None,
        killswitch: KillSwitch | None = None,
        config: BrainConfig | None = None,
        printer: Printer | Callable[[str], None] | None = None,
        cursor: Callable[[], tuple[float, float]] | None = None,
        ax_chain: Callable[[float, float], list] | None = None,
        user_idle: Callable[[], float] | None = None,
        pointer=None,
        elements=None,
        app_notes=None,
    ):
        self.provider = provider
        self.app_notes = app_notes
        self.pointer = pointer
        self.elements = elements
        self.table = None
        self._pointer_at: tuple[int, int] | None = None
        self._focus: dict | None = None
        self._client_stale = False
        self._planned_held: set[str] = set()
        self._hold_points: dict[int, tuple[int, int] | None] = {}
        self._held_at: tuple[int, int] | None = None
        self._focus_moved_t = 0.0
        self._releasing = False
        self._moving_back = False
        self.decider = decider
        self.ring = ring
        self.space = coordinate_space(provider, (config or BrainConfig()).coordinate_space)
        self.executor = executor
        self.gate = gate
        self.clock = clock
        self.telemetry = telemetry
        self.tasks = tasks or TaskStore()
        self.note_task_id: int | None = None
        self.killswitch = killswitch or executor.killswitch
        self.cfg = config or BrainConfig()
        self.print = printer or Printer(clock)
        self.cursor = cursor
        self.ax_chain = ax_chain
        self.user_idle = user_idle
        self.confirmed: list[str] = []
        self.feedback: list[str] = []
        self.transcript: list[str] = []
        self.hints: list[str] = []
        self.private_hints: list[str] = []
        self.timings: list[ActionTiming] = []
        self.extra_images: list[Frame] = []
        self._look = False
        self.interrupted = asyncio.Event()
        self._took_over = False
        self._answering = False
        self._asked_t = float("inf")
        self._answered_t = float("-inf")
        self.takeovers = 0
        self.task_from_partial = False
        self._done_summary: str | None = None
        self._own_task: int | None = None
        self._suspicious: str | None = None
        self._failed_step = False
        self._expects: list[Command] = []
        self._proven = False
        self._did_more = False
        self._missed = False
        self._turn_ran: list[Command] = []
        self._before_delete: Frame | None = None
        # The list row the last action selected, and the deleted rows not yet seen to go.
        self._row: dict | None = None
        self._deleted: list[Deleted] = []
        self._turn_not_run: list[str] = []
        self._refusals: tuple[str, int] = ("", 0)
        self._unmoved: dict[str, int] = {}
        self._totals: dict[str, int] = {}
        self._typed: set[str] = set()
        self._last_dispatch_t: float | None = None
        self._last_posted_client_t: float | None = None
        self._last_mutating_cmd: Command | None = None
        self._changes_at_mutation: int | None = None
        self._seq_at_mutation: int | None = None
        self._watchers: list[asyncio.Task] = []
        self._hold: asyncio.Event | None = None
        self._turn_mutated = False
        self._model_failed = False
        self.last_point = None
        self._inspected = False
        self._showed = False
        self._refused_turn = False
        self._turn_strokes = 0
        self._stroke_points = 0
        self._stroke_capped = False
        self._opened: str | None = None
        self._opened_turn = 0
        self._opened_as: str | None = None
        self.said: list[str] = []
        self._turn_verbs: set[str] = set()
        self._turn_copied = False
        self._clipboard: int | None = None
        self.draw_budget = draw.DrawBudget()
        self._turn_actions: list[str] = []
        self._prev_actions: list[str] = []
        self._repeat_streak = 0
        self._repeat_blocked: list[str] = []

    def _log(self, type_: str, **fields) -> None:
        if self.telemetry:
            self.telemetry.event(type_, **fields)

    def _answers_prompt(self, keycode: int | None, at: float) -> bool:
        """Was a key pressed at `at` (time.monotonic, on the monitor's
        thread) part of the answer to a terminal confirmation? The loop may
        handle the key's callback long after it was pressed (it is busy
        posting a typed chunk), so the window is judged by when the key was
        pressed, never by when the loop got to it."""
        if self._answering:
            return True
        if at < self._asked_t:
            return False
        return at < self._answered_t or (keycode in RETURN_KEYCODES and at - self._answered_t < ANSWER_GRACE_S)

    def interrupt(self, reason: str = "user input", keycode: int | None = None, at: float | None = None) -> None:
        """Called from the input monitor (on the loop) when the user takes
        over. `at`: time.monotonic when the key was pressed (None: now)."""
        if reason == ANSWER_KEY and self._answers_prompt(keycode, time.monotonic() if at is None else at):
            self._log("interrupt_ignored", reason=reason)
            return
        if reason.startswith("user"):
            self.takeovers += 1
            self._took_over = True
        self.interrupted.set()
        self._log("interrupt", reason=reason)

    def add_utterance(self, text: str) -> None:
        """Final transcript. If the task started from a partial, upgrade it."""
        self.transcript.append(text)
        if self.task_from_partial and getattr(self, "task", None):
            self.task_from_partial = False
            if text.strip() != self.task.strip():
                self.feedback.append(f"The user finished speaking; full request: {text!r}")
                self.task = text

    def _cursor_px(self, frame: Frame) -> tuple[int, int] | None:
        if not self.cursor or frame.display is None:
            return None
        try:
            gx, gy = self.cursor()
        except Exception:
            return None
        return Mapping.for_frame(frame).to_shot(gx, gy)

    async def _decide(self, questions, *, text: str, images=()) -> list | None:
        if self.decider is None:
            return None
        t0 = time.perf_counter()
        try:
            answers = await asyncio.wait_for(self.decider.decide(questions, text=text, images=list(images)), 8.0)
        except Exception as exc:
            names = ",".join(q.name for q in questions)
            self.print(f"decide {names} failed: {type(exc).__name__}: {error_text(exc, 120)}")
            self._log("decision_error", questions=[q.name for q in questions], error=error_text(exc, 300))
            return None
        ms = (time.perf_counter() - t0) * 1000
        self._log(
            "decision",
            backend=getattr(self.decider, "name", ""),
            ms=round(ms, 1),
            answers=[{k: v for k, v in a.__dict__.items() if v is not None} for a in answers],
        )
        return answers

    async def ground_target(self, utterance: str, frame: Frame) -> None:
        """Resolve 'this/that' to an AX element near the cursor via `target`."""
        if not DEICTIC.search(utterance) or not self.ax_chain or not self.cursor or frame.display is None:
            return
        try:
            gx, gy = self.cursor()
            chain = self.ax_chain(gx, gy)
        except Exception:
            return
        labels, seen = [], set()
        for el in chain:
            lbl = el.label()
            if lbl not in seen:
                seen.add(lbl)
                labels.append((lbl, el))
        if len(labels) < 2:
            if labels:
                self.hints.append(f"Element under the cursor: {labels[0][0]}")
            return
        answers = await self._decide(
            [dq.target([l for l, _ in labels])], text=f"User said: {utterance}", images=[frame]
        )
        if not answers or answers[0].choice is None:
            return
        el = dict(labels)[answers[0].choice]
        m = Mapping.for_frame(frame)
        center = m.to_shot(el.x + el.w / 2, el.y + el.h / 2) if el.w else None
        if center and self.space == NORM1000:
            center = (round(center[0] * 1000 / frame.width), round(center[1] * 1000 / frame.height))
        where = f" at {center[0]} {center[1]}" if center else ""
        self.hints.append(f"User most likely means: {answers[0].choice}{where}")
        self.print(f"target -> {answers[0].choice}{where}")

    def refuses(self, cmd: Command) -> bool:
        """Guide mode never acts: True for every line it does not allow.
        Background mode: True for global shortcuts and the rest of their turn,
        but never for the move back and release that let go of the mouse."""
        if (
            self.cfg.background
            and not self._releasing
            and (self._refused_turn or global_shortcut(cmd, self.cfg.platform))
        ):
            return True
        return self.cfg.guide and cmd.verb not in GUIDE_VERBS

    def _foreign_paste(self, cmd: Command) -> bool:
        """A paste of what the user had copied before the task: private, and
        never what this task put there. Their own words can ask for it."""
        keys = set(cmd.args["keys"]) if cmd.verb == "press" else set()
        if "control" in keys and keys & {"c", "x"}:
            self._turn_copied = True
        if not {"control", "v"} <= keys:
            return False
        return (
            not self._turn_copied
            and self._clipboard is not None
            and clipboard_seq() == self._clipboard
            and not CLIPBOARD_ASKED.search(self.task or "")
        )

    def _not_run(self, cmd: Command) -> None:
        """A line that did not run (refused, skipped, denied or failed) was
        planned at stream time as if it would: drop the focus it planned."""
        self._turn_not_run.append("type [redacted]" if cmd.verb in ("type", "el_type") else cmd.as_written)
        if moves_focus(cmd):
            self._focus = None

    def _refuse(self, cmd: Command, timing: ActionTiming, assessment: asyncio.Task | None) -> None:
        self._not_run(cmd)
        if assessment is not None:
            assessment.cancel()
        timing.dispatched_t = self.clock.now()
        timing.extra["verdict"] = "deny"
        if not self.cfg.guide:
            if self._refused_turn:
                self.confirmed.append(f"{cmd.as_written} (skipped: an earlier line was refused)")
            else:
                self._refused_turn = True
                self.confirmed.append(f"{cmd.as_written} (refused: background mode)")
                can_open = self.cfg.app_client and resolve_platform(self.cfg.platform) in ("macos", "windows")
                how = (
                    'To launch or switch to an app write open "App Name".'
                    if can_open
                    else "Work inside the app you are given, or click inside one of its windows."
                )
                self.feedback.append(
                    f"{cmd.as_written} refused: in Background mode keys reach only the app in front, so system "
                    f"shortcuts (app search, the app switcher) do nothing. {how} The rest of that turn was skipped."
                )
                self.print(f"  REFUSED {cmd.raw}: background mode")
                self._log("background_refused", line=cmd.raw)
            self._finish_timing(timing)
            return
        self.confirmed.append(f"{cmd.as_written} (refused: guide mode never acts)")
        self.feedback.append(
            f"{cmd.as_written} refused: Guide mode never acts. Show it with point, circle or arrow "
            "and let the user do it."
        )
        self.print(f"  REFUSED {cmd.raw}: guide mode")
        self._log("guide_refused", line=cmd.raw)
        self._finish_timing(timing)

    def refuses_draw(self, cmd: Command, timing: ActionTiming, assessment: asyncio.Task | None) -> bool:
        """Check a draw line once (capability and limits). True: refused here,
        with feedback for the model; the run goes on (a drawing is not an action)."""
        if cmd.verb not in draw.ALL_DRAW_VERBS:
            return False
        timing.extra["draw_checked"] = True
        why = self._draw_refusal(cmd)
        if why is None:
            return False
        if assessment is not None:
            assessment.cancel()
        timing.dispatched_t = self.clock.now()
        timing.extra["verdict"] = "deny"
        timing.extra["soft"] = True
        self.confirmed.append(f"{cmd.as_written} (not drawn: {why})")
        self.feedback.append(f"{cmd.as_written} not drawn: {why}")
        self.print(f"  NOT DRAWN {cmd.raw}: {why}")
        self._log("draw_refused", line=cmd.raw, reason=why)
        self._finish_timing(timing)
        return True

    def skips_past_stroke_limit(self, cmd: Command, timing: ActionTiming, assessment: asyncio.Task | None) -> bool:
        """Count a line against this turn's mouse-drawing limits, once, in
        command order. True: it went past a limit, or an earlier line did, so
        it is skipped. A drawing is otherwise bounded only by the model's
        reply, and the prompt's limit is only text. Not a denial: the run goes
        on, and the model finishes the drawing on the next turn."""
        timing.extra["stroke_checked"] = True
        why = self._stroke_limit(cmd)
        if why is None:
            return False
        first = not self._stroke_capped
        self._stroke_capped = True
        self._not_run(cmd)
        if assessment is not None:
            assessment.cancel()
        if cmd.verb == "hold" and cmd.args.get("key") == "mouse":
            self._hold_points.pop(id(cmd), None)
            self._planned_held.discard("mouse")
        timing.dispatched_t = self.clock.now()
        timing.extra["verdict"] = "deny"
        timing.extra["soft"] = True
        timing.extra["stroke_limit"] = True
        self.confirmed.append(f"{cmd.as_written} (skipped: {why})")
        if first:
            self.feedback.append(
                f"{cmd.as_written} and the rest of that turn were skipped: {why}. One turn draws at most "
                f"{MAX_STROKES_PER_TURN} strokes and {MAX_STROKE_POINTS} move points in one stroke; "
                "look at the new screenshot and draw the rest now."
            )
            self.print(f"  SKIPPED {cmd.raw}: {why}")
            self._log("stroke_limit", line=cmd.raw, reason=why)
        self._finish_timing(timing)
        return True

    def _stroke_limit(self, cmd: Command) -> str | None:
        """Why a line may not run under this turn's drawing limits, or None.
        Counts strokes (`drag`, `hold mouse`) and moves while the button is
        held. Once a line went past, every later line of the turn is skipped,
        except a release: letting go of what is held always runs."""
        held = self._held_at is not None or self.gate.mouse_held()
        if self._stroke_capped:
            if cmd.verb == "release" and (cmd.args.get("key") != "mouse" or held):
                return None
            return "an earlier line went past the drawing limit"
        if cmd.verb == "drag" or (cmd.verb == "hold" and cmd.args.get("key") == "mouse"):
            if self._turn_strokes >= MAX_STROKES_PER_TURN:
                return f"more than {MAX_STROKES_PER_TURN} strokes in one turn"
            self._turn_strokes += 1
            if cmd.verb == "hold":
                self._stroke_points = 0
        elif cmd.verb == "move" and held:
            if self._stroke_points >= MAX_STROKE_POINTS:
                return f"more than {MAX_STROKE_POINTS} move points in one stroke"
            self._stroke_points += 1
        return None

    def _draw_refusal(self, cmd: Command) -> str | None:
        """Why a draw line may not go out (capability, limits), or None."""
        if not self.cfg.draw and not draw.is_legacy(cmd):
            return (
                "this client cannot draw that; use say, point, or plain circle, arrow and highlight "
                "lines without labels, ids or options"
            )
        return self.draw_budget.check(cmd, self.clock.now())

    def draw_event(self, kind: str, ids: list[str] | None = None, by: str = "user") -> None:
        """The client reported something about the drawings (`draw.event`)."""
        if kind == "cleared":
            self.draw_budget.cleared()
        elif kind == "dismissed":
            self.draw_budget.dismissed(ids or [])
        line = draw.feedback_line(kind, ids, by)
        if line not in self.feedback:
            self.feedback.append(line)

    def _hit(self, x: int, y: int) -> dict | None:
        """The smallest element of this turn's table under a point, or None."""
        table = self.table
        if table is None:
            return None
        hits = [
            (el["w"] * el["h"], n, el)
            for n, el in table.elements.items()
            if el["x"] <= x < el["x"] + el["w"] and el["y"] <= y < el["y"] + el["h"]
        ]
        return min(hits, key=lambda h: (h[0], h[1]))[2] if hits else None

    def _under(self, cmd: Command) -> str:
        """For a pixel click, the smallest element of this turn's table under
        the point (`button "Delete selected"`); "" when there is no table, no
        element there, or the command is not a click."""
        if cmd.verb not in ("click", "double") or "x" not in cmd.args:
            return ""
        el = self._hit(cmd.args["x"], cmd.args["y"])
        return element_describe(el) if el else ""

    def client_focus(self) -> dict | None:
        """The element with keyboard focus as the client last reported it
        (client.state `ax_focus`), as an element dict; None here."""
        return None

    def _note_focus_moved(self) -> None:
        """A line that may have moved keyboard focus just ran: older focus
        reports from the client no longer count."""
        self._focus_moved_t = time.monotonic()

    def _focused(self) -> list[dict]:
        """What Space or Return would press: the brain's planned focus and,
        unless a line planned since may have moved focus, the client's report
        when it is newer than the last line that did. Both are checked: a
        fresh report of button "Delete selected" asks even when an earlier
        turn planned focus on a text field. [] when neither can be named
        (the gate then asks)."""
        out = [self._focus] if self._focus is not None else []
        if not self._client_stale and (f := self.client_focus()):
            out.append(f)
        return out

    def _plan(self, cmd: Command) -> dict:
        """What the safety gate needs about where a line lands, as
        `gate.assess` keywords. Call once per command in command order: it
        also advances the planned pointer, keyboard focus and held keys,
        which streamed lines are assessed against before the earlier lines
        have run.

        targets:
        - click / double: the element under the point; drag: under the drop.
        - hold mouse / release mouse: the element under the pointer (the last
          point a line moved it to), since a button fires where it is
          released.
        - press or hold of Space or Return, and typing a space or line break:
          the focused element (`_focused`).
        held: keys a `hold` line before this one keeps down, so `hold cmd`
        then `press return` is checked as Cmd+Return."""
        v, a = cmd.verb, cmd.args
        held = frozenset(self._planned_held)
        out: list[dict | None] = []
        focus_key = (v == "press" and bool(set(a["keys"]) & FOCUS_KEYS)) or (v == "hold" and a.get("key") in FOCUS_KEYS)
        if v in ("click", "double") and "x" in a:
            out.append(self._hit(a["x"], a["y"]))
        elif v == "drag":
            out.append(self._hit(a["x2"], a["y2"]))
        elif (
            v in ("hold", "release")
            and (a.get("key") == "mouse" or (a.get("key") == "all" and "mouse" in self._planned_held))
            and self._pointer_at is not None
        ):
            out.append(self._hit(*self._pointer_at))
        elif focus_key or (v == "type" and any(c in a["text"] for c in " \n\r")) or (
            v == "press" and mnemonic(set(a["keys"]) | held)
        ):
            out += self._focused()
        targets = [e for e in out if e]
        if v in ("move", "click", "double", "scroll") and "x" in a:
            self._pointer_at = (a["x"], a["y"])
        elif v == "drag":
            self._pointer_at = (a["x2"], a["y2"])
        if v == "hold" and a.get("key") == "mouse":
            self._hold_points[id(cmd)] = self._pointer_at
            self._planned_held.add("mouse")
        elif v == "hold":
            self._planned_held.add(a["key"])
        elif v == "release" and a.get("key") == "all":
            self._planned_held.clear()
        elif v == "release":
            self._planned_held.discard(a["key"])
        if moves_focus(cmd):
            self._client_stale = True
            if v in ("el_type", "type") and leaves_field_at(a["text"]) >= 0:
                self._focus = None
            elif v in ("el_focus", "el_type"):
                self._focus = a.get("element")
            elif v == "type":
                pass
            elif v in ("el_press", "click", "double") or focus_key:
                el = a.get("element") if v == "el_press" else (targets[0] if targets else None)
                self._focus = el if el and el.get("role") in TEXT_ROLES else None
            else:
                self._focus = None
        plan = {"targets": targets, "held": held}
        if v in ("type", "el_type") and has_line_break(a["text"]):
            plan["app"] = self.notes_app()
        return plan

    async def _let_go_before_exit(self, why: str) -> None:
        """A run is ending (done, early done, max turns, timeout, an
        interrupt, an error or a cancel) with the mouse button still down.
        Letting go where the pointer is would fire the control under it: move
        back to where the button went down and let go there first, even after
        a stop. Best effort: if the move does not run, the button stays down."""
        if self._held_at is None:
            return
        frame = self.ring.newest()
        release = parse_line("release mouse")
        if frame is None or not isinstance(release, Command):
            return
        now = self.clock.now()
        timing = ActionTiming(0, 0, f"release mouse  [{why}]", frame.t, now, now, now, now)
        self._releasing = True
        try:
            await self._release_where_pressed(release, timing, frame)
        finally:
            self._releasing = False

    async def _let_go_bounded(self, why: str) -> None:
        """`_let_go_before_exit` within LET_GO_TIMEOUT_S, for a run or a
        batch that is ending on an error, a cancel or a closed connection.
        When the move back stalls (a slow client), the release still goes
        out after it: the client runs lines in order, so it lets go where the
        move left the pointer, not over the control the drag ended on."""
        try:
            await asyncio.wait_for(self._let_go_before_exit(why), LET_GO_TIMEOUT_S)
        except BaseException:
            pass
        if self._moving_back:
            self._moving_back = False
            try:
                await asyncio.wait_for(self._release_after_stalled_move(), 1)
            except BaseException:
                pass

    async def _release_after_stalled_move(self) -> None:
        """Send `release mouse` without waiting for it to run. Commands run
        in this process here, so a move back cannot stall: nothing to do."""

    async def _release_where_pressed(self, release: Command, timing: ActionTiming, frame: Frame) -> None:
        """A refused `release mouse` still leaves the button down, and letting
        go where the pointer is (Stop and Esc twice release every held
        button) would fire the control under it. Move back to where the
        button went down and let go there, only once the move ran: dragging
        off a control before letting go cancels it. Both lines skip the gate:
        they undo a press the gate allowed."""
        at, self._held_at = self._held_at, None
        if at is None:
            return
        back = parse_line(f"move {at[0]} {at[1]}", width=frame.width, height=frame.height)
        if not isinstance(back, Command):
            return
        self._pointer_at = at
        for c in (back, release):
            done = asyncio.get_running_loop().create_future()
            done.set_result(Verdict("allow", "release where pressed (the release was refused)"))
            now = self.clock.now()
            t = ActionTiming(
                timing.turn, timing.index, f"{c.raw}  [release where pressed]", timing.frame_t, now, now, now, now
            )
            self._moving_back = c is back
            await self._dispatch(c, t, frame, done)
            self._moving_back = False
            ran = (
                self.timings
                and self.timings[-1] is t
                and t.extra.get("verdict") == "allow"
                and not t.extra.get("error")
            )
            if not ran:
                self.print(f"  {c.raw} did not run: held input is let go where the button went down")
                return

    def _snap(self, cmd: Command) -> Command:
        """`point X Y` on an element of this turn's table becomes `point #N`:
        the client then flies to the element's exact frame (re-read when it
        runs) instead of the model's pixel guess. The smallest element under
        the point wins; with none, the pixel point stays."""
        table = self.table
        if table is None or cmd.verb != "point_at":
            return cmd
        x, y = cmd.args["x"], cmd.args["y"]
        hits = [
            (el["w"] * el["h"], n, el)
            for n, el in table.elements.items()
            if el["x"] <= x < el["x"] + el["w"] and el["y"] <= y < el["y"] + el["h"]
        ]
        if not hits:
            return cmd
        _, n, el = min(hits, key=lambda h: (h[0], h[1]))
        label = cmd.args.get("label") or element_name(el)[:MAX_LABEL_CHARS]
        line = f"point #{n}" + (f" {quote(cmd.args['label'])}" if cmd.args.get("label") else "")
        return Command(
            "el_point",
            {"el": n, "element": el, "table": table.table, "label": label},
            line,
            cmd.index,
            source=cmd.as_written,
        )

    def _stopping(self) -> bool:
        """The kill switch or an interrupt is set, outside the move back and
        release that let go of a held mouse button (those run after a stop)."""
        return (self.killswitch.stopped or self.interrupted.is_set()) and not self._releasing

    def _skip_stopped(self, cmd: Command, timing: ActionTiming, held: set[str] | None = None) -> None:
        """The run stopped while this line waited for the gate (the decider,
        or the user's answer): it is not sent. Not a failure or a denial, so
        an interrupt stays an interrupt and does not become a stop. `held` is
        the gate's held keys before this line's finalize."""
        timing.dispatched_t = self.clock.now()
        timing.extra["skipped"] = "interrupted"
        if held is not None and held != self.gate.held:
            self.gate.held.clear()
            self.gate.held.update(held)
        if cmd.verb in MUTATING and self._turn_actions and self._turn_actions[-1] == cmd.as_written:
            self._turn_actions.pop()
        if cmd.verb in draw.ALL_DRAW_VERBS:
            self.draw_budget.release(cmd)
        if cmd.verb == "hold" and cmd.args.get("key") == "mouse":
            self._planned_held.discard("mouse")
        self._not_run(cmd)
        self.confirmed.append(f"{cmd.as_written} (skipped: interrupted)")
        self.print(f"  SKIPPED {cmd.raw}: stopped before it was sent")
        self._log("stop_skipped", line=cmd.raw)
        self._finish_timing(timing)

    async def _finalize(self, cmd: Command, assessed: Verdict) -> Verdict:
        """gate.finalize. In the CLI the user answers a confirmation at the
        terminal, and the input monitor sees those keys: while the prompt is
        open they are the answer, not a takeover (`interrupt`)."""
        confirm = self.gate.confirm
        if confirm is None or self.cfg.app_client:
            return await self.gate.finalize(cmd, assessed)

        async def answered(c: Command, v: Verdict) -> bool:
            self._answering = True
            self._asked_t = time.monotonic()
            try:
                return await confirm(c, v)
            finally:
                self._answering = False
                self._answered_t = time.monotonic()

        self.gate.confirm = answered
        try:
            return await self.gate.finalize(cmd, assessed)
        finally:
            self.gate.confirm = confirm

    async def _dispatch(
        self,
        cmd: Command,
        timing: ActionTiming,
        frame: Frame,
        assessment: asyncio.Task | None = None,
        plan: dict | None = None,
    ) -> None:
        """Gate and run one line. `plan` is the `_plan(cmd)` the caller made
        for `assessment`; a fast line checked again gets the same keywords."""
        if self._stopping():
            self._not_run(cmd)
            self.confirmed.append(f"{cmd.as_written} (skipped: interrupted)")
            if assessment is not None:
                assessment.cancel()
            return
        self._turn_verbs.add(cmd.verb)
        if self.refuses(cmd):
            self._refuse(cmd, timing, assessment)
            return
        if self._foreign_paste(cmd):
            self._not_run(cmd)
            if assessment is not None:
                assessment.cancel()
            await self.gate.finalize(cmd, Verdict("deny", "nothing was copied in this task"))
            timing.dispatched_t = self.clock.now()
            timing.extra["verdict"] = "deny"
            self.confirmed.append(f"{cmd.as_written} (refused: nothing was copied in this task)")
            self.feedback.append(
                f"{cmd.as_written} refused: nothing was copied in this task, so the clipboard holds the user's own. "
                "Type the text instead."
            )
            self.print(f"  REFUSED {cmd.raw}: the clipboard is the user's")
            self._log("paste_refused", line=cmd.raw)
            self._finish_timing(timing)
            return
        if "draw_checked" not in timing.extra and self.refuses_draw(cmd, timing, assessment):
            return
        if "stroke_checked" not in timing.extra and self.skips_past_stroke_limit(cmd, timing, assessment):
            return
        if cmd.verb in MUTATING and self._repeats(cmd):
            self._not_run(cmd)
            if assessment is not None:
                assessment.cancel()
            await self.gate.finalize(cmd, Verdict("deny", "repeated action"))
            timing.dispatched_t = self.clock.now()
            timing.extra["verdict"] = "deny"
            timing.extra["repeat_skipped"] = True
            self._repeat_blocked.append("type [redacted]" if cmd.verb in ("type", "el_type") else cmd.as_written)
            self.confirmed.append(f"{cmd.as_written} (skipped: the same action already ran in the last two turns)")
            self.print(f"  SKIPPED {cmd.raw}: repeated")
            self._log("repeat_skipped", line=cmd.raw)
            self._finish_timing(timing)
            return
        self._showed = True
        if cmd.verb == "inspect":
            self._inspected = True
        cmd = self._snap(cmd)
        if cmd.verb == "point":
            if assessment is not None:
                assessment.cancel()
            await self._point(cmd, timing, frame)
            return
        note_task_id: int | None = None
        if cmd.verb == "note":
            if self.note_task_id is not None:
                note_task_id = self.note_task_id
            else:
                active = self.tasks.active()
                note_task_id = active.id if active else None
        if cmd.verb == "task":
            self._task_cmd(cmd)
        elif cmd.verb == "say":
            self.print(f'say: "{cmd.args["text"]}"')
            self.said.append(cmd.args["text"])
        elif cmd.verb in ("answer", "el_answer"):
            self.print(f"answer: {len(cmd.args['text'])} chars")
            self.said.append(cmd.args["text"])
        elif cmd.verb == "inspect":
            newest = self.ring.newest()
            same = newest is not None and (newest.width, newest.height) == (frame.width, frame.height)
            self._inspect(cmd, newest if same else frame)
        elif cmd.verb == "done":
            self._done_summary = cmd.args["text"] or "done"

        if assessment is None:
            context = f"Task: {self.task}\nRecent: {'; '.join(self.confirmed[-4:])}"
            plan = self._plan(cmd)
            assessment = asyncio.ensure_future(self.gate.assess(cmd, frame, context, **plan))
        mouse = cmd.verb in ("hold", "release") and cmd.args.get("key") == "mouse"
        hold_at = self._hold_points.pop(id(cmd), None) if mouse and cmd.verb == "hold" else None
        held = set(self.gate.held)
        if mouse and cmd.verb == "hold" and hold_at is None:
            assessment.cancel()
            verdict = Verdict("deny", "hold mouse needs a move or click first, so a refused release can let go safely")
            self.feedback.append(
                f"{cmd.as_written} refused: move the pointer to the start point first (move X Y), then hold mouse."
            )
        else:
            verdict = await self._with_focus(cmd, frame, await assessment, plan)
            if self._look_first(cmd, verdict, timing):
                return
            verdict = await self._finalize(cmd, verdict)
        timing.extra["verdict"] = verdict.action
        if verdict.action != "allow":
            timing.extra["reason"] = verdict.reason
        if verdict.fast:
            timing.extra["risk_backend"] = verdict.backend
        if verdict.risk is not None:
            timing.extra["risk"] = round(verdict.risk, 3)
            timing.extra["risk_ms"] = round(verdict.decision_ms or 0, 1)
            timing.extra["risk_backend"] = verdict.backend
        if verdict.action == "deny":
            if cmd.verb in draw.ALL_DRAW_VERBS:
                self.draw_budget.release(cmd)
            timing.dispatched_t = self.clock.now()
            self.confirmed.append(f"{cmd.as_written} (denied: {verdict.reason})")
            self.print(f"  DENIED {cmd.raw}: {verdict.reason}")
            self._finish_timing(timing)
            lets_go = cmd.verb == "release" and (
                cmd.args.get("key") == "mouse" or (cmd.args.get("key") == "all" and self._held_at is not None)
            )
            if lets_go:
                await self._release_where_pressed(cmd, timing, frame)
            elif mouse and cmd.verb == "hold":
                self._planned_held.discard("mouse")
            self._not_run(cmd)
            self._stop_on_refused(cmd, f"{cmd.verb} denied")
            return
        if self._stopping():
            self._skip_stopped(cmd, timing, held)
            return
        changes0 = getattr(self.ring, "changes", None)
        seq0 = getattr(self.ring, "seq", None)
        res = await self.executor.execute(
            replace(cmd, args={**cmd.args, "ax_only": True}) if verdict.fast else cmd, frame
        )
        if res.error == STOPPED_BEFORE_SEND:
            self._skip_stopped(cmd, timing, held)
            return
        if verdict.fast and res.error and res.error.startswith(AX_FOCUS_FAILED):
            self.print(f"  {cmd.raw}: AX focus failed, checking it the normal way")
            self._log("fast_path_fallback", line=cmd.raw)
            context = f"Task: {self.task}\nRecent: {'; '.join(self.confirmed[-4:])}"
            again = await self.gate.assess(cmd, frame, context, allow_fast=False, **(plan or {}))
            verdict = await self._finalize(cmd, again)
            timing.extra["verdict"] = verdict.action
            timing.extra["risk_backend"] = verdict.backend
            if verdict.risk is not None:
                timing.extra["risk"] = round(verdict.risk, 3)
            if verdict.action == "deny":
                res = ExecResult(cmd, error=f"denied: {verdict.reason}")
            elif self._stopping():
                self._skip_stopped(cmd, timing, held)
                return
            else:
                res = await self.executor.execute(cmd, frame)
                if res.error == STOPPED_BEFORE_SEND:
                    self._skip_stopped(cmd, timing, held)
                    return
        timing.dispatched_t = res.posted_t if res.posted_t is not None else self.clock.now()
        if moves_focus(cmd):
            self._note_focus_moved()
        if mouse and res.error is None:
            self._held_at = hold_at if cmd.verb == "hold" else None
        elif cmd.verb == "release" and cmd.args.get("key") == "all" and res.error is None:
            self._held_at = None
        if cmd.verb in MUTATING:
            self._turn_ran.append(cmd)
            self._last_dispatch_t = timing.dispatched_t
            self._last_posted_client_t = res.posted_client_t
            if res.error is None:
                if self._before_delete is None and deletes(cmd):
                    self._before_delete = frame
                if deletes(cmd) and self._row and self.table:
                    self._deleted.append(Deleted(self._row, self.table))
                el = command_element(cmd) if cmd.verb == "el_focus" else None
                self._row = el if el and element_role(el) == "row" and element_name(el) else None
                self._last_mutating_cmd, self._changes_at_mutation = cmd, changes0
                self._seq_at_mutation = seq0
        status = "ok" if res.error is None else f"error: {res.error}"
        if self.cfg.dry_run and res.events:
            status = "ok, simulated"
        if verdict.action == "confirm":
            status += ", would ask user" if self.cfg.dry_run else ""
        # Named, because an id means nothing once the list changed: the finish check must know what #7 was.
        what = element_text(cmd)
        self.confirmed.append(f"{cmd.as_written}{f' [{what}]' if what else ''} ({status})")
        self._report(cmd, res.events, verdict, timing)
        if cmd.verb == "note" and res.error is None:
            self.tasks.note_for(note_task_id, cmd.args["text"])
        if cmd.verb == "open" and res.error is None:
            name = cmd.args["text"].strip()
            self._opened = None if SCHEME.match(name) or FOLDER_PATH.match(name) else cmd.args["text"]
            self._opened_as, self._opened_turn = res.front, timing.turn
        elif cmd.verb in MUTATING and res.error is None:
            self._did_more = True
        if res.error:
            timing.extra["error"] = res.error
            self._not_run(cmd)
            if cmd.verb in draw.ALL_DRAW_VERBS:
                self.draw_budget.release(cmd)
            self.feedback.append(f"{cmd.as_written} failed: {res.error}")
            self._failed_step = True
            self._stop_on_refused(cmd, f"{cmd.verb} failed: {res.error}")
        self._finish_timing(timing)

    async def _with_focus(self, cmd: Command, frame: Frame, verdict: Verdict, plan: dict | None) -> Verdict:
        """A line judged before the lines ahead of it ran could not know where
        its Return lands. They have run now: wait for the client to say what
        has the focus, then judge the line on that. No report: as it was."""
        if verdict.reason not in (UNKNOWN_FOCUS, MULTILINE) or not self._turn_ran or self.cfg.dry_run:
            return verdict
        end = time.monotonic() + FOCUS_WAIT_S
        while (focus := self.client_focus()) is None:
            if time.monotonic() > end or self._stopping():
                return verdict
            await asyncio.sleep(0.05)
        context = f"Task: {self.task}\nRecent: {'; '.join(self.confirmed[-4:])}"
        again = {**(plan or {}), "targets": [focus]}
        if "app" in again:
            again["app"] = self.frontmost_app()
        self._log("focus_seen", line=cmd.raw[:80], role=focus.get("role"), title=str(focus.get("title"))[:80])
        return await self.gate.assess(cmd, frame, context, **again)

    def _return_after_typing(self, cmd: Command, verdict: Verdict) -> bool:
        """A Return that would ask, right after typing in the same turn: often only meant to leave the field."""
        ran = [c for c in self._turn_ran if c.verb not in ("wait", "label", "say", "expect")]
        return (
            verdict.action == "confirm"
            and verdict.risk is not None and verdict.reason != UNKNOWN_FOCUS
            and cmd.verb == "press"
            and cmd.args["keys"] == ["return"]
            and bool(ran)
            and ran[-1].verb in ("type", "el_type")
        )

    def _look_first(self, cmd: Command, verdict: Verdict, timing: ActionTiming) -> bool:
        """Return or Space after a shortcut, a pressed button or `open` in the same turn (a Save
        dialog just opened): the next turn's screen says what has it, so look before
        asking the user. As the first line of a turn it asks as usual."""
        opened = any(
            c.verb in ("open", "el_press") or c.verb == "press" and len(c.args["keys"]) > 1 and MODIFIER_KEYS & set(c.args["keys"])
            for c in self._turn_ran
        )
        unheard = verdict.reason == MULTILINE and bool(self._turn_ran) and self.elements is not None and self.client_focus() is None
        focus = self.client_focus() or {}
        if self.cfg.dry_run or self.cfg.guide:
            return False
        if self._return_after_typing(cmd, verdict):
            why = (
                f"{cmd.as_written} has not run: Return here may send or submit. To accept what you typed or go to the "
                f"next field, use press tab and end the turn there, since the focus can stay in the same field. If the task asks "
                f"to send or submit now, write {cmd.as_written} as your first line. The lines before it did run, do not repeat them."
            )
        elif (
            cmd.verb == "type"
            and any(c.isalpha() for c in cmd.args["text"])
            and focus.get("role") in NO_TEXT_ROLES
        ):
            why = (
                f"{cmd.as_written} has not run: the keyboard is on the {focus['role']} {quote(str(focus.get('title'))[:60])}, "
                "which takes no text. Text typed just before may have gone there too: check each field on the screen, "
                "then type into the field itself."
            )
        elif verdict.reason in (UNKNOWN_FOCUS, MULTILINE) and (opened or unheard):
            why = (
                f"{cmd.as_written} has not run yet: the lines before it moved the focus, so check the screen first. Those "
                f"lines did run, do not repeat them. If the right control has the focus, write {cmd.as_written} as your "
                "first line; a button in the list is better pressed with press #N."
            )
        elif verdict.reason == MULTILINE and cmd.verb in TEXT_VERBS:
            why = (
                f"{cmd.as_written} has not run: each line break in it presses Return, which sends or submits in some "
                "apps. Type the first line, then press return as its own line, then type the next line."
            )
        else:
            return False
        timing.dispatched_t = self.clock.now()
        timing.extra["verdict"], timing.extra["reason"] = "look first", verdict.reason
        self.confirmed.append(f"{cmd.as_written} (not run yet)")
        self.feedback.append(why)
        self._not_run(cmd)
        self._finish_timing(timing)
        self.interrupt("look first")
        return True

    def _stop_on_refused(self, cmd: Command, why: str) -> None:
        if self.stops_on_refused_line and (cmd.verb in MUTATING or cmd.verb == "release"):
            self.killswitch.trigger(why)

    async def _point(self, cmd: Command, timing: ActionTiming, frame: Frame) -> None:
        """Hand one instruction to the pointer lane; gate and run each line it returns."""
        timing.extra["verdict"] = "allow"
        if self.pointer is None:
            timing.dispatched_t = self.clock.now()
            timing.extra["error"] = "no_pointer"
            self.confirmed.append(f"{cmd.raw} (error: no pointer lane)")
            self.feedback.append(
                "point is unavailable here: it needs OPENDIVE_POINTER and a client with a target app. "
                "Use click/move/scroll lines instead."
            )
            self._finish_timing(timing)
            return
        sub_index = 0

        async def dispatch(line: str) -> bool:
            nonlocal sub_index
            if self.killswitch.stopped or self.interrupted.is_set():
                return False
            f = self.ring.newest() or frame
            sub = parse_line(line, width=f.width, height=f.height)
            if not isinstance(sub, Command) or sub.verb == "point":
                return False
            sub_index += 1
            now = self.clock.now()
            t = ActionTiming(timing.turn, timing.index, f"{line}  [point {sub_index}]", f.t, now, now, now, now)
            self.print(f"  point -> {line}")
            try:
                await self._dispatch(sub, t, f)
            except Exception:
                if self.stops_on_refused_line:
                    self.killswitch.trigger(f"{line} inside {cmd.raw} failed with an error")
                raise
            last = self.timings[-1] if self.timings else None
            ok = last is t and t.extra.get("verdict") != "deny" and not t.extra.get("error")
            if not ok and self.stops_on_refused_line:
                self.killswitch.trigger(f"{line} inside {cmd.raw} was denied or failed")
            return ok

        instruction = cmd.args["text"]
        self.print(f"point: {instruction!r} -> {self.pointer.name}")
        result = await self.pointer.point(
            instruction,
            frames=self.ring,
            dispatch=dispatch,
            should_stop=lambda: self.killswitch.stopped or self.interrupted.is_set(),
            stop_after_press=self.cfg.dry_run,
        )
        timing.dispatched_t = self.clock.now()
        summary = result.summary()
        self.print(f"  {summary}")
        self.confirmed.append(f"{cmd.raw} ({summary})")
        if result.status not in ("done", "pressed"):
            self.feedback.append(f"{cmd.raw} ended: {result.status} {result.detail}".strip())
        if result.status in ("error", "stopped"):
            timing.extra["error"] = f"point_{result.status}"
        self._log(
            "point",
            instruction=instruction,
            status=result.status,
            detail=result.detail,
            steps=result.steps,
            step_ms=[round(v, 1) for v in result.step_ms],
            inference_ms=[round(v, 1) for v in result.inference_ms],
            setup_ms=round(result.setup_ms, 1),
            first_press_ms=result.first_press_ms,
            lines=result.lines,
        )
        self.last_point = result
        self._finish_timing(timing)

    def _report(self, cmd: Command, events: list[OSEvent], verdict: Verdict, timing: ActionTiming) -> None:
        gate = verdict.action
        if verdict.risk is not None:
            gate += f" risk={verdict.risk:.2f} ({verdict.backend}, {verdict.decision_ms:.0f} ms)"
        if verdict.fast or verdict.action == "confirm":
            gate += f" [{verdict.reason}]"
        evs = " ".join(e.describe() for e in events if e.kind != "sleep")
        if self.cfg.show_events and evs:
            prefix = "would post" if self.cfg.dry_run else "posted"
            self.print(f"  {prefix}: {evs}")
        self.print(f"  gate: {gate} | {timing.format()}")

    def _finish_timing(self, timing: ActionTiming) -> None:
        self.timings.append(timing)

    def _task_cmd(self, cmd: Command) -> None:
        op = cmd.args["op"]
        if op == "add":
            t = self.tasks.add(cmd.args["text"])
            if self.note_task_id is not None and t.status == "active":
                self.note_task_id = t.id
            self.feedback.append(f"task #{t.id} added ({t.status})")
        elif op == "activate":
            ok = self.tasks.activate(cmd.args["id"])
            if self.note_task_id is not None and ok:
                self.note_task_id = ok.id
            self.feedback.append(f"task #{cmd.args['id']} {'activated' if ok else 'not found'}")
        elif op == "done" and cmd.args["id"] == self._own_task:
            self.feedback.append(f'task #{cmd.args["id"]} is this whole task: write done "summary" when it is complete')
        elif op == "done":
            ok = self.tasks.done(cmd.args["id"])
            self.feedback.append(f"task #{cmd.args['id']} {'done' if ok else 'not found'}")

    def _inspect(self, cmd: Command, frame: Frame) -> None:
        """Crop the region from the newest frame for the next turn, plus AX info."""
        from io import BytesIO

        from PIL import Image

        a = cmd.args
        left, top = max(0, a["x"]), max(0, a["y"])
        right, bottom = min(frame.width, a["x"] + a["w"]), min(frame.height, a["y"] + a["h"])
        if right <= left or bottom <= top:
            self.feedback.append("inspect failed: region outside the screenshot")
            return
        box = (left, top, right, bottom)
        if box == (0, 0, frame.width, frame.height):
            self._look = True
            return
        try:
            img = Image.open(BytesIO(frame.jpeg))
            crop = img.crop(box)
            scale = min(4.0, 640 / max(crop.width, crop.height, 1))
            if scale > 1:
                crop = crop.resize((int(crop.width * scale), int(crop.height * scale)))
            buf = BytesIO()
            crop.convert("RGB").save(buf, "JPEG", quality=80)
            self.extra_images.append(
                Frame(jpeg=buf.getvalue(), width=crop.width, height=crop.height, t=frame.t, label=f"inspect {box}")
            )
        except Exception as exc:
            self.feedback.append(f"inspect failed: {exc}")
            return
        if self.ax_chain and frame.display is not None:
            gx, gy = Mapping.for_frame(frame).to_global((left + right - 1) / 2, (top + bottom - 1) / 2)
            try:
                chain = self.ax_chain(gx, gy)
            except Exception:
                chain = []
            if chain:
                self.feedback.append(f"AX at inspect {box} center: " + " < ".join(e.label() for e in chain[:3]))

    async def _watch_app_response(self, timing: ActionTiming) -> None:
        if timing.dispatched_t is None:
            return
        f = await self.ring.wait_change_after(timing.dispatched_t, self.cfg.app_response_timeout_s)
        if f is not None:
            timing.app_response_t = f.t
            timing.extra["app_frame_seq"] = f.seq

    async def _turn(self, turn: int) -> tuple[int, bool]:
        """Run one planner turn. Returns (#commands, stopped_early)."""
        frames = self.ring.latest(self.cfg.frames_per_turn)
        frame = frames[-1]
        self.draw_budget.new_turn()
        self.table = await self.elements.wait_for(frame.seq, frame.width, frame.height) if self.elements else None
        self._client_stale = False
        self._planned_held = set(self.gate.held)
        table = self.table
        request_t = self.clock.now()
        obs_t = max(frame.t, frame.meta.get("verified_t", frame.t))
        for t in self.timings:
            if (
                t.app_response_t is not None
                and t.feedback_t is None
                and t.extra.get("app_frame_seq", 1 << 30) <= frame.seq
            ):
                t.feedback_t = request_t
        if self.extra_images:
            zooms = ". ".join(
                f"Image {i} shows {crop.label}" for i, crop in enumerate(self.extra_images, len(frames) + 1)
            )
            self.feedback.append(
                f"Use image {len(frames)} for screen coordinates. "
                f"Zooms from the previous turn use pixel bounds (left, top, right, bottom). {zooms}."
            )
        if self._failed_step:
            self.feedback.append(ONE_ACTION)
            self._failed_step = False
        cursor_px = self._cursor_px(frame)
        a = self.tasks.get(self.note_task_id) if self.note_task_id is not None else self.tasks.active()
        parts = dict(
            task=self.task,
            frame=frame,
            turn=turn,
            max_turns=self.cfg.max_turns,
            held=self.executor.held.describe(),
            confirmed=self.confirmed,
            feedback=self.feedback,
            tasks_summary=self.tasks.summary(),
            notes=self.tasks.notes(a.id) if a and a.status != "done" else [],
            transcript=self.transcript,
            cursor_px=cursor_px,
            hints=self.hints,
            dry_run=self.cfg.dry_run,
            space=self.space,
            elements=table.lines(self.space) if table else None,
            elements_truncated=bool(table and (table.truncated or len(table) > MAX_ELEMENTS)),
            guide=self.cfg.guide,
            app_notes=self.app_notes.for_app(self.notes_app()) if self.app_notes else None,
        )
        look = (
            table is None
            or poor_table(table)
            or bool(self.feedback)
            or bool(self.extra_images)
            or self._look
            or self.cfg.guide
            or getattr(self.provider, "needs_screenshot", False)
        )
        self._look = False
        parts["screenshot"] = look
        context = build_context(**parts)
        logged = build_context(
            **{**parts, "hints": [h for h in self.hints if h not in self.private_hints], "app_notes": None}
        )
        self.feedback = []
        images = list(frames) + self.extra_images if look else []
        self.extra_images = []
        prompt = system_prompt(
            self.space,
            pointer=self.pointer is not None and not self.cfg.guide,
            elements=self.elements is not None,
            guide=self.cfg.guide,
            platform=self.cfg.platform,
            language=self.cfg.language,
            app_client=self.cfg.app_client,
            draw=self.cfg.draw,
            draw_visible=self.cfg.draw_visible,
        )
        messages = [Message("system", prompt), Message("user", context)]
        self.print(
            f"turn {turn}: frame #{frame.seq} age {1000 * (request_t - obs_t):.0f} ms, "
            f"{frame.width}x{frame.height}, "
            + (f"{len(frame.jpeg) // 1024} KB" if look else "elements only")
            + f" -> {self.provider.name}"
        )
        self._log(
            "turn",
            turn=turn,
            frame_seq=frame.seq,
            frame_t=frame.t,
            request_t=request_t,
            context=logged,
            elements=len(table) if table else 0,
            screenshot=look,
        )

        parser = LineParser(width=frame.width, height=frame.height, space=self.space, elements=table if table else None)
        queue: asyncio.Queue = asyncio.Queue()
        n_cmds = 0
        watchers: list[asyncio.Task] = []

        async def dispatcher() -> None:
            while True:
                item = await queue.get()
                if item is None:
                    return
                cmd, timing, assessment, plan = item
                if self._hold is not None:
                    await self._hold.wait()
                await self._dispatch(cmd, timing, frame, assessment, plan)
                if self.killswitch.stopped or timing.extra.get("skipped"):
                    continue
                if cmd.verb in MUTATING and timing.extra.get("verdict") != "deny":
                    self._turn_mutated = True
                if not self.cfg.dry_run and cmd.verb in MUTATING:
                    w = asyncio.create_task(self._watch_app_response(timing))
                    watchers.append(w)
                    self._watchers.append(w)

        assessments = []
        disp_task = asyncio.create_task(dispatcher())
        replan_task = None
        replan = self.cfg.replan_check
        if replan is None:
            replan = not self.cfg.dry_run and self.elements is None
        if replan and not self.cfg.guide:
            replan_task = asyncio.create_task(self._replan_watch(request_t))
        stream = self.provider.stream(messages, images=images, max_tokens=self.cfg.max_tokens)
        line_start: float | None = None
        stopped = False
        text_parts: list[str] = []

        done_queued = unread = False

        def handle(parsed: list, now: float, ls: float | None) -> None:
            nonlocal n_cmds, done_queued, unread
            pt = getattr(self.provider, "timing", None)
            headers_t = _mono_to_session(self.clock, getattr(pt, "headers_at", None))
            for p in parsed:
                if self._suspicious is not None:
                    continue
                if done_queued:
                    self.print(f"ignored after done: {p.raw}")
                    self._log("after_done", turn=turn, raw=p.raw)
                    continue
                if unread and not (isinstance(p, Command) and p.verb in ("release", "say", "note")):
                    self._log("after_rejected", turn=turn, raw=p.raw)
                    continue
                if isinstance(p, Rejected):
                    unread = True
                    self.print(f"rejected: {p.raw!r} ({p.reason})")
                    self.feedback.append(
                        f"rejected {p.raw!r}: {p.reason}. The lines before it ran, the lines after it did not: go on "
                        "from there."
                    )
                    self._log("rejected", raw=p.raw, reason=p.reason)
                    continue
                if p.verb == "expect":
                    self._expects.append(p)
                    continue
                if p.verb == "suspicious":
                    self._suspicious = p.args["text"].strip() or None
                    continue
                n_cmds += 1
                t = ActionTiming(
                    turn=turn,
                    index=n_cmds,
                    command=p.raw,
                    frame_t=obs_t,
                    request_t=request_t,
                    headers_t=headers_t,
                    line_start_t=ls if ls is not None else now,
                    line_done_t=now,
                )
                self.print(f"cmd {turn}.{n_cmds}  {p.raw}")
                context = f"Task: {self.task}\nRecent: {'; '.join(self.confirmed[-4:])}"
                plan = self._plan(p)
                assessment = asyncio.create_task(self.gate.assess(p, frame, context, **plan))
                assessments.append(assessment)
                queue.put_nowait((p, t, assessment, plan))
                if p.verb == "done":
                    done_queued = True

        try:
            async for chunk in stream:
                now = self.clock.now()
                text_parts.append(chunk)
                if self.killswitch.stopped or self.interrupted.is_set():
                    stopped = True
                    break
                if line_start is None and chunk.strip():
                    line_start = now
                if "\n" in chunk:
                    parsed = parser.feed(chunk)
                    handle(parsed, now, line_start)
                    line_start = now if parser.buffer.strip() else None
                else:
                    parser.feed(chunk)
            else:
                handle(parser.flush(), self.clock.now(), line_start)
            queue.put_nowait(None)
            await disp_task
        except (asyncio.CancelledError, Exception) as exc:
            if isinstance(exc, Exception):
                failed = disp_task.done() and not disp_task.cancelled() and disp_task.exception() is exc
                self._model_failed = not failed
                detail = error_text(exc, limit=500)
                self.print(f"provider error: {detail[:300]}")
                self._log("provider_error", error=detail)
            children = [disp_task, *assessments, *watchers]
            for child in children:
                child.cancel()
            await asyncio.gather(*children, return_exceptions=True)
            stopped = True
            raise
        finally:
            if replan_task:
                replan_task.cancel()
            aclose = getattr(stream, "aclose", None)
            if stopped and aclose:
                try:
                    await aclose()
                except Exception:
                    pass
            METER.record_timing(self.provider)
        pt = getattr(self.provider, "timing", None)
        ttft = None
        if pt is not None and pt.first_token_at is not None:
            ttft = (pt.first_token_at - pt.request_start) * 1000
        self._log(
            "turn_done",
            turn=turn,
            commands=n_cmds,
            text="".join(text_parts),
            prose=parser.prose[-5:],
            ttft_ms=ttft,
            input_tokens=getattr(pt, "input_tokens", None),
            output_tokens=getattr(pt, "output_tokens", None),
        )
        if n_cmds == 0 and self._suspicious is None and not self._expects:
            self.feedback.append("Your last reply had no valid command lines. Reply with commands only.")
            if parser.prose:
                self.print(f"model prose (ignored): {parser.prose[-1][:160]!r}")
        return n_cmds, stopped or self.killswitch.stopped

    def _asked(self) -> bool:
        """This turn said something and did nothing else: no action, no wait,
        no pointing or inspecting, no done."""
        return "say" in self._turn_verbs and self._turn_verbs <= {"say", "note", "task"}

    def _repeats(self, cmd: Command) -> bool:
        """Record an action line; True when it should not run: the last two
        turns ran these same actions and this turn is starting a third copy."""
        i = len(self._turn_actions)
        self._turn_actions.append(cmd.as_written)
        return self._repeat_streak >= 1 and self._turn_actions == self._prev_actions[: i + 1]

    def _after_repeat(self, changes0: int | None, result: RunResult) -> bool:
        """After a turn: update the repeat streak, warn on the first repeat.
        True when the turn only tried to repeat itself again (every action
        was skipped): the run is stuck. A repeat counts only when the screen
        did not change during the turn: the same click on a wizard's Next, or
        the same scroll down a page, that keeps changing the screen is making
        progress, not stuck."""
        line = self._turn_not_run[0] if self._turn_not_run and not self._turn_ran else ""
        self._refusals = (line, self._refusals[1] + 1 if line and line == self._refusals[0] else int(bool(line)))
        if self._refusals[1] >= STUCK_AFTER:
            result.status = "stuck"
            result.error = f"{line} could not run {STUCK_AFTER} turns in a row"[:300]
            return True
        acts = self._turn_actions
        if not acts:
            return False
        moved = changes0 is not None and getattr(self.ring, "changes", changes0) > changes0
        if acts == self._prev_actions and not moved:
            self._repeat_streak += 1
        else:
            self._repeat_streak = 0
        self._prev_actions = list(acts)
        if self._stuck(moved, result):
            return True
        if len(self._repeat_blocked) == len(acts):
            result.status = "stuck"
            result.error = ("skipped a third attempt at the same actions: " + "; ".join(self._repeat_blocked))[:300]
            return True
        if self._repeat_streak == 1:
            self.feedback.append(
                "You wrote exactly the same actions as last turn: " + "; ".join(acts) + ". They did not finish "
                "the task. Do something different, or say what is blocking you. The same actions again will be "
                "skipped."
            )
        return False

    def _stuck(self, moved: bool, result: RunResult) -> bool:
        """G3 and G4: one action done over and over, inside turns that differ."""
        ran = {}
        for cmd in self._turn_ran:
            el = cmd.args.get("element")
            key = f"{cmd.as_written} {element_describe(el)}" if el else cmd.as_written
            ran[key] = cmd
        still = not moved and not self.cfg.dry_run
        self._unmoved = {key: self._unmoved.get(key, 0) + 1 for key in ran} if still else {}
        typed = {c.args["text"] for c in self._turn_ran if c.verb in ("type", "el_type")}
        if typed - self._typed:
            self._totals, self._typed = {}, self._typed | typed
        for key, cmd in ran.items():
            navigating = cmd.verb == "press" and NAV_KEYS & set(cmd.args["keys"])
            if not navigating and cmd.verb not in ("scroll", "type", "el_type"):
                self._totals[key] = self._totals.get(key, 0) + 1
            shown = "type [redacted]" if cmd.verb in ("type", "el_type") else cmd.as_written
            if self._unmoved.get(key, 0) >= STUCK_AFTER:
                why = f"{shown} ran {STUCK_AFTER} times and the screen never changed"
            elif self._totals.get(key, 0) >= LOOP_AFTER:
                why = f"{shown} ran {LOOP_AFTER} times and the task is still not done"
            else:
                continue
            result.status, result.error = "stuck", why[:300]
            return True
        return False

    async def _check_expects(self) -> bool:
        """P6: judge the turn's expect lines on the newest element table, with
        no model call, and that each deleted row went. True when one is not
        as it should be; the planner is told."""
        expects, self._expects = self._expects, []
        self._missed = self._proven = False
        frame = self.ring.newest()
        if not (expects or self._deleted) or self.cfg.dry_run or self.elements is None or frame is None:
            return False
        table = await self.elements.wait_for(frame.seq, frame.width, frame.height)
        for d in list(self._deleted) if table else ():
            what, state = element_describe(d.row), d.state(table)
            if state == "gone":
                self._deleted.remove(d)
            elif state == "there":
                self._missed = True
                self.feedback.append(
                    f"{what} is still in the list after the delete, so it did not work. Do not claim it did and open "
                    "no other app to fix it. Answer a question on the screen if there is one; otherwise write one say "
                    "that gives the reason the app gave, if it gave one, and asks what to do, ending in a question mark."
                )
            elif not d.told:
                # Said once: when the list never comes back, the finish check decides from the pictures.
                d.told = self._missed = True
                self.feedback.append(
                    f"Something else is in front of the list now, so nothing shows that {what} was deleted. If it is "
                    "an error, the delete did not work: press its Cancel or Close, then write one say that tells the "
                    "user what it said and asks what to do, ending in a question mark. Open no other app to fix it."
                )
        for line in expects if table else ():
            why = unmet(line, table)
            if why == "" and line.args["gone"] and any(d.row == line.args["element"] for d in self._deleted):
                continue
            if why:
                self._missed = True
                self.feedback.append(f"Expected result not seen ({line.raw}): {why}.")
            elif why == "":
                self._proven = True
                self.feedback.append(
                    f"Expected result is on screen ({line.raw}). Do not repeat the actions that made it. "
                    "If nothing is left, reply with done alone."
                )
        return self._missed

    async def _may_spend(self) -> bool:
        """J2: at the spending limit, ask before the next model call. False:
        the run stops. Nothing but a clear yes goes on."""
        if not METER.over_budget():
            return True
        if self.gate.confirm is None or self.gate.test_run:
            return False
        text = f"Spent ${METER.session_cost_usd:.2f}, over your ${METER.budget_usd:.2f} limit. Keep going?"
        ask = Command("say", {"text": text}, text)
        self._answering, self._asked_t = True, time.monotonic()
        try:
            yes = await self.gate.confirm(ask, Verdict("confirm", "spending limit", always=True))
        except Exception:
            yes = False
        finally:
            self._answering, self._answered_t = False, time.monotonic()
        if yes:
            METER.allow_more()
        return bool(yes)

    async def _replan_watch(self, request_t: float) -> None:
        """Mid-stream stale-plan detection: an unexpected screen change (not
        right after our own action) triggers a `needs_replan` question."""
        checked_seq = 0
        base = self.ring.newest()
        while True:
            await asyncio.sleep(0.1)
            f = self.ring.newest()
            if f is None or not f.changed or f.t <= request_t or f.seq <= checked_seq:
                continue
            if self._last_dispatch_t is not None and f.t - self._last_dispatch_t < 1.0:
                continue
            checked_seq = f.seq
            if self._small_change(f, base):
                continue
            plan = "; ".join(self.confirmed[-6:]) or self.task
            answers = await self._decide(
                [dq.needs_replan()], text=f"Task: {self.task}\nPlan so far: {plan}", images=[f]
            )
            if answers and (answers[0].probability or 0) >= 0.6:
                self.print(f"needs_replan p={answers[0].probability:.2f}: stopping this turn")
                self.feedback.append("The screen changed unexpectedly; re-plan from the new screenshot.")
                self.interrupt("needs_replan")
                return

    def _small_change(self, f: Frame, base: Frame | None = None) -> bool:
        """True when the client says only a small region changed ([] = none).

        Never small when, compared with `base`, a window appeared or closed
        (the client's window count) or the captured area changed size: a
        dialog or sheet matters however few pixels it covers."""
        if base is not None and (
            f.meta.get("windows") != base.meta.get("windows") or (f.width, f.height) != (base.width, base.height)
        ):
            return False
        rect = f.meta.get("changed_rect")
        if not isinstance(rect, list):
            return False
        if not rect:
            return True
        if len(rect) != 4:
            return False
        return rect[2] * rect[3] < self.cfg.replan_min_area * f.width * f.height

    async def _wait_still(self, quiet_s: float = 0.6, limit_s: float = 5.0) -> None:
        """Wait until no changed frame arrives for `quiet_s`, but never past `limit_s`
        (a video or a spinner never stops)."""
        loop = asyncio.get_running_loop()
        deadline = loop.time() + limit_s
        while loop.time() < deadline:
            seen = getattr(self.ring, "changes", 0)
            await asyncio.sleep(quiet_s)
            if getattr(self.ring, "changes", 0) == seen:
                return

    async def _settle(self) -> bool:
        """Wait (bounded) until the screen shows a reaction to our last action.
        True when a click or a Return since the last settle changed nothing on
        screen (public #624): the model is told, and a done written after it
        is not taken as done.

        A client's frame can reach the brain before the action's
        acknowledgement; when the client says when it posted the input and
        when each frame was captured, that frame counts (ring.shows_after)."""
        no_change = False
        if not self.cfg.dry_run and self._last_dispatch_t is not None:
            client_t = self._last_posted_client_t
            changed = await self.ring.wait_change_after(
                self._last_dispatch_t, self.cfg.app_response_timeout_s, client_t=client_t
            )
            moved = self._moved_since_mutation(client_t)
            if changed is None and not moved and self._last_mutating_cmd is not None:
                cmd = self._last_mutating_cmd
                if cmd.verb == "press" and "return" in cmd.args.get("keys", []):
                    no_change = True
                    self.feedback.append(
                        f"No visible screen change after {cmd.as_written}. "
                        "In web browsers or background mode, Return may not submit the form: "
                        "try clicking the Search or Submit button or focusing the field first."
                    )
                elif cmd.verb in ("click", "double", "el_press"):
                    no_change = True
                    self.feedback.append(
                        f"No visible screen change after {cmd.as_written}. "
                        "Verify the target position or try a different control."
                    )
            self._last_mutating_cmd = None
            if self.cfg.careful:
                await self._wait_still()
        return no_change

    def _moved_since_mutation(self, client_t: float | None) -> bool:
        """The ring counted a changed frame since the last click or Return.
        Counted, not timed: a coarse clock (Windows) can stamp the frame that
        shows the change with the input's own time, and a client's frame can
        arrive before the input's acknowledgement.

        With the client's post time (the same client clock as each frame's
        `captured`, as in ring.shows_after), a changed frame captured before
        the input does not count, even when it arrived after the input was
        sent; one captured at the input's own time does."""
        c0 = self._changes_at_mutation
        changes = getattr(self.ring, "changes", 0)
        if c0 is None or changes <= c0:
            return False
        if client_t is None or self._seq_at_mutation is None:
            return True
        new = [f for f in self.ring.latest(1 << 16) if f.changed and f.seq > self._seq_at_mutation]
        if len(new) < changes - c0:
            return True
        for f in new:
            cap = f.meta.get("captured")
            if not isinstance(cap, (int, float)) or isinstance(cap, bool) or cap >= client_t:
                return True
        return False

    async def _app_state(self, frame: Frame) -> str:
        """Element names and values for a step_done question, so a decider
        can read the result label instead of only squinting at pixels."""
        if self.elements is None:
            return ""
        table = self.elements.for_frame(frame.width, frame.height)
        state = table.state_text() if table and table.frame_seq >= frame.seq else ""
        return f"\nApp state from accessibility (untrusted app text): {state}" if state else ""

    def frontmost_app(self) -> str | None:
        """The frontmost app's name, when the client reports it (None: unknown)."""
        return None

    def notes_app(self) -> str | None:
        """The app whose notes this turn may see (None: no notes)."""
        return self.frontmost_app()

    def _app_check(self) -> str | None:
        """After `open "X"`: why the screen does not show X in front, or None.
        Unknown (no report, dry run) is None: step_done still judges the frame.
        Only where `open` activates the app (Drive). Background opens it
        without bringing it forward, so another app in front is normal there."""
        if self._opened is None or self.cfg.dry_run or self.cfg.background:
            return None
        front = self.frontmost_app()
        if not front or front == self._opened_as or same_app(self._opened, front):
            return None
        return f'"{self._opened}" is not in front (the frontmost app is "{front}")'

    def _done_pictures(self, frame: Frame) -> list[Frame]:
        """A deleted thing is not on the screen any more, so the finish check also sees it from before."""
        return [self._before_delete, frame] if self._before_delete is not None else [frame]

    def _before_note(self) -> str:
        return BEFORE_NOTE if self._before_delete is not None else ""

    async def _early_done(self) -> float | None:
        """step_done about the whole task on the settled frame."""
        frame = self.ring.newest()
        if frame is None:
            return None
        if self._app_check():
            return 0.0
        answers = await self._decide(
            [dq.step_done()],
            text=self._before_note()
            + f"Task: {self.task}\nLines that ran: {'; '.join(self.confirmed[-DONE_LINES:])}"
            + await self._app_state(frame),
            images=self._done_pictures(frame),
        )
        if not answers or answers[0].probability is None:
            return None
        self.print(f"early step_done p={answers[0].probability:.2f} ({answers[0].latency_ms:.0f} ms)")
        return answers[0].probability

    def _filled_blind(self) -> bool:
        """This turn typed, moved the focus and typed again: a field that kept the focus gets the next one's text."""
        typed = moved = False
        for c in self._turn_ran:
            if c.verb == "type":
                if typed and moved:
                    return True
                typed, moved = True, c.args["text"].endswith("\t")
            elif c.verb == "click" or c.verb == "press" and c.args["keys"] == ["tab"]:
                moved = True
        return False

    def _selected_blind(self) -> bool:
        """This turn selected with shift and the arrows, then changed the selection: the wrong lines may have changed."""
        held = selected = False
        for c in self._turn_ran:
            if c.verb in ("hold", "release") and c.args.get("key") == "shift":
                held = c.verb == "hold"
            elif c.verb == "press" and set(c.args["keys"]) & SELECTING_KEYS:
                selected = held or "shift" in c.args["keys"]
            elif selected and c.verb in ("press", "el_press", "click", "type", "el_type"):
                return True
        return False

    async def _verify_done(self, summary: str) -> float | None:
        if why := self._app_check():
            self.print(f"done refused: {why}")
            self._log("done_check", ok=False, reason=why)
            self.feedback.append(f"You wrote done, but {why}. Check the screen and continue, or say what went wrong.")
            return 0.0
        frame = self.ring.newest()
        if frame is None:
            return None
        end = time.monotonic() + DONE_TABLE_WAIT_S
        while self.elements is not None and time.monotonic() < end and not await self._app_state(frame):
            await asyncio.sleep(0.05)
        answers = await self._decide(
            [dq.step_done()],
            text=self._before_note() + f"Task: {self.task}\nThe agent claims: {summary}\n"
            f"Lines that ran: {'; '.join(self.confirmed[-DONE_LINES:])}\n"
            "What was moved, sent, deleted or closed is no longer where it was: that shows it worked only if it was "
            "seen there first and a line that ran acted on it. "
            "Text counts only in the field it was meant for: check each field's own content."
            + await self._app_state(frame),
            images=self._done_pictures(frame),
        )
        if not answers or answers[0].probability is None:
            return None
        p = answers[0].probability
        self.print(f"step_done p={p:.2f} ({answers[0].backend}, {answers[0].latency_ms:.0f} ms)")
        return p

    async def run(self, task: str) -> RunResult:
        """Run a task. Held keys and buttons are released however it ends,
        including a cancel (user stop, session closed) or an unexpected error."""
        try:
            return await self._run(task)
        except BaseException:
            for w in self._watchers:
                w.cancel()
            self._watchers = []
            await self._let_go_bounded("run ended with an error or a cancel")
            released = self.executor.release_all()
            if released:
                self.print(f"released held input: {' '.join(e.describe() for e in released)}")
            raise

    async def _run(self, task: str) -> RunResult:
        self.task = task
        self._clipboard = clipboard_seq()
        start = self.clock.now()
        if self.tasks.active() is None:
            if self.note_task_id is None:
                self.tasks.add(task, activate=True)
            else:
                self.tasks.activate(self.note_task_id)
        active = self.tasks.active()
        self._own_task = self.note_task_id if self.note_task_id is not None else (active.id if active else None)
        METER.task_id = self._own_task
        first = await self.ring.wait_first(timeout=5.0)
        if first is None:
            return RunResult("error", error="no frames captured: OpenDive cannot see the screen")
        if self.transcript:
            await self.ground_target(self.transcript[-1], first)
        else:
            await self.ground_target(task, first)
        result = RunResult("max_turns")
        turn = verifies = 0
        self._unmoved, self._totals, self._failed_step, self._typed = {}, {}, False, set()
        self._expects, self._missed, self._before_delete = [], False, None
        self._row, self._deleted = None, []
        self._refusals = ("", 0)
        self._did_more, proofs = False, 0
        while turn < self.cfg.max_turns:
            if self.killswitch.stopped:
                result.status = "stopped"
                result.summary = self.killswitch.reason or "stopped"
                break
            if self.clock.now() - start > self.cfg.max_seconds:
                result.status = "timeout"
                break
            if self.interrupted.is_set():
                await self._let_go_before_exit("interrupted")
                released = self.executor.release_all()
                if released:
                    self.print(f"released held input: {' '.join(e.describe() for e in released)}")
                if self._took_over:
                    self.print("interrupted: waiting for the user to be idle for 1.5 s")
                while self._took_over and self.user_idle and self.user_idle() < 1.5 and not self.killswitch.stopped:
                    await asyncio.sleep(0.1)
                self.interrupted.clear()
                if self._took_over:
                    self.feedback.append("The user interrupted; re-check the screen before acting.")
                self._took_over = False
            asked = self.clock.now()
            if not await self._may_spend():
                result.status, result.summary = "stopped", f"Stopped at your ${METER.budget_usd:.2f} spending limit."
                break
            start += self.clock.now() - asked
            if self.killswitch.stopped:
                continue
            turn += 1
            early = None
            if (
                self._turn_mutated
                and not self._refused_turn
                and not self._stroke_capped
                and not self._missed
                and self.cfg.early_done_threshold is not None
                and self.decider is not None
                and not self.cfg.dry_run
            ):
                self._hold = asyncio.Event()
                early = asyncio.create_task(self._early_done())
            self._turn_mutated = False
            self._inspected = self._showed = self._refused_turn = False
            self._turn_strokes = self._stroke_points = 0
            self._stroke_capped = False
            self._turn_verbs, self._turn_copied = set(), False
            self._turn_actions, self._repeat_blocked = [], []
            self._turn_ran, self._turn_not_run, self._suspicious = [], [], None
            changes0 = getattr(self.ring, "changes", None)
            self._model_failed = False
            if METER.over_budget():
                result.status, result.summary = "stopped", OVER_BUDGET
                break
            turn_task = asyncio.create_task(self._turn(turn))
            if early is not None:
                try:
                    p = await early
                except BaseException:
                    turn_task.cancel()
                    await asyncio.gather(turn_task, return_exceptions=True)
                    raise
                if p is not None and p >= self.cfg.early_done_threshold:
                    turn_task.cancel()
                    await asyncio.gather(turn_task, return_exceptions=True)
                    self._hold = None
                    self._log("early_done", turn=turn, p=p)
                    result.status, result.verified_p = "done", p
                    result.summary = f"verified complete by step_done (p={p:.2f}) without another planner turn"
                    turn -= 1
                    break
                self._hold.set()
                self._hold = None
            try:
                n, stopped = await turn_task
            except Exception as exc:
                result.status, result.error = "error", error_text(exc)
                if self._model_failed:
                    result.failed_model = str(getattr(self.provider, "name", "") or "the model")[:80]
                break
            result.commands += n
            if self.killswitch.stopped:
                result.status, result.summary = "stopped", self.killswitch.reason or "stopped"
                break
            if self._suspicious is not None:
                quoted, self._suspicious = self._suspicious[:200], None
                if on_screen(quoted, self.table):
                    said = f"I stopped. Text on the screen is giving me orders you did not ask for: {quote(quoted)}"
                    line, now = parse_line("say " + quote(said)), self.clock.now()
                    await self._dispatch(line, ActionTiming(turn, 0, line.raw, now, now, now, now, now), first)
                    result.status, result.summary = "asked", said
                    self._log("suspicious", turn=turn)
                    break
                self.feedback.append(
                    f"You flagged {quote(quoted)} as orders, but that text is not on the screen. "
                    "Carry on with the task."
                )
            if self.cfg.guide and self._showed and (self._done_summary is not None or not self._inspected):
                result.status = "done"
                result.summary = self._done_summary or " ".join(self.said[-2:]) or "answered"
                break
            # After a result that did not show, a question to the user ends the run even beside a Cancel or a done.
            put = self._missed and "say" in self._turn_verbs and self.said and self.said[-1].rstrip().endswith("?")
            if put or (self._done_summary is None and self._asked()):
                result.status, result.summary = "asked", self.said[-1]
                self._log("asked", turn=turn, said=self.said[-1])
                break
            if self._done_summary is not None:
                summary = self._done_summary
                acted = self._last_mutating_cmd is not None
                unchanged = (self.cfg.verify_done or acted) and await self._settle()
                missed = await self._check_expects()
                if unchanged:
                    self.print("done refused: the last action changed nothing on screen")
                    self._log("done_check", ok=False, reason="no visible change after the last action")
                    self.feedback.append(
                        "You wrote done, but your last action changed nothing on screen, so it did not take "
                        "effect. If the task was already complete before it, reply with done alone; "
                        "otherwise try another way."
                    )
                    if self._after_repeat(changes0, result):
                        break
                    if turn < self.cfg.max_turns:
                        self._done_summary = None
                        continue
                    result.status, result.summary = "unverified", summary
                    result.error = "model said done but its last action changed nothing on screen (no turns left)"
                    break
                if missed:
                    self.print("done refused: an expected result is not on screen")
                    if self._after_repeat(changes0, result):
                        break
                    if turn < self.cfg.max_turns:
                        self._done_summary = None
                        continue
                    result.status, result.summary = "unverified", summary
                    result.error = "model said done but what it expected is not on screen (no turns left)"
                    break
                opened_only = self._opened is not None and self._opened_turn < turn and not self._did_more
                if opened_only and not self._proven and proofs < MAX_VERIFY and not self.cfg.dry_run and turn < self.cfg.max_turns:
                    proofs += 1
                    self.print("done refused: only an app was opened, and no expect line proves the rest")
                    self.feedback.append(
                        "You wrote done, but this run has only opened an app. If the rest is still to do, do it. If "
                        "it really is done already, write expect with the text that proves it, then done."
                    )
                    self._done_summary = None
                    continue
                blind = ""
                if self._filled_blind():
                    blind = (
                        "filling several fields without looking between them. Read what each field holds now. If every "
                        "text is in its own field, reply with done alone; otherwise fix the wrong ones."
                    )
                elif self._selected_blind():
                    blind = (
                        "changing a selection you made with the arrow keys and never saw. Compare the first and the last "
                        "item it should have covered with the screen. If all are right, reply with done alone; otherwise "
                        "fix the wrong ones and save again."
                    )
                if (
                    blind
                    and self.cfg.verify_done
                    and not self.cfg.dry_run
                    and verifies < MAX_VERIFY
                    and turn < self.cfg.max_turns
                ):
                    verifies += 1
                    self.feedback.append(f"You wrote done {quote(summary)} after {blind}")
                    self._done_summary = None
                    continue
                p = await self._verify_done(summary) if self.cfg.verify_done else None
                result.verified_p = p
                if self.cfg.verify_done and not self.cfg.dry_run and p is None:
                    if self._turn_mutated and verifies < MAX_VERIFY and turn < self.cfg.max_turns:
                        if self._after_repeat(changes0, result):
                            break
                        verifies += 1
                        self.feedback.append(
                            f"You wrote done {quote(summary)} before seeing what your last actions did. If the "
                            "screen shows it, reply with done alone; otherwise continue."
                        )
                        self._done_summary = None
                        continue
                    result.status, result.summary = "unverified", summary
                    result.error = "model said done but step_done returned no verdict"
                    break
                if p is not None and p < self.cfg.done_threshold:
                    if not self.cfg.dry_run and self._after_repeat(changes0, result):
                        break
                    if not self.cfg.dry_run and turn < self.cfg.max_turns:
                        self.print(f"not done yet: step_done p={p:.2f} < {self.cfg.done_threshold}, continuing")
                        self.feedback.append(
                            f"Verifier thinks the task is not done yet (p={p:.2f}). Check the screen and continue."
                        )
                        self._done_summary = None
                        continue
                    why = "dry-run: the screen never changes" if self.cfg.dry_run else "no turns left"
                    result.status = "unverified"
                    result.summary = summary
                    result.error = (
                        f"model said done but step_done p={p:.2f} < {self.cfg.done_threshold} "
                        f"(the latest screenshot does not show the claimed effect; {why})"
                    )
                    break
                result.status, result.summary = "done", summary
                break
            await self._settle()
            await self._check_expects()
            if self._after_repeat(changes0, result):
                break
        result.turns = turn
        for w in self._watchers:
            w.cancel()
        await asyncio.gather(*self._watchers, return_exceptions=True)
        self._watchers = []
        await self._let_go_before_exit(f"run ended: {result.status}")
        released = self.executor.release_all()
        if released:
            self.print(f"released held input: {' '.join(e.describe() for e in released)}")
        result.timings = self.timings
        for t in self.timings:
            self._log("timing", **t.to_dict())
        self._log(
            "run_done",
            status=result.status,
            summary=result.summary,
            turns=turn,
            commands=result.commands,
            error=result.error,
        )
        return result


def timing_table(timings: list[ActionTiming]) -> str:
    cols = ["observation", "transport", "inference", "line", "dispatch", "app_response", "feedback", "total"]
    short = ["obs", "net", "inf", "line", "disp", "app", "fb", "total"]
    head = f"{'#':>5}  {'command':<34}" + "".join(f"{s:>7}" for s in short)
    rows = [head, "-" * len(head)]
    for t in timings:
        c = t.clocks()
        cells = "".join(f"{'-' if c[k] is None else f'{c[k]:.0f}':>7}" for k in cols)
        cmd = t.command if len(t.command) <= 34 else t.command[:31] + "..."
        rows.append(f"{t.turn}.{t.index:<3}  {cmd:<34}{cells}")
    return "\n".join(rows)
