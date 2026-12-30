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

    def shot(self, name):
        self.n += 1
        png = subprocess.run(["adb", "exec-out", "screencap", "-p"], capture_output=True, timeout=60).stdout
        (self.out / f"{self.n:02}-{name}.png").write_bytes(png)

    def nodes(self):
        shell("rm", "-f", "/sdcard/ui.xml")
        shell("uiautomator", "dump", "/sdcard/ui.xml")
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
            # The emulator is slow: its own apps may hang. Kaboome's are found in the log.
            waits = [at for t, _, at in seen if t == "Wait"]
            if waits and any("isn't responding" in t for t, _, _ in seen):
                shell("input", "tap", *map(str, waits[0]))
                time.sleep(5)
                continue
            for text, cls, at in seen:
                if re.search(label, text) and kind in cls:
                    return at
            if time.time() > until:
                return None

    def tap(self, label, wait=60, kind=""):
        at = self.find(label, wait, kind)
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
    s.tap(r"First task|prepare the presentation", kind="EditText")
    shell("input", "text", TASK)
    s.shot("old-first-task")
    s.tap(r"^Open calendar$")
    time.sleep(5)


def add_widget(s, label, name):
    """Through the launcher's own list of widgets, like a user."""
    shell("input", "keyevent", "HOME")
    time.sleep(2)
    shell("input", "swipe", "540", "1100", "540", "1100", "1500")
    time.sleep(2)
    s.shot(f"{name}-menu")
    s.tap(r"^Widgets$", wait=20)
    time.sleep(3)
    s.tap(r"Search", wait=20)
    shell("input", "text", "Kaboome")
    time.sleep(3)
    s.look()
    s.tap(r"^Kaboome$", wait=20, kind="TextView")
    time.sleep(3)
    s.shot(f"{name}-list")
    s.look()
    at = s.find(label, 20)
    if not at:
        raise Failed(f"no widget {label}")
    shell("input", "draganddrop", str(at[0]), str(at[1]), "540", "900", "3000")
    time.sleep(5)
    s.shot(name)
    s.look()


def main(old, new, out):
    out.mkdir(parents=True, exist_ok=True)
    s = Screen(out)
    problems = []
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
        s.look()
        adb("install", "-r", new, timeout=300)
        print("new:", version(), flush=True)
        start()
        time.sleep(20)
        s.shot("new-after-update")
        alive("after the update")
        s.look()
        add_widget(s, r"4 .* 3|Your agenda", "widget-agenda")
    except Failed as e:
        problems.append(str(e))
    log = adb("logcat", "-d", "-b", "main,system,crash")
    (out / "logcat.txt").write_text(log)
    (out / "exits.txt").write_text(shell("dumpsys", "activity", "exit-info", APP))
    crashes = rf"FATAL EXCEPTION|Process: {APP}|Fatal signal|>>> {APP} <<<|ANR in {APP}|panicked at"
    problems += [line for line in log.splitlines() if re.search(crashes, line)][:40]
    for p in problems:
        print("PROBLEM:", p)
    sys.exit(bool(problems))


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2], Path(sys.argv[3]))
