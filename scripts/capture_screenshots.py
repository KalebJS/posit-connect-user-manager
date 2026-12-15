#!/usr/bin/env python3
"""Capture README screenshots of posit-access running against the mock server.

The app is driven in a detached tmux session with a temporary HOME, so it never
touches your real ~/.config/posit-access state. ANSI output is converted to a
polished SVG terminal window and rendered to a 2x PNG with rsvg-convert.

Requirements:
    - cargo, tmux, and rsvg-convert on PATH
    - Fira Code installed for the terminal text

Usage:
    python3 scripts/capture_screenshots.py
"""

from __future__ import annotations

import html
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import unicodedata
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT_DIR = ROOT / "docs" / "screenshots"
PORT = 8765
COLS = 132
ROWS = 26
TMUX_SOCKET = "posit-access-screens"
SESSION = "capture"
TITLE = "posit-access — Posit Connect access manager"

DEFAULT_FG = "#abb2bf"
DEFAULT_BG = "#282c34"

# Seed data identifiers from scripts/mock_connect.py.
ALICE = "11111111-1111-4111-8111-111111111111"
BOB = "22222222-2222-4222-8222-222222222222"
CAROL = "33333333-3333-4333-8333-333333333333"
DAVE = "44444444-4444-4444-8444-444444444444"
ERIN = "55555555-5555-4555-8555-555555555555"
FRANK = "66666666-6666-4666-8666-666666666666"
GRACE = "77777777-7777-4777-8777-777777777777"
HEIDI = "88888888-8888-4888-8888-888888888888"

SALES = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
CHURN = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb"
QUARTERLY = "cccccccc-cccc-4ccc-8ccc-cccccccccccc"
INTERNAL = "dddddddd-dddd-4ddd-8ddd-dddddddddddd"
EXECUTIVE = "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee"
ARCHIVED = "ffffffff-ffff-4fff-8fff-ffffffffffff"

DS_GROUP = "10000000-0000-4000-8000-000000000001"
FINANCE_GROUP = "10000000-0000-4000-8000-000000000002"
CONTRACTORS_GROUP = "10000000-0000-4000-8000-000000000003"


# ---------------------------------------------------------------------------
# ANSI -> SVG rendering
# ---------------------------------------------------------------------------


def cell_width(ch: str) -> int:
    if unicodedata.combining(ch) or ch in ("\u200b", "\ufe0f"):
        return 0
    if unicodedata.east_asian_width(ch) in ("W", "F"):
        return 2
    return 1


def parse_ansi_line(line: str):
    cells = []
    fg = bg = None
    bold = dim = italic = underline = False
    i = 0
    while i < len(line):
        ch = line[i]
        if ch == "\x1b":
            match = re.match(r"\x1b\[([0-9;:]*)m", line[i:])
            if not match:
                skip = re.match(r"\x1b\[[0-9;?]*[A-Za-z]", line[i:])
                i += skip.end() if skip else 1
                continue
            raw = match.group(1)
            params = [int(p) if p else 0 for p in re.split(r"[;:]", raw)] if raw else [0]
            j = 0
            while j < len(params):
                p = params[j]
                if p == 0:
                    fg = bg = None
                    bold = dim = italic = underline = False
                elif p == 1:
                    bold = True
                elif p == 2:
                    dim = True
                elif p == 3:
                    italic = True
                elif p == 4:
                    underline = True
                elif p == 22:
                    bold = dim = False
                elif p == 23:
                    italic = False
                elif p == 24:
                    underline = False
                elif p == 39:
                    fg = None
                elif p == 49:
                    bg = None
                elif p in (38, 48):
                    if j + 4 < len(params) and params[j + 1] == 2:
                        color = "#%02x%02x%02x" % tuple(params[j + 2 : j + 5])
                        if p == 38:
                            fg = color
                        else:
                            bg = color
                        j += 4
                    elif j + 2 < len(params) and params[j + 1] == 5:
                        n = params[j + 2]
                        color = f"#{n:02x}{n:02x}{n:02x}"
                        if p == 38:
                            fg = color
                        else:
                            bg = color
                        j += 2
                j += 1
            i += match.end()
            continue
        if ch == "\t":
            for _ in range(8 - (len(cells) % 8)):
                cells.append((" ", fg, bg, bold, dim, italic, underline, 1))
            i += 1
            continue
        w = cell_width(ch)
        if w == 0:
            if cells:
                prev = cells[-1]
                cells[-1] = (prev[0] + ch, *prev[1:])
            i += 1
            continue
        cells.append((ch, fg, bg, bold, dim, italic, underline, w))
        i += 1
    return cells


