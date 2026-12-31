"""Run with an unreleased, asset-enabled CLI. Only temporary tools and loopback HTTP."""
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
import subprocess
import sys
import tempfile
import threading

import pexpect

AWS = """#!/bin/sh
echo "$*" >> "$HOME/calls"
case "$*" in
  --version) echo "aws-cli/$VERSION";;
  "configure get region") [ -f "$HOME/region" ] && echo us-east-1;;
  "configure get $SSO") echo https://hidden.invalid;;
  "configure export-credentials "*)
    if [ -f "$HOME/signed" ]; then
      echo AWS_ACCESS_KEY_ID=synthetic
      echo AWS_SECRET_ACCESS_KEY=hidden-key
    else
      echo "$WHY https://hidden.invalid hidden-token" >&2
      exit 1
    fi;;
  "sso login"|login)
    [ "$*" = "$EXPECTED" ] || exit 3
    echo signed > "$HOME/signed"
    if [ "$SET_REGION" = yes ]; then echo configured > "$HOME/region"; fi;;
  *) exit 1;;
esac
"""
BREW = """#!/bin/sh
case "$*" in
  --version) exit 0;;
  "install awscli")
    echo 'package question'
    read -r answer
    [ "$answer" = continue ] || exit 2
    echo 'package diagnostic' >&2
    [ "$INSTALL" = yes ] || exit 1
    /bin/mv "$HOME/pending" "$HOME/aws";;
  *) exit 1;;
esac
"""


class Account(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, status, body):
        self.send_response(status)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        assert self.path == "/2016-08-19/account-settings/"
        self.reply(200, b"{}")

    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        if b"Action=GetCallerIdentity" in body:
            self.reply(200, b"<GetCallerIdentityResponse><GetCallerIdentityResult>"
                       b"<Arn>arn:aws:iam::111122223333:user/operator</Arn>"
                       b"<Account>111122223333</Account><UserId>1</UserId>"
                       b"</GetCallerIdentityResult></GetCallerIdentityResponse>")
        else:
            assert b"Action=DescribeStacks" in body
            self.reply(400, b"<ErrorResponse><Error><Code>ValidationError</Code>"
                       b"<Message>The stack does not exist</Message></Error></ErrorResponse>")


def check(home, url, lang):
    def tool(name, script):
        path = home / name
        path.write_text(script)
        path.chmod(0o700)

    tool("brew", BREW)
    env = dict(HOME=str(home), PATH=str(home), LANG=lang, AWS_PROFILE="demo",
               VERSION="2.32.0", EXPECTED="login", SET_REGION="yes", SSO="none",
               AWS_ENDPOINT_URL=url, TURSO_DATABASE_URL=url, TURSO_AUTH_TOKEN="hidden-db",
               CLOUDFLARE_API_BASE_URL=url, CLOUDFLARE_ACCOUNT_ID="a"*32,
               CLOUDFLARE_API_TOKEN="hidden-cf", WHY="session expired")
    aws = ["deploy", "aws", "--build", "false"]

    def run(args, *dialog, **settings):
        if dialog:
            child = pexpect.spawn(sys.argv[1], args, env=env | settings, encoding="utf8", timeout=10)
            output = ""
            for prompt, answer in dialog:
                child.expect_exact(prompt)
                output += child.before + prompt
                child.sendline(answer)
            child.expect(pexpect.EOF)
            output += child.before
            child.close()
            code = child.exitstatus
        else:
            done = subprocess.run([sys.argv[1], *args], env=env | settings, text=True,
                                  stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                  stderr=subprocess.STDOUT, timeout=10)
            output, code = done.stdout, done.returncode
        assert "hidden" not in output
        return code, output

    for args in (["deploy", "cloudflare"], ["cloud", "deploy", "--to", "cloudflare"]):
        code, out = run(args)
        assert code and "--yes" in out and "Paid plans" in out, out
        code, out = run(args, ("Go on?", "n"))
        assert code == 0 and "Nothing was changed" in out, out

    install = ("Run brew install awscli?", "y"), ("package question", "continue")
    code, out = run(aws + ["--yes"], ("Run brew install awscli?", "n"))
    assert code and "Installation declined" in out, out
    code, out = run(aws, *install, INSTALL="no")
    assert code and "package diagnostic" in out and "could not install" in out, out
    tool("pending", AWS)
    code, out = run(aws, *install, INSTALL="yes", SET_REGION="no")
    assert code and out.index("Running aws login") < out.index("--region"), out
    (home / "signed").unlink()
    code, out = run(aws, VERSION="1.40.0", SSO="sso_session")
    assert code and "Update to AWS CLI version 2" in out, out
    code, out = run(aws)
    assert code and out.index("aws login") < out.index("--region"), out
    code, out = run(aws, VERSION="2.31.9")
    assert code and "2.32.0 or later" in out, out
    (home / "region").write_text("configured")
    code, out = run(aws, WHY="unexpected hidden error")
    assert code and "could not export credentials" in out, out
    code, out = run(aws, ("Running aws login", ""), EXPECTED="failed")
    assert code and "Sign in with aws login in your own terminal" in out, out
    assert not (home / "signed").exists()
    for sso in ("none", "sso_session", "sso_start_url"):
        expected = "login" if sso == "none" else "sso login"
        version = "2.32.0" if sso == "none" else "2.31.9"
        (home / "region").write_text("configured")
        code, out = run(aws, SSO=sso, VERSION=version, WHY="Unable to locate credentials")
        assert code and "not configured" in out and f"with aws {expected}" in out, out
        code, out = run(aws, ("Go on?", "n"), SSO=sso, EXPECTED=expected, VERSION=version)
        assert code == 0 and "session expired" in out and "Nothing was changed" in out, out
        (home / "signed").unlink()
        (home / "region").unlink()
    code, out = run(aws, ("Go on?", "n"))
    assert code == 0 and "Running aws login" in out and "Nothing was changed" in out, out
    assert (home / "calls").read_text().splitlines().count("login") == 4
    print(lang, "passed")


with HTTPServer(("127.0.0.1", 0), Account) as server:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        for locale in ("en_US.UTF-8", "ja_JP.UTF-8"):
            with tempfile.TemporaryDirectory() as directory:
                check(Path(directory), f"http://127.0.0.1:{server.server_port}", locale)
    finally:
        server.shutdown()
