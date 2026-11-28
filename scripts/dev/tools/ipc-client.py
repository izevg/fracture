#!/usr/bin/env python3
"""DEV-ONLY: length-prefixed JSON IPC client for fracture-service.

Framing matches crates/proxy-ipc/src/protocol.rs:
  [4-byte big-endian length][UTF-8 JSON body], max 1 MiB.

Commands: status | connect [--mode proxy|tunnel] | disconnect
Aliases:  get_status | enable_proxy | disable_proxy
"""

from __future__ import annotations

import argparse
import json
import os
import struct
import sys
from typing import Any

MAX_FRAME_SIZE = 1024 * 1024
DEFAULT_UNIX_ENDPOINT = "/var/run/fracture.sock"
DEFAULT_WINDOWS_ENDPOINT = r"\\.\pipe\Fracture"


def ipc_endpoint() -> str:
    return (
        os.environ.get("FRACTURE_IPC")
        or os.environ.get("ACCESS_PROXY_IPC")
        or (DEFAULT_WINDOWS_ENDPOINT if sys.platform == "win32" else DEFAULT_UNIX_ENDPOINT)
    )


def encode_frame(payload: bytes) -> bytes:
    if len(payload) > MAX_FRAME_SIZE:
        raise ValueError(f"frame body {len(payload)} exceeds {MAX_FRAME_SIZE}")
    return struct.pack(">I", len(payload)) + payload


def decode_length_prefix(header: bytes) -> int:
    if len(header) != 4:
        raise ValueError(f"length prefix must be 4 bytes, got {len(header)}")
    declared = struct.unpack(">I", header)[0]
    if declared > MAX_FRAME_SIZE:
        raise ValueError(f"declared frame {declared} exceeds {MAX_FRAME_SIZE}")
    return declared


def command_payload(command: str, mode: str | None) -> dict[str, Any]:
    if command in {"status", "get_status"}:
        return {"command": "get_status"}
    if command == "connect":
        body: dict[str, Any] = {"command": "connect"}
        if mode is not None:
            body["mode"] = mode
        return body
    if command == "enable_proxy":
        return {"command": "enable_proxy"}
    if command in {"disconnect", "disable_proxy"}:
        return {"command": command if command == "disable_proxy" else "disconnect"}
    raise ValueError(f"unsupported command {command}")


def _recv_exact(sock: Any, size: int) -> bytes:
    chunks: list[bytes] = []
    remaining = size
    while remaining > 0:
        chunk = sock.recv(remaining)
        if not chunk:
            break
        chunks.append(chunk)
        remaining -= len(chunk)
    data = b"".join(chunks)
    if len(data) != size:
        raise ConnectionError(f"short read: expected {size}, got {len(data)}")
    return data


def transact_unix(endpoint: str, payload: dict[str, Any], timeout: float) -> dict[str, Any]:
    import socket

    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sock.settimeout(timeout)
    try:
        sock.connect(endpoint)
        sock.sendall(encode_frame(json.dumps(payload, separators=(",", ":")).encode("utf-8")))
        declared = decode_length_prefix(_recv_exact(sock, 4))
        return json.loads(_recv_exact(sock, declared).decode("utf-8"))
    finally:
        sock.close()


class PipeIO:
    """Transport seam for the Windows named pipe (real: pywin32 overlapped I/O)."""

    def open(self, endpoint: str, timeout: float) -> None:
        raise NotImplementedError

    def write(self, data: bytes, timeout: float) -> int:
        """Write once; return bytes written (may be partial)."""
        raise NotImplementedError

    def read(self, size: int, timeout: float) -> bytes:
        """Read at most `size` bytes (may be short); b'' means EOF."""
        raise NotImplementedError

    def close(self) -> None:
        raise NotImplementedError


def _load_pywin32() -> tuple[Any, Any, Any, Any]:
    try:
        import pywintypes
        import win32event
        import win32file
        import win32pipe
    except ImportError as exc:
        raise RuntimeError("pywin32 is not installed; cannot use named pipe IPC") from exc
    return win32event, win32file, win32pipe, pywintypes


