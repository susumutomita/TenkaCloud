"""Calls the handler. The simulator is on the other side of one file, a line of JSON at a time."""
import json
import os
import sys
import types

_bridge = os.open("/simulator/bridge", os.O_RDWR)


def _send(message):
    data = message.encode() + b"\n"
    while data:
        data = data[os.write(_bridge, data):]


def _receive():
    data = b""
    while not data.endswith(b"\n"):
        part = os.read(_bridge, 65536)
        if not part:
            raise RuntimeError("The simulator does not answer.")
        data += part
    return json.loads(data)


def _call(request):
    _send(json.dumps(request))
    return _receive()


def _failure(error, kind=None):
    import traceback

    return {
        "errorMessage": str(error),
        "errorType": kind or type(error).__name__,
        "stackTrace": [] if kind else traceback.format_tb(error.__traceback__)[1:],
    }


class _Context:
    def __init__(self, context, milliseconds):
        import time

        self.__dict__.update(context)
        ends = time.monotonic() + milliseconds / 1000
        self.get_remaining_time_in_millis = lambda: max(0, int((ends - time.monotonic()) * 1000))


def _run():
    order = _receive()
    module, _, name = order["handler"].rpartition(".")
    sys.path[:0] = ["/var/task", "/simulator/modules"]
    sys.modules["_simulator"] = types.SimpleNamespace(call=_call)
    try:
        import importlib

        try:
            loaded = importlib.import_module(module.replace("/", "."))
        except ImportError as error:
            message = f"Unable to import module '{module}': {error}"
            return False, _failure(message, "Runtime.ImportModuleError")
        except SyntaxError as error:
            message = f"Syntax error in module '{module}': {error}"
            return False, _failure(message, "Runtime.UserCodeSyntaxError")
        handler = getattr(loaded, name, None)
        if handler is None:
            message = f"Handler '{name}' missing on module '{module}'"
            return False, _failure(message, "Runtime.HandlerNotFound")
        context = _Context(order["context"], order["milliseconds"])
        value = handler(order["event"], context)
    except SystemExit as error:
        return False, _failure(f"The function called sys.exit({error}).", "Runtime.ExitError")
    except BaseException as error:
        return False, _failure(error)
    try:
        text = json.dumps(value, allow_nan=False)
    except (TypeError, ValueError, RecursionError) as error:
        message = f"Unable to marshal response: {error}"
        return False, _failure(message, "Runtime.MarshalError")
    if len(text) > order["limit"]:
        message = f"Response payload size exceeded the limit of {order['limit']} bytes."
        return False, _failure(message, "Function.ResponseSizeTooLarge")
    return True, text


_returned, _result = _run()
if not _returned:
    print("[ERROR] " + _result["errorType"] + ": " + _result["errorMessage"])
    print("".join(_result["stackTrace"]), end="")
    _result = json.dumps(_result)
sys.stdout.flush()
sys.stderr.flush()
_send(('{"returned":%s}' if _returned else '{"raised":%s}') % _result)
os._exit(0)
