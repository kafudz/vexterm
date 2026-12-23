#!/usr/bin/env python3
"""Scripted vttest conformance run, using tmux as the reference emulator.

Drives the real `vttest` through menus 1 (cursor movements) and 2 (screen
features) at 80x24. At every "press RETURN" pause, the bytes produced so
far are replayed into vexterm and into tmux, and the two screens compared.

Needs vttest, tmux and `cargo build --example screendump`.
Exit status is 1 if any screen differs. Text only: attributes and colors
are not compared, and 132-column mode is not exercised.
"""
import os, pty, select, signal, subprocess, sys, tempfile, time

DUMP = os.environ.get("SCREENDUMP", "target/debug/examples/screendump")
MENUS = ("1", "2")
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
        os.execvp("vttest", ["vttest", "24x80.80"])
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
    tmux = ["tmux", "-u", "-L", f"conf{os.getpid()}", "-f", "/dev/null"]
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
    return reference


def main():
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
    # Too few pages means vttest was not actually driven.
    return 1 if failures or total < 8 else 0


if __name__ == "__main__":
    sys.exit(main())
