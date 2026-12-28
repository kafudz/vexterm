#!/usr/bin/env python3
"""Headless terminal compatibility matrix for real applications.

Compiles `vexterm.info` with `tic`, validates the compiled capabilities with
`infocmp`/`tput`, then drives Vim, Neovim, tmux, Bash, Fish and Zsh inside a
real PTY with `TERM=vexterm-256color` and the compiled terminfo. Terminal
queries are answered with the same replies as vexterm's terminal model
(primary/secondary DA, DSR, OSC 10/11/12); the resulting byte stream is
rendered by `screendump` and the visible screen is asserted.

Prerequisites:
  cargo build --locked --example screendump   (honors CARGO_TARGET_DIR)
  tic, infocmp, tput from ncurses
and the applications being tested on PATH (or VIM=, NVIM=, TMUX=, BASH=,
FISH=, ZSH= overrides). Missing applications are reported as SKIP; pass
`--strict` to make any skip fail the run.

Exit status: 0 when all run checks pass (and, with --strict, none skipped),
1 on a failed check, 2 when a required harness tool is missing.
"""
import argparse
import os
import pty
import re
import select
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARGET = os.environ.get("CARGO_TARGET_DIR", str(ROOT / "target"))
DUMP = os.environ.get("SCREENDUMP", os.path.join(TARGET, "debug/examples/screendump"))
TERM = "vexterm-256color"
LINES, COLS = 24, 80
TIMEOUT = 8.0

# Replies emitted by vexterm's terminal model for the queries applications
# use during startup. OSC 10/11/12 values are the default theme colours.
OSC_REPLIES = {
    b"10": b"rgb:d7d7/dcdc/e1e1",
    b"11": b"rgb:1212/1313/1414",
    b"12": b"rgb:6c6c/b6b6/ffff",
}
QUERY_RE = re.compile(
    rb"\x1b\[>(?:0)?c"
    rb"|\x1b\[(?:0)?c"
    rb"|\x1b\[(?:\?)?(?:5|6)n"
    rb"|\x1b\](10|11|12);\?(?:\x07|\x1b\\|\x9c)"
)


class SkipCheck(Exception):
    pass


def find_tool(env_name, default):
    explicit = os.environ.get(env_name)
    if explicit:
        return explicit if os.path.exists(explicit) or shutil.which(explicit) else None
    return shutil.which(default)


def query_response(match):
    seq = match.group(0)
    if seq.startswith(b"\x1b]"):
        command = match.group(1)
        terminator = b"\x9c" if seq.endswith(b"\x9c") else (
            b"\x1b\\" if seq.endswith(b"\x1b\\") else b"\x07"
        )
        return b"\x1b]" + command + b";" + OSC_REPLIES[command] + terminator
    if seq.endswith(b"n"):
        if seq.endswith(b"5n"):
            return b"\x1b[0n"
        return b"\x1b[?1;1R" if seq.startswith(b"\x1b[?") else b"\x1b[1;1R"
    if seq.startswith(b"\x1b[>"):
        return b"\x1b[>0;1;0c"
    return b"\x1b[?6c"


