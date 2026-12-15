#!/usr/bin/env python3
"""A tiny in-memory Posit Connect API for developing posit-access.

It implements only the endpoints used by the TUI:

    GET    /__api__/v1/users
    GET    /__api__/v1/content
    GET    /__api__/v1/content/<guid>/permissions
    POST   /__api__/v1/content/<guid>/permissions
    PUT    /__api__/v1/content/<guid>/permissions/<id>
    DELETE /__api__/v1/content/<guid>/permissions/<id>
    PATCH  /__api__/v1/content/<guid>

Use the API key "dev". Any other key gets a 401.

    python3 scripts/mock_connect.py --port 8765

Then configure posit-access with server URL http://127.0.0.1:8765 and API key dev.
The /debug endpoint dumps the full in-memory state.
"""

from __future__ import annotations

import argparse
import json
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import parse_qs, urlparse

USERS = [
    {
        "guid": "11111111-1111-4111-8111-111111111111",
        "username": "alice",
        "first_name": "Alice",
        "last_name": "Anderson",
        "email": "alice@example.com",
        "user_role": "administrator",
        "locked": False,
        "confirmed": True,
        "active_time": "2026-12-01T10:00:00Z",
    },
    {
        "guid": "22222222-2222-4222-8222-222222222222",
        "username": "bob",
        "first_name": "Bob",
        "last_name": "Brown",
        "email": "bob@example.com",
        "user_role": "publisher",
        "locked": False,
        "confirmed": True,
        "active_time": "2026-12-02T10:00:00Z",
    },
    {
        "guid": "33333333-3333-4333-8333-333333333333",
        "username": "carol",
        "first_name": "Carol",
        "last_name": "Clark",
        "email": "carol@example.com",
        "user_role": "publisher",
        "locked": False,
        "confirmed": True,
        "active_time": "2026-12-03T10:00:00Z",
    },
    {
        "guid": "44444444-4444-4444-8444-444444444444",
        "username": "dave",
        "first_name": "Dave",
        "last_name": "Davis",
        "email": "dave@example.com",
        "user_role": "viewer",
        "locked": False,
        "confirmed": True,
        "active_time": "2026-12-04T10:00:00Z",
    },
    {
        "guid": "55555555-5555-4555-8555-555555555555",
        "username": "erin",
        "first_name": "Erin",
        "last_name": "Evans",
        "email": "erin@example.com",
        "user_role": "viewer",
        "locked": True,
        "confirmed": True,
        "active_time": None,
    },
    {
        "guid": "66666666-6666-4666-8666-666666666666",
        "username": "frank",
        "first_name": "Frank",
        "last_name": "Foster",
        "email": "frank@example.com",
        "user_role": "viewer",
        "locked": False,
        "confirmed": False,
        "active_time": None,
    },
    {
        "guid": "77777777-7777-4777-8777-777777777777",
        "username": "grace",
        "first_name": "Grace",
        "last_name": "Green",
        "email": "grace@example.com",
        "user_role": "publisher",
        "locked": False,
        "confirmed": True,
        "active_time": "2026-12-05T10:00:00Z",
    },
    {
        "guid": "88888888-8888-4888-8888-888888888888",
        "username": "heidi",
        "first_name": "Heidi",
        "last_name": "Hill",
        "email": "heidi@example.com",
        "user_role": "viewer",
        "locked": False,
        "confirmed": True,
        "active_time": "2026-12-06T10:00:00Z",
    },
]

CONTENT = [
    {
        "guid": "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
        "name": "sales-dashboard",
        "title": "Sales Dashboard",
        "access_type": "acl",
        "archived": False,
        "owner_guid": USERS[0]["guid"],
        "app_role": "owner",
    },
    {
        "guid": "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb",
        "name": "churn-model",
        "title": "Churn Model",
        "access_type": "acl",
        "archived": False,
        "owner_guid": USERS[1]["guid"],
        "app_role": "editor",
    },
    {
        "guid": "cccccccc-cccc-4ccc-8ccc-cccccccccccc",
        "name": "quarterly-report",
        "title": "Quarterly Report",
        "access_type": "logged_in",
        "archived": False,
        "owner_guid": USERS[2]["guid"],
        "app_role": "viewer",
    },
    {
        "guid": "dddddddd-dddd-4ddd-8ddd-dddddddddddd",
        "name": "internal-api",
        "title": "Internal API",
        "access_type": "acl",
        "archived": False,
        "owner_guid": USERS[0]["guid"],
        "app_role": "owner",
    },
    {
        "guid": "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee",
        "name": "executive-briefing",
        "title": "Executive Briefing",
        "access_type": "all",
        "archived": False,
        "owner_guid": USERS[6]["guid"],
        "app_role": "viewer",
    },
    {
        "guid": "ffffffff-ffff-4fff-8fff-ffffffffffff",
        "name": "archived-experiment",
        "title": "Archived Experiment",
        "access_type": "acl",
        "archived": True,
        "owner_guid": USERS[2]["guid"],
        "app_role": "editor",
    },
]

