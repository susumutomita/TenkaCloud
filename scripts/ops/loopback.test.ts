import { expect, test } from "bun:test";
import { isLoopbackUrl } from "./loopback";

test("only http(s) URLs of this machine are loopback URLs", () => {
  for (const url of [
    "http://127.0.0.1:18081/verify",
    "http://localhost:8080",
    "https://localhost:8443/admin",
    "http://[::1]:9000",
  ])
    expect(isLoopbackUrl(url)).toBe(true);
  for (const url of [
    "http://evil.example.com/verify",
    "http://169.254.169.254/latest/meta-data",
    "https://10.0.0.5/verify",
    "ftp://localhost/x",
    "file:///etc/passwd",
    "not a url",
  ])
    expect(isLoopbackUrl(url)).toBe(false);
});
