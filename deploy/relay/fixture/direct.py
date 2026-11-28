#!/usr/bin/env python3
"""Run an authenticated XHTTP/REALITY stream-up probe entirely on loopback."""

import http.server
import json
import secrets
import socket
import ssl
import subprocess
import tempfile
import threading
import time
import uuid
from contextlib import ExitStack, closing
from pathlib import Path

LOOPBACK = "127.0.0.1"
NAME = "fixture.example"
MARKER = b"fracture-xhttp-fixture"


class Target(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Length", str(len(MARKER)))
        self.end_headers()
        self.wfile.write(MARKER)

    def log_message(self, *_args):
        pass


def reserve_port():
    with closing(socket.socket()) as listener:
        listener.bind((LOOPBACK, 0))
        return listener.getsockname()[1]


def run(*command, **kwargs):
    return subprocess.run(command, capture_output=True, check=True, timeout=10, **kwargs)


def write_config(directory, name, config):
    config_file = directory / name
    config_file.write_text(json.dumps(config), encoding="utf-8")
    run("xray", "run", "-test", "-config", str(config_file))
    return config_file


def start_xray(stack, config):
    process = subprocess.Popen(
        ["xray", "run", "-config", str(config)],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )

    def stop():
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)

    stack.callback(stop)
    return process


def reality_target(stack, directory):
    if not ssl.HAS_TLSv1_3:
        raise RuntimeError("the Xray fixture requires Python with TLS 1.3 support")
    certificate = str(directory / "target.pem")
    key = str(directory / "target.key")
    run("openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
        "-subj", f"/CN={NAME}", "-keyout", key, "-out", certificate)
    server = stack.enter_context(http.server.ThreadingHTTPServer((LOOPBACK, 0), Target))
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.minimum_version = ssl.TLSVersion.TLSv1_3
    tls.set_alpn_protocols(["h2"])
    tls.load_cert_chain(certificate, key)
    server.socket = tls.wrap_socket(server.socket, server_side=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    stack.callback(server.shutdown)
    return server.server_port


def build_configs(directory, target_port, canary_port, server_port, client_port, user):
    generated = run("xray", "x25519", text=True).stdout
    key = dict(line.split(": ", 1) for line in generated.splitlines() if ": " in line)
    short_id = secrets.token_hex(4)
    streams = {
        "network": "xhttp",
        "security": "reality",
        "xhttpSettings": {"path": "/fixture", "mode": "stream-up"},
    }
    server = {
        "log": {"loglevel": "error"},
        "inbounds": [{
            "listen": LOOPBACK,
            "port": server_port,
            "protocol": "vless",
            "settings": {"decryption": "none", "clients": [{"id": user}]},
            "streamSettings": {
                **streams,
                "realitySettings": {
                    "target": f"{LOOPBACK}:{target_port}",
                    "serverNames": [NAME],
                    "privateKey": key["PrivateKey"],
                    "shortIds": [short_id],
                },
            },
        }],
        "outbounds": [
            {"protocol": "blackhole", "tag": "deny"},
            {"protocol": "freedom", "tag": "canary"},
        ],
        "routing": {"rules": [{
            "type": "field", "ip": [LOOPBACK], "port": canary_port, "outboundTag": "canary",
        }]},
    }
    client = {
        "log": {"loglevel": "error"},
        "inbounds": [{
            "listen": LOOPBACK, "port": client_port, "protocol": "socks",
        }],
        "outbounds": [{
            "protocol": "vless",
            "settings": {"vnext": [{
                "address": LOOPBACK,
                "port": server_port,
                "users": [{"id": user, "encryption": "none"}],
            }]},
            "streamSettings": {
                **streams,
                "realitySettings": {
                    "serverName": NAME,
                    "fingerprint": "chrome",
                    "publicKey": key["Password (PublicKey)"],
                    "shortId": short_id,
                },
            },
        }],
    }
    wrong_user = str(uuid.uuid4())
    positive = write_config(directory, "valid-client.json", client)
    client["outbounds"][0]["settings"]["vnext"][0]["users"][0]["id"] = wrong_user
    negative = write_config(directory, "invalid-client.json", client)
    return write_config(directory, "server.json", server), positive, negative


def probe(client_port, canary_port):
    return subprocess.run(
        [
            "curl", "-q", "--silent", "--fail", "--max-time", "2", "--noproxy", "",
            "--proxy", f"socks5h://{LOOPBACK}:{client_port}", f"http://{LOOPBACK}:{canary_port}/",
        ],
        capture_output=True,
        check=False,
        timeout=3,
    )


def await_listener(process, port):
    for _ in range(30):
        if process.poll() is not None:
            raise RuntimeError("Xray fixture process exited before binding")
        try:
            with socket.create_connection((LOOPBACK, port), timeout=0.2):
                return
        except ConnectionRefusedError:
            time.sleep(0.1)
    raise RuntimeError("Xray fixture listener did not become ready")


def main():
    with ExitStack() as stack:
        directory = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="fracture-xray-fixture.")))
        target_port = reality_target(stack, directory)
        canary = stack.enter_context(http.server.ThreadingHTTPServer((LOOPBACK, 0), Target))
        threading.Thread(target=canary.serve_forever, daemon=True).start()
        stack.callback(canary.shutdown)
        server_port, client_port = reserve_port(), reserve_port()
        server, valid, invalid = build_configs(
            directory, target_port, canary.server_port, server_port, client_port, str(uuid.uuid4()),
        )
        await_listener(start_xray(stack, server), server_port)
        with ExitStack() as client_stack:
            await_listener(start_xray(client_stack, valid), client_port)
            for _ in range(10):
                attempt = probe(client_port, canary.server_port)
                if attempt.returncode == 0 and attempt.stdout == MARKER:
                    break
                time.sleep(0.1)
            else:
                raise RuntimeError("authenticated Xray fixture did not return the canary response")
        await_listener(start_xray(stack, invalid), client_port)
        denied = probe(client_port, canary.server_port)
        if denied.returncode == 0 or denied.stdout:
            raise RuntimeError("Xray fixture accepted an unknown UUID")
        print("Authenticated XHTTP/REALITY stream-up passed and an unknown UUID was denied.")


if __name__ == "__main__":
    main()
