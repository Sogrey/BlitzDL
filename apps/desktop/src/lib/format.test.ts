import { describe, expect, it } from "vitest";
import { fmtBytes, fmtEta, fmtSpeed, percent, statusKey } from "./format";

describe("fmtBytes", () => {
  it("formats sub-KiB values with the B unit", () => {
    expect(fmtBytes(0)).toBe("0 B");
    expect(fmtBytes(512)).toBe("512 B");
    expect(fmtBytes(1023)).toBe("1023 B");
  });

  it("formats with two decimals below 100", () => {
    expect(fmtBytes(1024)).toBe("1.00 KB");
    expect(fmtBytes(1024 * 1.5)).toBe("1.50 KB");
  });

  it("formats with no decimals from 100 up (fixed-width-ish)", () => {
    expect(fmtBytes(100 * 1024)).toBe("100 KB");
    expect(fmtBytes(999 * 1024)).toBe("999 KB");
  });

  it("walks up units", () => {
    expect(fmtBytes(1024 * 1024)).toBe("1.00 MB");
    expect(fmtBytes(1024 ** 3)).toBe("1.00 GB");
    expect(fmtBytes(1024 ** 4)).toBe("1.00 TB");
    // beyond TB stays at TB instead of overflowing the unit list
    // (1024 ≥ 100 → no decimals)
    expect(fmtBytes(1024 ** 5)).toBe("1024 TB");
  });

  it("returns a dash for non-finite input", () => {
    expect(fmtBytes(Number.NaN)).toBe("—");
    expect(fmtBytes(Number.POSITIVE_INFINITY)).toBe("—");
  });
});

describe("fmtSpeed", () => {
  it("formats positive speeds with a per-second suffix", () => {
    expect(fmtSpeed(1024)).toBe("1.00 KB/s");
    expect(fmtSpeed(2 * 1000 * 1000)).toBe("1.91 MB/s");
  });

  it("returns a dash for zero (nothing running)", () => {
    expect(fmtSpeed(0)).toBe("—");
  });
});

describe("fmtEta", () => {
  it("returns a dash without a speed, total, or when already done", () => {
    expect(fmtEta(0, 100, 0)).toBe("—"); // no speed
    expect(fmtEta(0, 0, 100)).toBe("—"); // no total (unknown size)
    expect(fmtEta(100, 100, 100)).toBe("—"); // finished
    expect(fmtEta(0, 1e16, 100)).toBe("—"); // unknown-size sentinel
  });

  it("formats seconds under a minute (ceil)", () => {
    expect(fmtEta(0, 1000, 300)).toBe("4s");
    expect(fmtEta(0, 1, 1000)).toBe("1s");
  });

  it("formats minutes+seconds below an hour (rounded)", () => {
    // 5m30s
    expect(fmtEta(0, 3300, 10)).toMatch(/^5m(29|30)s$/);
  });

  it("formats hours+minutes beyond an hour", () => {
    // 1h0m: 3600 bytes at 1 B/s
    expect(fmtEta(0, 3600, 1)).toBe("1h0m");
  });
});

describe("percent", () => {
  it("computes progress, clamped at 100", () => {
    expect(percent(0, 100)).toBe(0);
    expect(percent(25, 100)).toBe(25);
    expect(percent(100, 100)).toBe(100);
    expect(percent(200, 100)).toBe(100); // clamped
  });

  it("returns 0 without a total or for the unknown-size sentinel", () => {
    expect(percent(50, 0)).toBe(0);
    expect(percent(50, 1e16)).toBe(0);
  });
});

describe("statusKey", () => {
  it("maps every backend status to its i18n key", () => {
    expect(statusKey("queued")).toBe("status.queued");
    expect(statusKey("resolving")).toBe("status.resolving");
    expect(statusKey("downloading")).toBe("status.downloading");
    expect(statusKey("paused")).toBe("status.paused");
    expect(statusKey("verifying")).toBe("status.verifying");
    expect(statusKey("completed")).toBe("status.completed");
    expect(statusKey("failed")).toBe("status.failed");
  });

  it("returns null for unknown statuses so callers can show the raw value", () => {
    expect(statusKey("weird")).toBeNull();
    expect(statusKey("")).toBeNull();
  });
});
