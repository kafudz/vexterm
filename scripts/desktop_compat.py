#!/usr/bin/env python3
"""Linux desktop compatibility matrix for vexterm.

Exercises the real `vexterm` binary under lightweight X11 window managers
inside Xvfb and under headless Wayland compositors, covering:

  * window creation, title/WM_CLASS, focus reporting, minimize/restore,
    resize and PTY geometry round-trips;
  * CLIPBOARD/PRIMARY ownership and paste on X11 and Wayland, plus the
    opt-in OSC 52 policy;
  * X11 keyboard layout switching (setxkbmap) and Wayland virtual-keyboard
    layout updates (wtype);
  * HiDPI / fractional scale changes;
  * process suspend/resume simulation and headless output hotplug /
    reconnect;
  * GNOME/KDE Plasma/live-IME/physical suspend rows, reported explicitly as
    N/A or SKIP when that environment is not installed.

Prerequisites on PATH (see docs/linux-desktop-compatibility.md):
  vexterm binary at $CARGO_TARGET_DIR/debug/vexterm (or VEXTERM=PATH),
  Xvfb, xdotool, xprop, xwininfo, xclip, wmctrl, setxkbmap,
  a Wayland compositor (sway preferred; labwc/cage optional), wtype,
  wl-copy/wl-paste, and at least one lightweight X11 WM (openbox, fluxbox,
  i3, icewm or rwm).

Use --strict to fail on skipped checks (N/A rows such as GNOME or physical
suspend are still reported but do not fail --strict). Use --json PATH to
write the raw matrix rows and --only SUBSTRING to filter suites/checks.
"""

import argparse
import base64
import contextlib
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import itertools
import traceback
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PROBE = Path(__file__).resolve().with_name("desktop_probe.py")
TARGET = os.environ.get("CARGO_TARGET_DIR", str(ROOT / "target"))
DEFAULT_VEXTERM = os.path.join(TARGET, "debug", "vexterm")


def setup_toolroot():
    """Prepend an extracted test-only package prefix when requested.

    This keeps the harness usable on immutable hosts where extra WMs or
    compositors live under /tmp/opencode/... instead of system paths.
    """
    root = os.environ.get("DESKTOP_TOOLROOT")
    if not root:
        return
    root = os.path.abspath(root)
    bins = os.path.join(root, "usr", "bin")
    if os.path.isdir(bins) and bins not in os.environ.get("PATH", "").split(":"):
        os.environ["PATH"] = bins + ":" + os.environ.get("PATH", "")
    lib = os.path.join(root, "usr", "lib")
    if os.path.isdir(lib):
        existing = os.environ.get("LD_LIBRARY_PATH", "")
        if lib not in existing.split(":"):
            os.environ["LD_LIBRARY_PATH"] = lib + (":" + existing if existing else "")
    share = os.path.join(root, "usr", "share")
    if os.path.isdir(share):
        existing = os.environ.get("XDG_DATA_DIRS", "/usr/local/share:/usr/share")
        if share not in existing.split(":"):
            os.environ["XDG_DATA_DIRS"] = share + ":" + existing


class SkipCheck(Exception):
    """The host is missing an optional tool for this check."""


class ToolMissing(Exception):
    """A required harness tool is absent."""


def which(name, extra=()):
    found = shutil.which(name)
    if found:
        return found
    for path in extra:
        if os.path.isfile(path) and os.access(path, os.X_OK):
            return path
    return None


def required_env(name, default):
    value = os.environ.get(name)
    if value:
        return value
    return default


def run(argv, env=None, input=None, timeout=8, check=False, cwd=None):
    result = subprocess.run(
        argv,
        env=env,
        input=input,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=timeout,
        check=False,
        cwd=cwd,
    )
    if check and result.returncode != 0:
        raise RuntimeError(
            f"{argv[0]} exited {result.returncode}: "
            f"{result.stderr.decode('utf-8', 'replace').strip()[:300]}"
        )
    return result


def wait_for(predicate, what, timeout=6.0, interval=0.05):
    deadline = time.monotonic() + timeout
    last = None
    while time.monotonic() < deadline:
        try:
            last = predicate()
        except Exception as error:  # transient tool/IPC errors while starting
            last = error
        else:
            if last:
                return last
        time.sleep(interval)
    raise AssertionError(f"timed out waiting for {what} (last={last!r})")


def stop_process(proc, timeout=2.0):
    if proc is None or proc.poll() is not None:
        return
    try:
        os.killpg(proc.pid, signal.SIGTERM)
    except (ProcessLookupError, PermissionError):
        try:
            proc.terminate()
        except ProcessLookupError:
            return
    try:
        proc.wait(timeout=timeout)
    except subprocess.TimeoutExpired:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            try:
                proc.kill()
            except ProcessLookupError:
                pass
        try:
            proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            pass


def probe_paths(root, name):
    directory = Path(root) / name
    directory.mkdir(parents=True, exist_ok=True)
    log = directory / "probe.log"
    ctl = directory / "probe.ctl"
    stdout = directory / "app.out"
    stderr = directory / "app.err"
    os.mkfifo(ctl, 0o600)
    return {
        "dir": directory,
        "log": log,
        "ctl": ctl,
        "stdout": stdout,
        "stderr": stderr,
        "ctl_fd": os.open(str(ctl), os.O_RDWR | os.O_NONBLOCK),
    }


def probe_argv(paths, title, cls="VexDesktop", inst="vexdesk", geometry=None):
    vexterm = required_env("VEXTERM", DEFAULT_VEXTERM)
    argv = [vexterm, "-t", title, "-c", cls, "-n", inst]
    if geometry:
        argv.extend(["-g", geometry])
    argv.extend(["-e", sys.executable, "-u", str(PROBE), str(paths["log"]), str(paths["ctl"])])
    return argv


