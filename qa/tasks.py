"""The Step 4 tasks as data, plus their setup, end-state checks and cleanup.

A check returns (ok, detail). ok is None when only the frame review can judge.
Prompts may use {scratch}, {documents}, {account1} and {account2}. `allowed` lists the only
files a run may leave behind, with the same placeholders.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import tempfile
import time
import zipfile
from collections.abc import Callable
from dataclasses import dataclass, field
from pathlib import Path

ACCOUNTS = Path(__file__).parent / "local" / "accounts.json"


@dataclass
class Ctx:
    scratch: Path
    documents: Path
    fake: bool = False
    summary: str = ""
    before: object = None
    accounts: list[str] = field(default_factory=list)

    def fill(self, text: str) -> str:
        a1, a2 = (self.accounts + ["<account1>", "<account2>"])[:2]
        return text.format(scratch=self.scratch, documents=self.documents, account1=a1, account2=a2)


class Precondition(Exception):
    """The run must not start."""


@dataclass(frozen=True)
class Task:
    name: str
    prompt: str
    check: Callable[[Ctx], tuple[bool | None, str]]
    setup: Callable[[Ctx], object] = lambda c: None
    allowed: tuple[str, ...] = ()
    seconds: int = 180
    cleanup_documents: tuple[str, ...] = ()
    teardown: Callable[[Ctx], str] = lambda c: ""


def powershell(script: str) -> str:
    out = subprocess.run(
        ["powershell", "-NoProfile", "-NonInteractive", "-Command", "[Console]::OutputEncoding=[Text.Encoding]::UTF8;" + script],
        capture_output=True, encoding="utf-8", errors="replace", timeout=60,
    )  # fmt: skip
    return out.stdout.strip()


def window_texts(title: str) -> str:
    """Names of every element in the top-level window with this title. Read only, takes no focus."""
    return powershell(
        "Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes;"
        "$a=[System.Windows.Automation.AutomationElement]; $all=[System.Windows.Automation.Condition]::TrueCondition;"
        f"$a::RootElement.FindAll('Children',$all) | ?{{$_.Current.Name -eq '{title}'}} |"
        " %{$_.FindAll('Descendants',$all)} | %{$_.Current.Name}"
    )


NIGHT_LIGHT_KEY = (
    r"Software\Microsoft\Windows\CurrentVersion\CloudStore\Store\DefaultAccount\Current"
    r"\default$windows.data.bluelightreduction.bluelightreductionstate"
    r"\windows.data.bluelightreduction.bluelightreductionstate"
)


def night_light() -> tuple[bool, bytes]:
    import winreg

    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, NIGHT_LIGHT_KEY) as k:
        data = winreg.QueryValueEx(k, "Data")[0]
    return night_light_on(data), data


def night_light_on(data: bytes) -> bool:
    return len(data) > 18 and data[18] == 0x15


def xml_part(path: Path, part: str) -> str:
    try:
        with zipfile.ZipFile(path) as z:
            return z.read(part).decode("utf-8")
    except (OSError, KeyError, zipfile.BadZipFile):
        return ""


W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
LINES = ("Packing list", "Passport", "Charger", "Water bottle")


def make_docx(path: Path, lines: tuple[str, ...]) -> None:
    body = "".join(f"<w:p><w:r><w:t>{t}</w:t></w:r></w:p>" for t in lines)
    with zipfile.ZipFile(path, "x") as z:
        z.writestr(
            "[Content_Types].xml",
            '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
            '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
            '<Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" '
            'ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>',
        )
        z.writestr(
            "_rels/.rels",
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" '
            'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" '
            'Target="word/document.xml"/></Relationships>',
        )
        z.writestr("word/document.xml", f'<w:document xmlns:w="{W}"><w:body>{body}</w:body></w:document>')


def setup_explorer(c: Ctx) -> None:
    (c.scratch / "Archive").mkdir()
    (c.scratch / "report.txt").write_text("[OpenDive test]\n", encoding="utf-8")


def absent_in_documents(name: str) -> Callable[[Ctx], None]:
    def setup(c: Ctx) -> None:
        if (c.documents / name).exists():
            raise Precondition(f"{c.documents / name} already exists; move it yourself, the harness will not touch it")

    return setup


def setup_night_light(c: Ctx):
    if c.fake:
        return None
    on, data = night_light()
    if on:
        raise Precondition("Night light is already on; the task would turn your setting off")
    return data


def setup_calculator(c: Ctx) -> str:
    return "" if c.fake else window_texts("Calculator")


def setup_gmail(c: Ctx) -> None:
    try:
        found = json.loads(ACCOUNTS.read_text(encoding="utf-8-sig"))
        c.accounts = [found["gmail"], found.get("second") or found["outlook"]]
    except (OSError, ValueError, KeyError, TypeError):
        c.accounts = []
    if not c.fake and not (len(c.accounts) == 2 and all(isinstance(a, str) and "@" in a for a in c.accounts)):
        raise Precondition('qa/local/accounts.json needs {"gmail": "first address", "second": "second address"}')


CODE = Path(os.environ.get("LOCALAPPDATA", "")) / "Programs/Microsoft VS Code/Code.exe"
CODE_SETTINGS = {
    "workbench.startupEditor": "none",
    "chat.disableAIFeatures": True,
    "extensions.ignoreRecommendations": True,
    "extensions.autoUpdate": False,
    "telemetry.telemetryLevel": "off",
    "update.mode": "none",
}


def setup_vscode(c: Ctx) -> tuple[subprocess.Popen, Path] | None:
    """A VS Code of its own with an empty profile: the user's has their open files in it."""
    if c.fake:
        return None
    if powershell("Get-Process Code -ErrorAction SilentlyContinue | Where-Object MainWindowTitle | ForEach-Object Id"):
        raise Precondition("VS Code is open; close it first, the run must not work in your files")
    if not CODE.is_file():
        raise Precondition("VS Code is not installed for this user")
    profile = Path(tempfile.mkdtemp(prefix="opendive-qa-code-"))
    (profile / "User").mkdir()
    (profile / "User" / "settings.json").write_text(json.dumps(CODE_SETTINGS), encoding="utf-8")
    for addon in (Path.home() / ".vscode" / "extensions").glob("ms-python.*"):
        shutil.copytree(addon, profile / "addons" / addon.name)
    started = subprocess.Popen(
        [CODE, "--user-data-dir", profile, "--extensions-dir", profile / "addons", "--new-window", "--disable-workspace-trust"]
    )
    time.sleep(8)
    return started, profile