def parse_ansi(text: str, cols: int, rows: int):
    lines = text.splitlines()[:rows]
    while len(lines) < rows:
        lines.append("")
    grid = []
    for line in lines:
        cells = parse_ansi_line(line)
        used = sum(c[7] for c in cells)
        if used > cols:
            trimmed = []
            acc = 0
            for c in cells:
                if acc + c[7] > cols:
                    break
                trimmed.append(c)
                acc += c[7]
            cells = trimmed
            used = acc
        if used < cols:
            cells.extend([(" ", None, None, False, False, False, False, 1)] * (cols - used))
        grid.append(cells)
    return grid


def is_fallback_glyph(ch: str) -> bool:
    # Fira Code lacks these symbols and Braille spinner glyphs; MesloLGS NF
    # covers them while keeping a monospaced terminal look.
    return ch in "▸▾⚠✗" or "\u2800" <= ch <= "\u28ff"


def render_svg(grid, cols: int, rows: int) -> str:
    fs = 15.0
    cell_w = 9.0
    cell_h = 19.5
    pad_x = 22
    pad_y = 16
    title_h = 34
    margin = 26
    win_w = pad_x * 2 + cols * cell_w
    win_h = title_h + pad_y * 2 + rows * cell_h
    width = win_w + margin * 2
    height = win_h + margin * 2

    out = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width:.0f}" height="{height:.0f}" '
        f'viewBox="0 0 {width:.0f} {height:.0f}">',
        """<defs>
  <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
    <stop offset="0" stop-color="#151922"/>
    <stop offset="0.55" stop-color="#1d2230"/>
    <stop offset="1" stop-color="#2a2f3d"/>
  </linearGradient>
  <linearGradient id="titlebg" x1="0" y1="0" x2="0" y2="1">
    <stop offset="0" stop-color="#2b303b"/>
    <stop offset="1" stop-color="#21252e"/>
  </linearGradient>
  <filter id="shadow" x="-20%" y="-20%" width="140%" height="150%">
    <feDropShadow dx="0" dy="12" stdDeviation="18" flood-color="#000000" flood-opacity="0.5"/>
  </filter>
  <clipPath id="winclip">
""",
        f'    <rect x="0" y="0" width="{win_w:.0f}" height="{win_h:.0f}" rx="14" ry="14"/>',
        """  </clipPath>
</defs>""",
        f'<rect width="{width:.0f}" height="{height:.0f}" fill="url(#bg)"/>',
        f'<g transform="translate({margin},{margin})" filter="url(#shadow)">',
        '<g clip-path="url(#winclip)">',
        f'<rect x="0" y="0" width="{win_w:.0f}" height="{win_h:.0f}" fill="{DEFAULT_BG}"/>',
        f'<rect x="0" y="0" width="{win_w:.0f}" height="{title_h}" fill="url(#titlebg)"/>',
        f'<line x1="0" y1="{title_h}" x2="{win_w:.0f}" y2="{title_h}" stroke="#3a404d" stroke-width="1"/>',
    ]
    for idx, color in enumerate(["#ff5f56", "#ffbd2e", "#27c93f"]):
        out.append(
            f'<circle cx="{20 + idx * 19}" cy="{title_h / 2}" r="6" fill="{color}"/>'
        )
    out.append(
        f'<text x="{win_w / 2:.1f}" y="{title_h / 2 + 5:.1f}" text-anchor="middle" '
        f'font-family="Fira Code, monospace" font-size="12.5" fill="#8b93a3" '
        f'letter-spacing="0.2">{html.escape(TITLE)}</text>'
    )
    out.append("</g>")
    out.append(
        f'<rect x="0.5" y="0.5" width="{win_w - 1:.0f}" height="{win_h - 1:.0f}" rx="14" ry="14" '
        f'fill="none" stroke="#3d4452" stroke-width="1"/>'
    )
    out.append("</g>")

    x0 = margin + pad_x
    y0 = margin + title_h + pad_y
    out.append(
        f'<g font-family="Fira Code, monospace" font-size="{fs}" '
        f'style="font-variant-ligatures:none" xml:space="preserve">'
    )

    for r, cells in enumerate(grid):
        col = 0
        for cell in cells:
            _, _, bg, _, _, _, _, w = cell
            if bg is not None and bg != DEFAULT_BG:
                out.append(
                    f'<rect x="{x0 + col * cell_w:.2f}" y="{y0 + r * cell_h:.2f}" '
                    f'width="{w * cell_w:.2f}" height="{cell_h:.2f}" fill="{bg}"/>'
                )
            col += w

        baseline = y0 + r * cell_h + cell_h * 0.76
        row_spans = []
        col = 0
        for cell in cells:
            ch, fg, _, bold, dim, italic, underline, w = cell
            x = x0 + col * cell_w
            col += w
            if not ch.strip():
                continue
            attrs = [f'x="{x:.2f}"', f'fill="{fg or DEFAULT_FG}"']
            if bold:
                attrs.append('font-weight="700"')
            if italic:
                attrs.append('font-style="italic"')
            if dim:
                attrs.append('opacity="0.65"')
            if underline:
                attrs.append('text-decoration="underline"')
            if any(is_fallback_glyph(c) for c in ch):
                attrs.append('font-family="MesloLGS NF"')
            row_spans.append(
                "<tspan " + " ".join(attrs) + ">" + html.escape(ch) + "</tspan>"
            )

        if row_spans:
            out.append(f'<text y="{baseline:.2f}">' + "".join(row_spans) + "</text>")

    out.append("</g>")
    out.append("</svg>")
    return "\n".join(out)