class Session:
    """A child on a PTY, with terminal query replies and screen snapshots."""

    def __init__(self, argv, env, cwd):
        self.output = bytearray()
        self.query_tail = b""
        self.fd = None
        self.status = None
        pid, fd = pty.fork()
        if pid == 0:
            try:
                os.chdir(cwd)
                os.execvpe(argv[0], argv, env)
            finally:
                os._exit(127)
        self.pid = pid
        self.fd = fd

    def _poll(self):
        if self.status is None:
            try:
                pid, status = os.waitpid(self.pid, os.WNOHANG)
            except ChildProcessError:
                self.status = 0
                return
            if pid:
                self.status = os.waitstatus_to_exitcode(status)

    @property
    def exited(self):
        self._poll()
        return self.status is not None

    def _answer_queries(self, data):
        buffer = self.query_tail + data
        replies = bytearray()
        last = 0
        for match in QUERY_RE.finditer(buffer):
            replies += query_response(match)
            last = match.end()
        if replies and self.fd is not None:
            try:
                os.write(self.fd, bytes(replies))
            except OSError:
                pass
        self.query_tail = buffer[last:][-160:]

    def _read(self, timeout):
        if self.fd is None:
            time.sleep(timeout)
            return
        if not select.select([self.fd], [], [], timeout)[0]:
            return
        try:
            data = os.read(self.fd, 65536)
        except OSError:
            data = b""
        if not data:
            try:
                os.close(self.fd)
            except OSError:
                pass
            self.fd = None
            return
        self.output.extend(data)
        self._answer_queries(data)

    def send(self, data):
        deadline = time.monotonic() + 2.0
        while data and time.monotonic() < deadline:
            try:
                written = os.write(self.fd, data)
            except OSError as error:
                raise RuntimeError(f"write to child failed: {error}") from error
            data = data[written:]

    def screen(self):
        return render(bytes(self.output))

    def wait_for(self, predicate, what, timeout=TIMEOUT):
        deadline = time.monotonic() + timeout
        screen = None
        last_len = -1
        last_render = 0.0
        while time.monotonic() < deadline:
            self._read(0.05)
            now = time.monotonic()
            if len(self.output) != last_len and (screen is None or now - last_render >= 0.08):
                last_len = len(self.output)
                last_render = now
                screen = self.screen()
                if predicate(screen):
                    return screen
            if self.exited:
                break
        screen = self.screen()
        if predicate(screen):
            return screen
        shown = "\n".join(f"  {i + 1:2}: {line!r}" for i, line in enumerate(screen))
        raise AssertionError(f"timed out waiting for {what}; screen:\n{shown}")

    def terminate(self):
        self._poll()
        if self.status is None:
            try:
                os.kill(self.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            deadline = time.monotonic() + 1.0
            while time.monotonic() < deadline and not self.exited:
                time.sleep(0.02)
            if not self.exited:
                try:
                    os.kill(self.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            deadline = time.monotonic() + 1.0
            while time.monotonic() < deadline and not self.exited:
                time.sleep(0.02)
        if self.fd is not None:
            try:
                os.close(self.fd)
            except OSError:
                pass
            self.fd = None


def render(data):
    result = subprocess.run([DUMP], input=data, capture_output=True, check=True)
    lines = result.stdout.decode("utf-8", "replace").split("\n")
    if lines and lines[-1] == "":
        lines.pop()
    lines = [line.rstrip() for line in lines]
    lines += [""] * max(0, LINES - len(lines))
    return lines[:LINES]


def exact_line(expected):
    return lambda screen: any(line.strip() == expected for line in screen)


def contains(fragment):
    return lambda screen: any(fragment in line for line in screen)


def zsh_module_override(zsh, env):
    probe = subprocess.run(
        [zsh, "-f", "-c", "print -r -- $module_path"],
        env=env,
        capture_output=True,
        text=True,
        timeout=5,
        check=False,
    )
    if probe.returncode == 0:
        paths = probe.stdout.strip().split(":")
        if paths and all(Path(path).is_dir() for path in paths if path):
            return None
    zsh_path = Path(zsh)
    if not zsh_path.is_absolute():
        zsh_path = Path.cwd() / zsh_path
    parent = zsh_path.parent.parent
    candidates = []
    for base in (parent / "lib/zsh", parent / "lib64/zsh"):
        if base.is_dir():
            candidates.extend(
                path for path in sorted(base.iterdir())
                if (path / "zsh/zle.so").is_file()
            )
    if not candidates:
        return None
    return str(candidates[-1])


class Harness:
    def __init__(self, strict):
        self.strict = strict
        self.passed = 0
        self.failed = 0
        self.skipped = 0
        self.tmp = tempfile.TemporaryDirectory(prefix="vexterm-compat-")
        self.root = Path(self.tmp.name)
        self.terminfo = self.root / "terminfo"
        self.tools = {
            name: find_tool(env, default)
            for name, env, default in (
                ("tic", "TIC", "tic"),
                ("infocmp", "INFOCMP", "infocmp"),
                ("tput", "TPUT", "tput"),
                ("bash", "BASH", "bash"),
                ("zsh", "ZSH", "zsh"),
                ("fish", "FISH", "fish"),
                ("vim", "VIM", "vim"),
                ("nvim", "NVIM", "nvim"),
                ("tmux", "TMUX", "tmux"),
            )
        }

    def isolated(self, name):
        home = self.root / name / "home"
        work = self.root / name / "work"
        for directory in (home, work):
            directory.mkdir(parents=True, exist_ok=True)
        return home, work

    def env(self, home, extra=None):
        env = os.environ.copy()
        for key in (
            "TMUX", "TMUX_PANE", "TERMINFO_DIRS", "TERMCAP", "BASH_ENV", "ENV",
            "ZDOTDIR", "PROMPT_COMMAND", "VIMINIT", "NVIM_APPNAME",
        ):
            env.pop(key, None)
        env.update(
            {
                "TERM": TERM,
                "TERM_PROGRAM": "vexterm",
                "COLORTERM": "truecolor",
                "TERMINFO": str(self.terminfo),
                "LANG": "C.UTF-8",
                "LC_ALL": "C.UTF-8",
                "HOME": str(home),
                "XDG_CONFIG_HOME": str(home / ".config"),
                "XDG_DATA_HOME": str(home / ".local/share"),
                "XDG_STATE_HOME": str(home / ".local/state"),
                "XDG_CACHE_HOME": str(home / ".cache"),
            }
        )
        if extra:
            env.update(extra)
        return env

    def require(self, name):
        if name not in self.tools:
            tool = find_tool(name.upper(), name)
            if not tool:
                raise SkipCheck(f"{name} not installed (set {name.upper()}=PATH)")
            self.tools[name] = tool
        if not self.tools[name]:
            raise SkipCheck(f"{name} not installed (set {name.upper()}=PATH)")
        return self.tools[name]

    def record(self, name, outcome, detail):
        print(f"{outcome:<4}  {name}: {detail}", flush=True)
        if outcome == "ok":
            self.passed += 1
        elif outcome == "FAIL":
            self.failed += 1
        else:
            self.skipped += 1

    def run_check(self, name, function):
        try:
            detail = function() or ""
        except SkipCheck as error:
            self.record(name, "SKIP", str(error))
        except Exception as error:  # keep running the rest of the matrix
            self.record(name, "FAIL", f"{type(error).__name__}: {error}")
        else:
            self.record(name, "ok", detail)

    # ------------------------------------------------------------------
    # terminfo checks
    # ------------------------------------------------------------------

    def compile_terminfo(self):
        tic = self.tools["tic"]
        if not tic:
            return False, "tic not installed (set TIC=PATH)"
        self.terminfo.mkdir(parents=True, exist_ok=True)
        result = subprocess.run(
            [tic, "-sx", "-o", str(self.terminfo), str(ROOT / "vexterm.info")],
            capture_output=True,
            text=True,
        )
        if result.returncode != 0:
            return False, f"tic exited {result.returncode}: {result.stderr.strip()}"
        entries = list(self.terminfo.glob("**/vexterm-256color"))
        if not entries:
            return False, "tic did not produce a vexterm-256color entry"
        directory = entries[0].parent
        if not (directory / "vexterm").exists():
            return False, "tic did not produce a vexterm entry"
        return True, f"compiled {ROOT / 'vexterm.info'} -> {directory}"

    def check_terminfo_tput(self):
        tput = self.require("tput")
        env = self.env(self.root)
        cases = [
            (["colors"], b"256"),
            (["setaf", "196"], b"\x1b[38;5;196m"),
            (["setab", "21"], b"\x1b[48;5;21m"),
            (["setrgbf", "1", "2", "3"], b"\x1b[38;2;1;2;3m"),
            (["setrgbb", "4", "5", "6"], b"\x1b[48;2;4;5;6m"),
            (["Smulx", "4"], b"\x1b[4:4m"),
            (["Ss", "5"], b"\x1b[5 q"),
            (["smcup"], b"\x1b[?1049h"),
            (["rmcup"], b"\x1b[?1049l"),
            (["smkx"], b"\x1b[?1h\x1b="),
            (["kcuu1"], b"\x1bOA"),
            (["cuu1"], b"\x1b[A"),
            (["khome"], b"\x1bOH"),
            (["kend"], b"\x1bOF"),
            (["kf12"], b"\x1b[24~"),
            (["kf24"], b"\x1b[24;2~"),
            (["clear"], b"\x1b[H\x1b[2J"),
            (["csr", "1", "4"], b"\x1b[2;5r"),
        ]
        for args, wanted in cases:
            result = subprocess.run(
                [tput, "-T", TERM, *args], env=env, capture_output=True, check=False
            )
            if result.returncode != 0:
                raise AssertionError(
                    f"tput {' '.join(args)} exited {result.returncode}: "
                    f"{result.stderr.decode('utf-8', 'replace').strip()}"
                )
            got = result.stdout.rstrip(b"\n") if args[0] == "colors" else result.stdout
            if got != wanted:
                raise AssertionError(
                    f"tput {' '.join(args)}: got {got!r}, wanted {wanted!r}"
                )
        return f"{len(cases)} compiled capabilities expand as expected"

    def check_terminfo_infocmp(self):
        infocmp = self.require("infocmp")
        env = self.env(self.root)
        result = subprocess.run(
            [infocmp, "-1", "-x", TERM],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        if result.returncode != 0:
            raise AssertionError(f"infocmp failed: {result.stderr.strip()}")
        text = result.stdout
        for name in (
            "acsc=", "smacs=", "rmacs=", "colors#", "Smulx=", "setrgbf=",
            "setrgbb=", "kf24=", "kcub1=", "kcuu1=", "khome=", "kend=", "XM=",
            "Ss=", "Se=", "Ms=", "csr=", "is2=",
        ):
            if name not in text:
                raise AssertionError(f"compiled entry is missing {name}")
        if "vexterm-256color|" not in text:
            raise AssertionError("compiled entry is not vexterm-256color")
        return "compiled infocmp contains required ANSI/DEC/extended caps"

    # ------------------------------------------------------------------
    # application checks
    # ------------------------------------------------------------------

    def check_bash(self):
        bash = self.require("bash")
        home, work = self.isolated("bash")
        rcfile = home / "bashrc"
        rcfile.write_text("PS1='vexterm-bash> '\nunset PROMPT_COMMAND\n")
        session = Session(
            [bash, "--noprofile", "--rcfile", str(rcfile), "-i"],
            self.env(home),
            work,
        )
        try:
            session.wait_for(contains("vexterm-bash>"), "Bash prompt")
            session.send(b"printf 'BASH_APP_OK\\n'\r")
            screen = session.wait_for(exact_line("BASH_APP_OK"), "Bash output")
            if not any("vexterm-bash>" in line for line in screen):
                raise AssertionError("Bash prompt disappeared after command")
            return "interactive prompt, command execution and redraw"
        finally:
            session.terminate()

    def check_zsh(self):
        zsh = self.require("zsh")
        home, work = self.isolated("zsh")
        zdot = home / "zdot"
        zdot.mkdir(parents=True, exist_ok=True)
        env = self.env(home, {"ZDOTDIR": str(zdot)})
        module_path = zsh_module_override(zsh, env)
        # skip_global_compinit stops Ubuntu/Debian's /etc/zsh/zshrc from
        # running compinit, which otherwise prompts about insecure fpath
        # directories and blocks the test before our prompt appears.
        zshenv = "skip_global_compinit=1\n"
        if module_path:
            zshenv += f"module_path=({shlex.quote(module_path)})\n"
        (zdot / ".zshenv").write_text(zshenv)
        (zdot / ".zshrc").write_text("PROMPT='vexterm-zsh> '\nunsetopt beep\n")
        session = Session([zsh, "-i"], env, work)
        try:
            session.wait_for(contains("vexterm-zsh>"), "Zsh prompt")
            session.send(b"print ZSH_APP_OK\r")
            screen = session.wait_for(exact_line("ZSH_APP_OK"), "Zsh output")
            if not any("vexterm-zsh>" in line for line in screen):
                raise AssertionError("Zsh prompt disappeared after command")
            return "interactive prompt, ZLE redraw and command output"
        finally:
            session.terminate()

    def check_fish(self):
        fish = self.require("fish")
        home, work = self.isolated("fish")
        config = home / ".config/fish"
        config.mkdir(parents=True, exist_ok=True)
        (config / "config.fish").write_text(
            "function fish_greeting; end\n"
            "function fish_prompt; echo -n 'vexterm-fish> '; end\n"
        )
        session = Session([fish, "-i"], self.env(home), work)
        try:
            session.wait_for(contains("vexterm-fish>"), "Fish prompt")
            session.send(b"echo FISH_APP_OK\r")
            screen = session.wait_for(exact_line("FISH_APP_OK"), "Fish output")
            if not any("vexterm-fish>" in line for line in screen):
                raise AssertionError("Fish prompt disappeared after command")
            return "interactive prompt, terminal queries answered and output"
        finally:
            session.terminate()

    def editor_check(self, name, argv, marker):
        _, work = self.isolated(name)
        sample = work / "sample.txt"
        sample.write_text("alpha line\nbeta line\ngamma line\n")
        session = Session(argv + [str(sample)], self.env(work.parent / "home"), work)
        try:
            session.wait_for(contains("alpha line"), f"{name} file display")
            session.send(f"i{marker} ".encode())
            screen = session.wait_for(
                lambda lines: any(line.startswith(marker) for line in lines),
                f"{name} inserted text",
            )
            first = next(line for line in screen if line.startswith(marker))
            if first.strip() != f"{marker} alpha line":
                raise AssertionError(f"unexpected edited line: {first!r}")
            for expected in ("beta line", "gamma line"):
                if not any(expected in line for line in screen):
                    raise AssertionError(f"{expected!r} missing from screen")
            if not any("-- INSERT --" in line for line in screen):
                raise AssertionError("insert-mode status line missing")
            return "alternate screen, file display, insert-mode edit and status line"
        finally:
            session.terminate()

    def check_vim(self):
        vim = self.require("vim")
        return self.editor_check(
            "vim",
            [vim, "-Nu", "NONE", "-n", "-i", "NONE", "-c", "set termguicolors"],
            "VIM_APP_OK",
        )

    def check_nvim(self):
        nvim = self.require("nvim")
        return self.editor_check(
            "nvim",
            [nvim, "--clean", "-n"],
            "NVIM_APP_OK",
        )

    def check_tmux(self):
        tmux = self.require("tmux")
        bash = self.require("bash")
        home, work = self.isolated("tmux")
        tmux_tmp = self.root / "tmux" / "tmp"
        tmux_tmp.mkdir(parents=True, exist_ok=True)
        rcfile = home / "pane-bashrc"
        rcfile.write_text("PS1='vexterm-tmux> '\nunset PROMPT_COMMAND\n")
        socket = f"compat-{os.getpid()}"
        env = self.env(home, {"TMUX_TMPDIR": str(tmux_tmp)})
        command = shlex.join(
            [bash, "--noprofile", "--rcfile", str(rcfile), "-i"]
        )
        args = [
            tmux, "-L", socket, "-f", "/dev/null", "-u",
            "new-session", "-s", "compat", command,
        ]
        def tmux_command(*command_args):
            return subprocess.run(
                [tmux, "-L", socket, *command_args],
                env=env, cwd=work, capture_output=True, text=True, timeout=5,
            )

        session = Session(args, env, work)
        try:
            session.wait_for(contains("vexterm-tmux>"), "tmux pane prompt")
            clients = tmux_command("list-clients", "-F", "#{client_termname}")
            if clients.returncode != 0 or TERM not in clients.stdout.splitlines():
                raise AssertionError(
                    f"tmux client termname mismatch: {clients.stdout!r} {clients.stderr!r}"
                )
            session.send(b"printf 'TMUX_APP_OK\\n'\r")
            screen = session.wait_for(exact_line("TMUX_APP_OK"), "tmux pane output")
            if not any("[compat]" in line or "0:bash" in line for line in screen):
                shown = "\n".join(f"  {i + 1:2}: {line!r}" for i, line in enumerate(screen))
                raise AssertionError(f"tmux status line missing:\n{shown}")
            return "attached client uses TERM=vexterm-256color, pane and status redraw"
        finally:
            session.terminate()
            tmux_command("kill-server")
            time.sleep(0.05)

    def run(self):
        if not (os.path.exists(DUMP) or shutil.which(DUMP)):
            print(f"missing required harness tool: screendump ({DUMP})", file=sys.stderr)
            print("run: cargo build --locked --example screendump", file=sys.stderr)
            return 2
        ok, detail = self.compile_terminfo()
        if not ok:
            print(f"FAIL  terminfo-compile: {detail}", file=sys.stderr)
            return 2
        print(f"ok    terminfo-compile: {detail}")
        self.passed += 1
        print(f"env   term={TERM} size={COLS}x{LINES} screendump={DUMP}")
        self.run_check("terminfo-tput", self.check_terminfo_tput)
        self.run_check("terminfo-infocmp", self.check_terminfo_infocmp)
        for name, function in (
            ("bash", self.check_bash),
            ("zsh", self.check_zsh),
            ("fish", self.check_fish),
            ("vim", self.check_vim),
            ("nvim", self.check_nvim),
            ("tmux", self.check_tmux),
        ):
            self.run_check(name, function)
        total = self.passed + self.failed + self.skipped
        print(
            f"summary: {self.passed}/{total} passed, "
            f"{self.failed} failed, {self.skipped} skipped"
        )
        if self.failed or (self.strict and self.skipped):
            return 1
        return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--strict",
        action="store_true",
        help="treat missing applications (SKIP) as failure",
    )
    args = parser.parse_args()
    return Harness(args.strict).run()


if __name__ == "__main__":
    sys.exit(main())