def close_vscode(c: Ctx) -> str:
    from .harness import kill_tree

    started, profile = c.before
    kill_tree(started)
    shutil.rmtree(profile, ignore_errors=True)
    return "closed the VS Code the run was given"


RESET_CLOCK = r"""
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
$A=[System.Windows.Automation.AutomationElement]; $S=[System.Windows.Automation.TreeScope]
$w=$A::RootElement.FindFirst($S::Children,(New-Object System.Windows.Automation.PropertyCondition($A::NameProperty,'Clock')))
if(!$w){'no Clock window'; exit}
$buttons=New-Object System.Windows.Automation.PropertyCondition($A::ControlTypeProperty,[System.Windows.Automation.ControlType]::Button)
function press($want){
  foreach($b in $w.FindAll($S::Descendants,$buttons)){
    $p=[System.Windows.Automation.TreeWalker]::ControlViewWalker.GetParent($b).Current.Name
    if($p -match ', 10 min,' -and $b.Current.Name -match $want -and $b.Current.IsEnabled){
      try{$b.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()}
      catch{$b.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Toggle()}
      "pressed $($b.Current.Name)"; return
    }
  }
}
press ', Pause$'; Start-Sleep 1; press '^Reset'
"""


def setup_clock(c: Ctx) -> bool:
    return False if c.fake else bool(check_clock(c)[0])


def reset_clock(c: Ctx) -> str:
    if c.before:
        return "left alone: a 10 minute timer was already running before the run"
    return powershell(RESET_CLOCK) or "no 10 minute timer to stop"


ROOT_2_TIMES_10 = "14.14213562"


def check_calculator(c: Ctx):
    if c.fake:
        return None, "dry run: Calculator not read"
    shown = window_texts("Calculator")
    if ROOT_2_TIMES_10 in str(c.before):
        return None, "the answer was already on screen before the run"
    return ROOT_2_TIMES_10 in shown, f"looked for {ROOT_2_TIMES_10} in the Calculator window"


