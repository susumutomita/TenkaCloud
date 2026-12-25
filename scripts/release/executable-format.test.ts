import { expect, test } from "bun:test";
import { needsLoader } from "./executable-format";

function executable(...segments: number[]): Buffer {
  const bytes = Buffer.alloc(64 + segments.length * 56);
  bytes.write("\x7fELF\x02\x01", "latin1");
  bytes.writeBigUInt64LE(64n, 32);
  bytes.writeUInt16LE(56, 54);
  bytes.writeUInt16LE(segments.length, 56);
  segments.forEach((type, index) => {
    bytes.writeUInt32LE(type, 64 + index * 56);
  });
  return bytes;
}

test("only an executable that names an interpreter needs a loader", () => {
  const [load, dynamic, interpreter, header] = [1, 2, 3, 6];
  expect(needsLoader(executable(header, interpreter, load, dynamic))).toBe(true);
  // Both static forms: at any address, as on x64, and at a fixed one.
  expect(needsLoader(executable(load, dynamic))).toBe(false);
  expect(needsLoader(executable(load))).toBe(false);
});

test("anything but a 64-bit executable for Linux is refused", () => {
  for (const other of [Buffer.alloc(0), Buffer.from("\xcf\xfa\xed\xfe\x07\x00", "latin1")])
    expect(() => needsLoader(other)).toThrow("Not a 64-bit executable for Linux.");
});
