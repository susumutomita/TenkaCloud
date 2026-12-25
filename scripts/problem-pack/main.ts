#!/usr/bin/env bun
/**
 * The entry of `bun run pack`: the store of installed packs. Authors create and check a pack with
 * `tenkacloud pack init` and `tenkacloud pack validate`, which the executable has.
 */

import { runPackCli } from "./pack-cli.js";

const exitCode = runPackCli(process.argv.slice(2), (line) => {
  console.log(line);
});
process.exit(exitCode);
