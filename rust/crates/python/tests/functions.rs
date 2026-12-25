//! Functions of participants, run as the simulator runs them.
#![allow(clippy::unwrap_used)]

use std::sync::LazyLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use tenkacloud_python::{INTERPRETER, LIBRARY, Means, Outcome, Program, Runtime, Step, pack};

static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| Runtime::new(INTERPRETER, LIBRARY).unwrap());

fn program(source: &str, event: &Value) -> Program {
    Program {
        code: pack(&[("index.py", source.as_bytes())]).unwrap(),
        handler: "index.handler".into(),
        event: event.to_string().into_bytes(),
        environment: vec![("PREFIX".into(), "/team/".into())],
        context: Map::from_iter([("function_name".into(), json!("viewer"))]),
        timeout_seconds: 5,
    }
}

fn play(program: &Program, mut simulator: impl FnMut(Value) -> Value) -> Outcome {
    let means = Means {
        now: Box::new(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos() as u64
        }),
        random: Box::new(|bytes| bytes.fill(7)),
    };
    let mut run = RUNTIME.begin(program, means).unwrap();
    loop {
        match run.step() {
            Step::Works => {}
            Step::Sleeps(nanoseconds) => std::thread::sleep(Duration::from_nanos(nanoseconds)),
            Step::Asks(line) => {
                let answer = simulator(serde_json::from_str(&line).unwrap());
                run.answer(answer.to_string());
            }
            Step::Ends(outcome) => return outcome,
        }
    }
}

fn alone(source: &str, event: &Value) -> (bool, Value, String) {
    let outcome = play(&program(source, event), |asked| panic!("{asked}"));
    let payload = serde_json::from_str(&outcome.payload).unwrap();
    (
        outcome.failed,
        payload,
        String::from_utf8(outcome.log).unwrap(),
    )
}

#[test]
fn a_function_gets_its_event_and_returns_json() {
    let source = "
import os, sys, time
def handler(event, context):
    print('hello')
    print('there', file=sys.stderr)
    time.sleep(0.05)
    left = context.get_remaining_time_in_millis()
    return {**event, 'prefix': os.environ['PREFIX'], 'name': context.function_name,
            'python': sys.version_info[:2], 'left': 3000 < left < 4960}
";
    let event = json!({ "text": "天下\n一", "large": 12_345_678_901_234_567_890_u64 });
    let (failed, payload, log) = alone(source, &event);
    let expected = json!({
        "text": "天下\n一", "large": 12_345_678_901_234_567_890_u64,
        "prefix": "/team/", "name": "viewer", "python": [3, 12], "left": true,
    });
    assert_eq!((failed, payload), (false, expected));
    assert_eq!(log, "hello\nthere\n");
}

#[test]
fn the_client_asks_the_simulator() {
    let source = "
import boto3
from botocore.exceptions import ClientError
ssm = boto3.client('ssm')
def handler(event, context):
    try:
        ssm.get_parameter(Name='/other')
    except ssm.exceptions.ParameterNotFound as error:
        refused = [error.response['Error']['Code'], str(error), isinstance(error, ClientError)]
    found = ssm.get_parameter(Name='/one')['Parameter']
    return [refused, found['Value'], found['LastModifiedDate'].isoformat()]
";
    let outcome = play(&program(source, &json!({})), |asked| {
        assert_eq!(
            (&asked["service"], &asked["operation"]),
            (&json!("ssm"), &json!("GetParameter"))
        );
        match asked["input"].as_str().unwrap() {
            r#"{"Name": "/one"}"# => {
                let found = json!({ "Value": "flag", "LastModifiedDate": 1_790_726_400.5 });
                json!({ "status": 200, "output": { "Parameter": found } })
            }
            _ => {
                json!({ "status": 400, "error": { "Code": "ParameterNotFound", "Message": "none" } })
            }
        }
    });
    let message =
        "An error occurred (ParameterNotFound) when calling the GetParameter operation: none";
    let expected = json!([
        ["ParameterNotFound", message, true],
        "flag",
        "2026-09-30T00:00:00.500000+00:00"
    ]);
    let payload: Value = serde_json::from_str(&outcome.payload).unwrap();
    assert_eq!((outcome.failed, payload), (false, expected));
}

