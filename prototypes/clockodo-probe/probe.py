#!/usr/bin/env python3
"""Clockodo write-side probe for tca wayfinder ticket #27.

Stdlib only. Read-only by default; writes need --write. Never prints the API key.
Responses are redacted by default (name/email/company/contact values -> "***").
"""
import argparse, json, os, sys, urllib.request, urllib.error
from datetime import datetime, timedelta, timezone

BASE = "https://my.clockodo.com/api"
REDACT = ("name", "email", "company", "contact", "phone")

def redact(v):
    if isinstance(v, dict):
        return {k: ("***" if any(s in k.lower() for s in REDACT) else redact(x)) for k, x in v.items()}
    if isinstance(v, list):
        return [redact(x) for x in v]
    return v

def call(method, path, body=None):
    email, key = os.environ.get("CLOCKODO_EMAIL", ""), os.environ.get("CLOCKODO_API_KEY", "")
    if not email or not key:
        sys.exit("Set CLOCKODO_EMAIL and CLOCKODO_API_KEY (header X-Clockodo-External-Application defaults to the email).")
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(BASE + path, data=data, method=method, headers={
        "X-Clockodo-External-Application": os.environ.get("CLOCKODO_EXTERNAL_APP", email),
        "X-ClockodoApiUser": email, "X-ClockodoApiKey": key,
        **({"Content-Type": "application/json"} if data else {}),
    })
    try:
        with urllib.request.urlopen(req) as r:
            return r.status, json.loads(r.read() or b"{}")
    except urllib.error.HTTPError as e:
        raw = e.read().decode(errors="replace")
        try: raw = json.loads(raw)
        except Exception: pass
        return e.code, raw

def show(label, status, body):
    print(f"\n== {label}: HTTP {status}")
    print(json.dumps(redact(body), indent=1)[:4000])

def first_id(body, *keys):
    for k in keys:
        if isinstance(body, dict) and isinstance(body.get(k), list) and body[k]:
            return body[k][0].get("id") if isinstance(body[k][0], dict) else None
    return None

def ids(body, *keys):
    for k in keys:
        if isinstance(body, dict) and isinstance(body.get(k), list):
            return [x.get("id") for x in body[k] if isinstance(x, dict)]
    return []

def pick_ids():
    _, cust = call("GET", "/v3/customers?filter[active]=true")
    _, serv = call("GET", "/v4/services?filter[active]=true")
    return first_id(cust, "customers", "data"), first_id(serv, "services", "data")

def entry_payload(cust, serv, start, hours, text="tca probe - delete me"):
    end = start + timedelta(hours=hours)
    fmt = lambda d: d.astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    return {"customers_id": cust, "services_id": serv, "time_since": fmt(start),
            "time_until": fmt(end), "billable": True, "text": text}

def me_user(me):
    # /v4/users/me wraps the user in "data" (observed in trial results).
    return (me.get("data") or me.get("user") or me) if isinstance(me, dict) else {}

def discover():
    s, me = call("GET", "/v4/users/me"); show("GET /v4/users/me", s, me)
    user = me_user(me)
    locks = {k: v for k, v in user.items() if "edit_lock" in k}
    print("edit_lock* fields:", json.dumps(locks))
    uid = user.get("id")
    for label, path in [("customers", "/v3/customers?filter[active]=true"),
                        ("services", "/v4/services?filter[active]=true"),
                        ("projects", "/v4/projects?filter[active]=true&filter[completed]=false"),
                        ("subprojects", "/v3/subprojects?filter[active]=true&filter[completed]=false")]:
        s, b = call("GET", path); show(label, s, b)
        print(f"{label}: ids={ids(b, label, 'data')[:20]}")
    if uid:
        for p in (f"/v2/users/{uid}/access/customers-projects", f"/v2/users/{uid}/access/services"):
            s, b = call("GET", p); show(p, s, b)

def cleanup(created):
    for i in created:
        s, b = call("DELETE", f"/v2/entries/{i}"); print(f"cleanup DELETE {i}: HTTP {s} {b}")

def overlap(args):
    cust, serv = pick_ids()
    if not cust or not serv: sys.exit("No active customer/service visible; overlap probe needs one each.")
    start = (datetime.now(timezone.utc) - timedelta(days=2)).replace(hour=9, minute=0, second=0, microsecond=0)
    created = []
    try:
        s, b = call("POST", "/v2/entries", entry_payload(cust, serv, start, 1)); show("POST entry A 09:00-10:00", s, b)
        if s >= 300: return
        created.append(b["entry"]["id"])
        s, b = call("POST", "/v2/entries", entry_payload(cust, serv, start + timedelta(minutes=30), 1))
        show("POST entry B overlapping 09:30-10:30", s, b)
        if s < 300: created.append(b["entry"]["id"])
    finally:
        if args.cleanup: cleanup(created)
        else: print("created ids (delete manually):", created)

def editlock(args):
    s, me = call("GET", "/v4/users/me"); show("GET /v4/users/me", s, me)
    user = me_user(me)
    # Effective lock date: absolute edit_lock, else derived from edit_lock_dyn
    # (entries older than dyn days are locked) or edit_lock_period=current_month.
    lock = user.get("edit_lock")
    today = datetime.now(timezone.utc).date()
    if not lock and user.get("edit_lock_dyn"):
        lock = (today - timedelta(days=int(user["edit_lock_dyn"]))).isoformat()
    if not lock and user.get("edit_lock_period") == "current_month":
        lock = today.replace(day=1).isoformat()
    print("edit_lock:", user.get("edit_lock"), "| edit_lock_dyn:", user.get("edit_lock_dyn"),
          "| edit_lock_period:", user.get("edit_lock_period"), "| effective lock date:", lock)
    if not lock:
        sys.exit("No edit lock configured for this user (edit_lock/edit_lock_dyn/edit_lock_period all empty). "
                 "Set one in Clockodo and rerun; attempts below target a day before the effective lock date.")
    cust, serv = pick_ids()
    if not cust or not serv: sys.exit("No active customer/service visible.")
    day = datetime.strptime(str(lock)[:10], "%Y-%m-%d") - timedelta(days=1)
    start = day.replace(hour=9, tzinfo=timezone.utc)
    created = []
    s, b = call("POST", "/v2/entries", entry_payload(cust, serv, start, 1)); show(f"POST entry before lock ({lock})", s, b)
    if s < 300:
        created.append(b["entry"]["id"])
        s2, b2 = call("DELETE", f"/v2/entries/{created[0]}"); show("DELETE that entry (inside lock)", s2, b2)
        if s2 < 300: created = []
    if created and args.cleanup: cleanup(created)
    elif created: print("left undeleted (locked?) id:", created)

def main():
    p = argparse.ArgumentParser(description=__doc__)
    sub = p.add_subparsers(dest="cmd", required=True)
    sub.add_parser("discover", help="read-only: me/locks, picker lists, access/*")
    for name in ("overlap", "editlock"):
        q = sub.add_parser(name); q.add_argument("--write", action="store_true", required=True,
                                                 help="required: performs real POST/DELETE on a trial account")
        q.add_argument("--cleanup", action="store_true", help="delete created probe entries afterwards")
    a = p.parse_args()
    {"discover": lambda: discover(), "overlap": lambda: overlap(a), "editlock": lambda: editlock(a)}[a.cmd]()

if __name__ == "__main__":
    main()