def save_screenshot(name: str, ansi_text: str) -> None:
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    grid = parse_ansi(ansi_text, COLS, ROWS)
    svg = render_svg(grid, COLS, ROWS)
    with tempfile.NamedTemporaryFile("w", suffix=".svg", encoding="utf-8", delete=False) as tmp:
        tmp.write(svg)
        svg_path = tmp.name
    png_path = OUT_DIR / f"{name}.png"
    try:
        subprocess.run(
            ["rsvg-convert", "-z", "2", svg_path, "-o", str(png_path)],
            check=True,
        )
    finally:
        os.unlink(svg_path)
    print(f"  wrote {png_path.relative_to(ROOT)}")


# ---------------------------------------------------------------------------
# Demo environment
# ---------------------------------------------------------------------------


def http_json(url: str, method: str = "GET", payload=None):
    data = json.dumps(payload).encode() if payload is not None else None
    request = urllib.request.Request(
        url,
        data=data,
        method=method,
        headers={"Authorization": "Key dev", "Content-Type": "application/json"},
    )
    with urllib.request.urlopen(request, timeout=2) as response:
        body = response.read()
        return json.loads(body) if body else None


def start_mock_server() -> subprocess.Popen:
    log = tempfile.NamedTemporaryFile("w", suffix=".log", delete=False)
    proc = subprocess.Popen(
        [sys.executable, str(ROOT / "scripts" / "mock_connect.py"), "--port", str(PORT)],
        stdout=log,
        stderr=subprocess.STDOUT,
    )
    deadline = time.time() + 5
    while time.time() < deadline:
        try:
            http_json(f"http://127.0.0.1:{PORT}/debug")
            return proc
        except Exception:
            time.sleep(0.1)
    proc.terminate()
    raise RuntimeError("mock Connect server did not start")


def seed_permissions() -> dict:
    heidi_on_sales = http_json(
        f"http://127.0.0.1:{PORT}/__api__/v1/content/{SALES}/permissions",
        "POST",
        {
            "principal_guid": HEIDI,
            "principal_type": "user",
            "role": "viewer",
            "send_email": False,
        },
    )
    heidi_on_internal = http_json(
        f"http://127.0.0.1:{PORT}/__api__/v1/content/{INTERNAL}/permissions",
        "POST",
        {
            "principal_guid": HEIDI,
            "principal_type": "user",
            "role": "viewer",
            "send_email": False,
        },
    )
    debug = http_json(f"http://127.0.0.1:{PORT}/debug")
    erin_on_churn = next(
        p
        for p in debug["permissions"][CHURN]
        if p["principal_guid"] == ERIN and p["principal_type"] == "user"
    )
    return {
        "heidi_on_sales": str(heidi_on_sales["id"]),
        "heidi_on_internal": str(heidi_on_internal["id"]),
        "erin_on_churn": str(erin_on_churn["id"]),
    }