class Win32PipeIO(PipeIO):
    """Overlapped pipe I/O with a timeout on every read and write."""

    def __init__(self) -> None:
        self._mods = _load_pywin32()
        self._handle: Any = None

    def open(self, endpoint: str, timeout: float) -> None:
        _event, win32file, win32pipe, pywintypes = self._mods
        wait_ms = max(1, int(timeout * 1000))
        try:
            win32pipe.WaitNamedPipe(endpoint, wait_ms)
        except pywintypes.error as exc:
            raise ConnectionError(f"named pipe wait timed out or failed: {exc}") from exc
        self._handle = win32file.CreateFile(
            endpoint,
            win32file.GENERIC_READ | win32file.GENERIC_WRITE,
            0,
            None,
            win32file.OPEN_EXISTING,
            win32file.FILE_FLAG_OVERLAPPED,
            None,
        )

    def _wait(self, ov: Any, timeout: float, what: str) -> int:
        win32event, win32file, _pipe, _pywintypes = self._mods
        rc = win32event.WaitForSingleObject(ov.hEvent, max(1, int(timeout * 1000)))
        if rc != win32event.WAIT_OBJECT_0:
            try:
                win32file.CancelIo(self._handle)
            except Exception:  # noqa: BLE001 - best-effort cancel before raising
                pass
            raise TimeoutError(f"named pipe {what} timed out after {timeout}s")
        return int(win32file.GetOverlappedResult(self._handle, ov, True))

    def write(self, data: bytes, timeout: float) -> int:
        win32event, win32file, _pipe, pywintypes = self._mods
        ov = pywintypes.OVERLAPPED()
        ov.hEvent = win32event.CreateEvent(None, True, False, None)
        try:
            win32file.WriteFile(self._handle, data, ov)
            return self._wait(ov, timeout, "write")
        finally:
            win32file.CloseHandle(ov.hEvent)

    def read(self, size: int, timeout: float) -> bytes:
        win32event, win32file, _pipe, pywintypes = self._mods
        ov = pywintypes.OVERLAPPED()
        ov.hEvent = win32event.CreateEvent(None, True, False, None)
        buf = win32file.AllocateReadBuffer(size)
        try:
            win32file.ReadFile(self._handle, buf, ov)
            got = self._wait(ov, timeout, "read")
        finally:
            win32file.CloseHandle(ov.hEvent)
        return bytes(buf[:got])

    def close(self) -> None:
        if self._handle is not None:
            self._mods[1].CloseHandle(self._handle)
            self._handle = None


def _pipe_write_all(io: PipeIO, frame: bytes, timeout: float) -> None:
    """Write the frame exactly once, continuing only the unwritten tail."""
    view = memoryview(frame)
    sent = 0
    while sent < len(frame):
        n = io.write(bytes(view[sent:]), timeout)
        if n <= 0:
            raise ConnectionError(f"short pipe write: expected {len(frame)}, got {sent}")
        sent += n


def _pipe_read_exact(io: PipeIO, size: int, timeout: float) -> bytes:
    chunks: list[bytes] = []
    remaining = size
    while remaining > 0:
        chunk = io.read(remaining, timeout)
        if not chunk:
            break
        chunks.append(chunk)
        remaining -= len(chunk)
    data = b"".join(chunks)
    if len(data) != size:
        raise ConnectionError(f"short pipe read: expected {size}, got {len(data)}")
    return data


def transact_named_pipe(
    endpoint: str,
    payload: dict[str, Any],
    timeout: float,
    io: PipeIO | None = None,
) -> dict[str, Any]:
    """Windows transport: always overlapped + timeout, read-exact, never resends."""
    if io is None:
        if sys.platform != "win32":
            raise RuntimeError("named pipe IPC is only supported on Windows")
        io = Win32PipeIO()
    frame = encode_frame(json.dumps(payload, separators=(",", ":")).encode("utf-8"))
    try:
        io.open(endpoint, timeout)
        _pipe_write_all(io, frame, timeout)
        declared = decode_length_prefix(_pipe_read_exact(io, 4, timeout))
        return json.loads(_pipe_read_exact(io, declared, timeout).decode("utf-8"))
    finally:
        io.close()


def transact(endpoint: str, payload: dict[str, Any], timeout: float) -> dict[str, Any]:
    if endpoint.startswith(r"\\.\pipe") or endpoint.startswith("//./pipe"):
        return transact_named_pipe(endpoint, payload, timeout)
    return transact_unix(endpoint, payload, timeout)


def response_ok(response: dict[str, Any]) -> bool:
    kind = response.get("response")
    return kind in {"ok", "status", "config", "metrics"}


def _self_test_no_resend_after_write() -> None:
    import socket
    import tempfile
    import threading

    if sys.platform == "win32":
        return

    path = os.path.join(tempfile.gettempdir(), f"fracture-ipc-selftest-{os.getpid()}.sock")
    try:
        os.unlink(path)
    except FileNotFoundError:
        pass
    writes = {"n": 0}
    ready = threading.Event()

    def server() -> None:
        srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            srv.bind(path)
            srv.listen(1)
            ready.set()
            conn, _ = srv.accept()
            try:
                header = conn.recv(4)
                declared = decode_length_prefix(header)
                got = 0
                while got < declared:
                    chunk = conn.recv(declared - got)
                    if not chunk:
                        break
                    got += len(chunk)
                writes["n"] += 1
            finally:
                conn.close()
        finally:
            srv.close()

    thread = threading.Thread(target=server, daemon=True)
    thread.start()
    if not ready.wait(2):
        raise AssertionError("self-test server did not bind")
    try:
        transact_unix(path, {"command": "get_status"}, 1.0)
        raise AssertionError("expected ConnectionError after server closed")
    except (OSError, ConnectionError, ValueError):
        pass
    thread.join(2)
    try:
        os.unlink(path)
    except OSError:
        pass
    assert writes["n"] == 1, f"server saw {writes['n']} writes; must be 1 (no resend)"


