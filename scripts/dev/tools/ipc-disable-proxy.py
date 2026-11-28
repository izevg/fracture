#!/usr/bin/env python3
"""DEV-ONLY: Send DisableProxy to fracture-service over IPC (dev uninstall helper)."""

from __future__ import annotations

import json
import os
import struct
import sys

COMMAND = {"command": "disable_proxy"}

DEFAULT_UNIX_ENDPOINT = "/var/run/fracture.sock"
DEFAULT_WINDOWS_ENDPOINT = r"\\.\pipe\Fracture"


def ipc_endpoint() -> str:
    return (
        os.environ.get("FRACTURE_IPC")
        or os.environ.get("ACCESS_PROXY_IPC")
        or (DEFAULT_WINDOWS_ENDPOINT if sys.platform == "win32" else DEFAULT_UNIX_ENDPOINT)
    )


def disable_via_unix(endpoint: str) -> bool:
    import socket

    sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    sock.settimeout(5.0)
    try:
        sock.connect(endpoint)
        body = json.dumps(COMMAND).encode("utf-8")
        sock.sendall(struct.pack(">I", len(body)) + body)
        header = _recv_exact(sock, 4)
        if not header:
            return False
        length = struct.unpack(">I", header)[0]
        payload = _recv_exact(sock, length)
        if not payload:
            return False
        response = json.loads(payload.decode("utf-8"))
        if response.get("response") == "ok":
            print("IPC DisableProxy: ok")
            return True
        if response.get("response") == "error":
            error = response.get("error", {})
            print(
                f"IPC DisableProxy error: {error.get('user_message', error)}",
                file=sys.stderr,
            )
            return False
        print(f"IPC DisableProxy unexpected response: {response}", file=sys.stderr)
        return False
    except OSError as exc:
        print(f"IPC DisableProxy failed: {exc}", file=sys.stderr)
        return False
    finally:
        sock.close()


def disable_via_named_pipe(endpoint: str) -> bool:
    if sys.platform != "win32":
        print("Named pipe IPC is only supported on Windows", file=sys.stderr)
        return False

    try:
        import win32file  # type: ignore[import-untyped]
        import pywintypes  # type: ignore[import-untyped]
    except ImportError:
        print(
            "pywin32 not installed; skip IPC DisableProxy on Windows",
            file=sys.stderr,
        )
        return False

    handle = win32file.CreateFile(
        endpoint,
        win32file.GENERIC_READ | win32file.GENERIC_WRITE,
        0,
        None,
        win32file.OPEN_EXISTING,
        0,
        None,
    )
    try:
        body = json.dumps(COMMAND).encode("utf-8")
        win32file.WriteFile(handle, struct.pack(">I", len(body)) + body)
        _, header = win32file.ReadFile(handle, 4)
        if len(header) != 4:
            return False
        length = struct.unpack(">I", header)[0]
        _, payload = win32file.ReadFile(handle, length)
        response = json.loads(payload.decode("utf-8"))
        if response.get("response") == "ok":
            print("IPC DisableProxy: ok")
            return True
        print(f"IPC DisableProxy response: {response}", file=sys.stderr)
        return False
    except pywintypes.error as exc:
        print(f"IPC DisableProxy failed: {exc}", file=sys.stderr)
        return False
    finally:
        win32file.CloseHandle(handle)


def _recv_exact(sock, size: int) -> bytes:
    chunks: list[bytes] = []
    remaining = size
    while remaining > 0:
        chunk = sock.recv(remaining)
        if not chunk:
            break
        chunks.append(chunk)
        remaining -= len(chunk)
    return b"".join(chunks)


def main() -> int:
    endpoint = ipc_endpoint()
    print(f"IPC endpoint: {endpoint}")

    if endpoint.startswith(r"\\.\pipe") or endpoint.startswith("//./pipe"):
        ok = disable_via_named_pipe(endpoint)
    else:
        ok = disable_via_unix(endpoint)

    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