def write_demo_home(home: Path, ids: dict) -> None:
    config_dir = home / ".config" / "posit-access"
    config_dir.mkdir(parents=True, exist_ok=True)
    (config_dir / "config.toml").write_text(
        f'''server_url = "http://127.0.0.1:{PORT}"
api_key = "dev"
access_path = "~/.config/posit-access/access.json"
last_refresh = "2026-12-15T09:30:00+00:00"
theme = "onedark"
'''
    )
    access = {
        "version": 1,
        "server_url": f"http://127.0.0.1:{PORT}",
        "groups": [
            {
                "id": DS_GROUP,
                "name": "Data Science",
                "members": [BOB, CAROL, HEIDI],
            },
            {
                "id": FINANCE_GROUP,
                "name": "Finance",
                "members": [DAVE, GRACE],
            },
            {
                "id": CONTRACTORS_GROUP,
                "name": "Contractors",
                "members": [FRANK],
            },
        ],
        "assignments": {
            SALES: [
                {"role": "viewer", "principal_type": "group", "group_id": DS_GROUP},
                {"role": "owner", "principal_type": "user", "user_guid": DAVE},
            ],
            CHURN: [
                {"role": "viewer", "principal_type": "group", "group_id": FINANCE_GROUP},
                {"role": "reviewer", "principal_type": "user", "user_guid": HEIDI},
            ],
            QUARTERLY: [
                {"role": "viewer", "principal_type": "group", "group_id": DS_GROUP},
            ],
            INTERNAL: [
                {"role": "owner", "principal_type": "user", "user_guid": HEIDI},
            ],
            ARCHIVED: [
                {"role": "viewer", "principal_type": "group", "group_id": CONTRACTORS_GROUP},
            ],
        },
        "managed_permissions": {
            SALES: [
                {
                    "permission_id": ids["heidi_on_sales"],
                    "principal_guid": HEIDI,
                    "role": "viewer",
                }
            ],
            CHURN: [
                {
                    "permission_id": ids["erin_on_churn"],
                    "principal_guid": ERIN,
                    "role": "viewer",
                }
            ],
            INTERNAL: [
                {
                    "permission_id": ids["heidi_on_internal"],
                    "principal_guid": HEIDI,
                    "role": "viewer",
                }
            ],
        },
        "dirty_apps": [SALES, CHURN, QUARTERLY, INTERNAL],
    }
    (config_dir / "access.json").write_text(json.dumps(access, indent=2) + "\n")
    for path in (config_dir / "config.toml", config_dir / "access.json"):
        path.chmod(0o600)


# ---------------------------------------------------------------------------
# tmux driving
# ---------------------------------------------------------------------------


def tmux(*args: str, capture: bool = False) -> str:
    cmd = ["tmux", "-L", TMUX_SOCKET, *args]
    result = subprocess.run(cmd, check=not capture, text=True, capture_output=capture)
    return result.stdout if capture else ""


def capture_plain() -> str:
    return tmux("capture-pane", "-t", SESSION, "-p", capture=True)


def capture_ansi() -> str:
    return tmux("capture-pane", "-t", SESSION, "-e", "-p", capture=True)


def wait_for(needle: str, timeout: float = 6.0) -> None:
    deadline = time.time() + timeout
    while time.time() < deadline:
        if needle in capture_plain():
            return
        time.sleep(0.1)
    raise RuntimeError(f"timed out waiting for {needle!r}")


def wait_until_gone(needle: str, timeout: float = 8.0) -> None:
    deadline = time.time() + timeout
    while time.time() < deadline:
        if needle not in capture_plain():
            return
        time.sleep(0.15)
    raise RuntimeError(f"timed out waiting for {needle!r} to clear")


def send(*keys: str) -> None:
    for key in keys:
        tmux("send-keys", "-t", SESSION, key)
        time.sleep(0.06)