class _FakePipe(PipeIO):
    """Scripted pipe: short writes/reads, optional read timeout; counts writes."""

    def __init__(self, reply: bytes, read_chunk: int, write_chunk: int, stall: bool = False) -> None:
        self.reply = reply
        self.read_chunk = read_chunk
        self.write_chunk = write_chunk
        self.stall = stall
        self.opens = 0
        self.write_calls: list[bytes] = []
        self.closed = False

    def open(self, endpoint: str, timeout: float) -> None:
        self.opens += 1

    def write(self, data: bytes, timeout: float) -> int:
        part = data[: self.write_chunk]
        self.write_calls.append(part)
        return len(part)

    def read(self, size: int, timeout: float) -> bytes:
        if self.stall:
            raise TimeoutError("fake read timeout")
        out = self.reply[: min(size, self.read_chunk)]
        self.reply = self.reply[len(out) :]
        return out

    def close(self) -> None:
        self.closed = True


def _self_test_named_pipe_transport() -> None:
    request = {"command": "get_status"}
    expected_frame = encode_frame(json.dumps(request, separators=(",", ":")).encode("utf-8"))
    reply_body = b'{"response":"ok"}'
    reply = encode_frame(reply_body)

    # Short reads (1 byte) and short writes (3 bytes) must be continued, and the
    # frame must reach the server exactly once, in order.
    fake = _FakePipe(reply, read_chunk=1, write_chunk=3)
    result = transact_named_pipe(r"\\.\pipe\Fracture", request, 1.0, io=fake)
    assert result == {"response": "ok"}, result
    assert fake.opens == 1 and fake.closed
    assert b"".join(fake.write_calls) == expected_frame, "frame written once, no resend"

    # Read timeout after a successful write: error surfaces, nothing is resent.
    stalled = _FakePipe(reply, read_chunk=4, write_chunk=1024, stall=True)
    try:
        transact_named_pipe(r"\\.\pipe\Fracture", request, 0.1, io=stalled)
        raise AssertionError("expected TimeoutError")
    except TimeoutError:
        pass
    assert b"".join(stalled.write_calls) == expected_frame and len(stalled.write_calls) == 1
    assert stalled.closed

    # Truncated reply (EOF mid-body) is a ConnectionError, not a silent short parse.
    truncated = _FakePipe(reply[:-3], read_chunk=5, write_chunk=1024)
    try:
        transact_named_pipe(r"\\.\pipe\Fracture", request, 0.1, io=truncated)
        raise AssertionError("expected ConnectionError")
    except ConnectionError:
        pass


def run_self_test() -> int:
    body = b'{"command":"get_status"}'
    frame = encode_frame(body)
    assert frame[:4] == struct.pack(">I", len(body)), "be length prefix"
    assert frame[4:] == body, "payload follows prefix"
    assert decode_length_prefix(frame[:4]) == len(body)
    assert command_payload("connect", "tunnel") == {"command": "connect", "mode": "tunnel"}
    assert command_payload("connect", None) == {"command": "connect"}
    assert command_payload("disconnect", None) == {"command": "disconnect"}
    assert command_payload("status", None) == {"command": "get_status"}
    _self_test_no_resend_after_write()
    _self_test_named_pipe_transport()
    print("ipc-client self-test: ok")
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--endpoint",
        default=None,
        help="Unix socket or \\\\.\\pipe\\Name (default: FRACTURE_IPC / platform default)",
    )
    parser.add_argument("--timeout", type=float, default=15.0, help="I/O timeout seconds")
    parser.add_argument("--self-test", action="store_true", help="frame encode/decode checks")
    sub = parser.add_subparsers(dest="command")

    sub.add_parser("status", aliases=["get_status"])
    connect = sub.add_parser("connect")
    connect.add_argument("--mode", choices=("proxy", "tunnel"), default=None)
    sub.add_parser("disconnect")
    sub.add_parser("enable_proxy")
    sub.add_parser("disable_proxy")
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    if args.self_test:
        return run_self_test()
    if not args.command:
        parser.error("command required (status|connect|disconnect)")

    endpoint = args.endpoint or ipc_endpoint()
    payload = command_payload(args.command, getattr(args, "mode", None))
    print(f"IPC endpoint: {endpoint}", file=sys.stderr)
    print(f"IPC request: {json.dumps(payload, separators=(',', ':'))}", file=sys.stderr)

    try:
        response = transact(endpoint, payload, args.timeout)
    except (OSError, ValueError, ConnectionError, RuntimeError, TimeoutError) as exc:
        print(f"IPC error: {exc}", file=sys.stderr)
        return 1

    print(json.dumps(response, indent=2, sort_keys=True))
    if response_ok(response):
        return 0
    if response.get("response") == "error":
        kind = response.get("kind") or (response.get("error") or {}).get("kind")
        message = response.get("message") or (response.get("error") or {}).get("user_message")
        print(f"IPC error kind={kind} message={message}", file=sys.stderr)
        return 1
    print(f"IPC unexpected response: {response}", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main())