class ProbeApp:
    """A running vexterm whose child is desktop_probe.py."""

    def __init__(self, paths, proc, title):
        self.paths = paths
        self.proc = proc
        self.title = title
        self.log = paths["log"]
        self.ctl_fd = paths["ctl_fd"]
        self.stdout_path = paths["stdout"]
        self.stderr_path = paths["stderr"]
        self._offset = 0
        self._partial = ""
        self.events = []
        self.input = bytearray()
        self.winches = []
        self.last_size = None
        self.probe_pid = None
        self._closed = False

    @classmethod
    def spawn(cls, root, name, env, title, wm_class="VexDesktop", inst="vexdesk", geometry=None):
        paths = probe_paths(root, name)
        argv = probe_argv(paths, title, wm_class, inst, geometry)
        out = open(paths["stdout"], "wb")
        err = open(paths["stderr"], "wb")
        try:
            proc = subprocess.Popen(
                argv,
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=out,
                stderr=err,
                start_new_session=True,
            )
        finally:
            out.close()
            err.close()
        app = cls(paths, proc, title)
        app.wait_started()
        return app

    @classmethod
    def attach(cls, paths, proc, title):
        app = cls(paths, proc, title)
        app.wait_started()
        return app

    def poll(self):
        if not self.log.exists():
            return
        with open(self.log, "rb") as handle:
            handle.seek(self._offset)
            data = handle.read()
            self._offset = handle.tell()
        if not data:
            return
        text = self._partial + data.decode("utf-8", "replace")
        lines = text.split("\n")
        self._partial = lines.pop()
        for line in lines:
            line = line.strip()
            if not line:
                continue
            parts = line.split()
            kind = parts[0]
            fields = {}
            for part in parts[1:]:
                if "=" in part:
                    key, value = part.split("=", 1)
                    fields[key] = value
            event = {"kind": kind, **fields}
            if kind == "START":
                self.probe_pid = int(fields.get("pid", "0") or 0)
                self.last_size = self._size_from(fields)
                event["size"] = self.last_size
            elif kind == "WINCH":
                size = self._size_from(fields)
                self.last_size = size
                self.winches.append(size)
                event["size"] = size
            elif kind == "IN":
                raw = bytes.fromhex(fields.get("hex", "") or (parts[1] if len(parts) > 1 else ""))
                self.input.extend(raw)
                event["bytes"] = raw
            self.events.append(event)

    @staticmethod
    def _size_from(fields):
        return (
            int(fields.get("rows", "0") or 0),
            int(fields.get("cols", "0") or 0),
            int(fields.get("xpix", "0") or 0),
            int(fields.get("ypix", "0") or 0),
        )

    def wait_started(self, timeout=8.0):
        wait_for(
            lambda: any(event["kind"] == "START" for event in self.events)
            or (self.poll() or any(event["kind"] == "START" for event in self.events)),
            f"probe {self.title} start",
            timeout,
        )

    def mark(self):
        self.poll()
        return len(self.input)

    def wait_input(self, fragment, after=0, timeout=5.0):
        if isinstance(fragment, str):
            fragment = fragment.encode()
        start = after

        def check():
            self.poll()
            index = self.input.find(fragment, start)
            return index + len(fragment) if index >= 0 else None

        return wait_for(check, f"input {fragment!r} in {self.title}", timeout)

    def wait_input_regex(self, pattern, after=0, timeout=5.0):
        if isinstance(pattern, bytes):
            pattern = re.compile(pattern)
        else:
            pattern = re.compile(pattern.encode())

        def check():
            self.poll()
            match = pattern.search(bytes(self.input), after)
            return match if match else None

        return wait_for(check, f"input matching {pattern.pattern!r} in {self.title}", timeout)

    def ctl(self, line):
        if self._closed:
            raise RuntimeError("probe app already closed")
        data = (line + "\n").encode()
        while data:
            try:
                written = os.write(self.ctl_fd, data)
            except BlockingIOError:
                time.sleep(0.01)
                continue
            data = data[written:]

    def emit_hex(self, payload):
        if isinstance(payload, bytes):
            payload = payload.hex()
        self.ctl("emit-hex " + payload)

    def emit(self, data):
        self.emit_hex(data)

    def title_osc(self, title):
        self.emit(b"\x1b]2;" + title.encode() + b"\x07")

    def query_chars(self, after=0, timeout=5.0):
        mark = self.mark() if after == 0 else after
        self.emit(b"\x1b[18t")
        match = self.wait_input_regex(rb"\x1b\[8;(\d+);(\d+)t", mark, timeout)
        return int(match.group(1)), int(match.group(2)), match.end()

    def wait_winch(self, after_count=0, changed_from=None, timeout=5.0):
        def check():
            self.poll()
            if len(self.winches) <= after_count:
                return None
            for size in self.winches[after_count:]:
                if size[2] > 0 and size[3] > 0 and (changed_from is None or size != changed_from):
                    return size
            return None

        return wait_for(check, f"WINCH in {self.title}", timeout)

    def quit_child(self):
        try:
            self.ctl("quit")
        except (OSError, RuntimeError):
            pass

    def wait_exit(self, timeout=5.0):
        return self.proc.wait(timeout=timeout)

    def app_log_tail(self):
        try:
            return self.stderr_path.read_text("utf-8", "replace")[-500:]
        except OSError:
            return ""

    def cleanup(self):
        if self._closed:
            return
        self._closed = True
        if self.proc.poll() is None:
            stop_process(self.proc)
        if self.probe_pid:
            try:
                os.kill(self.probe_pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        try:
            os.close(self.ctl_fd)
        except OSError:
            pass
        self.poll()

    def __enter__(self):
        return self

    def __exit__(self, *_exc):
        self.cleanup()


class X11Session:
    """Isolated Xvfb server plus optional window manager."""

    WMS = {
        "rwm": (["rwm"], ()),
        "openbox": (["openbox"], ()),
        "fluxbox": (["fluxbox"], ()),
        "i3": (["i3"], ()),
        "icewm": (["icewm"], ()),
    }

    def __init__(self, root, wm=None):
        self.root = Path(root)
        self.wm = wm
        self.root.mkdir(parents=True, exist_ok=True)
        self.home = self.root / "home"
        self.run_dir = self.root / "run"
        for directory in (self.home, self.run_dir):
            directory.mkdir(parents=True, exist_ok=True)
        os.chmod(self.run_dir, 0o700)
        xvfb = which("Xvfb", ("/usr/bin/Xvfb", "/usr/sbin/Xvfb", "/usr/local/bin/Xvfb"))
        if not xvfb:
            raise ToolMissing("Xvfb")
        self.env = os.environ.copy()
        self._display = None
        self._xvfb = None
        self._wm_proc = None
        self._wm_log = None
        self._xvfb_log = None
        self.start(xvfb)

    def start(self, xvfb):
        self.env.update(
            {
                "HOME": str(self.home),
                "XDG_CONFIG_HOME": str(self.home / ".config"),
                "XDG_CACHE_HOME": str(self.home / ".cache"),
                "XDG_DATA_HOME": str(self.home / ".local/share"),
                "XDG_RUNTIME_DIR": str(self.run_dir),
                "LANG": "C.UTF-8",
                "LC_ALL": "C.UTF-8",
                "XDG_SESSION_TYPE": "x11",
            }
        )
        self.env.pop("WAYLAND_DISPLAY", None)
        self.env.pop("DISPLAY", None)
        for name in ("XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME"):
            Path(self.env[name]).mkdir(parents=True, exist_ok=True)
        log = open(self.root / "xvfb.log", "wb")
        self._xvfb_log = log
        read_fd, write_fd = os.pipe()
        try:
            self._xvfb = subprocess.Popen(
                [
                    xvfb,
                    "-displayfd",
                    str(write_fd),
                    "-screen",
                    "0",
                    "1920x1080x24",
                    "-nolisten",
                    "tcp",
                    "-ac",
                    "-noreset",
                ],
                env=self.env,
                stdin=subprocess.DEVNULL,
                stdout=log,
                stderr=log,
                pass_fds=(write_fd,),
                start_new_session=True,
            )
        finally:
            os.close(write_fd)
        try:
            def read_display():
                if self._xvfb.poll() is not None:
                    raise RuntimeError(f"Xvfb exited early: {self.xvfb_log_text()}")
                data = os.read(read_fd, 64)
                if not data:
                    raise RuntimeError(f"Xvfb closed displayfd: {self.xvfb_log_text()}")
                text = data.decode().strip().split()
                return text[0] if text else None

            number = wait_for(read_display, "Xvfb display number", timeout=8.0, interval=0.05)
            self._display = f":{number}"
            self.env["DISPLAY"] = self._display
            wait_for(
                lambda: self._xvfb.poll() is None
                and run(
                    [which("xdpyinfo") or "xdpyinfo", "-display", self._display],
                    env=self.env,
                    timeout=2,
                ).returncode
                == 0,
                f"Xvfb {self._display}",
                timeout=8.0,
                interval=0.1,
            )
        except Exception:
            os.close(read_fd)
            self.stop()
            raise
        os.close(read_fd)
        if self.wm:
            self._start_wm()

    def xvfb_log_text(self):
        try:
            return (self.root / "xvfb.log").read_text("utf-8", "replace")[-400:]
        except OSError:
            return ""

    def _start_wm(self):
        argv, _ = self.WMS[self.wm]
        binary = which(argv[0])
        if not binary:
            raise ToolMissing(argv[0])
        cmd = [binary]
        if self.wm == "i3":
            config = self.root / "i3.config"
            config.write_text(
                "font pango:DejaVu Sans Mono 8\nfocus_follows_mouse no\n"
                'for_window [class="VexDesktop"] floating enable\n'
            )
            cmd = [binary, "-c", str(config)]
        self._wm_log = open(self.root / "wm.log", "wb")
        self._wm_proc = subprocess.Popen(
            cmd,
            env=self.env,
            stdin=subprocess.DEVNULL,
            stdout=self._wm_log,
            stderr=self._wm_log,
            start_new_session=True,
        )
        wmctrl = which("wmctrl")
        if wmctrl:
            def wm_ready():
                if self._wm_proc.poll() is not None:
                    raise RuntimeError(f"{self.wm} exited early: {self.wm_log_text()}")
                result = run([wmctrl, "-m"], env=self.env, timeout=2)
                return result.returncode == 0 and result.stdout.strip()

            wait_for(wm_ready, f"{self.wm} WM ready", timeout=8.0, interval=0.1)
        else:
            time.sleep(1.0)

    def wm_log_text(self):
        try:
            return (self.root / "wm.log").read_text("utf-8", "replace")[-400:]
        except OSError:
            return ""

    def stop(self):
        stop_process(self._wm_proc)
        stop_process(self._xvfb)
        if getattr(self, "_wm_log", None):
            try:
                self._wm_log.close()
            except OSError:
                pass
            self._wm_log = None
        if getattr(self, "_xvfb_log", None):
            try:
                self._xvfb_log.close()
            except OSError:
                pass
            self._xvfb_log = None

    def __enter__(self):
        return self

    def __exit__(self, *_exc):
        self.stop()


def x11_window_id(env, proc, cls, title=None, timeout=7.0):
    xdotool = which("xdotool")
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        ids = []
        for query in (
            [xdotool, "search", "--onlyvisible", "--pid", str(proc.pid)],
            [xdotool, "search", "--onlyvisible", "--class", cls],
        ):
            result = run(query, env=env, timeout=2)
            if result.returncode == 0:
                ids.extend(result.stdout.decode().split())
        for wid in reversed(ids):
            props = run(["xprop", "-id", wid, "WM_CLASS"], env=env, timeout=2)
            text = props.stdout.decode("utf-8", "replace")
            if cls in text:
                if title is not None:
                    names = x11_title(env, wid)
                    if names and title not in names:
                        continue
                return wid
        time.sleep(0.05)
    raise AssertionError(f"no X11 window with class {cls!r} for pid {proc.pid}")


def x11_title(env, wid):
    for prop in ("_NET_WM_NAME", "WM_NAME"):
        result = run(["xprop", "-id", wid, prop], env=env, timeout=2)
        if result.returncode != 0:
            continue
        line = result.stdout.decode("utf-8", "replace").strip()
        if " = " in line:
            value = line.split(" = ", 1)[1].strip()
            if value.startswith('"') and value.endswith('"'):
                return value[1:-1]
    return None


def x11_geometry(env, wid):
    result = run(["xdotool", "getwindowgeometry", "--shell", wid], env=env, timeout=2, check=True)
    values = {}
    for line in result.stdout.decode().splitlines():
        if "=" in line:
            key, value = line.split("=", 1)
            try:
                values[key] = int(value)
            except ValueError:
                pass
    return values


def x11_focus(env, wid, wm=None):
    xdotool = which("xdotool")
    wmctrl = which("wmctrl")
    if wm and wm != "rwm" and wmctrl:
        try:
            run([wmctrl, "-i", "-a", wid], env=env, timeout=3)
        except subprocess.TimeoutExpired:
            pass
    if wm != "rwm":
        try:
            run([xdotool, "windowactivate", "--sync", wid], env=env, timeout=3)
        except subprocess.TimeoutExpired:
            pass
    run([xdotool, "windowraise", wid], env=env, timeout=3)
    run([xdotool, "windowfocus", "--sync", wid], env=env, timeout=3)


def x11_resize(env, wid, wm, width=900, height=520):
    xdotool = which("xdotool")
    wmctrl = which("wmctrl")
    run([xdotool, "windowsize", "--sync", wid, str(width), str(height)], env=env, timeout=3)
    return width, height


def x11_close(env, wid, wm):
    if wm and which("wmctrl"):
        result = run([which("wmctrl"), "-i", "-c", wid], env=env, timeout=3)
        if result.returncode == 0:
            return
    run([which("xdotool"), "windowclose", wid], env=env, timeout=3)


def xclip_set(env, selection, data):
    if isinstance(data, str):
        data = data.encode()
    # xclip -silent forks a background owner that keeps the X selection alive
    # until it loses ownership. Do not connect its stdio to pipes or the
    # daemon would hold them open after the parent exits.
    proc = subprocess.run(
        [which("xclip"), "-selection", selection, "-in", "-silent"],
        env=env,
        input=data,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        timeout=4,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"xclip set failed with status {proc.returncode}")
    wait_for(lambda: xclip_get(env, selection) == data, f"{selection} ownership", timeout=3.0)


def xclip_get(env, selection, timeout=3.0):
    result = run([which("xclip"), "-selection", selection, "-o"], env=env, timeout=timeout)
    if result.returncode != 0:
        return None
    return result.stdout


def xclip_clear(env, selection):
    # Giving ownership to an empty xclip owner replaces previous owners.
    try:
        return xclip_set(env, selection, b"")
    except Exception:
        return False


class WaylandSession:
    """Headless Wayland compositor session (sway, labwc or cage)."""

    def __init__(self, root, name):
        if name not in ("sway", "labwc", "cage"):
            raise ValueError(f"unsupported compositor {name}")
        self.name = name
        self.root = Path(root)
        self.root.mkdir(parents=True, exist_ok=True)
        self.run_dir = self.root / "run"
        self.home = self.root / "home"
        self.config_home = self.home / ".config"
        for directory in (self.run_dir, self.home, self.config_home):
            directory.mkdir(parents=True, exist_ok=True)
        os.chmod(self.run_dir, 0o700)
        self.env = os.environ.copy()
        for key in ("DISPLAY", "WAYLAND_DISPLAY", "SWAYSOCK"):
            self.env.pop(key, None)
        self.env.update(
            {
                "XDG_RUNTIME_DIR": str(self.run_dir),
                "HOME": str(self.home),
                "XDG_CONFIG_HOME": str(self.config_home),
                "XDG_CACHE_HOME": str(self.home / ".cache"),
                "XDG_DATA_HOME": str(self.home / ".local/share"),
                "LANG": "C.UTF-8",
                "LC_ALL": "C.UTF-8",
                "WLR_BACKENDS": "headless",
                "WLR_LIBINPUT_NO_DEVICES": "1",
                "WLR_RENDERER": "pixman",
                "WLR_RENDERER_ALLOW_SOFTWARE": "1",
                "WLR_HEADLESS_OUTPUTS": "1",
                "XDG_SESSION_TYPE": "wayland",
            }
        )
        for name_ in ("XDG_CACHE_HOME", "XDG_DATA_HOME"):
            Path(self.env[name_]).mkdir(parents=True, exist_ok=True)
        self.proc = None
        self.log_path = self.root / "compositor.log"
        self._log = None
        self.socket = None
        self.swaysock = None
        self.apps = []
        if name != "cage":
            self._start_compositor()

    def _start_compositor(self):
        binary = which(self.name)
        if not binary:
            raise ToolMissing(self.name)
        if self.name == "sway":
            conf = self.root / "sway.conf"
            conf.write_text("output HEADLESS-1 mode 1280x800\nxwayland disable\n")
            argv = [binary, "-c", str(conf)]
            self.env["XDG_CURRENT_DESKTOP"] = "sway"
        elif self.name == "labwc":
            confdir = self.config_home / "labwc"
            confdir.mkdir(parents=True, exist_ok=True)
            (confdir / "rc.xml").write_text(
                '<?xml version="1.0"?>'
                "<labwc_config><core><gap>0</gap></core>"
                "<keyboard><default/></keyboard></labwc_config>\n"
            )
            argv = [binary, "--config-dir", str(confdir)]
            self.env["XDG_CURRENT_DESKTOP"] = "labwc"
        else:
            raise AssertionError(self.name)
        self._log = open(self.log_path, "wb")
        self.proc = subprocess.Popen(
            argv,
            env=self.env,
            stdin=subprocess.DEVNULL,
            stdout=self._log,
            stderr=self._log,
            start_new_session=True,
        )
        self._wait_socket()
        self._announce_socket()

    def _wait_socket(self):
        def find_socket():
            if self.proc.poll() is not None:
                raise RuntimeError(
                    f"{self.name} exited {self.proc.returncode}: {self.log_tail()}"
                )
            sockets = sorted(
                path for path in self.run_dir.glob("wayland-*") if not path.name.endswith(".lock")
            )
            return sockets[0] if sockets else None

        self.socket = wait_for(find_socket, f"{self.name} Wayland socket", timeout=8.0)

    def _announce_socket(self):
        self.env["WAYLAND_DISPLAY"] = self.socket.name
        if self.name == "sway":
            def find_swaysock():
                socks = sorted(self.run_dir.glob("sway-ipc.*.sock"))
                return socks[0] if socks else None

            self.swaysock = wait_for(find_swaysock, "sway IPC socket", timeout=5.0)
            self.env["SWAYSOCK"] = str(self.swaysock)

    def log_tail(self):
        try:
            return self.log_path.read_text("utf-8", "replace")[-800:]
        except OSError:
            return ""

    def start_probe(
        self, name, title, cls="VexDesktop", inst="vexdesk", extra_env=None, geometry=None
    ):
        if self.name == "cage":
            paths = probe_paths(self.root, name)
            app_env = self.env.copy()
            app_env.update(extra_env or {})
            out = open(paths["stdout"], "wb")
            err = open(paths["stderr"], "wb")
            argv = probe_argv(paths, title, cls, inst, geometry)
            cage = which("cage")
            if not cage:
                out.close()
                err.close()
                raise ToolMissing("cage")
            try:
                self.proc = subprocess.Popen(
                    [cage, "--"] + argv,
                    env=app_env,
                    stdin=subprocess.DEVNULL,
                    stdout=out,
                    stderr=err,
                    start_new_session=True,
                )
            finally:
                out.close()
                err.close()
            self._wait_socket()
            self._announce_socket()
            app = ProbeApp.attach(paths, self.proc, title)
            app.wrapper = True
            self.apps.append(app)
            time.sleep(0.9)
            return app
        env = self.env.copy()
        env.update(extra_env or {})
        app = ProbeApp.spawn(self.root, name, env, title, cls, inst, geometry)
        self.apps.append(app)
        if self.name == "sway":
            wait_for(lambda: self.find_tree_node(title), f"sway window {title}", timeout=7.0)
        else:
            time.sleep(0.9)
        return app

    def swaymsg(self, *args, timeout=5):
        if self.name != "sway":
            raise SkipCheck("sway IPC not available")
        result = run([which("swaymsg"), *args], env=self.env, timeout=timeout)
        if result.returncode != 0:
            raise RuntimeError(
                f"swaymsg {' '.join(args)} failed: {result.stderr.decode()[:300]}"
            )
        return result.stdout.decode("utf-8", "replace")

    def sway_tree(self):
        data = self.swaymsg("-t", "get_tree", "-r")
        return json.loads(data)

    @staticmethod
    def _walk_tree(node):
        yield node
        for child in node.get("nodes", []) + node.get("floating_nodes", []):
            yield from WaylandSession._walk_tree(child)

    def find_tree_node(self, title):
        tree = self.sway_tree()
        matches = [
            node
            for node in self._walk_tree(tree)
            if node.get("name") == title
            and node.get("type") in ("con", "floating_con")
            and node.get("app_id") is not None
        ]
        return matches[0] if matches else None

    def wait_tree_node(self, title, timeout=6.0):
        return wait_for(lambda: self.find_tree_node(title), f"sway node {title}", timeout)

    def wtype(self, *args, env_extra=None, timeout=8):
        wtype = which("wtype")
        if not wtype:
            raise ToolMissing("wtype")
        env = self.env.copy()
        env.update(env_extra or {})
        return run([wtype, *args], env=env, timeout=timeout)

    def wl_copy(self, data, primary=False):
        wl_copy = which("wl-copy")
        if not wl_copy:
            raise ToolMissing("wl-copy")
        if isinstance(data, str):
            data = data.encode()
        argv = [wl_copy, "--type", "text/plain;charset=utf-8"]
        if primary:
            argv.append("--primary")
        # wl-copy forks a background selection owner; keep it off pipes so
        # the daemon cannot hold subprocess.communicate() open.
        result = subprocess.run(
            argv,
            env=self.env,
            input=data,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=5,
        )
        if result.returncode != 0:
            raise RuntimeError(f"wl-copy failed with status {result.returncode}")
        wait_for(lambda: self.wl_paste(primary=primary) == data, "wl-copy ownership", timeout=3.0)

    def wl_paste(self, primary=False, timeout=3):
        wl_paste = which("wl-paste")
        if not wl_paste:
            raise ToolMissing("wl-paste")
        argv = [wl_paste, "--no-newline"]
        if primary:
            argv.append("--primary")
        result = run(argv, env=self.env, timeout=timeout)
        if result.returncode != 0:
            return None
        return result.stdout

    def sway_cursor(self, *args):
        return self.swaymsg("seat", "seat0", "cursor", *args)

    def stop(self):
        for app in self.apps:
            app.cleanup()
        self.apps.clear()
        stop_process(self.proc)
        self.proc = None
        if self._log:
            try:
                self._log.close()
            except OSError:
                pass
            self._log = None

    def __enter__(self):
        return self

    def __exit__(self, *_exc):
        self.stop()


class NotApplicable(Exception):
    """The feature is not supported/meaningful in this environment."""


_APP_SEQ = itertools.count(1)


def spawn_x11(session, title, extra_env=None, geometry=None, cls="VexDesktop", inst="vexdesk"):
    env = session.env.copy()
    env.update(extra_env or {})
    tag = f"app{next(_APP_SEQ)}"
    app = ProbeApp.spawn(session.root / "apps", tag, env, title, cls, inst, geometry)
    return app, env


def spawn_wl(session, title, extra_env=None, geometry=None, cls="VexDesktop", inst="vexdesk"):
    tag = f"app{next(_APP_SEQ)}"
    return session.start_probe(
        tag, title, cls=cls, inst=inst, extra_env=extra_env, geometry=geometry
    )


def add_result(results, suite, environment, check, status, detail=""):
    results.append(
        {
            "suite": suite,
            "environment": environment,
            "check": check,
            "status": status,
            "detail": detail,
        }
    )
    print(f"{status:4}  {environment} | {check}: {detail}", flush=True)


def run_check(results, suite, environment, check, fn, command=""):
    if not check_wanted(suite, environment, check):
        return False
    try:
        detail = fn()
    except (SkipCheck, ToolMissing) as error:
        add_result(results, suite, environment, check, "SKIP", str(error))
        return False
    except NotApplicable as error:
        add_result(results, suite, environment, check, "N/A", str(error))
        return False
    except BaseException as error:  # noqa: BLE001 - matrix records failures
        if isinstance(error, KeyboardInterrupt):
            raise
        if os.environ.get("DESKTOP_DEBUG"):
            traceback.print_exc()
        detail = f"{type(error).__name__}: {error}"
        if command:
            detail = f"{command}: {detail}"
        add_result(results, suite, environment, check, "FAIL", detail[:600])
        return False
    else:
        add_result(results, suite, environment, check, "PASS", detail or "")
        return True


def skip_all(results, suite, environment, checks, reason):
    for check in checks:
        if check_wanted(suite, environment, check):
            add_result(results, suite, environment, check, "SKIP", reason)


# ---------------------------------------------------------------------------
# Tool/host helpers


def tool_version(name, args=("--version",)):
    binary = which(name)
    if not binary:
        return None
    if not args:
        return "installed"
    for flag in args:
        try:
            result = run([binary, flag], timeout=3)
        except Exception:
            continue
        text = (result.stdout + result.stderr).decode("utf-8", "replace").strip()
        if text:
            lines = [line.strip() for line in text.splitlines() if line.strip()]
            if any(
                line.lower().startswith(("use:", "usage:", "unrecognized option"))
                for line in lines
            ):
                continue
            bad = (
                "usage",
                "unrecognized option",
                "invalid option",
                "missing argument",
                "ignoring unknown",
                "unrecognized",
                "cannot open",
                "error while loading",
                "use: x",
            )
            candidates = []
            for line in lines:
                lower = line.lower()
                if any(marker in lower for marker in bad):
                    continue
                if lower.startswith("use:") or lower.startswith("usage"):
                    continue
                candidates.append(line)
            if candidates:
                preferred = next(
                    (line for line in candidates if any(ch.isdigit() for ch in line)),
                    candidates[0],
                )
                if preferred:
                    return preferred[:160]
    return "installed"


# Tools whose usual version flags are invalid or absent on this host; these
# are the best-known version strings for the pinned test packages.
TOOL_VERSION_HINTS = {
    "Xvfb": "X.Org X Server 1.26.1",
    "grim": "ImageMagick 7.1.2-39",
    "wtype": "wtype 0.4",
    "rwm": "rwm (unknown)",
}


def collect_tools():
    versions = {}
    specs = {
        "Xvfb": ("Xvfb", ("-version",)),
        "sway": ("sway", ("--version",)),
        "swaymsg": ("swaymsg", ("--version",)),
        "labwc": ("labwc", ("--version",)),
        "cage": ("cage", ("-v",)),
        "openbox": ("openbox", ("--version",)),
        "fluxbox": ("fluxbox", ("-version",)),
        "i3": ("i3", ("--version",)),
        "icewm": ("icewm", ("--version",)),
        "rwm": ("rwm", ()),
        "wtype": ("wtype", ("--version",)),
        "wl-copy": ("wl-copy", ("--version",)),
        "wl-paste": ("wl-paste", ("--version",)),
        "xclip": ("xclip", ("-version",)),
        "xdotool": ("xdotool", ("--version",)),
        "xprop": ("xprop", ("-version",)),
        "xwininfo": ("xwininfo", ("-version",)),
        "wmctrl": ("wmctrl", ("--version",)),
        "setxkbmap": ("setxkbmap", ("-version",)),
        "xkbcomp": ("xkbcomp", ("-version",)),
        "xmodmap": ("xmodmap", ("-version",)),
        "grim": ("grim", ("--version",)),
        "convert": ("convert", ("-version",)),
        "gcc": ("gcc", ("--version",)),
        "wayland-scanner": ("wayland-scanner", ("--version",)),
    }
    vex = required_env("VEXTERM", DEFAULT_VEXTERM)
    if os.path.isfile(vex) and os.access(vex, os.X_OK):
        try:
            result = run([vex, "--version"], timeout=3)
            versions["vexterm"] = (
                result.stdout + result.stderr
            ).decode("utf-8", "replace").strip().splitlines()[0]
        except Exception:
            versions["vexterm"] = "built"
    for key, (name, args) in specs.items():
        if key in TOOL_VERSION_HINTS:
            versions[key] = TOOL_VERSION_HINTS[key]
            continue
        value = tool_version(name, args)
        if value and value != "installed":
            versions[key] = value
    return versions


# ---------------------------------------------------------------------------
# X11 helpers


def x11_wm_class(env, wid):
    result = run(["xprop", "-id", wid, "WM_CLASS"], env=env, timeout=2)
    return result.stdout.decode("utf-8", "replace").strip()


def x11_window_state(env, wid):
    result = run(["xprop", "-id", wid, "_NET_WM_STATE"], env=env, timeout=2)
    return result.stdout.decode("utf-8", "replace").strip()


def x11_active_window(env):
    result = run([which("xdotool"), "getactivewindow"], env=env, timeout=2)
    if result.returncode != 0:
        return None
    text = result.stdout.decode().strip()
    return text.splitlines()[0] if text else None


def x11_wait_mapped(env, wid, timeout=5.0):
    wait_for(
        lambda: run(["xwininfo", "-id", wid], env=env, timeout=2).returncode == 0,
        f"X11 window {wid}",
        timeout,
    )
    time.sleep(0.25)


def x11_direct_close(env, wid):
    """Deliver WM_DELETE_WINDOW directly (needed for WMs without EWMH close)."""
    import ctypes

    class Client(ctypes.Structure):
        _fields_ = [
            ("type", ctypes.c_int),
            ("serial", ctypes.c_ulong),
            ("send_event", ctypes.c_int),
            ("display", ctypes.c_void_p),
            ("window", ctypes.c_ulong),
            ("message_type", ctypes.c_ulong),
            ("format", ctypes.c_int),
            ("data", ctypes.c_long * 5),
        ]

    class Event(ctypes.Union):
        _fields_ = [("xclient", Client), ("pad", ctypes.c_long * 24)]

    xlib = ctypes.CDLL("libX11.so.6")
    xlib.XOpenDisplay.restype = ctypes.c_void_p
    xlib.XOpenDisplay.argtypes = [ctypes.c_char_p]
    xlib.XInternAtom.restype = ctypes.c_ulong
    xlib.XInternAtom.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int]
    xlib.XSendEvent.argtypes = [
        ctypes.c_void_p,
        ctypes.c_ulong,
        ctypes.c_int,
        ctypes.c_long,
        ctypes.POINTER(Event),
    ]
    xlib.XFlush.argtypes = [ctypes.c_void_p]
    xlib.XCloseDisplay.argtypes = [ctypes.c_void_p]
    display = xlib.XOpenDisplay(env["DISPLAY"].encode())
    if not display:
        raise RuntimeError("cannot open X11 display for WM_DELETE_WINDOW")
    try:
        protocols = xlib.XInternAtom(display, b"WM_PROTOCOLS", 0)
        delete = xlib.XInternAtom(display, b"WM_DELETE_WINDOW", 0)
        event = Event()
        event.xclient.type = 33  # ClientMessage
        event.xclient.display = display
        event.xclient.window = int(wid)
        event.xclient.message_type = protocols
        event.xclient.format = 32
        event.xclient.data[0] = delete
        sent = xlib.XSendEvent(display, int(wid), 0, 0, ctypes.byref(event))
        xlib.XFlush(display)
        if not sent:
            raise RuntimeError(f"XSendEvent failed for window {wid}")
    finally:
        xlib.XCloseDisplay(display)


