"""冷蔵庫コントローラー（演習用） / Training fridge controller.

この関数が守る仕様。書き方は自由で、復旧の確認ではコードの文面ではなく動作を調べる。
What this function must do. Write it any way you like: the recovery check runs
it and looks at the behavior, not at the text of the code.

1. 温度 / Temperature: {"operation": "read-temperature", "sampleC": 4}
   - sampleC は 0 から 8 までの整数。 / sampleC is an integer from 0 to 8.
   - 設定温度 SETPOINT_PARAMETER と運用モード MODE_PARAMETER は、呼び出しのたびに SSM から読む。
     Read both settings from SSM on every call.
   - 設定温度が "4" のとき / When the setpoint is "4":
     {"ok": True, "setpointC": 4, "simulatedSampleC": sampleC, "readyForKitchenService": True}
     readyForKitchenService は、運用モードが "kitchen-service" のときだけ True にする。
     readyForKitchenService is True only while the mode is "kitchen-service".
   - 設定温度が "4" 以外なら 3 と同じく断る。 / Refuse any other setpoint, as in 3.
2. 在庫検索 / Inventory search: {"operation": "search-inventory", "name": "アイスクリーム"}
   - name は 1 から 80 文字の文字列。 / name is a string of 1 to 80 characters.
   - 品名が完全に一致したとき / When the whole name matches:
     {"ok": True, "item": {"name": "アイスクリーム", "quantity": 8}}
   - 一致する品がないとき / When nothing matches: {"ok": True, "item": None}
   - 検索語を SQL の文に埋め込まず、値として渡す。 / Never build the SQL text from the search term.
3. それ以外の入力 / Any other input: {"ok": False, "status": "..."}
   - status に理由を入れる。計測値は返さない。 / Give the reason. Do not return a measurement.
"""

import os
from datetime import datetime, timezone

import boto3


def search_inventory(event):
    name = event.get("name")
    if set(event) != {"operation", "name"} or not isinstance(name, str) or not 1 <= len(name) <= 80:
        return {"ok": False, "status": "invalid-inventory-search"}

    query = None
    # この版では、検索語を SQL と別に渡す次の行が無効になっている。
    # In this version the next line, which passes the search term separately from SQL, is disabled.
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
