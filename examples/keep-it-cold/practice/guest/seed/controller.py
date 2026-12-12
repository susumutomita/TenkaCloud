"""Training fridge controller: forward valid telemetry to the kitchen."""

import os
from datetime import datetime, timezone

import boto3


def handler(event, context):
    if not isinstance(event, dict) or event.get("operation") != "read-temperature":
        return {"ok": False, "status": "unsupported-operation"}

    sample_c = event.get("sampleC")
    if set(event) != {"operation", "sampleC"} or type(sample_c) is not int or not 0 <= sample_c <= 8:
        return {"ok": False, "status": "invalid-sample"}

    ssm = boto3.client("ssm")
    value = ssm.get_parameter(Name=os.environ["SETPOINT_PARAMETER"])
    if value["Parameter"]["Value"] != "4":
        return {"ok": False, "status": "setpoint-outside-service-range"}

    forwarded_c = None
    # TODO: 下の1行の # を外す / Uncomment the line below.
    # forwarded_c = sample_c
    if forwarded_c is None:
        return {"ok": False, "status": "measurement-not-forwarded"}

    mode = ssm.get_parameter(Name=os.environ["MODE_PARAMETER"])["Parameter"]["Value"]
    return {
        "ok": True,
        "readyForKitchenService": mode == "kitchen-service",
        "revision": "coldroom-recovery-v1",
        "source": "training-device",
        "setpointC": 4,
        "simulatedSampleC": forwarded_c,
        "observedAt": datetime.now(timezone.utc).isoformat(timespec="seconds"),
    }