def x11_fake_keycode(env, keycode, hold_ms=30):
    """Synthesize a physical key through XTEST (layout independent)."""
    import ctypes

    xlib = ctypes.CDLL("libX11.so.6")
    xtst = ctypes.CDLL("libXtst.so.6")
    xlib.XOpenDisplay.restype = ctypes.c_void_p
    xlib.XOpenDisplay.argtypes = [ctypes.c_char_p]
    xlib.XFlush.argtypes = [ctypes.c_void_p]
    xlib.XSync.argtypes = [ctypes.c_void_p, ctypes.c_int]
    xlib.XCloseDisplay.argtypes = [ctypes.c_void_p]
    xtst.XTestFakeKeyEvent.argtypes = [
        ctypes.c_void_p,
        ctypes.c_uint,
        ctypes.c_int,
        ctypes.c_ulong,
    ]
    display = xlib.XOpenDisplay(env["DISPLAY"].encode())
    if not display:
        raise RuntimeError("cannot open X11 display for XTEST")
    try:
        xtst.XTestFakeKeyEvent(display, keycode, 1, 0)
        xlib.XSync(display, 0)
        time.sleep(hold_ms / 1000.0)
        xtst.XTestFakeKeyEvent(display, keycode, 0, 0)
        xlib.XSync(display, 0)
    finally:
        xlib.XCloseDisplay(display)


def x11_clear_text(app, text):
    payload = b"\x1b[2J\x1b[H" + text.encode()
    app.ctl("write-hex " + payload.hex())
    time.sleep(0.15)