#[test]
fn a_failure_is_described_as_lambda_does() {
    for (source, kind, message) in [
        (
            "def handler(event, context):\n    raise KeyError('x')",
            "KeyError",
            "'x'",
        ),
        (
            "def handler(event, context):\n    return {1, 2}",
            "Runtime.MarshalError",
            "set is not JSON",
        ),
        (
            "def handler(event, context):\n    return 'x' * 2_000_000",
            "Function.ResponseSizeTooLarge",
            "limit",
        ),
        (
            "def other(event, context): pass",
            "Runtime.HandlerNotFound",
            "'handler' missing",
        ),
        (
            "import nothing_there",
            "Runtime.ImportModuleError",
            "nothing_there",
        ),
        (
            "def handler(:",
            "Runtime.UserCodeSyntaxError",
            "invalid syntax",
        ),
        (
            "import sys\ndef handler(event, context):\n    sys.exit(3)",
            "Runtime.ExitError",
            "3",
        ),
        (
            "import os\ndef handler(event, context):\n    os._exit(0)",
            "Runtime.ExitError",
            "ended",
        ),
        (
            "def handler(event, context):\n    return handler(event, context)",
            "RecursionError",
            "depth",
        ),
        (
            "def handler(event, context):\n    return len('x' * 500_000_000)",
            "MemoryError",
            "",
        ),
    ] {
        let (failed, payload, _) = alone(source, &json!({}));
        assert!(failed, "{source}");
        assert_eq!(payload["errorType"], kind, "{payload}");
        assert!(
            payload["errorMessage"].as_str().unwrap().contains(message),
            "{payload}"
        );
    }
}

#[test]
fn time_ends_a_function_that_does_not() {
    for source in [
        "def handler(event, context):\n    while True: pass",
        "import time\ndef handler(event, context):\n    print('waits')\n    time.sleep(60)",
    ] {
        let mut program = program(source, &json!({}));
        program.timeout_seconds = 1;
        let began = std::time::Instant::now();
        let outcome = play(&program, |asked| panic!("{asked}"));
        assert!(
            outcome.failed
                && outcome
                    .payload
                    .contains("Task timed out after 1.00 seconds")
        );
        assert!(began.elapsed() < Duration::from_secs(8));
    }
}

#[test]
fn there_is_nothing_of_this_machine() {
    let source = r"
import os, socket, subprocess
def attempt(action):
    try:
        return repr(action())
    except BaseException as error:
        return type(error).__name__
def handler(event, context):
    return {
        'root': sorted(os.listdir('/')),
        'task': os.listdir('/var/task'),
        'passwd': attempt(lambda: open('/etc/passwd').read()),
        'above': attempt(lambda: open('../../../../etc/passwd').read()),
        'write': attempt(lambda: open('/var/task/index.py', 'w')),
        'create': attempt(lambda: open('/tmp/x', 'w')),
        'remove': attempt(lambda: os.remove('/var/task/index.py')),
        'socket': attempt(lambda: socket.create_connection(('127.0.0.1', 80))),
        'process': attempt(lambda: subprocess.run(['id'])),
        'environment': sorted(os.environ),
    }
";
    let (failed, payload, _) = alone(source, &json!({}));
    assert!(!failed, "{payload}");
    assert_eq!(payload["root"], json!(["python", "simulator", "var"]));
    assert_eq!(payload["task"], json!(["index.py"]));
    assert_eq!(payload["environment"], json!(["PREFIX"]));
    for name in [
        "passwd", "above", "write", "create", "remove", "socket", "process",
    ] {
        let answer = payload[name].as_str().unwrap();
        assert!(answer.ends_with("Error"), "{name}: {answer}");
    }
}
