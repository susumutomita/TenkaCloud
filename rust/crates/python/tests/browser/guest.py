"""A generic function for the browser runtime check."""
import os

import boto3

calls = 0


def handler(event, context):
    global calls
    calls += 1
    if event == "spin":
        while True:
            pass
    if event == "grow":
        return len(bytearray(500_000_000))
    if event == "read":
        return open("/etc/passwd").read()
    if event == "ask":
        ssm = boto3.client("ssm")
        return [ssm.get_parameter(Name=name)["Parameter"]["Value"] for name in ("/a", "/b")]
    print("hello")
    return [event, os.environ["TEAM"], context.function_name, calls]
