#!/usr/bin/env python3
"""Child-side probe for `scripts/desktop_compat.py`.

Runs inside `vexterm -e python3 scripts/desktop_probe.py LOG CTL` as a real
PTY child. It puts its terminal into a raw-like mode, records every received
input byte as hex to LOG, records terminal size and SIGWINCH changes, and
executes simple hex-command directives read from the CTL FIFO so the harness
can make the application emit escape sequences (focus reporting, OSC 52,
titles, resizes, ...).
"""

import errno
import fcntl
import os
import select
import signal
import struct
import sys
import termios


def winsize(fd):
    try:
        packed = fcntl.ioctl(fd, termios.TIOCGWINSZ, b"\0" * 8)
        rows, cols, xpix, ypix = struct.unpack("HHHH", packed)
        return rows, cols, xpix, ypix
    except OSError:
        return (0, 0, 0, 0)


def main():
    log_path = sys.argv[1]
    ctl_path = sys.argv[2]
    log_fd = os.open(log_path, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)

    def log(line):
        data = (line + "\n").encode("utf-8", "replace")
        while data:
            written = os.write(log_fd, data)
            data = data[written:]

    # Raw-like input, but keep ordinary output newline processing so probe
    # output behaves like a normal terminal child.
    attrs = termios.tcgetattr(0)
    iflag, oflag, cflag, lflag = attrs[0], attrs[1], attrs[2], attrs[3]
    iflag &= ~(
        termios.IGNBRK
        | termios.BRKINT
        | termios.PARMRK
        | termios.ISTRIP
        | termios.INLCR
        | termios.IGNCR
        | termios.ICRNL
        | termios.IXON
    )
    lflag &= ~(
        termios.ECHO
        | termios.ECHONL
        | termios.ICANON
        | termios.ISIG
        | termios.IEXTEN
    )
    cflag = (cflag & ~(termios.CSIZE | termios.PARENB)) | termios.CS8
    attrs[0], attrs[1], attrs[2], attrs[3] = iflag, oflag, cflag, lflag
    attrs[6][termios.VMIN] = 1
    attrs[6][termios.VTIME] = 0
    termios.tcsetattr(0, termios.TCSANOW, attrs)

    try:
        ctl_fd = os.open(ctl_path, os.O_RDONLY | os.O_NONBLOCK)
    except OSError:
        ctl_fd = -1

    resized = [False]

    def on_winch(_signum, _frame):
        resized[0] = True

    signal.signal(signal.SIGWINCH, on_winch)

    rows, cols, xpix, ypix = winsize(0)
    log(f"START pid={os.getpid()} rows={rows} cols={cols} xpix={xpix} ypix={ypix}")

    pending = b""
    while True:
        if resized[0]:
            resized[0] = False
            rows, cols, xpix, ypix = winsize(0)
            log(f"WINCH rows={rows} cols={cols} xpix={xpix} ypix={ypix}")
        readers = [0] + ([ctl_fd] if ctl_fd >= 0 else [])
        try:
            ready, _, _ = select.select(readers, [], [], 0.05)
        except InterruptedError:
            continue
        if 0 in ready:
            try:
                data = os.read(0, 4096)
            except OSError as error:
                if error.errno in (errno.EINTR, errno.EAGAIN):
                    data = b""
                else:
                    break
            if not data:
                break
            log("IN hex=" + data.hex())
        if ctl_fd >= 0 and ctl_fd in ready:
            try:
                chunk = os.read(ctl_fd, 4096)
            except OSError as error:
                if error.errno in (errno.EAGAIN, errno.EINTR):
                    chunk = b""
                else:
                    break
            if chunk:
                pending += chunk
                while b"\n" in pending:
                    raw, pending = pending.split(b"\n", 1)
                    line = raw.decode("utf-8", "replace").strip()
                    if not line:
                        continue
                    if line == "quit":
                        log("QUIT")
                        return 0
                    if line.startswith("emit-hex ") or line.startswith("write-hex "):
                        is_write = line.startswith("write-hex ")
                        prefix = 10 if is_write else 9
                        try:
                            payload = bytes.fromhex(line[prefix:].strip())
                        except ValueError:
                            log("BADCMD " + line)
                            continue
                        try:
                            view = memoryview(payload)
                            while view:
                                written = os.write(1, view)
                                view = view[written:]
                        except OSError as error:
                            log(f"EMITERR {error}")
        # If the control writer closes its end, reads return b"" without
        # blocking; keep serving stdin with a short poll.
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        sys.exit(0)
