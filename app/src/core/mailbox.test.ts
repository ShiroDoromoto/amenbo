import { describe, it, expect } from "vitest";
import { arrivalsToAnnounce } from "./mailbox";

// Which items are to be announced at all — unread or not looked at, and not announced by an earlier run — is
// core's judgment, tested there (`inbox_standing`). What is left here is not to announce one twice while the
// record of the first time is still being written.
describe("arrivalsToAnnounce — what core names, once per run", () => {
  it("announces everything core names when this run has announced nothing", () => {
    expect(arrivalsToAnnounce([10, 11], new Set())).toEqual([10, 11]);
  });

  it("leaves out what this run has announced, though core still names it", () => {
    expect(arrivalsToAnnounce([1, 2, 3], new Set([2]))).toEqual([1, 3]);
  });

  it("stays silent when everything named was announced already", () => {
    expect(arrivalsToAnnounce([1, 3], new Set([1, 3]))).toEqual([]);
  });

  it("is empty when core names nothing", () => {
    expect(arrivalsToAnnounce([], new Set([1, 2]))).toEqual([]);
  });
});
