// The only surroundings a Battle plugin gets. Whatever a reviewed plugin does not use throws,
// because a silently different answer would change a match.
export default (native) => {
  const unsupported = (name) => () => {
    throw new Error(`${name} is not available to a Battle plugin.`);
  };
  const define = (target, members) => {
    for (const [name, value] of Object.entries(members))
      Object.defineProperty(target, name, { value, writable: true, configurable: true });
  };
  const refuse = (target, label, names) =>
    define(target, Object.fromEntries(names.map((name) => [name, unsupported(label + name)])));

  class Buffer extends Uint8Array {
    constructor(...source) {
      if (typeof source[0] === "string") unsupported("new Buffer(string)")();
      super(...source);
    }
    static alloc(size, ...fill) {
      if (!Number.isSafeInteger(size) || size < 0 || fill.length > 0)
        unsupported("Buffer.alloc with these arguments")();
      return new Buffer(size);
    }
    toString(encoding, ...range) {
      if (encoding !== "hex" || range.length > 0)
        unsupported('Buffer.toString other than toString("hex")')();
      return Array.from(this, (byte) => byte.toString(16).padStart(2, "0")).join("");
    }
    toJSON() {
      return { type: "Buffer", data: Array.from(this) };
    }
  }
  refuse(Buffer, "Buffer.", "allocUnsafe byteLength compare concat from isBuffer of".split(" "));
  refuse(
    Buffer.prototype,
    "Buffer.",
    "compare copy equals fill includes indexOf lastIndexOf slice toLocaleString write".split(" "),
  );

  // Node encodes strings as UTF-8 with U+FFFD in place of a lone surrogate.
  const input = (value, encoding) => {
    if (encoding !== undefined && encoding !== "utf8") unsupported(`Encoding ${encoding}`)();
    if (typeof value !== "string") unsupported("A hash input other than text")();
    return value.toWellFormed();
  };
  class Hash {
    #key;
    #chunks = [];
    constructor(algorithm, key) {
      if (algorithm !== "sha256") unsupported(`Hash algorithm ${algorithm}`)();
      this.#key = key;
    }
    update(value, encoding) {
      if (!this.#chunks) throw new Error("Digest already called");
      this.#chunks.push(input(value, encoding));
      return this;
    }
    digest(encoding) {
      if (!this.#chunks) throw new Error("Digest already called");
      if (encoding !== undefined && encoding !== "hex") unsupported(`Encoding ${encoding}`)();
      const hash = native.sha256(this.#chunks, this.#key, encoding === "hex");
      this.#chunks = undefined;
      return encoding ? hash : new Buffer(hash.buffer);
    }
  }
  const crypto = {};
  define(crypto, {
    createHash(algorithm, options) {
      if (options !== undefined) unsupported("createHash options")();
      return new Hash(algorithm);
    },
    createHmac(algorithm, key, options) {
      if (options !== undefined) unsupported("createHmac options")();
      return new Hash(algorithm, input(key));
    },
  });
  refuse(
    crypto,
    "node:crypto ",
    (
      "createCipheriv createDecipheriv createDiffieHellman createECDH createPrivateKey " +
      "createPublicKey createSecretKey createSign createVerify generateKeyPairSync getRandomValues " +
      "hash hkdfSync pbkdf2Sync privateDecrypt publicEncrypt randomBytes randomFillSync randomInt " +
      "randomUUID scryptSync sign subtle timingSafeEqual verify webcrypto"
    ).split(" "),
  );
  const require = (name) => {
    if (name === "node:crypto" || name === "crypto") return crypto;
    throw new Error(`Unsupported local coordination import: ${name}`);
  };

  // JSON-like values only; a state or an operation holds nothing else.
  const clone = (value, seen) => {
    if (typeof value === "function" || typeof value === "symbol")
      unsupported("structuredClone of a function or a symbol")();
    if (typeof value !== "object" || value === null) return value;
    if (seen.has(value)) return seen.get(value);
    const prototype = Object.getPrototypeOf(value);
    if (!Array.isArray(value) && prototype !== Object.prototype && prototype !== null)
      unsupported("structuredClone of a class instance")();
    const copy = Array.isArray(value) ? new Array(value.length) : {};
    seen.set(value, copy);
    for (const key of Object.keys(value))
      Object.defineProperty(copy, key, {
        value: clone(value[key], seen),
        writable: true,
        enumerable: true,
        configurable: true,
      });
    return copy;
  };
  define(globalThis, {
    Buffer,
    structuredClone(value, options) {
      if (options !== undefined) unsupported("structuredClone options")();
      return clone(value, new Map());
    },
  });
  define(String.prototype, {
    // The engine alone would compare code units.
    localeCompare(that, ...locale) {
      if (locale.length > 0) unsupported("localeCompare with a locale")();
      return native.compare(String(this).toWellFormed(), String(that).toWellFormed());
    },
  });
  for (const type of [Array, BigInt, Date, Number, Object])
    refuse(type.prototype, `${type.name}.`, ["toLocaleString"]);
  refuse(Date.prototype, "Date.", ["toLocaleDateString", "toLocaleTimeString"]);

  return (factory) => {
    const module = { exports: {} };
    factory.call(module.exports, module.exports, require, module);
    const plugin = module.exports.default;
    if (
      !plugin ||
      [plugin.initialState, plugin.validateOp, plugin.applyOp, plugin.projectForTeam].some(
        (hook) => typeof hook !== "function",
      )
    )
      throw new Error("Invalid coordination plugin.");
    const version = plugin.stateSchemaVersion ?? 1;
    const migrates = typeof plugin.migrateState === "function";
    if (!Number.isSafeInteger(version) || version < 1 || (version > 1 && !migrates))
      throw new Error("Invalid coordination schema contract.");
    return {
      version,
      ticks: Boolean(plugin.tickOnRequest && plugin.tick),
      migrates,
      initialState: (context) => plugin.initialState(context),
      tick: (state, elapsedMs, timing) => plugin.tick(state, elapsedMs, timing),
      dispatch(state, teamId, op) {
        const verdict = plugin.validateOp(state, teamId, op);
        if (verdict.ok) return { state: plugin.applyOp(state, teamId, op) };
        if (verdict.error && typeof verdict.error !== "string")
          throw new Error("Invalid coordination rejection.");
        return { rejection: verdict.error || "" };
      },
      projectForTeam: (state, teamId) => plugin.projectForTeam(state, teamId),
      teamScores: (state) => plugin.teamScores?.(state) ?? undefined,
      migrateState: (state, fromVersion) => plugin.migrateState(state, fromVersion),
    };
  };
};
