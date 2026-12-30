import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";

// Without the package that holds the binary, the launcher says so. It has nothing else to run here.
const { status, stderr } = spawnSync(
  process.execPath,
  ["../../takumi-cli/npm/bin/takumi.js", "--version"],
  { encoding: "utf8" },
);

assert.match(stderr, /has no binary to run/);
assert.equal(status, 1);
