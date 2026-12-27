#!/usr/bin/env python3
"""Scripted vttest conformance run, using tmux as the reference emulator.

Drives the real `vttest` through:
  1  cursor movements
  2  screen features (scroll regions, tabs, origin mode, attributes, ...)
  3  character sets (DEC special graphics / alternate ROM tables)
  8  VT102 insert/delete character and line features
at 80x24. At every "press RETURN" pause, the bytes produced so far are
replayed into vexterm and into tmux, and the two screens compared.
Menus that exercise deliberately unsupported features (double-size lines,
native VT52 mode, interactive keyboard/reports) are excluded and listed in
docs/terminal-compatibility.md.

Needs vttest, tmux and `cargo build --example screendump` (honors
CARGO_TARGET_DIR). Override binaries with VTTEST=, TMUX=, SCREENDUMP=.
Exit status is 1 if any screen differs or too few pages ran.
Text only: attributes, colors, double-size characters and 132-column mode
are covered by tests/vt_conformance.rs, tests/terminfo.rs and the app
matrix in scripts/compatibility.py instead.
"""
import os, pty, select, shutil, signal, subprocess, sys, tempfile, time

TARGET = os.environ.get("CARGO_TARGET_DIR", "target")
DUMP = os.environ.get("SCREENDUMP", os.path.join(TARGET, "debug/examples/screendump"))
VTTEST = os.environ.get("VTTEST", shutil.which("vttest") or "vttest")
TMUX = os.environ.get("TMUX", shutil.which("tmux") or "tmux")
MENUS = tuple(os.environ.get("VTTEST_MENUS", "1,2,3,8").split(","))
QUIET = 0.5  # seconds without output that mean "waiting for a key"


def read_until_quiet(fd, stream):
    start = len(stream)
    deadline = time.time() + 20
    while time.time() < deadline:
        if not select.select([fd], [], [], QUIET)[0]:
            if len(stream) > start:
                break
            continue
        try:
            data = os.read(fd, 4096)
        except OSError:
            break
        if not data:
            break
        stream += data
        if b"\x1b[c" in data or b"\x1b[0c" in data:
            os.write(fd, b"\x1b[?1;2c")
    return bytes(stream[start:])


def record():
    """Yields (label, byte stream up to that pause)."""
    pid, fd = pty.fork()
    if pid == 0:
        os.environ["TERM"] = "vt100"
        os.execv(VTTEST, [VTTEST, "24x80.80"])
    stream = bytearray()
    try:
        read_until_quiet(fd, stream)
        for menu in MENUS:
            os.write(fd, menu.encode() + b"\r")
            for page in range(1, 40):
                chunk = read_until_quiet(fd, stream)
                if b"Enter choice number" in chunk:
                    break
                yield f"menu {menu} page {page}", bytes(stream)
                os.write(fd, b"\r")
            else:
                raise RuntimeError(f"menu {menu} never returned")
    finally:
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)


def tmux_screen(data, directory):
    path = os.path.join(directory, "stream")
    with open(path, "wb") as f:
        f.write(data)
    tmux = [TMUX, "-u", "-L", f"conf{os.getpid()}", "-f", "/dev/null"]
    subprocess.run(
        tmux + ["new-session", "-d", "-x", "80", "-y", "24",
                f"stty raw -echo; cat {path}; tmux -L conf{os.getpid()} wait-for -S done; sleep 30"],
        check=True)
    try:
        subprocess.run(tmux + ["wait-for", "done"], check=True, timeout=20)
        time.sleep(0.2)
        out = subprocess.run(tmux + ["capture-pane", "-p"], check=True,
                             capture_output=True, text=True).stdout
    finally:
        subprocess.run(tmux + ["kill-server"], check=False)
    return normalize(out)


def normalize(text):
    lines = [line.rstrip() for line in text.split("\n")]
    return (lines + [""] * 24)[:24]


def expected_screen(label, reference):
    """Corrects tmux where it departs from what vttest says should appear."""
    if label in ("menu 1 page 3", "menu 1 page 4"):
        # "The left/right margins should have letters in order"
        for i, letter in enumerate("IJKLMNOPQRSTUVWXYZ"):
            reference[2 + i] = letter + " " * 78 + letter.lower()
    elif label == "menu 2 page 2":
        # vttest's custom tab stops put a literal tab in tmux's capture for
        # line 1; line 2 shows the same expected stops with explicit spaces.
        reference[0] = reference[1]
    elif label == "menu 2 page 11":
        # "This line should be at the bottom of the screen"
        reference = [""] * 22 + [
            "This line should be the one above the bottom of the screen. Push <RETURN>",
            "Origin mode test. This line should be at the bottom of the screen.",
        ]
    elif label == "menu 2 page 15":
        # capture-pane prints DEC line drawing cells as their ASCII codes.
        for row, code, glyph in ((11, "q", "\u2500"), (15, "`", "\u25c6")):
            reference[row] = reference[row].replace(code, glyph)
    elif label == "menu 3 page 1":
        # tmux's input parser does not implement DEC special graphics, so
        # its capture prints the raw ASCII bytes. Translate the two table
        # rows (0x5f blank + 0x60..0x7e glyphs) to the VT100 mapping.
        table = str.maketrans({
            "_": " ", "`": "◆", "a": "▒", "b": "␉",
            "c": "␌", "d": "␍", "e": "␊", "f": "°",
            "g": "±", "h": "␤", "i": "␋", "j": "┘",
            "k": "┐", "l": "┌", "m": "└", "n": "┼",
            "o": "⎺", "p": "⎻", "q": "─", "r": "⎼",
            "s": "⎽", "t": "├", "u": "┤", "v": "┴",
            "w": "┬", "x": "│", "y": "≤", "z": "≥",
            "{": "π", "|": "≠", "}": "£", "~": "·",
        })
        for row in (12, 13):
            reference[row] = reference[row].translate(table).rstrip()
    return reference


def main():
    for name, path in (("vttest", VTTEST), ("tmux", TMUX), ("screendump", DUMP)):
        if not os.path.exists(path) and not shutil.which(path):
            print(f"missing required tool: {name} ({path})", file=sys.stderr)
            return 2
    failures = total = 0
    with tempfile.TemporaryDirectory() as directory:
        for label, data in record():
            ours = normalize(subprocess.run(
                [DUMP], input=data, check=True, capture_output=True).stdout.decode())
            reference = expected_screen(label, tmux_screen(data, directory))
            total += 1
            if ours == reference:
                print(f"ok    {label}")
                continue
            failures += 1
            print(f"FAIL  {label}")
            for row, (a, b) in enumerate(zip(ours, reference)):
                if a != b:
                    print(f"  row {row + 1:2}\n    vexterm {a!r}\n    wanted  {b!r}")
    print(f"{total - failures}/{total} screens match")
    # Every selected vttest menu has multiple pages; too few means the
    # driver never actually exercised vttest.
    minimum = max(8, 4 * len(MENUS))
    return 1 if failures or total < minimum else 0


if __name__ == "__main__":
    sys.exit(main())