def fresh_app(home: Path) -> None:
    tmux("kill-session", "-t", SESSION, capture=True)
    tmux(
        "new-session",
        "-d",
        "-s",
        SESSION,
        "-x",
        str(COLS),
        "-y",
        str(ROWS),
        f"cd {shlex_quote(str(ROOT))} && HOME={shlex_quote(str(home))} ./target/debug/posit-access",
    )
    wait_for("Loaded 8 users and 6 applications")
    # Let the startup status toast expire so the key hints show instead.
    wait_until_gone("Loaded 8 users and 6 applications")


def shlex_quote(value: str) -> str:
    return "'" + value.replace("'", "'\"'\"'") + "'"


# ---------------------------------------------------------------------------
# Views
# ---------------------------------------------------------------------------


def shot_applications(home: Path) -> None:
    fresh_app(home)
    send("j", "j", "l")
    # Expand Churn Model, Internal API, Sales Dashboard, and Quarterly Report.
    send("Enter")
    send("j", "j", "j")
    send("Enter")
    send("j", "j")
    send("Enter")
    send("j", "j", "j", "j", "j")
    send("Enter")
    # Highlight Sales Dashboard's top row.
    send("g")
    send("j", "j", "j", "j", "j")
    time.sleep(0.25)
    save_screenshot("applications", capture_ansi())


def shot_sync_plan(home: Path) -> None:
    fresh_app(home)
    send("j", "j", "l")
    send("C-u")
    wait_for("Enter/y: Revalidate and apply")
    time.sleep(0.25)
    save_screenshot("sync-plan", capture_ansi())


def shot_live_acl(home: Path) -> None:
    fresh_app(home)
    send("j", "j", "l")
    send("j", "j")
    send("p")
    wait_for("Live ACL → Sales Dashboard")
    wait_for("managed")
    wait_until_gone("Loading permissions")
    time.sleep(0.25)
    save_screenshot("live-acl", capture_ansi())


def shot_access_type(home: Path) -> None:
    fresh_app(home)
    send("j", "j", "l")
    send("j", "j")
    send("t")
    wait_for("Access type for Sales Dashboard")
    time.sleep(0.25)
    save_screenshot("access-type", capture_ansi())


def shot_users(home: Path) -> None:
    fresh_app(home)
    send("l")
    # Expand every user that belongs to a local group.
    send("j", "Enter")
    send("j", "j", "Enter")
    send("j", "j", "Enter")
    send("j", "j", "j", "Enter")
    send("j", "j", "Enter")
    send("j", "j", "Enter")
    # Highlight Carol.
    send("g", "j", "j", "j")
    time.sleep(0.25)
    save_screenshot("users", capture_ansi())


def shot_groups(home: Path) -> None:
    fresh_app(home)
    send("j", "l")
    # Expand Contractors, Data Science, and Finance.
    send("Enter")
    send("j", "j", "Enter")
    send("j", "j", "j", "j", "Enter")
    # Highlight Data Science.
    send("k", "k", "k", "k")
    time.sleep(0.25)
    save_screenshot("groups", capture_ansi())


def main() -> None:
    for binary in ("tmux", "rsvg-convert", "cargo"):
        if shutil.which(binary) is None:
            raise SystemExit(f"missing required tool: {binary}")

    print("Building posit-access…")
    subprocess.run(["cargo", "build", "--quiet"], cwd=ROOT, check=True)

    print("Starting mock Connect server…")
    mock = start_mock_server()
    home_dir = Path(tempfile.mkdtemp(prefix="posit-demo-home-"))
    try:
        ids = seed_permissions()
        write_demo_home(home_dir, ids)
        print("Capturing screenshots…")
        for shot in (
            shot_applications,
            shot_sync_plan,
            shot_live_acl,
            shot_access_type,
            shot_users,
            shot_groups,
        ):
            shot(home_dir)
    finally:
        tmux("kill-server", capture=True)
        mock.terminate()
        try:
            mock.wait(timeout=2)
        except subprocess.TimeoutExpired:
            mock.kill()
        shutil.rmtree(home_dir, ignore_errors=True)
    print("Done.")


if __name__ == "__main__":
    main()
