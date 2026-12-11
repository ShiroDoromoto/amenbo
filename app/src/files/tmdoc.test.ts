// The lines too long to tokenize: they come back with no tokens, the grammar never sees them, and
// the line under one is read as though it were not there. And the lines too far down to read in
// one task: they have no tokens until a later task has read down to them.
import { Text } from "@codemirror/state";
import type { IGrammar } from "@shikijs/vscode-textmate";
import { describe, expect, it } from "vitest";

import { loadGrammar } from "./grammars";
import { TmDoc } from "./tmdoc";

/** A document's tokens, and every line the grammar was handed while they were read. */
async function read(lines: string[]) {
  const { grammar, initial } = await loadGrammar("rust");
  const seen: string[] = [];
  const watched = {
    tokenizeLine(text: string, stack: Parameters<IGrammar["tokenizeLine"]>[1]) {
      seen.push(text);
      return grammar.tokenizeLine(text, stack);
    },
  } as unknown as IGrammar;
  return { doc: Text.of(lines), tokens: new TmDoc(watched, initial), seen };
}

/** A line comment of exactly `length` characters. */
const comment = (length: number) => "// ".padEnd(length, "x");

describe("a line too long to tokenize", () => {
  it("is one past 2,000 characters, and not one of exactly that", async () => {
    const at = await read([comment(2_000)]);
    expect(at.tokens.typeAt(at.doc, 1, 3)).toBe("comment");

    const past = await read([comment(2_001)]);
    expect(past.tokens.tokensAt(past.doc, 1)).toEqual([]);
    expect(past.seen).toEqual([]);
  });

  it("hands the state it started from to the line under it", async () => {
    // Read, the long line would close the comment; passed over, the comment is still open.
    const inside = await read(["/* open", `*/ ${"x".repeat(2_000)}`, "still */ fn a() {}"]);
    expect(inside.tokens.typeAt(inside.doc, 3, 0)).toBe("comment");
    expect(inside.tokens.typeAt(inside.doc, 3, "still */ ".length)).toBe("other");

    // And the other way about: one that would open a comment opens nothing.
    const outside = await read(["fn a() {}", `/* ${"x".repeat(2_000)}`, "fn b() {}"]);
    expect(outside.tokens.typeAt(outside.doc, 3, 0)).toBe("other");
  });

  it("never reaches the grammar, read on the way down or asked for itself", async () => {
    const lines = ["fn a() {}", "x".repeat(2_001), "fn b() {}"];

    const down = await read(lines);
    down.tokens.tokensAt(down.doc, 3);
    expect(down.seen).toEqual([lines[0], lines[2]]);

    const itself = await read(lines);
    expect(itself.tokens.tokensAt(itself.doc, 2)).toEqual([]);
    expect(itself.seen).toEqual([lines[0]]);
  });
});

describe("a line further down than one task may read", () => {
  /** `count` lines of a TypeScript file, each about sixty characters — what the window was measured on. */
  const typescript = (count: number) =>
    Array.from({ length: count }, (_, i) => `const value${i} = "a string of text"; // and a comment ${i}`);

  /** A document whose clock moves one millisecond each time it is looked at. */
  async function slow(lines: string[]) {
    const { grammar, initial } = await loadGrammar("tsx");
    let clock = 0;
    const tokens = new TmDoc(grammar, initial, () => clock++);
    let told = 0;
    tokens.onBehind = () => told++;
    return { doc: Text.of(lines), tokens, told: () => told };
  }

  // Each task its own slice: the slice closes once the task is over.
  const nextTask = () => new Promise((resolve) => setTimeout(resolve, 0));

  it("is not read in the task that asked, and says so", async () => {
    const at = await slow(typescript(5_000));
    expect(at.tokens.tokensAt(at.doc, 5_000)).toBeNull();
    expect(at.told()).toBe(1);
    expect(at.tokens.behind).toBe(true);
  });

  it("reads as all code until it is reached", async () => {
    const at = await slow(typescript(5_000));
    const line = at.doc.line(5_000).text;
    expect(at.tokens.typeAt(at.doc, 5_000, line.indexOf("//"))).toBe("other");
    expect(at.tokens.bare(at.doc, 5_000)).toBe(line);
  });

  it("is reached a slice at a time, and then has its tokens", async () => {
    const at = await slow(typescript(5_000));
    at.tokens.tokensAt(at.doc, 5_000);
    let slices = 0;
    for (; !at.tokens.catchUp(at.doc); slices++) await nextTask();
    expect(slices).toBeGreaterThan(1);
    expect(at.tokens.behind).toBe(false);
    const line = at.doc.line(5_000).text;
    expect(at.tokens.typeAt(at.doc, 5_000, line.indexOf("//"))).toBe("comment");
  });

  it("shares one slice between every reader in a task", async () => {
    const at = await slow(typescript(5_000));
    expect(at.tokens.tokensAt(at.doc, 2_000)).toBeNull();
    // The slice is spent: a line a few below the last one read is not read in this task either.
    expect(at.tokens.tokensAt(at.doc, 100)).toBeNull();
    await nextTask();
    expect(at.tokens.tokensAt(at.doc, 100)).not.toBeNull();
  });

  it("is always read in a short file, however slow the first lines are", async () => {
    const at = await slow(typescript(30));
    expect(at.tokens.tokensAt(at.doc, 30)).not.toBeNull();
  });

  it("holds the window for well under 0.2 s at the end of 1 MB of TypeScript", async () => {
    const lines = typescript(17_000);
    expect(lines.join("\n").length).toBeGreaterThan(1_000_000);
    const { grammar, initial } = await loadGrammar("tsx");
    const doc = Text.of(lines);
    // The grammar's patterns are compiled as they are first met; that is paid once per window.
    new TmDoc(grammar, initial).tokensAt(doc, 1);
    await nextTask();

    const tokens = new TmDoc(grammar, initial);
    const started = performance.now();
    expect(tokens.tokensAt(doc, doc.lines)).toBeNull();
    expect(performance.now() - started).toBeLessThan(200);
  });
});
