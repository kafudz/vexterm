#!/usr/bin/env python3
# Run: cargo build --example screendump_cursor && python3 scripts/differential_fuzz.py --seeds 80 --ops 30
# Known tmux deviations (not vexterm bugs): pending-wrap state with ICH/DCH/ECH/REP, DECRC without prior DECSC restoring DECAWM, CHT/HPR/VPR, IL/DL outside region, DECOM+DECSTBM homing, leading combining marks (vexterm draws a dotted circle, tmux drops the mark), insert-mode shifts after TAB (tmux tab cells block the shift), cursor_x == width for pending wrap.
"""Differential fuzz: random VT streams through vexterm (screendump_cursor) vs tmux.

Usage: difffuzz.py [--seeds N] [--ops N] [--start S] [--vocab NAME]
Compares visible text (rstripped) and cursor position at 80x24.
Prints each differing seed, minimised by greedy op removal.
"""
import argparse, os, random, subprocess, sys, tempfile, time

DUMP = os.environ.get("DUMPCUR", "target/debug/examples/screendump_cursor")
TMUX = "tmux"
SOCK = f"dfz{os.getpid()}"

WORDS = ["hello", "abc", "XYZ", "0123456789", "the quick brown fox", "~", "...", "ab cd"]
WIDE = ["你", "好", "世界", "漢字", "ｱ", "ｲ"]
COMB = ["e\u0301", "a\u0308", "\u0301"]

class Gen:
    def __init__(self, rng, vocab):
        self.rng, self.vocab = rng, vocab
        self.top, self.bot = 1, 24
        self.last_text = False

    def region_row(self):
        return self.rng.randint(self.top, self.bot)

    def op(self):
        rng, n = self.rng, (lambda hi=30: self.rng.randint(0, hi))
        ops = []
        ops.append((10, lambda: ("t", rng.choice(WORDS))))
        ops.append((6, lambda: ("t", "x" * rng.randint(1, 100))))
        ops.append((3, lambda: ("m", rng.choice(["\r", "\n", "\r\n", "\b", "\t"]))))
        ops.append((5, lambda: ("m", f"\x1b[{n(30)};{n(90)}H")))
        ops.append((3, lambda: ("m", f"\x1b[{n(30)};{n(90)}f")))
        ops.append((5, lambda: ("m", f"\x1b[{n(30) or ''}" + rng.choice("ABCD"))))
        ops.append((2, lambda: ("m", f"\x1b[{n(30) or ''}" + rng.choice("EF"))))
        ops.append((2, lambda: ("m", f"\x1b[{n(90) or ''}" + rng.choice("G`"))))
        ops.append((2, lambda: ("m", f"\x1b[{n(30) or ''}d")))
        ops.append((3, lambda: ("m", f"\x1b[{rng.choice(['', '0', '1', '2'])}J")))
        ops.append((3, lambda: ("m", f"\x1b[{rng.choice(['', '0', '1', '2'])}K")))
        ops.append((3, lambda: ("m", f"\x1b[{n(10) or ''}@")))
        ops.append((3, lambda: ("m", f"\x1b[{n(10) or ''}P")))
        ops.append((3, lambda: ("m", f"\x1b[{n(10) or ''}X")))
        ops.append((3, lambda: ("m", f"\x1b[{self.region_row()};{n(80)}H\x1b[{n(6) or ''}L")))
        ops.append((3, lambda: ("m", f"\x1b[{self.region_row()};{n(80)}H\x1b[{n(6) or ''}M")))
        ops.append((2, lambda: ("m", f"\x1b[{n(4) or ''}S")))
        ops.append((2, lambda: ("m", f"\x1b[{n(4) or ''}T")))
        ops.append((2, lambda: ("rep", f"\x1b[{n(10) or ''}b")))
        ops.append((3, lambda: ("r", None)))
        ops.append((1, lambda: ("r0", "\x1b[r")))
        ops.append((2, lambda: ("m", rng.choice(["\x1bD", "\x1bE", "\x1bM"]))))
        ops.append((2, lambda: ("m", rng.choice(["\x1b7", "\x1b8"]))))
        ops.append((2, lambda: ("m", "\x1b[?7" + rng.choice("hl"))))
        ops.append((2, lambda: ("m", "\x1b[4" + rng.choice("hl"))))
        ops.append((1, lambda: ("m", "\x1bH")))
        ops.append((1, lambda: ("m", rng.choice(["\x1b[g", "\x1b[3g", "\x1b[0g"]))))
        ops.append((2, lambda: ("m", f"\x1b[{n(5) or ''}Z")))
        ops.append((1, lambda: ("m", "\x1b[?6" + rng.choice("hl"))))
        ops.append((2, lambda: ("m", rng.choice(["\x1b[s", "\x1b[u"]))))
        ops.append((1, lambda: ("m", rng.choice(["\x1b(0", "\x1b(B", "\x0e", "\x0f"]))))
        ops.append((1, lambda: ("m", "\x1b[?7" + rng.choice("hl"))))
        ops.append((1, lambda: ("m", "\x1bH")))
        ops.append((1, lambda: ("m", "\x1b#8")))
        if self.vocab in ("wide", "all"):
            ops.append((8, lambda: ("t", rng.choice(WIDE))))
            ops.append((3, lambda: ("t", rng.choice(COMB))))
        total = sum(w for w, _ in ops)
        x = rng.random() * total
        for w, f in ops:
            x -= w
            if x <= 0:
                break
        kind, text = f()
        if kind == "rep" and not self.last_text:
            kind, text = "t", "r"
        if kind == "r":
            t = rng.randint(1, 12); b = rng.randint(t + 2, 24)
            self.top, self.bot = t, b
            text = f"\x1b[{t};{b}r"
        elif kind == "r0":
            self.top, self.bot = 1, 24
        self.last_text = kind in ("t", "rep")
        return text

