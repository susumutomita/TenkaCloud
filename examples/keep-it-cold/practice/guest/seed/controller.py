"""Training fridge controller: process telemetry and read kitchen inventory."""

import os
from datetime import datetime, timezone

import boto3


def search_inventory(event):
    name = event.get("name")
    if set(event) != {"operation", "name"} or not isinstance(name, str) or not 1 <= len(name) <= 80:
        return {"ok": False, "status": "invalid-inventory-search"}

    query = None
    # 在庫検索を復旧するには次の行の # を外す。検索語は SQL と別に渡す。
    # Uncomment the next line to restore inventory search. Bind the input separately from SQL.
    # query = ("SELECT name, quantity FROM stock WHERE name = ?", (name,))
    if query is None:
        return {"ok": False, "status": "inventory-query-disabled"}

    import sqlite3

    db = sqlite3.connect(":memory:")
    try:
        db.execute("CREATE TABLE stock (name TEXT PRIMARY KEY, quantity INTEGER NOT NULL)")
        db.executemany("INSERT INTO stock (name, quantity) VALUES (?, ?)", [
            ("大間のマグロ", 12), ("Chef's special", 3), ("アイスクリーム", 8),
        ])
        db.execute("PRAGMA query_only = ON")
        row = db.execute(*query).fetchone()
        return {"ok": True, "item": None if row is None else {"name": row[0], "quantity": row[1]}}
    finally:
        db.close()


def handler(event, context):
    if isinstance(event, dict) and event.get("operation") == "search-inventory":
        return search_inventory(event)
    if not isinstance(event, dict) or event.get("operation") != "read-temperature":
        return {"ok": False, "status": "unsupported-operation"}

    sample_c = event.get("sampleC")
    if set(event) != {"operation", "sampleC"} or type(sample_c) is not int or not 0 <= sample_c <= 8:
        return {"ok": False, "status": "invalid-sample"}

    ssm = boto3.client("ssm")
    value = ssm.get_parameter(Name=os.environ["SETPOINT_PARAMETER"])
    if value["Parameter"]["Value"] != "4":
        return {"ok": False, "status": "setpoint-outside-service-range"}

    mode = ssm.get_parameter(Name=os.environ["MODE_PARAMETER"])["Parameter"]["Value"]
    return {
        "ok": True,
        "readyForKitchenService": mode == "kitchen-service",
        "revision": "coldroom-recovery-v1",
        "source": "training-device",
        "setpointC": 4,
        "simulatedSampleC": sample_c,
        "observedAt": datetime.now(timezone.utc).isoformat(timespec="seconds"),
    }