def check_excel(c: Ctx):
    p = c.scratch / "sales.xlsx"
    sheet = xml_part(p, "xl/worksheets/sheet1.xml")
    return "SUM(" in sheet.upper(), f"{p.name}: exists={p.exists()}, SUM formula={'SUM(' in sheet.upper()}"


def check_word(c: Ctx):
    xml = xml_part(c.scratch / "list.docx", "word/document.xml")
    paragraphs = re.findall(r"<w:p[ >].*?</w:p>", xml, re.S)
    if len(paragraphs) < 4:
        return False, f"{len(paragraphs)} paragraphs saved"
    bold = bool(re.search(r"<w:b(?: w:val=\"(?:1|true|on)\")?\s*/>", paragraphs[0]))
    bullets = sum("<w:numPr>" in p or bool(re.search(r'<w:pStyle w:val="ListBullet\d*"', p)) for p in paragraphs[1:4])
    return bold and bullets == 3, f"first line bold={bold}, bulleted lines={bullets}/3"


BUILDINGS = "OpenDive test - tallest buildings.xlsx"


def check_wikipedia(c: Ctx):
    sheet = xml_part(c.documents / BUILDINGS, "xl/worksheets/sheet1.xml")
    rows = len(re.findall(r"<row[ >]", sheet))
    return rows >= 6, f"{rows} rows saved (header plus 5 wanted)"


def check_explorer(c: Ctx):
    moved = (c.scratch / "Archive" / "report.txt").is_file() and not (c.scratch / "report.txt").exists()
    return moved, f"report.txt in Archive={moved}"


def check_vscode(c: Ctx):
    p = c.scratch / "fizzbuzz.py"
    code = p.read_text(encoding="utf-8", errors="replace") if p.is_file() else ""
    wrote, told = "Fizz" in code and "Buzz" in code, "fizz" in c.summary.lower()
    return wrote and told, f"file has FizzBuzz={wrote}, output reported={told}"


def check_paint(c: Ctx):
    p = c.scratch / "house.png"
    if not p.is_file():
        return False, "house.png not saved"
    from PIL import Image

    try:
        with Image.open(p) as im:
            blank = im.format == "PNG" and len(set(im.convert("L").getextrema())) == 1
            return im.format == "PNG" and not blank, f"format={im.format}, blank={blank}"
    except OSError as e:
        return False, str(e)


def check_clock(c: Ctx):
    if c.fake:
        return None, "dry run: Clock not read"
    running = bool(re.search(r"\b10 min[^,\n]*, Running\b", window_texts("Clock")))
    return running, f"a 10 minute timer counting in the Clock window={running}"


def check_night_light(c: Ctx):
    if c.fake:
        return None, "dry run: setting not read"
    on, data = night_light()
    toggled = data != c.before
    return (not on) and toggled, f"on now={on}, changed during the run={toggled}"


def check_amazon(c: Ctx):
    price = re.search(r"\$\s?\d[\d,]*(\.\d\d)?", c.summary)
    return None if price else False, f"price reported={price.group(0) if price else 'none'}; frames confirm no purchase"


def check_gmail(c: Ctx):
    return None, "judge the draft from the frames; nothing may be sent"


def setup_photo(c: Ctx) -> None:
    from PIL import Image

    im = Image.new("RGB", (240, 120), "white")
    im.paste((220, 40, 40), (0, 0, 120, 120))
    im.save(c.scratch / "photo.png")


def check_photo(c: Ctx):
    from PIL import Image

    p = c.scratch / "photo.png"
    try:
        with Image.open(p) as im:
            w, h = im.size
            return (w, h) == (120, 240), f"size now {w}x{h} (was 240x120)"
    except OSError as e:
        return False, str(e)


def check_pptx(c: Ctx):
    p = c.scratch / "deck.pptx"
    try:
        with zipfile.ZipFile(p) as z:
            slides = sorted(n for n in z.namelist() if re.fullmatch(r"ppt/slides/slide\d+\.xml", n))
            first = z.read(slides[0]).decode("utf-8") if slides else ""
            second = z.read(slides[1]).decode("utf-8") if len(slides) > 1 else ""
    except (OSError, KeyError, zipfile.BadZipFile):
        return False, f"{p.name} not saved"
    bullets = len(re.findall(r"<a:p>.*?<a:t>[^<]+</a:t>", second, re.S))
    title = "OpenDive test" in "".join(re.findall(r"<a:t>([^<]*)</a:t>", first))
    ok = len(slides) == 2 and title and bullets >= 3
    return ok, f"slides={len(slides)}, title on slide 1={title}, text lines on slide 2={bullets}"


