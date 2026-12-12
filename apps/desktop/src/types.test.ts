import { describe, expect, it } from "vitest";
import { hasUnknownSize, isRunning, isTerminal } from "./types";

describe("hasUnknownSize", () => {
  it("flags the u64::MAX sentinel written by the engine", () => {
    expect(hasUnknownSize({ total: Number.MAX_SAFE_INTEGER + 1 })).toBe(true);
    // The Rust side sends u64::MAX = 18446744073709551615 (serialized as a
    // double 1.8446744073709552e19, above the 1e15 sentinel threshold).
    expect(hasUnknownSize({ total: 1.8446744073709552e19 })).toBe(true);
  });

  it("does not flag realistic file sizes", () => {
    expect(hasUnknownSize({ total: 0 })).toBe(false); // not resolved yet
    expect(hasUnknownSize({ total: 1024 })).toBe(false);
    expect(hasUnknownSize({ total: 2 ** 40 })).toBe(false); // 1 TiB
  });
});

describe("isTerminal", () => {
  it("paused / completed / failed are terminal", () => {
    expect(isTerminal("paused")).toBe(true);
    expect(isTerminal("completed")).toBe(true);
    expect(isTerminal("failed")).toBe(true);
  });

  it("queued / resolving / downloading / verifying keep the engine pump alive", () => {
    expect(isTerminal("queued")).toBe(false);
    expect(isTerminal("resolving")).toBe(false);
    expect(isTerminal("downloading")).toBe(false);
    expect(isTerminal("verifying")).toBe(false);
  });
});

describe("isRunning", () => {
  it("is the exact complement of isTerminal", () => {
    for (const s of [
      "queued",
      "resolving",
      "downloading",
      "verifying",
      "paused",
      "completed",
      "failed",
    ] as const) {
      expect(isRunning(s)).toBe(!isTerminal(s));
    }
  });
});
