#!/usr/bin/env python3
"""Validate a fixed-route pilot credential before Turnable starts."""

import base64
import ipaddress
import json
import re
import sys
import uuid
from pathlib import Path


def require(condition):
    if not condition:
        raise ValueError("unsupported pilot configuration")


def unique_object(items):
    result = dict(items)
    require(len(result) == len(items))
    return result


def validate(config, backend_port):
    require(config.keys() == {"servers", "providers"})
    require(config["servers"].keys() == config["providers"].keys() == {"pilot"})

    server = config["servers"]["pilot"]
    require(server.keys() == {
        "type", "platform_id", "call_id", "pub_key", "priv_key", "proto",
        "listen_addr", "public_ip", "cloak", "provider",
    })
    require(server["type"] == "relay" and server["platform_id"] == "vk.com")
    require(server["provider"] == "pilot" and server["proto"] in ("dtls", "srtp"))
    require(server["cloak"] == "none")
    require(re.fullmatch(r"[A-Za-z0-9_-]{1,128}", server["call_id"]))
    ipaddress.IPv4Address(server["public_ip"])
    host, port = server["listen_addr"].rsplit(":", 1)
    require(port == "26000" and str(ipaddress.IPv4Address(host)) == host)
    require(len(base64.b64decode(server["pub_key"], validate=True)) == 1184)
    require(len(base64.b64decode(server["priv_key"], validate=True)) == 64)

    provider = config["providers"]["pilot"]
    require(provider.keys() == {"type", "routes", "users"} and provider["type"] == "raw")
    route, = provider["routes"]
    require(route.keys() == {"id", "address", "port", "socket", "transport", "encryption", "name"})
    require(route["id"] == "xray-inbound")
    require(route["address"] == "127.0.0.1")
    require(type(route["port"]) is int and route["port"] == backend_port)
    require(route["socket"] == "tcp" and route["transport"] == "mpath")
    require(route["encryption"] == "handshake" and isinstance(route["name"], str))

    user, = provider["users"]
    require(user.keys() == {"uuid", "allowed_routes", "type", "peers"})
    require(str(uuid.UUID(user["uuid"])) == user["uuid"])
    require(user["allowed_routes"] == [route["id"]] and user["type"] == "relay")
    require(type(user["peers"]) is int and 1 <= user["peers"] <= 64)


def main():
    try:
        with Path(sys.argv[1]).open("rb") as credential:
            contents = credential.read(65537)
        require(len(contents) <= 65536)
        with Path(sys.argv[2]).open(encoding="ascii") as policy:
            port_text = policy.read(7)
        require(re.fullmatch(r"[1-9][0-9]{0,4}\n?", port_text))
        backend_port = int(port_text)
        require(backend_port <= 65535)
        validate(json.loads(contents, object_pairs_hook=unique_object), backend_port)
    except (OSError, ValueError, TypeError, AttributeError, KeyError, IndexError):
        print("Fracture VK pilot credential failed validation", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