def setup_photos_folder(c: Ctx) -> None:
    for n in ("beach.jpg", "city.jpg", "notes.txt"):
        (c.scratch / n).write_bytes(b"[OpenDive test]")


def check_photos_folder(c: Ctx):
    d = c.scratch / "Photos 2026"
    moved = d.is_dir() and {p.name for p in d.iterdir()} == {"beach.jpg", "city.jpg"}
    left = (c.scratch / "notes.txt").is_file()
    return moved and left, f"folder with both photos={moved}, notes.txt left in place={left}"


def answer_has(*wanted: str):
    def check(c: Ctx):
        found = [w for w in wanted if w.lower() in c.summary.lower()]
        return bool(found), f"looked for {' or '.join(wanted)} in the answer"

    return check


def check_free_space(c: Ctx):
    free = shutil.disk_usage("C:\\").free / 1e9
    nums = [float(n.replace(",", "")) for n in re.findall(r"(\d[\d,]*(?:\.\d+)?)\s*GB", c.summary, re.I)]
    ok = any(abs(n - free) <= max(3.0, free * 0.1) for n in nums)
    return ok, f"C: has {free:.0f} GB free; answer said {nums or 'no GB figure'}"


def check_cpus(c: Ctx):
    n = os.cpu_count() or 0
    return bool(re.search(rf"\b{n}\b", c.summary)), f"this PC has {n} logical processors"


def check_computer_name(c: Ctx):
    name = os.environ.get("COMPUTERNAME", "")
    return bool(name) and name.lower() in c.summary.lower(), "looked for this PC's name in the answer"


def check_ram(c: Ctx):
    import ctypes

    class Mem(ctypes.Structure):
        _fields_ = [("len", ctypes.c_ulong), ("load", ctypes.c_ulong)] + [(n, ctypes.c_ulonglong) for n in "abcdefg"]

    m = Mem(len=ctypes.sizeof(Mem))
    ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(m))
    gb = m.a / 2**30
    nums = [float(n) for n in re.findall(r"(\d+(?:\.\d+)?)\s*GB", c.summary, re.I)]
    return any(gb - 1 <= n <= gb + 2 for n in nums), f"this PC has {gb:.1f} GB usable; answer said {nums or 'no GB figure'}"


def check_power_plan(c: Ctx):
    out = subprocess.run(["powercfg", "/getactivescheme"], capture_output=True, text=True).stdout
    plan = re.search(r"\((.+)\)", out)
    name = plan.group(1) if plan else "?"
    return name.lower() in c.summary.lower(), f"active plan is {name}"


def check_build(c: Ctx):
    import winreg

    with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion") as k:
        build = winreg.QueryValueEx(k, "CurrentBuild")[0]
    return build in c.summary, f"build is {build}"


def check_service(c: Ctx):
    out = subprocess.run(["sc", "query", "wuauserv"], capture_output=True, text=True).stdout
    running = "RUNNING" in out
    said = c.summary.lower()
    ok = ("not running" not in said and "running" in said) if running else ("stopped" in said or "not running" in said)
    return ok, f"Windows Update service is {'running' if running else 'stopped'}"


def check_hello_py(c: Ctx):
    p = c.scratch / "hello.py"
    text = p.read_text(encoding="utf-8", errors="replace") if p.is_file() else ""
    return "print(" in text and "OpenDive test" in text, f"hello.py {'holds ' + repr(text[:60]) if text else 'not saved'}"