def run_vex(data):
    p = subprocess.run([DUMP], input=data.encode(), capture_output=True, timeout=10)
    lines = p.stdout.decode(errors="replace").split("\n")
    cur = [l for l in lines if l.startswith("CURSOR ")][-1].split()
    screen = [l.expandtabs(8).rstrip() for l in lines if not l.startswith("CURSOR ")][:24]
    return (screen + [""] * 24)[:24], (int(cur[1]), int(cur[2]))

def run_tmux(data, tag):
    path = f"/tmp/dfz_{os.getpid()}_{tag}.bin"
    with open(path, "wb") as f:
        f.write(data.encode())
    sess = f"s{tag}"
    base = [TMUX, "-u", "-L", SOCK, "-f", "/dev/null"]
    subprocess.run(base + ["new-session", "-d", "-s", sess, "-x", "80", "-y", "24",
        f"stty raw -echo; cat {path}; {TMUX} -L {SOCK} wait-for -S {sess}; sleep 20"], check=True)
    try:
        subprocess.run(base + ["wait-for", sess], check=True, timeout=10)
        time.sleep(0.05)
        out = subprocess.run(base + ["capture-pane", "-p", "-t", sess], capture_output=True, text=True).stdout
        cur = subprocess.run(base + ["display-message", "-p", "-t", sess, "#{cursor_x} #{cursor_y}"],
                             capture_output=True, text=True).stdout.split()
    finally:
        subprocess.run(base + ["kill-session", "-t", sess], capture_output=True)
        os.unlink(path)
    # tmux capture prints tab stops as literal TAB bytes; expand them so
    # the comparison is about screen cells, not capture encoding.
    lines = [l.expandtabs(8).rstrip() for l in out.split("\n")]
    return (lines + [""] * 24)[:24], (int(cur[0]), int(cur[1]))

def differs(ops, tag, compare_cursor=True):
    data = "".join(ops)
    a = run_vex(data)
    b = run_tmux(data, tag)
    if a[0] != b[0]:
        return True
    return compare_cursor and a[1] != b[1]

def minimise(ops, tag, cc):
    i = 0
    while i < len(ops):
        trial = ops[:i] + ops[i + 1:]
        if trial and differs(trial, tag, cc):
            ops = trial
        else:
            i += 1
    return ops

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--seeds", type=int, default=100)
    ap.add_argument("--ops", type=int, default=40)
    ap.add_argument("--start", type=int, default=0)
    ap.add_argument("--vocab", default="ascii")
    ap.add_argument("--nocursor", action="store_true")
    ap.add_argument("--max-differing", type=int, default=None,
                    help="exit 1 if more than N seeds differ (CI budget for known tmux deviations)")
    a = ap.parse_args()
    bad = 0
    for seed in range(a.start, a.start + a.seeds):
        rng = random.Random(seed)
        g = Gen(rng, a.vocab); ops = [g.op() for _ in range(a.ops)]
        tag = f"{seed}"
        if differs(ops, tag, not a.nocursor):
            bad += 1
            small = minimise(ops, tag, not a.nocursor)
            data = "".join(small)
            va, vc = run_vex(data)
            ta, tc = run_tmux(data, tag + "m")
            print(f"--- seed {seed}: minimal {len(small)} ops: {small!r}")
            for r, (x, y) in enumerate(zip(va, ta)):
                if x != y:
                    print(f"  row{r}: vex={x!r}\n        tmx={y!r}")
            if vc != tc:
                print(f"  cursor: vex={vc} tmux={tc}")
    subprocess.run([TMUX, "-L", SOCK, "kill-server"], capture_output=True)
    print(f"done: {a.seeds} seeds, {bad} differing")
    if a.max_differing is not None and bad > a.max_differing:
        print(f"FAIL: {bad} differing seeds exceeds budget {a.max_differing}")
        sys.exit(1)

if __name__ == "__main__":
    main()