NEXT_PERMISSION_ID = 500
PERMISSIONS: dict[str, list[dict]] = {}


def seed_permissions() -> None:
    global NEXT_PERMISSION_ID

    def add(content_guid: str, principal_guid: str, principal_type: str, role: str) -> None:
        global NEXT_PERMISSION_ID
        PERMISSIONS.setdefault(content_guid, []).append(
            {
                "id": str(NEXT_PERMISSION_ID),
                "content_guid": content_guid,
                "principal_guid": principal_guid,
                "principal_type": principal_type,
                "role": role,
            }
        )
        NEXT_PERMISSION_ID += 1

    for item in CONTENT:
        # The owner is always present. posit-access treats this as external
        # and never removes it.
        add(item["guid"], item["owner_guid"], "user", "owner")

    # A pre-existing external viewer, deliberately at a lower role than a
    # likely local assignment. This makes conflict handling visible.
    add(CONTENT[0]["guid"], USERS[3]["guid"], "user", "viewer")
    # A native group permission. posit-access does not manage these.
    add(CONTENT[0]["guid"], "99999999-9999-4999-8999-999999999999", "group", "viewer")
    # Another external viewer.
    add(CONTENT[1]["guid"], USERS[4]["guid"], "user", "viewer")


class Handler(BaseHTTPRequestHandler):
    server_version = "mock-posit-connect/0.1"

    def log_message(self, fmt: str, *args) -> None:  # noqa: A003
        sys.stderr.write("[mock-connect] " + (fmt % args) + "\n")

    # ------------------------------------------------------------------
    # Helpers
    # ------------------------------------------------------------------

    def authorized(self) -> bool:
        return self.headers.get("Authorization") == "Key dev"

    def send_json(self, status: int, payload) -> None:
        body = json.dumps(payload).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def send_empty(self, status: int) -> None:
        self.send_response(status)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def read_json(self):
        length = int(self.headers.get("Content-Length") or 0)
        if length == 0:
            return None
        try:
            return json.loads(self.rfile.read(length))
        except json.JSONDecodeError:
            return None

    def find_content(self, guid: str):
        return next((item for item in CONTENT if item["guid"] == guid), None)

    def page(self, items: list, query: dict) -> dict:
        try:
            page_number = max(1, int(query.get("page_number", ["1"])[0]))
        except ValueError:
            page_number = 1
        try:
            page_size = max(1, int(query.get("page_size", ["20"])[0]))
        except ValueError:
            page_size = 20
        start = (page_number - 1) * page_size
        return {
            "current_page": page_number,
            "total": len(items),
            "results": items[start : start + page_size],
        }

    # ------------------------------------------------------------------
    # HTTP methods
    # ------------------------------------------------------------------

    def do_GET(self) -> None:  # noqa: N802
        parsed = urlparse(self.path)
        path = parsed.path
        query = parse_qs(parsed.query)

        if path == "/debug":
            self.send_json(
                200,
                {
                    "users": len(USERS),
                    "content": CONTENT,
                    "permissions": PERMISSIONS,
                },
            )
            return

        if not self.authorized():
            self.send_json(401, {"error": "Invalid API key"})
            return

        if path == "/__api__/v1/groups":
            # Deliberately unsupported: posit-access must not depend on it.
            self.send_json(404, {"error": "Not Found"})
            return

        if path == "/__api__/v1/users":
            self.send_json(200, self.page(USERS, query))
            return

        if path == "/__api__/v1/content":
            self.send_json(200, CONTENT)
            return

        parts = path.strip("/").split("/")
        if len(parts) == 5 and parts[:3] == ["__api__", "v1", "content"] and parts[4] == "permissions":
            guid = parts[3]
            if self.find_content(guid) is None:
                self.send_json(404, {"error": "Content not found"})
                return
            self.send_json(200, PERMISSIONS.get(guid, []))
            return

        self.send_json(404, {"error": "Not Found"})

    def do_POST(self) -> None:  # noqa: N802
        global NEXT_PERMISSION_ID
        if not self.authorized():
            self.send_json(401, {"error": "Invalid API key"})
            return

        parsed = urlparse(self.path)
        parts = parsed.path.strip("/").split("/")
        if len(parts) == 5 and parts[:3] == ["__api__", "v1", "content"] and parts[4] == "permissions":
            guid = parts[3]
            if self.find_content(guid) is None:
                self.send_json(404, {"error": "Content not found"})
                return
            body = self.read_json() or {}
            principal_guid = body.get("principal_guid")
            principal_type = body.get("principal_type", "user")
            role = body.get("role")
            if not principal_guid or not role:
                self.send_json(400, {"error": "principal_guid and role are required"})
                return

            existing = next(
                (
                    permission
                    for permission in PERMISSIONS.get(guid, [])
                    if permission["principal_guid"] == principal_guid
                    and permission["principal_type"] == principal_type
                ),
                None,
            )
            if existing:
                existing["role"] = role
                self.send_json(200, existing)
                return

            permission = {
                "id": str(NEXT_PERMISSION_ID),
                "content_guid": guid,
                "principal_guid": principal_guid,
                "principal_type": principal_type,
                "role": role,
            }
            NEXT_PERMISSION_ID += 1
            PERMISSIONS.setdefault(guid, []).append(permission)
            self.send_json(201, permission)
            return

        self.send_json(404, {"error": "Not Found"})

    def do_PUT(self) -> None:  # noqa: N802
        if not self.authorized():
            self.send_json(401, {"error": "Invalid API key"})
            return

        parsed = urlparse(self.path)
        parts = parsed.path.strip("/").split("/")
        if (
            len(parts) == 6
            and parts[:3] == ["__api__", "v1", "content"]
            and parts[4] == "permissions"
        ):
            guid = parts[3]
            permission_id = parts[5]
            body = self.read_json() or {}
            role = body.get("role")
            for permission in PERMISSIONS.get(guid, []):
                if permission["id"] == permission_id:
                    if role:
                        permission["role"] = role
                    self.send_json(200, permission)
                    return
            self.send_json(404, {"error": "Permission not found"})
            return

        self.send_json(404, {"error": "Not Found"})

    def do_DELETE(self) -> None:  # noqa: N802
        if not self.authorized():
            self.send_json(401, {"error": "Invalid API key"})
            return

        parsed = urlparse(self.path)
        parts = parsed.path.strip("/").split("/")
        if (
            len(parts) == 6
            and parts[:3] == ["__api__", "v1", "content"]
            and parts[4] == "permissions"
        ):
            guid = parts[3]
            permission_id = parts[5]
            before = len(PERMISSIONS.get(guid, []))
            PERMISSIONS[guid] = [
                permission
                for permission in PERMISSIONS.get(guid, [])
                if permission["id"] != permission_id
            ]
            if len(PERMISSIONS[guid]) != before:
                self.send_empty(204)
            else:
                self.send_json(404, {"error": "Permission not found"})
            return

        self.send_json(404, {"error": "Not Found"})

    def do_PATCH(self) -> None:  # noqa: N802
        if not self.authorized():
            self.send_json(401, {"error": "Invalid API key"})
            return

        parsed = urlparse(self.path)
        parts = parsed.path.strip("/").split("/")
        if len(parts) == 4 and parts[:3] == ["__api__", "v1", "content"]:
            item = self.find_content(parts[3])
            if item is None:
                self.send_json(404, {"error": "Content not found"})
                return
            body = self.read_json() or {}
            access_type = body.get("access_type")
            if access_type not in ("acl", "logged_in", "all"):
                self.send_json(400, {"error": "invalid access_type"})
                return
            item["access_type"] = access_type
            self.send_json(200, item)
            return

        self.send_json(404, {"error": "Not Found"})


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, default=8765)
    args = parser.parse_args()

    seed_permissions()
    server = HTTPServer(("127.0.0.1", args.port), Handler)
    print(
        f"mock Posit Connect listening on http://127.0.0.1:{args.port}\n"
        f"  API key: dev\n"
        f"  users: {len(USERS)}, content: {len(CONTENT)}\n"
        f"  debug: http://127.0.0.1:{args.port}/debug",
        flush=True,
    )
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
