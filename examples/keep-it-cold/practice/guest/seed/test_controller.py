"""Native tests for the commented SQL repair in the training Lambda."""

import sys
import types
import unittest
from pathlib import Path
from unittest.mock import patch


STARTER = Path(__file__).with_name("controller.py").read_text()
REPAIR = '# query = ("SELECT name, quantity FROM stock WHERE name = ?", (name,))'


def load(repair):
    source = STARTER
    if repair:
        if source.count(REPAIR) != 1:
            raise AssertionError("the exercise must expose one exact repair line")
        source = source.replace(REPAIR, REPAIR.removeprefix("# "), 1)
    params = {"setpoint": "4", "mode": "kitchen-service"}
    bridge = types.SimpleNamespace(
        client=lambda _service: types.SimpleNamespace(
            get_parameter=lambda Name: {"Parameter": {"Value": params[Name]}}
        )
    )
    scope = {}
    with patch.dict(sys.modules, {"boto3": bridge}):
        exec(compile(source, "controller.py", "exec"), scope)
    return scope["handler"]


class InventoryRecovery(unittest.TestCase):
    def test_starter_inventory_is_closed(self):
        self.assertEqual(
            load(False)({"operation": "search-inventory", "name": "大間のマグロ"}, None),
            {"ok": False, "status": "inventory-query-disabled"},
        )

    def test_repair_reads_expected_product_and_binds_apostrophe_as_text(self):
        handler = load(True)
        for name, quantity in [("大間のマグロ", 12), ("Chef's special", 3)]:
            self.assertEqual(
                handler({"operation": "search-inventory", "name": name}, None),
                {"ok": True, "item": {"name": name, "quantity": quantity}},
            )
        self.assertEqual(
            handler({"operation": "search-inventory", "name": "Not in stock"}, None),
            {"ok": True, "item": None},
        )

    def test_malformed_inventory_request_stays_rejected(self):
        self.assertEqual(
            load(True)({"operation": "search-inventory", "name": 1}, None),
            {"ok": False, "status": "invalid-inventory-search"},
        )

    def test_telemetry_preserves_measurement(self):
        with patch.dict("os.environ", {"SETPOINT_PARAMETER": "setpoint", "MODE_PARAMETER": "mode"}):
            for repaired in [False, True]:
                reading = load(repaired)({"operation": "read-temperature", "sampleC": 6}, None)
                self.assertTrue(reading["ok"])
                self.assertEqual(reading["setpointC"], 4)
                self.assertEqual(reading["simulatedSampleC"], 6)


if __name__ == "__main__":
    unittest.main()
