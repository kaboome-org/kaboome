#!/usr/bin/env python3
"""Tries the real APKs in a running emulator: sets up a folder in the old one, installs the
new one over it, starts that and puts the widgets on the home screen. Without accounts.

    python3 .github/scripts/android-smoke.py old.apk new.apk out/

Fails if the app crashes, hangs or is not there any more, or if the update loses the task.
Screenshots and the log go to `out/`. The recovery code of the throwaway folder is on none.
"""
import re
import subprocess
import sys
import time
from pathlib import Path
from xml.etree import ElementTree

APP = "dev.kaboome.desktop"
TASK = "Smoketest"


def adb(*args, check=True, timeout=120):
    r = subprocess.run(["adb", *args], capture_output=True, timeout=timeout)
    out = r.stdout.decode(errors="replace")
    if check and r.returncode:
        raise SystemExit(f"adb {' '.join(args)}: {out}{r.stderr.decode(errors='replace')}")
    return out


def shell(*args, check=False):
    return adb("shell", *args, check=check)


class Failed(Exception):
    pass


class Screen:
    """What is on the screen, read through the accessibility tree."""

    def __init__(self, out):
        self.out, self.n = out, 0
        # Where something was tapped before. Some screens are never still long enough to be read.
        self.known = {}

    def shot(self, name):
        self.n += 1
        png = subprocess.run(["adb", "exec-out", "screencap", "-p"], capture_output=True, timeout=60).stdout
        (self.out / f"{self.n:02}-{name}.png").write_bytes(png)

    def nodes(self):
        shell("rm", "-f", "/sdcard/ui.xml")
        said = shell("uiautomator", "dump", "/sdcard/ui.xml")
        if "ERROR" in said:
            print("  screen not readable:", said.strip(), flush=True)
        try:
            tree = ElementTree.fromstring(shell("cat", "/sdcard/ui.xml"))
        except ElementTree.ParseError:
            return []
        found = []
        for n in tree.iter("node"):
            x1, y1, x2, y2 = map(int, re.findall(r"-?\d+", n.get("bounds", "[0,0][0,0]")))
            if x2 > x1 and y2 > y1:
                label = n.get("text") or n.get("content-desc") or n.get("hint") or ""
                found.append((label.strip(), n.get("class", ""), ((x1 + x2) // 2, (y1 + y2) // 2)))
        return found

    def look(self):
        print([(t, c.rsplit(".")[-1], at) for t, c, at in self.nodes() if t], flush=True)

    def find(self, label, wait=60, kind=""):
        """The middle of the first thing with this label (a regular expression)."""
        until = time.time() + wait
        while True:
            seen = self.nodes()
            for text, cls, at in seen:
                if re.search(label, text) and kind in cls:
                    return at
            if time.time() > until:
                return None

    def tap(self, label, wait=60, kind=""):
        at = self.find(label, wait, kind)
        if not at and label in self.known and not self.nodes():
            at = self.known[label]
        self.known[label] = at
        if not at:
            self.shot("missing")
            raise Failed(f"not on the screen: {label}\n  there is: {[t for t, _, _ in self.nodes() if t]}")
        print("tap", label, at, flush=True)
        shell("input", "tap", *map(str, at))
        time.sleep(2)


def alive(when):
    if not shell("pidof", APP).strip():
        raise Failed(f"the app is gone {when}")


def start():
    shell("am", "start", "-W", "-n", f"{APP}/.MainActivity")


def version():
    d = shell("dumpsys", "package", APP)
    return " ".join(re.findall(r"version(?:Name|Code)=\S+", d)[:2])


def set_up(s):
    s.tap(r"^Allow$")
    s.tap(r"^Set up new")
    s.tap(r"I have noted the code safely")
    s.tap(r"^Continue$")
    s.tap(r"^Later$")
    s.tap(r"^Continue$")
    s.tap("", kind="EditText")
    shell("input", "text", TASK)
    s.shot("old-first-task")
    # Closes the keyboard, which covers the button.
    shell("input", "keyevent", "BACK")
    time.sleep(2)
    s.tap(r"^Open calendar$")
    # The tour covers the task list.
    s.tap(r"^Skip$")


def has_task(s, when):
    s.tap(r"^Tasks$")
    if not s.find(f"Edit task .{TASK}", 30):
        s.shot("no-task")
        s.look()
        raise Failed(f"the task is not there {when}")
    s.shot(f"task-{when.split()[-1]}")


def answer_reminder(s, problems):
    """Without tasks for today Kaboome rings when the free time begins, until answered."""
    shell("input", "keyevent", "HOME")
    shell("cmd", "statusbar", "expand-notifications")
    silence = r"(?i)^silence$"
    at = s.find(silence, 60)
    s.shot("reminder")
    if at:
        # Once the notifications stand still.
        time.sleep(2)
        shell("input", "tap", *map(str, s.find(silence, 5) or at))
        time.sleep(8)
        s.shot("reminder-answered")
        if s.find(silence, 0):
            problems.append("the reminder does not stop ringing")
    print("reminder answered:", bool(at), flush=True)
    shell("cmd", "statusbar", "collapse")
    time.sleep(2)


def touch(what, x, y, pause):
    shell("input", "motionevent", what, str(x), str(y))
    time.sleep(pause)


def add_widget(s, label, page):
    """Through the launcher's own list of widgets, like a user, each to a page of its own."""
    name = label.split()[-1].lower()
    shell("input", "keyevent", "HOME")
    time.sleep(3)
    for _ in range(page):
        shell("input", "swipe", "900", "1500", "150", "1500", "200")
        time.sleep(2)
    shell("input", "swipe", "540", "1500", "540", "1500", "1500")
    time.sleep(2)
    s.tap(r"^Widgets$", wait=20)
    s.tap(r"Search", wait=20)
    shell("input", "text", APP.split(".")[1])
    time.sleep(3)
    s.tap(r"^Kaboome$", wait=20, kind="TextView")
    time.sleep(3)
    preview = None
    for _ in range(4):
        preview = s.find(f"^{label}$", 5, "LauncherAppWidgetHostView")
        if preview and 500 < preview[1] < 1900:
            break
        shell("input", "swipe", "100", "1600", "100", "1000", "800")
        time.sleep(2)
    if not preview:
        s.shot(f"no-widget-{name}")
        raise Failed(f"the launcher has no widget {label}")
    touch("DOWN", *preview, 2)
    touch("MOVE", preview[0], preview[1] - 60, 1)
    touch("MOVE", 540, 900, 2)
    touch("MOVE", 1075, 900, 3)
    touch("MOVE", 540, 900, 2)
    touch("UP", 540, 900, 4)
    s.shot(f"widget-{name}")
    s.look()


def main(old, new, out):
    out.mkdir(parents=True, exist_ok=True)
    s = Screen(out)
    problems = []
    # The emulator is slow and its own apps may hang: no dialogs about that. If Kaboome does,
    # the log says so.
    shell("settings", "put", "global", "hide_error_dialogs", "1")
    # Online, Google's services update themselves, and Android ends the apps that use them.
    shell("cmd", "connectivity", "airplane-mode", "enable")
    time.sleep(30)
    adb("logcat", "-G", "16M")
    adb("logcat", "-c")
    try:
        adb("install", old, timeout=300)
        print("old:", version(), flush=True)
        start()
        time.sleep(15)
        s.shot("old-first-start")
        alive("after the first start of the old version")
        set_up(s)
        s.shot("old-set-up")
        has_task(s, "in the old version")
        adb("install", "-r", new, timeout=300)
        print("new:", version(), flush=True)
        start()
        time.sleep(20)
        s.shot("new-after-update")
        alive("after the update")
        has_task(s, "after the update")
        answer_reminder(s, problems)
        for page, label in enumerate(["Kaboome", "Kaboome · Mail", "Kaboome · Today"]):
            add_widget(s, label, page)
    except Failed as e:
        problems.append(str(e))
    log = adb("logcat", "-d", "-b", "main,system,crash")
    (out / "logcat.txt").write_text(log)
    (out / "widgets.txt").write_text(shell("dumpsys", "appwidget"))
    (out / "exits.txt").write_text(shell("dumpsys", "activity", "exit-info", APP))
    crashes = rf"Process: {APP}|Fatal signal|>>> {APP} <<<|ANR in {APP}|panicked at"
    problems += [line for line in log.splitlines() if re.search(crashes, line)][:40]
    for p in problems:
        print("PROBLEM:", p)
    sys.exit(bool(problems))


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2], Path(sys.argv[3]))
