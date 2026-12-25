"""The clients that the simulator answers, with the rights of the function's own role."""
import datetime
import json

from _simulator import call
from botocore.exceptions import ClientError

_SERVICES = ("ssm",)


class _Exceptions:
    ClientError = ClientError

    def __init__(self):
        self._known = {}

    def __getattr__(self, code):
        if code.startswith("_"):
            raise AttributeError(code)
        return self._known.setdefault(code, type(code, (ClientError,), {}))


def _shaped(value):
    if isinstance(value, dict):
        return {
            key: datetime.datetime.fromtimestamp(item, datetime.timezone.utc)
            if key == "LastModifiedDate"
            else _shaped(item)
            for key, item in value.items()
        }
    return [_shaped(item) for item in value] if isinstance(value, list) else value


class _Client:
    def __init__(self, service, region):
        self._service, self._region = service, region
        self.exceptions = _Exceptions()

    def __getattr__(self, name):
        if name.startswith("_"):
            raise AttributeError(name)
        operation = "".join(part.capitalize() for part in name.split("_"))

        def invoke(**parameters):
            request = {
                "service": self._service,
                "operation": operation,
                "region": self._region,
                "input": json.dumps(parameters),
            }
            answer = call(request)
            metadata = {"HTTPStatusCode": answer["status"], "RetryAttempts": 0}
            if "error" in answer:
                error = {"Error": answer["error"], "ResponseMetadata": metadata}
                raise getattr(self.exceptions, answer["error"]["Code"])(error, operation)
            return {**_shaped(answer["output"]), "ResponseMetadata": metadata}

        return invoke


def client(service_name, region_name=None, **options):
    if service_name not in _SERVICES:
        raise NotImplementedError(f"The simulator has no client for {service_name}.")
    if options:
        raise NotImplementedError("The simulator takes only the name of a service and a region.")
    return _Client(service_name, region_name)
