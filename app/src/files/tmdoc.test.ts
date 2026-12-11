// The lines too long to tokenize: they come back with no tokens, the grammar never sees them, and
// the line under one is read as though it were not there.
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
