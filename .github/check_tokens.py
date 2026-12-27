"""Lists the tokens that are missing from this repository, stopped working or soon expire.

Usage: check_tokens.py NAME... with each token in the environment variable of that name.
Prints one line of Markdown for each problem, and never a value."""

import json
import os
import subprocess
import sys
import urllib.error
import urllib.request
from datetime import datetime, timedelta, timezone

WARN = timedelta(days=14)
GITHUB = ("ghp_", "github_pat_", "gho_")


def github(token):
    """Status and expiry date. GitHub sends the date with every answer to a token that has one."""
    request = urllib.request.Request("https://api.github.com/rate_limit", headers={"Authorization": "Bearer " + token})
    try:
        with urllib.request.urlopen(request, timeout=30) as answer:
            date = answer.headers.get("github-authentication-token-expiration")
            return answer.status, date and datetime.strptime(date[:19], "%Y-%m-%d %H:%M:%S").replace(tzinfo=timezone.utc)
    except urllib.error.HTTPError as error:
        return error.code, None


def claude(token):
    """Claude gives no expiry date, so this only finds a login that already stopped working."""
    env = {name: value for name, value in os.environ.items() if name not in sys.argv[1:]}
    env["CLAUDE_CODE_OAUTH_TOKEN"] = token
    run = subprocess.run(["claude", "-p", "Reply OK", "--model", "haiku", "--output-format", "json"],
                         env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=120)
    return json.loads(run.stdout).get("api_error_status") or 200, None


def problems(secrets, now, github=github, claude=claude):
    for name, value in sorted(secrets.items()):
        if not value:
            yield f"- **{name}** is missing."
            continue
        check = github if value.startswith(GITHUB) else claude if value.startswith("sk-ant-oat") else None
        if not check:
            print(f"{name}: not a token this can check", file=sys.stderr)
            continue
        status, expires = check(value)
        if status == 401:
            yield f"- **{name}** no longer works."
        elif expires and expires - now < WARN:
            yield f"- **{name}** expires on {expires:%Y-%m-%d}."
        else:
            print(f"{name}: status {status}, expires {expires or 'unknown'}", file=sys.stderr)


if __name__ == "__main__":
    print("\n".join(problems({name: os.environ.get(name) for name in sys.argv[1:]}, datetime.now(timezone.utc))))
