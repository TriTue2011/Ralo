"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { test } = require("node:test");

// Source guard only: Rust execution is checked by the existing UDP burst test.
test("control burst counter matches ControlSent.attempt's declared Rust type", () => {
  const read = (name) => fs.readFileSync(path.join(__dirname, "../src/calls", name), "utf8");
  const burst = read("udp.rs").match(/let mut ctrl_burst\s*=\s*None::<\(([^)]+)\)>/);
  const attempt = read("media.rs").match(/ControlSent\s*\{[^}]*\battempt:\s*(\w+)/);
  assert.ok(burst, "explicit control burst tuple must be found");
  assert.ok(attempt, "ControlSent.attempt declaration must be found");
  const counterType = burst[1].split(",").at(-1).trim();
  assert.equal(counterType, attempt[1], "n + 1 must have the event attempt type");
});