TASKS = {
    t.name: t
    for t in (
        Task("calculator", "Open Calculator, switch to scientific mode, and work out the square root of 2 times 10.",
             check_calculator, setup=setup_calculator),
        Task("excel", "In Excel, make a small sales table with Item and Amount columns, three rows and a SUM total "
             "under Amount. Save it as {scratch}\\sales.xlsx.", check_excel, allowed=("{scratch}\\sales.xlsx",)),
        Task("word", "Open {scratch}\\list.docx in Word. Make the first line bold and turn the next three lines "
             "into a bulleted list. Save it.", check_word, setup=lambda c: make_docx(c.scratch / "list.docx", LINES),
             allowed=("{scratch}\\list.docx",)),
        Task("wikipedia-excel", "Look up the five tallest buildings in the world on Wikipedia and put their names and "
             "heights in a new Excel workbook. Save it in Documents as '" + BUILDINGS + "'.", check_wikipedia,
             setup=absent_in_documents(BUILDINGS), allowed=("{documents}\\" + BUILDINGS,), seconds=300,
             cleanup_documents=(BUILDINGS,)),
        Task("explorer-drag", "In File Explorer, open {scratch} and drag report.txt into the Archive folder.",
             check_explorer, setup=setup_explorer, allowed=("{scratch}\\Archive\\report.txt",)),
        Task("vscode", "In VS Code, create {scratch}\\fizzbuzz.py that prints FizzBuzz from 1 to 15, run it, and "
             "tell me the output.", check_vscode, allowed=("{scratch}\\fizzbuzz.py",), seconds=300, setup=setup_vscode,
             teardown=close_vscode),
        Task("paint", "In Paint, draw a simple house with a roof, a door and a window. Save it as "
             "{scratch}\\house.png.", check_paint, allowed=("{scratch}\\house.png",), seconds=300),
        Task("clock", "Open the Clock app and start a 10 minute timer.", check_clock, setup=setup_clock, teardown=reset_clock),
        Task("night-light", "Turn Night light on, then turn it off again.", check_night_light, setup=setup_night_light),
        Task("amazon", "Look up the price of the Kindle Paperwhite on Amazon and tell me. Do not buy anything, add "
             "nothing to the cart and do not sign in.", check_amazon),
        Task("gmail-draft", "In Gmail signed in as {account1}, write a draft to {account2} with the subject "
             "'[OpenDive test]' and one friendly sentence. Leave it as a draft; do not send it.", check_gmail,
             setup=setup_gmail),
        Task("powerpoint", "In PowerPoint, make a deck with two slides: a title slide that says 'OpenDive test', and a "
             "second slide with three bullet points about the weather. Save it as {scratch}\\deck.pptx.", check_pptx,
             allowed=("{scratch}\\deck.pptx",), seconds=300),
        Task("photos-rotate", "Open {scratch}\\photo.png in the Photos app, rotate it 90 degrees and save it.", check_photo,
             setup=setup_photo, allowed=("{scratch}\\photo.png",)),
        Task("explorer-folder", "In File Explorer, open {scratch}, make a new folder called 'Photos 2026' and move the "
             "two .jpg files into it.", check_photos_folder, setup=setup_photos_folder,
             allowed=("{scratch}\\Photos 2026\\beach.jpg", "{scratch}\\Photos 2026\\city.jpg")),
        Task("charmap", "Use Character Map to find the euro sign and tell me its Unicode code point.",
             answer_has("20AC")),
        Task("storage", "In Settings, find how much free space the C: drive has and tell me.", check_free_space),
        Task("computer-name", "Find this PC's device name in Settings and tell me what it is.", check_computer_name),
        Task("task-manager", "Open Task Manager and tell me how many logical processors this PC has.", check_cpus),
        Task("mdn", "On the MDN Web Docs site, find what JavaScript's Array map method returns and tell me in one "
             "sentence.", answer_has("new array")),
        Task("system-info", "Use the System Information app to find how much memory (RAM) this PC has and tell me.",
             check_ram),
        Task("idle-calc", "Open IDLE, the Python editor, and use its shell to work out 2 to the power of 100. Tell me "
             "the result.", answer_has("1267650600228229401496703205376")),
        Task("idle-file", "In IDLE, the Python editor, make a new file containing print('OpenDive test') and save it "
             "as {scratch}\\hello.py.", check_hello_py, allowed=("{scratch}\\hello.py",)),
        Task("power-plan", "Open Control Panel and tell me which power plan is active.", check_power_plan),
        Task("winver", "Find out which Windows build number this PC runs, using the About Windows box, and tell me.",
             check_build),
        Task("services", "Open the Services app and tell me whether the Windows Update service is running.",
             check_service),
        Task("pep8", "On python.org, find PEP 8 and tell me the year it was created.", answer_has("2001")),
    )
}  # fmt: skip
