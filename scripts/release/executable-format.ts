const INTERPRETER = 3;

/**
 * Whether a 64-bit Linux executable starts only with the loader of a C library, which then has to
 * be at least as new as the one it was linked to. `ldd` cannot tell: for an executable without a
 * loader it succeeds or fails by processor.
 */
export function needsLoader(executable: Buffer): boolean {
  if (executable.subarray(0, 6).toString("latin1") !== "\x7fELF\x02\x01")
    throw new Error("Not a 64-bit executable for Linux.");
  const table = Number(executable.readBigUInt64LE(32));
  const size = executable.readUInt16LE(54);
  const count = executable.readUInt16LE(56);
  return Array.from({ length: count }, (_, entry) =>
    executable.readUInt32LE(table + entry * size),
  ).includes(INTERPRETER);
}