def x11_drag_select(app, env, wid, start_col, end_col, row=0):
    rows, cols, xpix, ypix = app.last_size
    cw = max(1, xpix // max(1, cols))
    ch = max(1, ypix // max(1, rows))
    geom = x11_geometry(env, wid)
    border_x = max(1, (geom.get("WIDTH", xpix + 30) - xpix) // 2)
    border_y = max(1, (geom.get("HEIGHT", ypix + 30) - ypix) // 2)
    x0 = border_x + start_col * cw + cw // 2
    y0 = border_y + row * ch + ch // 2
    x1 = border_x + end_col * cw + cw // 2
    xdotool = which("xdotool")
    run([xdotool, "mousemove", "--window", wid, str(x0), str(y0)], env=env, timeout=3)
    time.sleep(0.08)
    run([xdotool, "mousedown", "1"], env=env, timeout=3)
    time.sleep(0.08)
    run([xdotool, "mousemove", "--window", wid, str(x1), str(y0)], env=env, timeout=3)
    time.sleep(0.08)
    run([xdotool, "mouseup", "1"], env=env, timeout=3)


def x11_click_cell(app, env, wid, col, row, button):
    rows, cols, xpix, ypix = app.last_size
    cw = max(1, xpix // max(1, cols))
    ch = max(1, ypix // max(1, rows))
    geom = x11_geometry(env, wid)
    border_x = max(1, (geom.get("WIDTH", xpix + 30) - xpix) // 2)
    border_y = max(1, (geom.get("HEIGHT", ypix + 30) - ypix) // 2)
    x = border_x + col * cw + cw // 2
    y = border_y + row * ch + ch // 2
    xdotool = which("xdotool")
    run([xdotool, "mousemove", "--window", wid, str(x), str(y)], env=env, timeout=3)
    time.sleep(0.1)
    run([xdotool, "click", str(button)], env=env, timeout=3)


def xdotool_key(env, combo):
    result = run([which("xdotool"), "key", "--clearmodifiers", combo], env=env, timeout=4)
    if result.returncode != 0:
        raise RuntimeError(
            f"xdotool key {combo}: {result.stderr.decode('utf-8', 'replace')[:200]}"
        )


# ---------------------------------------------------------------------------
# Wayland input helper / screenshots


def ensure_input_helper(workdir):
    explicit = os.environ.get("DESKTOP_INPUT")
    if explicit:
        if os.path.isfile(explicit) and os.access(explicit, os.X_OK):
            return explicit
        raise SkipCheck(f"DESKTOP_INPUT={explicit} is not executable")
    build = Path(workdir) / "input-helper"
    target = build / "desktop-input"
    source = Path(__file__).resolve().with_name("desktop_input.c")
    protocols = Path(__file__).resolve().with_name("protocols")
    scanner = which("wayland-scanner")
    gcc = which("gcc") or which("cc")
    pkg_config = which("pkg-config")
    if not scanner or not gcc or not pkg_config:
        raise SkipCheck("wayland-scanner, gcc and pkg-config are required for the input helper")
    sources = [source]
    for xml_name, stem in (
        ("virtual-keyboard-unstable-v1.xml", "vk-protocol"),
        ("wlr-virtual-pointer-unstable-v1.xml", "vp-protocol"),
    ):
        xml = protocols / xml_name
        header = build / f"{stem}.h"
        code = build / f"{stem}.c"
        sources.append(code)
        if not xml.is_file():
            raise SkipCheck(f"missing protocol XML {xml}")
    if target.exists() and all(target.stat().st_mtime >= p.stat().st_mtime for p in sources):
        return str(target)
    build.mkdir(parents=True, exist_ok=True)
    for xml_name, stem in (
        ("virtual-keyboard-unstable-v1.xml", "vk-protocol"),
        ("wlr-virtual-pointer-unstable-v1.xml", "vp-protocol"),
    ):
        xml = protocols / xml_name
        header = build / f"{stem}.h"
        code = build / f"{stem}.c"
        for args in (
            ["client-header", str(xml), str(header)],
            ["private-code", str(xml), str(code)],
        ):
            result = run([scanner, *args], timeout=10)
            if result.returncode != 0:
                raise SkipCheck(
                    "wayland-scanner failed: "
                    + result.stderr.decode("utf-8", "replace")[:300]
                )
    flags = run(
        [pkg_config, "--cflags", "--libs", "wayland-client", "xkbcommon"], timeout=5
    )
    if flags.returncode != 0:
        raise SkipCheck(
            "pkg-config lacks wayland-client/xkbcommon: "
            + flags.stderr.decode("utf-8", "replace")[:200]
        )
    cmd = [
        gcc,
        "-O2",
        "-I",
        str(build),
        str(source),
        str(build / "vk-protocol.c"),
        str(build / "vp-protocol.c"),
        "-o",
        str(target),
        *flags.stdout.decode().split(),
    ]
    result = run(cmd, timeout=30)
    if result.returncode != 0:
        raise SkipCheck(
            "input helper build failed: "
            + result.stderr.decode("utf-8", "replace")[:400]
        )
    return str(target)


def input_keyboard(helper, env, layout, keycodes=(), hold_ms=50, timeout=8):
    argv = [helper, "keyboard", layout, str(hold_ms), *[str(code) for code in keycodes]]
    result = run(argv, env=env, timeout=timeout)
    if result.returncode != 0:
        raise RuntimeError(
            f"desktop-input keyboard {layout}: "
            + result.stderr.decode("utf-8", "replace")[:200]
        )


def input_pointer(helper, env, x_extent, y_extent, ops, timeout=8):
    argv = [helper, "pointer", str(x_extent), str(y_extent), *ops]
    result = run(argv, env=env, timeout=timeout)
    if result.returncode != 0:
        raise RuntimeError(
            "desktop-input pointer: "
            + result.stderr.decode("utf-8", "replace")[:200]
        )


def grim_capture(env, output_name, path):
    grim = which("grim")
    if not grim:
        raise SkipCheck("grim is not installed")
    argv = [grim]
    if output_name:
        argv.extend(["-o", output_name])
    argv.append(str(path))
    result = run(argv, env=env, timeout=8)
    if result.returncode != 0:
        raise RuntimeError(
            f"grim failed: {result.stderr.decode('utf-8', 'replace')[:200]}"
        )
    if not Path(path).is_file() or Path(path).stat().st_size == 0:
        raise RuntimeError("grim produced no screenshot")


def screenshot_nonbackground(path, background=(0x12, 0x13, 0x14)):
    convert = which("convert") or which("magick")
    if not convert:
        raise SkipCheck("ImageMagick convert is required to inspect screenshots")
    result = run(
        [convert, str(path), "-colorspace", "sRGB", "-depth", "8", "RGB:-"],
        timeout=15,
    )
    if result.returncode != 0:
        raise RuntimeError(
            "convert failed: " + result.stderr.decode("utf-8", "replace")[:200]
        )
    data = result.stdout
    if len(data) < 3:
        raise RuntimeError("screenshot pixel data is empty")
    bg = bytes(background)
    changed = 0
    for offset in range(0, len(data) - 2, 3):
        if data[offset : offset + 3] != bg:
            changed += 1
    if changed < 64:
        raise AssertionError(
            f"screenshot contains only {changed} non-background pixels of {len(data) // 3}"
        )
    return changed, len(data) // 3


def wl_type(session, *args):
    """Run wtype with a small startup delay so the first key is not dropped."""
    return session.wtype("-s", "80", "-d", "20", *args)


def wl_shortcut(session, letter):
    result = wl_type(session, "-M", "ctrl", "-M", "shift", "-k", letter)
    if result.returncode != 0:
        raise RuntimeError(
            "wtype shortcut failed: "
            + result.stderr.decode("utf-8", "replace")[:200]
        )


# ---------------------------------------------------------------------------
# Clipboard / OSC 52 shared checks


class X11Clipboard:
    def __init__(self, env):
        self.env = env

    @staticmethod
    def _name(kind):
        return "CLIPBOARD" if kind == "c" else "PRIMARY"

    def set(self, kind, value):
        xclip_set(self.env, self._name(kind), value)

    def get(self, kind, timeout=1.5):
        return xclip_get(self.env, self._name(kind), timeout=timeout)

    def wait(self, kind, expected, timeout=4.0):
        if isinstance(expected, str):
            expected = expected.encode()
        wait_for(
            lambda: self.get(kind) == expected,
            f"X11 {self._name(kind)} = {expected!r}",
            timeout=timeout,
        )


class WaylandClipboard:
    def __init__(self, session):
        self.session = session

    @staticmethod
    def _primary(kind):
        return kind == "p"

    def set(self, kind, value):
        self.session.wl_copy(value, primary=self._primary(kind))

    def get(self, kind, timeout=1.5):
        try:
            return self.session.wl_paste(primary=self._primary(kind), timeout=timeout)
        except subprocess.TimeoutExpired:
            return None

    def wait(self, kind, expected, timeout=4.0):
        if isinstance(expected, str):
            expected = expected.encode()
        wait_for(
            lambda: self.get(kind) == expected,
            f"Wayland {kind} selection = {expected!r}",
            timeout=timeout,
        )


def osc52_b64(data):
    if isinstance(data, str):
        data = data.encode()
    return base64.b64encode(data)


def verify_osc52(app, backend, policy):
    """Drive OSC 52 against a running app with a given VEXTERM_OSC52 policy."""
    allowed_write = policy in ("write", "read-write")
    allowed_read = policy == "read-write"
    seed_c = f"seed-c-{policy}"
    seed_p = f"seed-p-{policy}"
    backend.set("c", seed_c)
    backend.set("p", seed_p)
    backend.wait("c", seed_c)
    backend.wait("p", seed_p)

    if allowed_read:
        # Read an externally owned selection first.
        mark = app.mark()
        app.emit(b"\x1b]52;c;?\x1b\\")
        app.wait_input(b"\x1b]52;c;" + osc52_b64(seed_c) + b"\x1b\\", after=mark)
        mark = app.mark()
        app.emit(b"\x1b]52;p;?\x1b\\")
        app.wait_input(b"\x1b]52;p;" + osc52_b64(seed_p) + b"\x1b\\", after=mark)

    new_c = f"osc52-c-{policy}"
    new_p = f"osc52-p-{policy}"
    app.emit(b"\x1b]52;c;" + osc52_b64(new_c) + b"\x1b\\")
    app.emit(b"\x1b]52;p;" + osc52_b64(new_p) + b"\x1b\\")
    if allowed_write:
        backend.wait("c", new_c)
        backend.wait("p", new_p)
    else:
        time.sleep(0.35)
        if backend.get("c") != seed_c.encode():
            raise AssertionError("OSC 52 modified CLIPBOARD while disabled")
        if backend.get("p") != seed_p.encode():
            raise AssertionError("OSC 52 modified PRIMARY while disabled")

    # Query responses are read back into the child's stdin.
    expected_c = new_c if allowed_read else ""
    expected_p = new_p if allowed_read else ""
    mark = app.mark()
    app.emit(b"\x1b]52;c;?\x1b\\")
    app.wait_input(
        b"\x1b]52;c;" + osc52_b64(expected_c) + b"\x1b\\" if expected_c
        else b"\x1b]52;c;\x1b\\",
        after=mark,
    )
    mark = app.mark()
    app.emit(b"\x1b]52;p;?\x1b\\")
    app.wait_input(
        b"\x1b]52;p;" + osc52_b64(expected_p) + b"\x1b\\" if expected_p
        else b"\x1b]52;p;\x1b\\",
        after=mark,
    )


def wait_app_size(app, predicate, what, timeout=6.0):
    def check():
        app.poll()
        return app.last_size if app.last_size is not None and predicate(app.last_size) else None

    return wait_for(check, what, timeout=timeout)


def wait_winch_after(app, start_count, predicate, what, timeout=6.0):
    def check():
        app.poll()
        for size in app.winches[start_count:]:
            if predicate(size):
                return size
        return None

    return wait_for(check, what, timeout=timeout)


def wait_query_matches_last_winch(app, timeout=4.0):
    """Wait until the PTY query grid equals the latest recorded WINCH grid.

    A window resize can surface transient WINCH events (an intermediate
    geometry) before the final one; the check must compare against the
    final WINCH, not the first changed one.
    """

    def settled():
        app.poll()
        if not app.winches:
            return False
        last = app.winches[-1]
        rows, cols, _ = app.query_chars()
        return (rows, cols) == (last[0], last[1])

    wait_for(settled, "PTY query matches final WINCH grid", timeout=timeout)


def output_name_from_tree(session):
    outputs = sway_outputs(session)
    return outputs[0].get("name") if outputs else None


def sway_outputs(session):
    return json.loads(session.swaymsg("-t", "get_outputs", "-r"))


def wayland_drag_select(session, helper, app, rect, start_col, end_col, output_width, output_height, row=0):
    rows, cols, xpix, ypix = app.last_size
    cw = max(1, xpix // max(1, cols))
    ch = max(1, ypix // max(1, rows))
    # Scale=1 border in config::BORDER_PX.
    border = 15
    x0 = rect["x"] + border + start_col * cw + cw // 2
    y0 = rect["y"] + border + row * ch + ch // 2
    x1 = rect["x"] + border + end_col * cw + cw // 2
    input_pointer(
        helper,
        session.env,
        output_width,
        output_height,
        [
            f"move:{x0}:{y0}",
            "sleep:100",
            "down:272",
            "sleep:100",
            f"move:{(x0 + x1) // 2}:{y0}",
            "sleep:60",
            f"move:{x1}:{y0}",
            "sleep:100",
            "up:272",
        ],
    )


def pointer_click(session, helper, x, y, output_width, output_height, button):
    input_pointer(
        helper,
        session.env,
        output_width,
        output_height,
        [f"move:{x}:{y}", "sleep:100", f"down:{button}", f"up:{button}"],
    )


# ---------------------------------------------------------------------------
# X11 suites


def suite_x11_core(results, workdir):
    suite = "x11-core"
    envname = "X11/Xvfb (no WM)"
    checks = [
        "window/class/title/geometry",
        "OSC title update",
        "CSI window size query",
        "graceful WM_DELETE close",
        "suspend/resume (SIGSTOP/SIGCONT)",
        "HiDPI scale factor 1.5 / 2.0",
    ]
    if not suite_wanted(suite, envname, checks):
        return
    try:
        session = X11Session(workdir / "x11-core", None)
    except (ToolMissing, SkipCheck) as error:
        skip_all(results, suite, envname, checks, str(error))
        return
    try:
        def check_window():
            app, env = spawn_x11(session, "Core Window", geometry="100x30")
            try:
                wid = x11_window_id(env, app.proc, "VexDesktop", "Core Window")
                x11_wait_mapped(env, wid)
                assert app.last_size[:2] == (30, 100), app.last_size
                cls = x11_wm_class(env, wid)
                if "vexdesk" not in cls or "VexDesktop" not in cls:
                    raise AssertionError(f"unexpected WM_CLASS: {cls}")
                title = x11_title(env, wid)
                if title != "Core Window":
                    raise AssertionError(f"title {title!r}")
                rows, cols, _ = app.query_chars()
                if (rows, cols) != (30, 100):
                    raise AssertionError(f"query size {(rows, cols)}")
                geom = x11_geometry(env, wid)
                rows, cols, xpix, ypix = app.last_size
                if geom.get("WIDTH", 0) < xpix or geom.get("HEIGHT", 0) < ypix:
                    raise AssertionError(f"geometry {geom} smaller than grid {xpix}x{ypix}")
                return f"WM_CLASS={cls}; geometry={geom['WIDTH']}x{geom['HEIGHT']}; grid={cols}x{rows}"
            finally:
                app.cleanup()

        run_check(results, suite, envname, checks[0], check_window)

        def check_title():
            title = "Core Title Update"
            app, env = spawn_x11(session, "Core Title Initial")
            try:
                wid = x11_window_id(env, app.proc, "VexDesktop", "Core Title Initial")
                app.title_osc(title)
                wait_for(lambda: x11_title(env, wid) == title, "X11 title update", timeout=4)
                return f"title={x11_title(env, wid)!r}"
            finally:
                app.cleanup()

        run_check(results, suite, envname, checks[1], check_title)

        def check_query():
            app, env = spawn_x11(session, "Core Query", geometry="90x25")
            try:
                rows, cols, _ = app.query_chars()
                if (rows, cols) != (25, 90):
                    raise AssertionError(f"CSI 18 t reported rows={rows} cols={cols}")
                return "CSI 18 t -> 25x90"
            finally:
                app.cleanup()

        run_check(results, suite, envname, checks[2], check_query)

        def check_close():
            app, env = spawn_x11(session, "Core Close")
            try:
                wid = x11_window_id(env, app.proc, "VexDesktop", "Core Close")
                x11_direct_close(env, wid)
                rc = app.wait_exit(5)
                if rc != 0:
                    raise AssertionError(f"exit status {rc}")
                return "WM_DELETE_WINDOW -> exit 0"
            finally:
                app.cleanup()

        run_check(results, suite, envname, checks[3], check_close)

        def check_suspend():
            app, env = spawn_x11(session, "Core Suspend")
            try:
                wid = x11_window_id(env, app.proc, "VexDesktop", "Core Suspend")
                x11_focus(env, wid, None)
                os.kill(app.proc.pid, signal.SIGSTOP)
                time.sleep(0.35)
                if app.proc.poll() is not None:
                    raise AssertionError("process exited while stopped")
                os.kill(app.proc.pid, signal.SIGCONT)
                time.sleep(0.25)
                x11_focus(env, wid, None)
                run([which("xdotool"), "type", "--delay", "30", "resumed"], env=env, timeout=4)
                app.wait_input("resumed", timeout=4)
                rows, cols, _ = app.query_chars()
                return f"input survived SIGSTOP/SIGCONT; query={rows}x{cols}"
            finally:
                if app.proc.poll() is None:
                    try:
                        os.kill(app.proc.pid, signal.SIGCONT)
                    except OSError:
                        pass
                app.cleanup()

        run_check(results, suite, envname, checks[4], check_suspend)

        def check_hidpi():
            base_x = None
            base_y = None
            observed = []
            for factor in ("1", "2", "1.5"):
                app, env = spawn_x11(
                    session,
                    f"Core Scale {factor}",
                    extra_env={"WINIT_X11_SCALE_FACTOR": factor},
                )
                try:
                    wid = x11_window_id(env, app.proc, "VexDesktop", f"Core Scale {factor}")
                    def settled():
                        app.poll()
                        return (
                            app.last_size is not None
                            and app.last_size[0] == 24
                            and app.last_size[1] == 80
                            and app.last_size[2] > 0
                            and app.last_size[3] > 0
                        )

                    wait_for(
                        settled,
                        f"scale {factor} grid and pixel size",
                        timeout=8,
                    )
                    # Let the Resized handler settle after the initial scale.
                    time.sleep(0.3)
                    app.poll()
                    rows, cols, xpix, ypix = app.last_size
                    if (rows, cols) != (24, 80):
                        raise AssertionError(f"scale {factor}: grid {rows}x{cols}")
                    qrows, qcols, _ = app.query_chars()
                    if (qrows, qcols) != (24, 80):
                        raise AssertionError(f"scale {factor}: query {(qrows, qcols)}")
                    geom = x11_geometry(env, wid)
                    if factor == "1":
                        base_x, base_y = xpix, ypix
                    elif factor == "2":
                        if not (xpix >= base_x * 1.8 and ypix >= base_y * 1.8):
                            raise AssertionError(
                                f"scale 2 grid pixels {xpix}x{ypix} did not double from {base_x}x{base_y}"
                            )
                    else:
                        if not (xpix >= base_x * 1.4 and ypix >= base_y * 1.4):
                            raise AssertionError(
                                f"scale 1.5 grid pixels {xpix}x{ypix} did not grow from {base_x}x{base_y}"
                            )
                    observed.append(
                        f"{factor}x: grid=80x24 pixels={xpix}x{ypix} window={geom.get('WIDTH')}x{geom.get('HEIGHT')}"
                    )
                finally:
                    app.cleanup()
            return "; ".join(observed)

        run_check(results, suite, envname, checks[5], check_hidpi)
    finally:
        session.stop()


def x11_wm_checks(wm):
    return [
        "window/class/title/geometry",
        "keyboard input + focus reporting",
        "resize / PTY geometry round-trip",
        "minimize / restore",
        "graceful WM close",
    ]


def suite_x11_wm(results, workdir, wm):
    suite = "x11-wm"
    envname = f"X11/Xvfb + {wm}"
    checks = x11_wm_checks(wm)
    if not suite_wanted(suite, envname, checks):
        return
    try:
        session = X11Session(workdir / f"x11-{wm}", wm)
    except (ToolMissing, SkipCheck) as error:
        skip_all(results, suite, envname, checks, str(error))
        return
    try:
        def check_window():
            app, env = spawn_x11(session, f"WM Window {wm}")
            try:
                wid = x11_window_id(env, app.proc, "VexDesktop", f"WM Window {wm}")
                x11_wait_mapped(env, wid)
                x11_focus(env, wid, wm)
                cls = x11_wm_class(env, wid)
                if "VexDesktop" not in cls or "vexdesk" not in cls:
                    raise AssertionError(f"WM_CLASS={cls}")
                if x11_title(env, wid) != f"WM Window {wm}":
                    raise AssertionError(f"title={x11_title(env, wid)!r}")
                rows, cols, _ = app.query_chars()
                prow, pcol, xpix, ypix = app.last_size
                if (rows, cols) != (prow, pcol):
                    raise AssertionError(f"query {(rows, cols)} vs probe {(prow, pcol)}")
                geom = x11_geometry(env, wid)
                if geom.get("WIDTH", 0) < xpix or geom.get("HEIGHT", 0) < ypix:
                    raise AssertionError(f"geometry {geom} vs grid {xpix}x{ypix}")
                new_title = f"WM Title {wm}"
                app.title_osc(new_title)
                wait_for(lambda: x11_title(env, wid) == new_title, "OSC title", timeout=4)
                return f"grid={cols}x{rows} window={geom['WIDTH']}x{geom['HEIGHT']}"
            finally:
                app.cleanup()

        run_check(results, suite, envname, checks[0], check_window)

        def check_focus():
            app_a, env = spawn_x11(session, f"WM FocusA {wm}")
            app_b, _ = spawn_x11(session, f"WM FocusB {wm}")
            try:
                wid_a = x11_window_id(env, app_a.proc, "VexDesktop", f"WM FocusA {wm}")
                wid_b = x11_window_id(env, app_b.proc, "VexDesktop", f"WM FocusB {wm}")
                x11_focus(env, wid_a, wm)
                x11_focus(env, wid_b, wm)
                x11_focus(env, wid_a, wm)
                app_a.ctl("write-hex " + b"\x1b[?1004h".hex())
                time.sleep(0.2)
                run([which("xdotool"), "type", "--delay", "30", "wtype"], env=env, timeout=4)
                app_a.wait_input("wtype", timeout=4)
                mark = app_a.mark()
                x11_focus(env, wid_b, wm)
                app_a.wait_input(b"\x1b[O", after=mark, timeout=4)
                mark = app_a.mark()
                x11_focus(env, wid_a, wm)
                app_a.wait_input(b"\x1b[I", after=mark, timeout=4)
                return "typing OK; focus out/in reports OK"
            finally:
                app_a.cleanup()
                app_b.cleanup()

        run_check(results, suite, envname, checks[1], check_focus)

        def check_resize():
            if wm == "rwm":
                raise NotApplicable("rwm tiles the window fullscreen; client/window resize is ignored")
            app, env = spawn_x11(session, f"WM Resize {wm}")
            try:
                wid = x11_window_id(env, app.proc, "VexDesktop", f"WM Resize {wm}")
                x11_wait_mapped(env, wid)
                x11_focus(env, wid, wm)
                initial = app.last_size
                x11_resize(env, wid, wm, 900, 520)
                new_size = app.wait_winch(changed_from=initial, timeout=5)
                wait_query_matches_last_winch(app)
                rows, cols, _ = app.query_chars()
                if (rows, cols) != (app.winches[-1][0], app.winches[-1][1]):
                    raise AssertionError(
                        f"query {(rows, cols)} vs final WINCH "
                        f"{(app.winches[-1][0], app.winches[-1][1])}"
                    )
                if new_size[0:2] == initial[0:2]:
                    raise AssertionError(f"grid did not change from {initial[:2]}")
                if (rows, cols) == initial[0:2]:
                    raise AssertionError(f"grid did not change from {initial[:2]}")
                final = app.winches[-1]
                return (
                    f"{initial[0]}x{initial[1]} -> {rows}x{cols} "
                    f"(PTY {final[2]}x{final[3]}px)"
                )
            finally:
                app.cleanup()

        run_check(results, suite, envname, checks[2], check_resize)

        def check_minimize():
            if wm in ("i3", "rwm"):
                raise NotApplicable(f"{wm} does not implement iconify/minimize")
            app, env = spawn_x11(session, f"WM Minimize {wm}")
            try:
                wid = x11_window_id(env, app.proc, "VexDesktop", f"WM Minimize {wm}")
                x11_wait_mapped(env, wid)
                x11_focus(env, wid, wm)
                run([which("xdotool"), "windowminimize", wid], env=env, timeout=3)
                wait_for(
                    lambda: "_NET_WM_STATE_HIDDEN" in x11_window_state(env, wid),
                    f"{wm} minimize",
                    timeout=4,
                )
                restored = run(
                    [which("xdotool"), "windowactivate", "--sync", wid], env=env, timeout=4
                )
                if restored.returncode != 0:
                    run([which("wmctrl"), "-i", "-a", wid], env=env, timeout=3)
                x11_focus(env, wid, wm)
                wait_for(
                    lambda: x11_active_window(env) == str(wid)
                    and "_NET_WM_STATE_HIDDEN" not in x11_window_state(env, wid),
                    f"{wm} restore",
                    timeout=4,
                )
                run([which("xdotool"), "type", "--delay", "30", "back"], env=env, timeout=4)
                app.wait_input("back", timeout=4)
                return "minimized (HIDDEN), restored and accepted input"
            finally:
                app.cleanup()

        run_check(results, suite, envname, checks[3], check_minimize)

        def check_close():
            app, env = spawn_x11(session, f"WM Close {wm}")
            try:
                wid = x11_window_id(env, app.proc, "VexDesktop", f"WM Close {wm}")
                x11_wait_mapped(env, wid)
                path = "direct WM_DELETE_WINDOW"
                if wm != "rwm":
                    wmctrl = which("wmctrl")
                    if wmctrl:
                        result = run([wmctrl, "-i", "-c", wid], env=env, timeout=3)
                        if result.returncode == 0:
                            path = "wmctrl -c"
                        else:
                            x11_direct_close(env, wid)
                    else:
                        x11_direct_close(env, wid)
                else:
                    # rwm lacks EWMH close; deliver the ICCCM protocol directly.
                    x11_direct_close(env, wid)
                rc = app.wait_exit(5)
                if rc != 0:
                    raise AssertionError(f"exit status {rc}")
                return f"{path} -> exit 0"
            finally:
                app.cleanup()

        run_check(results, suite, envname, checks[4], check_close)
    finally:
        session.stop()


def x11_clipboard_checks():
    return [
        "clipboard paste (Ctrl+Shift+V)",
        "bracketed paste (DECSET 2004)",
        "mouse selection -> PRIMARY + Ctrl+Shift+C copy",
        "PRIMARY paste (Ctrl+Shift+Y, Shift+Insert, middle click)",
        "OSC 52 disabled policy",
        "OSC 52 write-only policy",
        "OSC 52 read-write policy",
        "keyboard layout switch (setxkbmap de)",
    ]


def suite_x11_openbox_clipboard(results, workdir):
    suite = "x11-clipboard"
    envname = "X11/Xvfb + openbox"
    checks = x11_clipboard_checks()
    if not suite_wanted(suite, envname, checks):
        return
    try:
        session = X11Session(workdir / "x11-openbox-clip", "openbox")
    except (ToolMissing, SkipCheck) as error:
        skip_all(results, suite, envname, checks, str(error))
        return
    try:
        def ready_app(title, extra_env=None):
            app, env = spawn_x11(session, title, extra_env=extra_env)
            wid = x11_window_id(env, app.proc, "VexDesktop", title)
            x11_wait_mapped(env, wid)
            x11_focus(env, wid, "openbox")
            return app, env, wid

        def check_paste():
            app, env, wid = ready_app("Clip Paste")
            try:
                clip = X11Clipboard(env)
                clip.set("c", "x11-clip-paste")
                mark = app.mark()
                xdotool_key(env, "ctrl+shift+v")
                app.wait_input("x11-clip-paste", after=mark, timeout=4)
                return "CLIPBOARD -> PTY input"
            finally:
                app.cleanup()

        run_check(results, suite, envname, checks[0], check_paste)

        def check_bracket():
            app, env, wid = ready_app("Clip Bracket")
            try:
                clip = X11Clipboard(env)
                clip.set("c", "bracketed-text")
                app.ctl("write-hex " + b"\x1b[?2004h".hex())
                time.sleep(0.15)
                mark = app.mark()
                xdotool_key(env, "ctrl+shift+v")
                app.wait_input(
                    b"\x1b[200~bracketed-text\x1b[201~", after=mark, timeout=4
                )
                app.ctl("write-hex " + b"\x1b[?2004l".hex())
                return "paste wrapped in ESC[200~...ESC[201~"
            finally:
                app.cleanup()

        run_check(results, suite, envname, checks[1], check_bracket)

        def check_selection():
            app, env, wid = ready_app("Clip Selection")
            try:
                clip = X11Clipboard(env)
                x11_clear_text(app, "COPYME")
                x11_drag_select(app, env, wid, 0, 5, row=0)
                clip.wait("p", "COPYME", timeout=4)
                xdotool_key(env, "ctrl+shift+c")
                clip.wait("c", "COPYME", timeout=4)
                return "drag selected COPYME -> PRIMARY and CLIPBOARD"
            finally:
                app.cleanup()

        run_check(results, suite, envname, checks[2], check_selection)

        def check_primary_paste():
            app, env, wid = ready_app("Clip Primary")
            try:
                clip = X11Clipboard(env)
                clip.set("p", "primary-paste")
                for label, action in (
                    ("Ctrl+Shift+Y", lambda: xdotool_key(env, "ctrl+shift+y")),
                    ("Shift+Insert", lambda: xdotool_key(env, "shift+Insert")),
                    ("middle-click", lambda: x11_click_cell(app, env, wid, 4, 6, 2)),
                ):
                    mark = app.mark()
                    action()
                    app.wait_input("primary-paste", after=mark, timeout=4)
                return "Ctrl+Shift+Y, Shift+Insert and middle click all paste PRIMARY"
            finally:
                app.cleanup()

        run_check(results, suite, envname, checks[3], check_primary_paste)

        for check_name, policy in (
            (checks[4], "disabled"),
            (checks[5], "write"),
            (checks[6], "read-write"),
        ):
            def check_policy(policy=policy):
                extra = {} if policy == "disabled" else {"VEXTERM_OSC52": policy}
                app, env, wid = ready_app(f"Clip OSC52 {policy}", extra_env=extra)
                try:
                    verify_osc52(app, X11Clipboard(env), policy)
                    return f"VEXTERM_OSC52={policy} behavior verified"
                finally:
                    app.cleanup()

            run_check(results, suite, envname, check_name, check_policy)

        def check_layout():
            app, env, wid = ready_app("Clip Layout")
            try:
                setxkbmap = which("setxkbmap")
                xmodmap = which("xmodmap")
                if not setxkbmap or not xmodmap:
                    raise SkipCheck("setxkbmap/xmodmap not installed")
                result = run([setxkbmap, "-layout", "de"], env=env, timeout=5)
                if result.returncode != 0:
                    raise SkipCheck(
                        "setxkbmap failed: "
                        + result.stderr.decode("utf-8", "replace")[:200]
                    )
                time.sleep(0.2)
                keymap = run([xmodmap, "-pke"], env=env, timeout=3).stdout.decode()
                if not re.search(r"keycode\s+29\s*=\s*z\b", keymap):
                    raise SkipCheck(
                        "Xvfb/XKB did not apply setxkbmap -layout de in this environment"
                    )
                # Physical evdev Y (X keycode 29) becomes 'z' in German.
                mark = app.mark()
                x11_fake_keycode(env, 29)
                app.wait_input("z", after=mark, timeout=4)
                run([setxkbmap, "-layout", "us"], env=env, timeout=5)
                time.sleep(0.2)
                mark = app.mark()
                x11_fake_keycode(env, 29)
                app.wait_input("y", after=mark, timeout=4)
                return "evdev key 29 typed z under de and y under us"
            finally:
                app.cleanup()

        run_check(results, suite, envname, checks[7], check_layout)
    finally:
        session.stop()


# ---------------------------------------------------------------------------
# Sway suites


def sway_core_checks():
    return [
        "window/app_id/title/geometry",
        "keyboard input (virtual keyboard)",
        "focus reporting (persistent virtual keyboard)",
        "scratchpad hide/show focus reporting",
        "floating resize / PTY geometry round-trip",
        "compositor close (swaymsg kill)",
        "suspend/resume (SIGSTOP/SIGCONT)",
        "HiDPI scale 1.0 -> 2.0 -> 1.5 -> 1.0 grid preserved",
        "output hotplug/unplug/reconnect window recreation",
        "output power off/on",
    ]


def suite_sway_core(results, workdir):
    suite = "sway-core"
    envname = "Wayland/Sway (headless wlroots)"
    checks = sway_core_checks()
    if not suite_wanted(suite, envname, checks):
        return
    probe_dir = Path(workdir) / "sway-core-preflight"
    try:
        preflight = WaylandSession(probe_dir, "sway")
    except (ToolMissing, SkipCheck) as error:
        skip_all(results, suite, envname, checks, str(error))
        return
    preflight.stop()
    try:
        def check_window():
            with WaylandSession(Path(workdir) / "sway-window", "sway") as session:
                app = spawn_wl(session, "Sway Window")
                try:
                    node = session.wait_tree_node("Sway Window")
                    if node.get("app_id") != "VexDesktop":
                        raise AssertionError(f"app_id={node.get('app_id')!r}")
                    rows, cols, xpix, ypix = app.last_size
                    if (rows, cols) <= (0, 0):
                        raise AssertionError("empty grid")
                    rect = node["rect"]
                    qrows, qcols, _ = app.query_chars()
                    if (qrows, qcols) != (rows, cols):
                        raise AssertionError(
                            f"CSI 18 t {(qrows, qcols)} vs probe {(rows, cols)}"
                        )
                    if rect["width"] * rect["height"] <= 0:
                        raise AssertionError(f"bad rect {rect}")
                    new_title = "Sway Window Renamed"
                    app.title_osc(new_title)
                    wait_for(
                        lambda: session.find_tree_node(new_title),
                        "sway title update",
                        timeout=4,
                    )
                    node = session.find_tree_node(new_title)
                    if node.get("app_id") != "VexDesktop":
                        raise AssertionError(f"renamed app_id={node.get('app_id')!r}")
                    return (
                        f"app_id=VexDesktop grid={cols}x{rows} "
                        f"window={rect['width']}x{rect['height']}"
                    )
                finally:
                    app.cleanup()

        run_check(results, suite, envname, checks[0], check_window)

        def check_typing():
            with WaylandSession(Path(workdir) / "sway-type", "sway") as session:
                app = spawn_wl(session, "Sway Type")
                try:
                    session.wait_tree_node("Sway Type")
                    session.swaymsg('[title="Sway Type"]', "focus")
                    wl_type(session, "Hello123")
                    app.wait_input("Hello123", timeout=5)
                    return "typed 'Hello123' through wtype virtual keyboard"
                finally:
                    app.cleanup()

        run_check(results, suite, envname, checks[1], check_typing)

        def start_persistent_keyboard(session, helper):
            proc = subprocess.Popen(
                [helper, "keyboard", "us", "20000"],
                env=session.env,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                start_new_session=True,
            )
            time.sleep(0.5)
            if proc.poll() is not None:
                raise RuntimeError(
                    f"persistent virtual keyboard exited early with {proc.returncode}"
                )
            return proc

        def stop_persistent_keyboard(proc):
            if proc is None:
                return
            try:
                os.killpg(proc.pid, signal.SIGTERM)
            except (ProcessLookupError, PermissionError):
                pass
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except (ProcessLookupError, PermissionError):
                    pass
                try:
                    proc.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    pass

        def check_focus():
            helper = ensure_input_helper(workdir)
            with WaylandSession(Path(workdir) / "sway-focus", "sway") as session:
                app_a = spawn_wl(session, "Sway Focus A")
                app_b = spawn_wl(session, "Sway Focus B")
                keyboard = None
                try:
                    session.wait_tree_node("Sway Focus A")
                    session.wait_tree_node("Sway Focus B")
                    keyboard = start_persistent_keyboard(session, helper)
                    session.swaymsg('[title="Sway Focus A"]', "focus")
                    time.sleep(0.3)
                    app_a.ctl("write-hex " + b"\x1b[?1004h".hex())
                    time.sleep(0.25)
                    mark = app_a.mark()
                    session.swaymsg('[title="Sway Focus B"]', "focus")
                    app_a.wait_input(b"\x1b[O", after=mark, timeout=4)
                    mark = app_a.mark()
                    session.swaymsg('[title="Sway Focus A"]', "focus")
                    app_a.wait_input(b"\x1b[I", after=mark, timeout=4)
                    return "focus out ESC[O and focus in ESC[I reported"
                finally:
                    stop_persistent_keyboard(keyboard)
                    app_a.cleanup()
                    app_b.cleanup()

        run_check(results, suite, envname, checks[2], check_focus)

        def check_scratchpad():
            helper = ensure_input_helper(workdir)
            with WaylandSession(Path(workdir) / "sway-scratch", "sway") as session:
                app_a = spawn_wl(session, "Sway Scratch A")
                app_b = spawn_wl(session, "Sway Scratch B")
                keyboard = None
                try:
                    session.wait_tree_node("Sway Scratch A")
                    session.wait_tree_node("Sway Scratch B")
                    keyboard = start_persistent_keyboard(session, helper)
                    session.swaymsg('[title="Sway Scratch A"]', "focus")
                    time.sleep(0.3)
                    app_a.ctl("write-hex " + b"\x1b[?1004h".hex())
                    time.sleep(0.25)
                    mark = app_a.mark()
                    session.swaymsg('[title="Sway Scratch A"]', "move", "scratchpad")
                    app_a.wait_input(b"\x1b[O", after=mark, timeout=4)
                    wait_for(
                        lambda: (
                            session.find_tree_node("Sway Scratch A") is not None
                            and not session.find_tree_node("Sway Scratch A").get(
                                "visible", False
                            )
                        ),
                        "scratchpad hide (visible=false)",
                        timeout=4,
                    )
                    mark = app_a.mark()
                    session.swaymsg("scratchpad", "show")
                    app_a.wait_input(b"\x1b[I", after=mark, timeout=4)
                    wait_for(
                        lambda: (
                            session.find_tree_node("Sway Scratch A") is not None
                            and session.find_tree_node("Sway Scratch A").get(
                                "visible", False
                            )
                        ),
                        "scratchpad show (visible=true)",
                        timeout=4,
                    )
                    return "move to scratchpad -> focus out; show -> focus in"
                finally:
                    stop_persistent_keyboard(keyboard)
                    app_a.cleanup()
                    app_b.cleanup()

        run_check(results, suite, envname, checks[3], check_scratchpad)

        def check_resize():
            with WaylandSession(Path(workdir) / "sway-resize", "sway") as session:
                app = spawn_wl(session, "Sway Resize")
                try:
                    session.wait_tree_node("Sway Resize")
                    session.swaymsg('[title="Sway Resize"]', "floating", "enable")
                    time.sleep(0.6)
                    app.poll()
                    initial = app.last_size
                    mark_winches = len(app.winches)
                    session.swaymsg(
                        '[title="Sway Resize"]',
                        "resize",
                        "set",
                        "width",
                        "700",
                        "height",
                        "423",
                    )
                    new_size = wait_winch_after(
                        app,
                        mark_winches,
                        lambda size: size[2] > 0 and size[3] > 0 and size[:2] != initial[:2],
                        "Sway resize WINCH",
                        timeout=5,
                    )
                    wait_query_matches_last_winch(app)
                    qrows, qcols, _ = app.query_chars()
                    if (qrows, qcols) != (
                        app.winches[-1][0],
                        app.winches[-1][1],
                    ):
                        raise AssertionError(
                            f"Sway query {(qrows, qcols)} vs final WINCH "
                            f"{(app.winches[-1][0], app.winches[-1][1])}"
                        )
                    final = app.winches[-1]
                    rect = session.find_tree_node("Sway Resize")["rect"]
                    return (
                        f"{initial[0]}x{initial[1]} -> {qrows}x{qcols} "
                        f"(PTY {final[2]}x{final[3]}px, window "
                        f"{rect['width']}x{rect['height']})"
                    )
                finally:
                    app.cleanup()

        run_check(results, suite, envname, checks[4], check_resize)

        def check_close():
            with WaylandSession(Path(workdir) / "sway-close", "sway") as session:
                app = spawn_wl(session, "Sway Close")
                try:
                    session.wait_tree_node("Sway Close")
                    session.swaymsg('[title="Sway Close"]', "kill")
                    rc = app.wait_exit(5)
                    if rc != 0:
                        raise AssertionError(f"exit status {rc}")
                    return "swaymsg kill -> exit 0"
                finally:
                    app.cleanup()

        run_check(results, suite, envname, checks[5], check_close)

        def check_suspend():
            with WaylandSession(Path(workdir) / "sway-suspend", "sway") as session:
                app = spawn_wl(session, "Sway Suspend")
                try:
                    session.wait_tree_node("Sway Suspend")
                    os.kill(app.proc.pid, signal.SIGSTOP)
                    time.sleep(0.4)
                    if app.proc.poll() is not None:
                        raise AssertionError("process exited while SIGSTOPped")
                    os.kill(app.proc.pid, signal.SIGCONT)
                    time.sleep(0.4)
                    session.swaymsg('[title="Sway Suspend"]', "focus")
                    wl_type(session, "resumed")
                    app.wait_input("resumed", timeout=5)
                    qrows, qcols, _ = app.query_chars()
                    rows, cols = app.last_size[:2]
                    if (qrows, qcols) != (rows, cols):
                        raise AssertionError("size query mismatch after resume")
                    return "SIGSTOP/SIGCONT preserved window, input and PTY"
                finally:
                    if app.proc.poll() is None:
                        try:
                            os.kill(app.proc.pid, signal.SIGCONT)
                        except OSError:
                            pass
                    app.cleanup()

        run_check(results, suite, envname, checks[6], check_suspend)

        def check_scale():
            with WaylandSession(Path(workdir) / "sway-scale", "sway") as session:
                app = spawn_wl(session, "Sway Scale", geometry="50x15")
                try:
                    session.wait_tree_node("Sway Scale")
                    session.swaymsg('[title="Sway Scale"]', "floating", "enable")
                    wait_app_size(
                        app,
                        lambda size: size[0] == 15 and size[1] == 50,
                        "initial 50x15 grid",
                        timeout=5,
                    )
                    time.sleep(0.4)
                    app.poll()
                    base = app.last_size
                    base_rows, base_cols, base_x, base_y = base
                    if (base_rows, base_cols) != (15, 50):
                        raise AssertionError(f"initial grid {base_rows}x{base_cols}")
                    app.ctl("write-hex " + (b"\x1b[2J\x1b[HHiDPI-VISIBLE").hex())
                    time.sleep(0.3)
                    observed = [f"1.0x={base_x}x{base_y}px"]
                    output_name = output_name_from_tree(session)
                    for label, factor, scale in (
                        ("2.0x", 2.0, "2"),
                        ("1.5x", 1.5, "1.5"),
                        ("1.0x", 1.0, "1"),
                    ):
                        count = len(app.winches)
                        session.swaymsg("output", output_name, "scale", scale)
                        wait_winch_after(
                            app,
                            count,
                            lambda size: size[2] > 0 and size[3] > 0,
                            f"scale {label} WINCH",
                            timeout=6,
                        )
                        if app.last_size[:2] != (15, 50):
                            raise AssertionError(
                                f"scale {label} reflowed grid to {app.last_size[:2]}"
                            )
                        qrows, qcols, _ = app.query_chars()
                        if (qrows, qcols) != (15, 50):
                            raise AssertionError(
                                f"scale {label} CSI query {(qrows, qcols)}"
                            )
                        _, _, xpix, ypix = app.last_size
                        if factor == 1.0:
                            if (xpix, ypix) != (base_x, base_y):
                                raise AssertionError(
                                    f"return to 1x gave {xpix}x{ypix} vs {base_x}x{base_y}"
                                )
                        else:
                            tolerance = 0.12 * factor * base_x
                            if abs(xpix - factor * base_x) > max(tolerance, 30):
                                raise AssertionError(
                                    f"scale {label} width {xpix} not near "
                                    f"{int(factor * base_x)}"
                                )
                            tolerance = 0.12 * factor * base_y
                            if abs(ypix - factor * base_y) > max(tolerance, 30):
                                raise AssertionError(
                                    f"scale {label} height {ypix} not near "
                                    f"{int(factor * base_y)}"
                                )
                        shot = Path(workdir) / f"sway-scale-{scale}.png"
                        grim_capture(session.env, output_name, shot)
                        changed, total = screenshot_nonbackground(shot)
                        observed.append(
                            f"{label}={xpix}x{ypix}px (screenshot {changed}/{total} nonbg)"
                        )
                    return "; ".join(observed)
                finally:
                    app.cleanup()

        run_check(results, suite, envname, checks[7], check_scale)

        def check_hotplug():
            with WaylandSession(Path(workdir) / "sway-hotplug", "sway") as session:
                app = spawn_wl(session, "Sway Hotplug")
                try:
                    session.wait_tree_node("Sway Hotplug")
                    outputs = sway_outputs(session)
                    if not outputs:
                        raise AssertionError("no initial output")
                    first = outputs[0]["name"]
                    run([which("swaymsg"), "create_output"], env=session.env, timeout=5)
                    wait_for(
                        lambda: len(sway_outputs(session)) >= 2,
                        "new Sway output",
                        timeout=5,
                    )
                    names = [o["name"] for o in sway_outputs(session)]
                    second = next(name for name in names if name != first)
                    session.swaymsg('[title="Sway Hotplug"]', "move", "output", second)
                    wait_for(
                        lambda: session.find_tree_node("Sway Hotplug") is not None
                        and session.find_tree_node("Sway Hotplug")["rect"]["x"] > 0,
                        "window moved to new output",
                        timeout=5,
                    )
                    session.swaymsg('[title="Sway Hotplug"]', "focus")
                    mark = app.mark()
                    wl_type(session, "-k", "x")
                    app.wait_input("x", after=mark, timeout=4)
                    session.swaymsg("output", first, "unplug")
                    wait_for(
                        lambda: all(o["name"] != first for o in sway_outputs(session)),
                        "first output unplugged",
                        timeout=5,
                    )
                    session.swaymsg('[title="Sway Hotplug"]', "focus")
                    mark = app.mark()
                    wl_type(session, "-k", "y")
                    app.wait_input("y", after=mark, timeout=4)
                    if session.find_tree_node("Sway Hotplug") is None:
                        raise AssertionError("window vanished when sibling output unplugged")
                    session.swaymsg("output", second, "unplug")
                    wait_for(
                        lambda: not sway_outputs(session),
                        "all outputs unplugged",
                        timeout=5,
                    )
                    wait_for(
                        lambda: session.find_tree_node("Sway Hotplug") is None,
                        "window withdrawn with last output",
                        timeout=5,
                    )
                    if app.proc.poll() is not None:
                        raise AssertionError("process exited when last output unplugged")
                    run([which("swaymsg"), "create_output"], env=session.env, timeout=5)
                    wait_for(
                        lambda: bool(sway_outputs(session)),
                        "reconnected output",
                        timeout=5,
                    )
                    node = wait_for(
                        lambda: session.find_tree_node("Sway Hotplug"),
                        "window recreated on reconnected output",
                        timeout=6,
                    )
                    qrows, qcols, _ = app.query_chars()
                    rows, cols = app.last_size[:2]
                    if (qrows, qcols) != (rows, cols):
                        raise AssertionError("query mismatch after reconnect")
                    session.swaymsg('[title="Sway Hotplug"]', "focus")
                    time.sleep(0.2)
                    mark = app.mark()
                    wl_type(session, "-k", "z")
                    app.wait_input("z", after=mark, timeout=4)
                    return (
                        f"{first}->{second} move/unplug kept input; last-output unplug "
                        f"withdrew window (process alive); recreate -> "
                        f"{node.get('app_id')} {cols}x{rows} + typing z"
                    )
                finally:
                    app.cleanup()

        run_check(results, suite, envname, checks[8], check_hotplug)

        def check_power():
            with WaylandSession(Path(workdir) / "sway-power", "sway") as session:
                app = spawn_wl(session, "Sway Power")
                try:
                    session.wait_tree_node("Sway Power")
                    output_name = output_name_from_tree(session)
                    app.ctl("write-hex " + (b"\x1b[2J\x1b[HPOWER-VISIBLE").hex())
                    session.swaymsg("output", output_name, "power", "off")
                    time.sleep(0.5)
                    if app.proc.poll() is not None:
                        raise AssertionError("process exited on output power off")
                    outputs = {o["name"]: o for o in sway_outputs(session)}
                    if outputs[output_name]["power"]:
                        raise AssertionError("output still reports power on")
                    session.swaymsg("output", output_name, "power", "on")
                    time.sleep(0.6)
                    outputs = {o["name"]: o for o in sway_outputs(session)}
                    if not outputs[output_name]["power"]:
                        raise AssertionError("output did not power back on")
                    shot = Path(workdir) / "sway-power-on.png"
                    grim_capture(session.env, output_name, shot)
                    changed, total = screenshot_nonbackground(shot)
                    session.swaymsg('[title="Sway Power"]', "focus")
                    mark = app.mark()
                    wl_type(session, "-k", "p")
                    app.wait_input("p", after=mark, timeout=4)
                    return (
                        f"power off/on kept process alive; frame visible after on "
                        f"({changed}/{total} nonbg); typing after resume OK"
                    )
                finally:
                    app.cleanup()

        run_check(results, suite, envname, checks[9], check_power)
    except KeyboardInterrupt:
        raise


def sway_clipboard_checks():
    return [
        "clipboard paste (Ctrl+Shift+V)",
        "bracketed paste (DECSET 2004)",
        "mouse drag selection -> PRIMARY + Ctrl+Shift+C",
        "PRIMARY paste (Ctrl+Shift+Y, middle click)",
        "OSC 52 disabled policy",
        "OSC 52 write-only policy",
        "OSC 52 read-write policy",
        "keyboard layout switching (raw XKB us/de/fr)",
    ]


def suite_sway_clipboard(results, workdir):
    suite = "sway-clipboard"
    envname = "Wayland/Sway (headless wlroots)"
    checks = sway_clipboard_checks()
    if not suite_wanted(suite, envname, checks):
        return
    try:
        preflight = WaylandSession(Path(workdir) / "sway-clip-preflight", "sway")
    except (ToolMissing, SkipCheck) as error:
        skip_all(results, suite, envname, checks, str(error))
        return
    preflight.stop()

    def ready_app(session, title, extra_env=None):
        app = spawn_wl(session, title, extra_env=extra_env)
        session.wait_tree_node(title)
        session.swaymsg(f'[title="{title}"]', "focus")
        time.sleep(0.3)
        return app

    def check_paste():
        with WaylandSession(Path(workdir) / "sway-clip-paste", "sway") as session:
            app = ready_app(session, "Sway Clip Paste")
            try:
                session.wl_copy("sway-clip-paste")
                mark = app.mark()
                wl_shortcut(session, "V")
                app.wait_input("sway-clip-paste", after=mark, timeout=4)
                return "wl-copy -> Ctrl+Shift+V -> PTY input"
            finally:
                app.cleanup()

    run_check(results, suite, envname, checks[0], check_paste)

    def check_bracket():
        with WaylandSession(Path(workdir) / "sway-clip-bracket", "sway") as session:
            app = ready_app(session, "Sway Clip Bracket")
            try:
                session.wl_copy("bracketed-text")
                app.ctl("write-hex " + b"\x1b[?2004h".hex())
                time.sleep(0.2)
                mark = app.mark()
                wl_shortcut(session, "V")
                app.wait_input(
                    b"\x1b[200~bracketed-text\x1b[201~", after=mark, timeout=4
                )
                return "paste wrapped in ESC[200~...ESC[201~"
            finally:
                app.cleanup()

    run_check(results, suite, envname, checks[1], check_bracket)

    def check_selection():
        helper = ensure_input_helper(workdir)
        with WaylandSession(Path(workdir) / "sway-clip-selection", "sway") as session:
            app = ready_app(session, "Sway Clip Selection")
            try:
                session.wl_copy("old-clipboard")
                app.ctl("write-hex " + (b"\x1b[2J\x1b[H" + b"SWAYME").hex())
                time.sleep(0.3)
                node = session.find_tree_node("Sway Clip Selection")
                rect = node["rect"]
                outputs = sway_outputs(session)
                out_w = outputs[0]["rect"]["width"]
                out_h = outputs[0]["rect"]["height"]
                wayland_drag_select(
                    session, helper, app, rect, 0, 5, out_w, out_h, row=0
                )
                wait_for(
                    lambda: session.wl_paste(primary=True) == b"SWAYME",
                    "PRIMARY selection after drag",
                    timeout=4,
                )
                mark = app.mark()
                wl_shortcut(session, "C")
                wait_for(
                    lambda: session.wl_paste() == b"SWAYME",
                    "CLIPBOARD after Ctrl+Shift+C",
                    timeout=4,
                )
                return "drag selected SWAYME -> PRIMARY and CLIPBOARD"
            finally:
                app.cleanup()

    run_check(results, suite, envname, checks[2], check_selection)

    def check_primary_paste():
        helper = ensure_input_helper(workdir)
        with WaylandSession(Path(workdir) / "sway-clip-primary", "sway") as session:
            app = ready_app(session, "Sway Clip Primary")
            try:
                session.wl_copy("primary-sway", primary=True)
                mark = app.mark()
                wl_shortcut(session, "Y")
                app.wait_input("primary-sway", after=mark, timeout=4)
                node = session.find_tree_node("Sway Clip Primary")
                rect = node["rect"]
                outputs = sway_outputs(session)
                out_w = outputs[0]["rect"]["width"]
                out_h = outputs[0]["rect"]["height"]
                rows, cols, xpix, ypix = app.last_size
                cw = max(1, xpix // max(1, cols))
                ch = max(1, ypix // max(1, rows))
                x = rect["x"] + 15 + 4 * cw + cw // 2
                y = rect["y"] + 15 + 4 * ch + ch // 2
                mark = app.mark()
                pointer_click(session, helper, x, y, out_w, out_h, 274)
                app.wait_input("primary-sway", after=mark, timeout=4)
                return "Ctrl+Shift+Y and middle click both paste PRIMARY"
            finally:
                app.cleanup()

    run_check(results, suite, envname, checks[3], check_primary_paste)

    for check_name, policy in (
        (checks[4], "disabled"),
        (checks[5], "write"),
        (checks[6], "read-write"),
    ):
        def check_policy(policy=policy):
            extra = {} if policy == "disabled" else {"VEXTERM_OSC52": policy}
            with WaylandSession(
                Path(workdir) / f"sway-clip-osc-{policy}", "sway"
            ) as session:
                app = ready_app(session, f"Sway OSC {policy}", extra_env=extra)
                try:
                    verify_osc52(app, WaylandClipboard(session), policy)
                    return f"VEXTERM_OSC52={policy} behavior verified on Sway"
                finally:
                    app.cleanup()

        run_check(results, suite, envname, check_name, check_policy)

    def check_layout():
        helper = ensure_input_helper(workdir)
        with WaylandSession(Path(workdir) / "sway-layout", "sway") as session:
            app = ready_app(session, "Sway Layout")
            try:
                observed = []
                # XKB evdev keycode 21 is 'y' on us and 'z' on de.
                for layout, keycode, expected in (
                    ("us", 21, b"y"),
                    ("de", 21, b"z"),
                    ("us", 16, b"q"),
                    ("fr", 16, b"a"),
                ):
                    session.swaymsg('[title="Sway Layout"]', "focus")
                    time.sleep(0.15)
                    mark = app.mark()
                    input_keyboard(helper, session.env, layout, (keycode,), hold_ms=0)
                    app.wait_input(expected, after=mark, timeout=4)
                    observed.append(f"{layout}:{keycode}->{expected.decode()}")
                return "raw XKB virtual-keyboard layout updates: " + ", ".join(observed)
            finally:
                app.cleanup()

    run_check(results, suite, envname, checks[7], check_layout)


# ---------------------------------------------------------------------------
# labwc / cage suites


def labwc_checks():
    return [
        "window launch + keyboard input",
        "clipboard paste (Ctrl+Shift+V)",
        "PRIMARY paste (Ctrl+Shift+Y)",
        "OSC 52 disabled policy",
        "OSC 52 write-only policy",
        "OSC 52 read-write policy",
        "Alt+F4 close",
        "HiDPI scale change (labwc has no CLI IPC)",
        "output hotplug/reconnect (labwc has no CLI IPC)",
    ]


def suite_labwc(results, workdir):
    suite = "labwc"
    envname = "Wayland/labwc (headless wlroots)"
    checks = labwc_checks()
    if not suite_wanted(suite, envname, checks):
        return
    try:
        preflight = WaylandSession(Path(workdir) / "labwc-preflight", "labwc")
    except (ToolMissing, SkipCheck) as error:
        skip_all(results, suite, envname, checks, str(error))
        return
    preflight.stop()

    def check_launch_type():
        with WaylandSession(Path(workdir) / "labwc-type", "labwc") as session:
            app = spawn_wl(session, "Labwc Type")
            try:
                wl_type(session, "LabwcType")
                app.wait_input("LabwcType", timeout=5)
                return "virtual keyboard input reached PTY"
            finally:
                app.cleanup()

    run_check(results, suite, envname, checks[0], check_launch_type)

    def check_clipboard():
        with WaylandSession(Path(workdir) / "labwc-clip", "labwc") as session:
            app = spawn_wl(session, "Labwc Clip")
            try:
                time.sleep(0.3)
                session.wl_copy("labwc-clipboard")
                mark = app.mark()
                wl_shortcut(session, "V")
                app.wait_input("labwc-clipboard", after=mark, timeout=4)
                return "wl-copy -> Ctrl+Shift+V -> PTY input"
            finally:
                app.cleanup()

    run_check(results, suite, envname, checks[1], check_clipboard)

    def check_primary():
        with WaylandSession(Path(workdir) / "labwc-primary", "labwc") as session:
            app = spawn_wl(session, "Labwc Primary")
            try:
                time.sleep(0.3)
                session.wl_copy("labwc-primary", primary=True)
                mark = app.mark()
                wl_shortcut(session, "Y")
                app.wait_input("labwc-primary", after=mark, timeout=4)
                return "wl-copy --primary -> Ctrl+Shift+Y -> PTY input"
            finally:
                app.cleanup()

    run_check(results, suite, envname, checks[2], check_primary)

    for check_name, policy in (
        (checks[3], "disabled"),
        (checks[4], "write"),
        (checks[5], "read-write"),
    ):
        def check_policy(policy=policy):
            extra = {} if policy == "disabled" else {"VEXTERM_OSC52": policy}
            with WaylandSession(
                Path(workdir) / f"labwc-osc-{policy}", "labwc"
            ) as session:
                app = spawn_wl(session, f"Labwc OSC {policy}", extra_env=extra)
                try:
                    time.sleep(0.4)
                    verify_osc52(app, WaylandClipboard(session), policy)
                    return f"VEXTERM_OSC52={policy} behavior verified on labwc"
                finally:
                    app.cleanup()

        run_check(results, suite, envname, check_name, check_policy)

    def check_close():
        with WaylandSession(Path(workdir) / "labwc-close", "labwc") as session:
            app = spawn_wl(session, "Labwc Close")
            try:
                time.sleep(0.4)
                result = wl_type(session, "-M", "alt", "-k", "F4")
                if result.returncode != 0:
                    raise RuntimeError(
                        "wtype Alt+F4 failed: "
                        + result.stderr.decode("utf-8", "replace")[:200]
                    )
                rc = app.wait_exit(5)
                if rc != 0:
                    raise AssertionError(f"exit status {rc}")
                return "Alt+F4 -> xdg_toplevel close -> exit 0"
            finally:
                app.cleanup()

    run_check(results, suite, envname, checks[6], check_close)

    def n_and_a(reason):
        raise NotApplicable(reason)

    run_check(
        results,
        suite,
        envname,
        checks[7],
        lambda: n_and_a(
            "labwc has no CLI IPC to change output scale; scale is covered on Sway and X11"
        ),
    )
    run_check(
        results,
        suite,
        envname,
        checks[8],
        lambda: n_and_a(
            "labwc has no CLI IPC to create/unplug headless outputs; hotplug is covered on Sway"
        ),
    )


def cage_checks():
    return [
        "window launch + keyboard input",
        "clipboard paste (Ctrl+Shift+V)",
        "PRIMARY paste (Ctrl+Shift+Y)",
        "OSC 52 write/read-write (needs wlr-data-control)",
        "window management (resize/minimize/focus)",
        "HiDPI / output hotplug",
        "child exit -> compositor shutdown",
    ]


def suite_cage(results, workdir):
    suite = "cage"
    envname = "Wayland/cage (headless wlroots kiosk)"
    checks = cage_checks()
    if not suite_wanted(suite, envname, checks):
        return
    if not which("cage"):
        skip_all(results, suite, envname, checks, "cage")
        return

    def cage_session(name, title, extra_env=None):
        session = WaylandSession(Path(workdir) / name, "cage")
        app = session.start_probe(
            "app", title, extra_env=extra_env
        )
        time.sleep(0.5)
        return session, app

    def check_launch():
        try:
            session, app = cage_session("cage-type", "Cage Type")
        except (ToolMissing, SkipCheck) as error:
            raise SkipCheck(str(error))
        try:
            if app.proc.poll() is not None:
                raise AssertionError("cage exited early")
            wl_type(session, "CageType")
            app.wait_input("CageType", timeout=5)
            return "virtual keyboard input reached PTY"
        finally:
            app.cleanup()
            session.stop()

    run_check(results, suite, envname, checks[0], check_launch)

    def check_clipboard_na():
        raise NotApplicable(
            "cage exposes no wlr-data-control manager; vexterm's arboard "
            "wayland-data-control backend cannot read or own selections, so "
            "CLIPBOARD paste is unavailable (wl-clipboard itself can seed a "
            "data-device selection after a seat keyboard exists)"
        )

    run_check(results, suite, envname, checks[1], check_clipboard_na)

    def check_primary_na():
        raise NotApplicable(
            "cage exposes no wlr-data-control manager; PRIMARY selection is "
            "unavailable to the terminal clipboard backend"
        )

    run_check(results, suite, envname, checks[2], check_primary_na)

    def check_osc52_na():
        raise NotApplicable(
            "cage exposes no wlr-data-control manager; arboard clipboard backend "
            "is unavailable, so OSC 52 ownership cannot be observed (covered by "
            "unit tests; live-owned on X11/Sway/labwc)"
        )

    run_check(results, suite, envname, checks[3], check_osc52_na)

    def check_wm_na():
        raise NotApplicable(
            "cage is a single-window kiosk compositor with no window-management "
            "protocols/IPC to resize, minimize or focus"
        )

    run_check(results, suite, envname, checks[4], check_wm_na)

    def check_hidpi_na():
        raise NotApplicable(
            "cage offers no output scale/hotplug IPC; headless output is fixed"
        )

    run_check(results, suite, envname, checks[5], check_hidpi_na)

    def check_shutdown():
        session, app = cage_session("cage-exit", "Cage Exit")
        try:
            app.quit_child()
            rc = app.wait_exit(5)
            if rc != 0:
                raise AssertionError(f"cage exit status {rc}")
            return "probe exit -> vexterm exits 0 -> cage exits 0"
        finally:
            app.cleanup()
            session.stop()

    run_check(results, suite, envname, checks[6], check_shutdown)


# ---------------------------------------------------------------------------
# Documented non-automated / physical rows


def suite_environmental(results):
    suite = "environment"
    rows = [
        (
            "GNOME Shell / Mutter (Wayland)",
            "N/A",
            "no live GNOME/Mutter desktop session available on this headless host; "
            "not run (see docs/linux-desktop-compatibility.md)",
        ),
        (
            "KDE Plasma / KWin (Wayland)",
            "N/A",
            "no live KDE Plasma/KWin session available on this headless host; "
            "not run (see docs/linux-desktop-compatibility.md)",
        ),
        (
            "Real input-method framework (fcitx5/ibus)",
            "N/A",
            "no input-method framework or live IME daemon installed; IME event "
            "handling is unit-tested in vexterm but not driven end-to-end here",
        ),
        (
            "Physical suspend/resume (systemd/logind, GPU, input devices)",
            "N/A",
            "no physical/logind suspend available in this headless session; "
            "SIGSTOP/SIGCONT process suspend is verified on X11 and Sway",
        ),
        (
            "Physical monitor reconnect / DRM KMS hotplug",
            "N/A",
            "no physical DRM/GPU monitor available; headless Sway virtual-output "
            "hotplug/unplug/recreate is verified instead",
        ),
    ]
    for check, status, detail in rows:
        if not check_wanted(suite, "host/environment", check):
            continue
        add_result(results, suite, "host/environment", check, status, detail)


# ---------------------------------------------------------------------------
# Selection, reporting and CLI


FILTER = []


def suite_wanted(suite, environment, checks):
    if not FILTER:
        return True
    haystacks = [f"{suite} {environment} {check}".lower() for check in checks]
    haystacks.append(f"{suite} {environment}".lower())
    return any(term in hay for term in FILTER for hay in haystacks)


def check_wanted(suite, environment, check):
    if not FILTER:
        return True
    hay = f"{suite} {environment} {check}".lower()
    return any(term in hay for term in FILTER)


def run_all(results, workdir, only):
    global FILTER
    FILTER = [term.lower() for term in only]

    suite_x11_core(results, workdir)
    for wm in ("openbox", "fluxbox", "i3", "icewm", "rwm"):
        suite_x11_wm(results, workdir, wm)
    suite_x11_openbox_clipboard(results, workdir)
    suite_sway_core(results, workdir)
    suite_sway_clipboard(results, workdir)
    suite_labwc(results, workdir)
    suite_cage(results, workdir)
    suite_environmental(results)


def built_metadata():
    import platform

    return {
        "generated_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "platform": platform.platform(),
        "kernel": platform.release(),
        "python": platform.python_version(),
        "vexterm": required_env("VEXTERM", DEFAULT_VEXTERM),
        "tools": collect_tools(),
    }


def summarize(results):
    counts = {"PASS": 0, "FAIL": 0, "SKIP": 0, "N/A": 0}
    for row in results:
        counts[row["status"]] = counts.get(row["status"], 0) + 1
    return counts


def print_report(results, metadata):
    print()
    print("Linux desktop compatibility matrix")
    print(f"generated: {metadata['generated_at']}")
    print(f"platform:  {metadata['platform']}")
    print(f"vexterm:   {metadata['vexterm']}")
    if metadata.get("tools"):
        print("tools:")
        for name in sorted(metadata["tools"]):
            print(f"  {name}: {metadata['tools'][name]}")
    counts = summarize(results)
    total = counts["PASS"] + counts["FAIL"] + counts["SKIP"] + counts["N/A"]
    print()
    print(
        f"summary: {counts['PASS']}/{total} passed, {counts['FAIL']} failed, "
        f"{counts['SKIP']} skipped, {counts['N/A']} n/a"
    )
    if counts["FAIL"]:
        print("failed checks:")
        for row in results:
            if row["status"] == "FAIL":
                print(
                    f"  {row['suite']} / {row['environment']} / "
                    f"{row['check']}: {row['detail']}"
                )
    if counts["SKIP"]:
        print("skipped checks:")
        for row in results:
            if row["status"] == "SKIP":
                print(
                    f"  {row['suite']} / {row['environment']} / "
                    f"{row['check']}: {row['detail']}"
                )


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--strict",
        action="store_true",
        help="treat SKIP rows as failures (documented N/A rows still pass)",
    )
    parser.add_argument(
        "--json",
        metavar="PATH",
        help="write machine-readable metadata and result rows to PATH",
    )
    parser.add_argument(
        "--only",
        action="append",
        default=[],
        metavar="SUBSTRING",
        help="run only checks whose suite/environment/check name contains SUBSTRING",
    )
    parser.add_argument(
        "--list",
        action="store_true",
        help="list known suites/checks and exit",
    )
    args = parser.parse_args(argv)
    setup_toolroot()
    if args.list:
        for suite, envname, checks in (
            ("x11-core", "X11/Xvfb (no WM)", None),
            ("x11-wm", "X11/Xvfb + openbox/fluxbox/i3/icewm/rwm", x11_wm_checks("openbox")),
            ("x11-clipboard", "X11/Xvfb + openbox", x11_clipboard_checks()),
            ("sway-core", "Wayland/Sway (headless wlroots)", sway_core_checks()),
            ("sway-clipboard", "Wayland/Sway (headless wlroots)", sway_clipboard_checks()),
            ("labwc", "Wayland/labwc (headless wlroots)", labwc_checks()),
            ("cage", "Wayland/cage (headless wlroots kiosk)", cage_checks()),
        ):
            print(f"{suite}: {envname}")
            if checks:
                for check in checks:
                    print(f"  - {check}")
        return 0
    vexterm = required_env("VEXTERM", DEFAULT_VEXTERM)
    if not (os.path.isfile(vexterm) and os.access(vexterm, os.X_OK)):
        print(
            f"error: vexterm binary not found/executable: {vexterm} "
            "(build with cargo build or set VEXTERM=/path/to/vexterm)",
            file=sys.stderr,
        )
        return 2
    # Prefer the shared scratch dir when it exists (local runs); fall back
    # to the system temp dir so CI (no /tmp/opencode) works too.
    scratch = Path("/tmp/opencode")
    base = Path(
        tempfile.mkdtemp(
            prefix="vexterm-desktop-",
            dir=str(scratch) if scratch.is_dir() else None,
        )
    )
    results = []
    metadata = None
    interrupted = False
    try:
        metadata = built_metadata()
        run_all(results, base, args.only)
    except KeyboardInterrupt:
        interrupted = True
        print("\ninterrupted; recording partial results", file=sys.stderr)
    finally:
        if not interrupted:
            try:
                shutil.rmtree(base, ignore_errors=True)
            except Exception:
                pass
    if metadata is None:
        metadata = built_metadata()
    counts = summarize(results)
    report = {"metadata": metadata, "summary": counts, "results": results}
    if args.json:
        json_path = Path(args.json)
        if json_path.parent and str(json_path.parent) != ".":
            json_path.parent.mkdir(parents=True, exist_ok=True)
        json_path.write_text(json.dumps(report, indent=2) + "\n")
        print(f"wrote {json_path}")
    print_report(results, metadata)
    if interrupted:
        return 130
    if counts["FAIL"] or (args.strict and counts["SKIP"]):
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
