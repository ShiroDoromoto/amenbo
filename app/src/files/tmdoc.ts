// The whole document's TextMate state, kept across edits.
//
// Colour needs the lines on screen. **The editing manners need more than that**: where a line's
// indentation belongs is decided by the line above it, which is above the viewport as often as not,
// and which bracket the caret answers to can be anywhere at all. So the rule stacks a painter would
// keep for a screenful are kept here for the document, and everything that reads tokens reads them
// from one place rather than tokenizing the file again per feature.
//
// **An edit forgets forward, never backward.** A line that changed may end in a different state, so
// its stack and every stack after it are dropped; everything above is untouched, which is what keeps
// a keystroke from costing the file (`AMB-T-3745` measured 1-2 ms per keystroke at the panel's read
// cap).
//
// **Catching up is done a slice at a time.** Asked about line 20,000 of a file whose states reach
// line 10, the tokens cannot be had without reading the 19,990 lines between, and read at once
// that was 13.2 s with the window held (a 1 MB TypeScript file, jumping to its end). So one task
// reads forward for `SLICE_MS` at most, a line it did not reach has no tokens yet — drawn
// uncoloured, read by the manners as all code, the same as a line past `TOKENIZE_CAP` — and the
// rest is read later, a slice per task, by whoever drives the document (`./highlight`).
//
// What a token IS, for the manners' purposes, is one of four things — VS Code decides it by running
// a single regular expression over the scope name, and so does this.

import { StateEffect, StateField, type Text } from "@codemirror/state";
import type { IGrammar, IToken, StateStack } from "@shikijs/vscode-textmate";

/**
 * The longest line that is tokenized.
 *
 * The cost of tokenizing a line climbs with the square of its length, and it is paid on the thread
 * that draws the window: one line of a million characters, which is what an SQL dump holds, stops
 * the window altogether. A line past this has no tokens: it is drawn uncoloured, the editing
 * manners read all of it as code, and the line under it starts from the state it started from.
 */
const TOKENIZE_CAP = 2_000;

/**
 * How long one task may spend reading down to the line it was asked about.
 *
 * Every reader in the task shares it — the painter, then the indent rule, then the bracket scan — so
 * a screenful of lines nobody has read yet costs one slice, not one per line asked about.
 */
const SLICE_MS = 20;

/**
 * How many lines a task reads before the clock is looked at.
 *
 * The first lines a grammar reads are slow ones: its patterns are compiled as they are first met.
 * Without a floor, a short file could run out of time inside its first few lines and be drawn
 * uncoloured for no reason but that.
 */
const SLICE_FLOOR = 32;

/**
 * Announcing that the lines owed have been read, so everything drawn from tokens is drawn again —
 * the colour, and the box around a bracket's partner.
 */
export const tokenized = StateEffect.define<null>();

/** What a run of characters is, as far as the editing manners care. */
export type TokenType = "comment" | "string" | "regex" | "other";

// VS Code's own test, verbatim in effect (`tokenization.ts`): a scope is one of the three named
// kinds if any dotted segment of it says so. `notIn: ["string"]` is answered with this and nothing
// more, and it is not decoration — over half the quote characters typed in a file are typed inside
// a string or a comment (`AMB-T-3745`).
const NAMED = /\b(comment|string|regex|regexp)\b/;

function typeOf(scopes: readonly string[]): TokenType {
  for (let i = scopes.length - 1; i >= 0; i--) {
    const named = NAMED.exec(scopes[i]);
    if (named !== null) return named[1] === "regexp" ? "regex" : (named[1] as TokenType);
  }
  return "other";
}

/**
 * One document's tokens, tokenized forward on demand — a slice at a time — and forgotten from the
 * first line an edit touched.
 */
export class TmDoc {
  // `stacks[n]` is the rule stack line n + 1 starts from, so index 0 is where the grammar begins.
  private stacks: StateStack[];
  // The last line asked for, kept because the callers ask about the same line several times in a
  // row — the painter, then the indent rule, then the bracket under the caret.
  private cachedLine = -1;
  private cached: IToken[] = [];
  // The furthest line asked about and not reached: what is still owed, and what `catchUp` reads to.
  private wanted = 0;
  // When this task's slice runs out, and how many lines it has read; null between tasks.
  private slice: { ends: number; read: number } | null = null;

  /** Called when a line was asked about and not reached, so somebody can arrange to read on. */
  onBehind: (() => void) | null = null;

  constructor(
    private readonly grammar: IGrammar,
    initial: StateStack,
    private readonly now: () => number = () => performance.now(),
  ) {
    this.stacks = [initial];
  }

  /** Forget the state of line `n` and everything after it. */
  forgetFrom(n: number): void {
    if (n < this.stacks.length) this.stacks.length = n;
    if (this.cachedLine >= n) this.cachedLine = -1;
  }

  /**
   * The tokens of line `n` (1-based), or null for a line not reached yet.
   *
   * The lines above it are read down from the last one held for as long as this task's slice lasts;
   * if that is not far enough, the line is owed and `onBehind` is told.
   */
  tokensAt(doc: Text, n: number): IToken[] | null {
    if (this.cachedLine === n) return this.cached;
    if (!this.reach(doc, n - 1)) {
      if (n > this.wanted) this.wanted = n;
      this.onBehind?.();
      return null;
    }
    this.cached = this.read(doc, n);
    this.cachedLine = n;
    return this.cached;
  }

  /** Whether a line was asked about that the states do not reach yet. */
  get behind(): boolean {
    return this.wanted > this.stacks.length;
  }

  /**
   * Read on towards the furthest line owed, for one slice. True when nothing is owed any more.
   *
   * The line count is held against `doc` as it is now: a line owed in a document that has since
   * lost it is owed no longer.
   */
  catchUp(doc: Text): boolean {
    this.wanted = Math.min(this.wanted, doc.lines);
    this.reach(doc, this.wanted - 1);
    return !this.behind;
  }

  /** Read down until line `n` has a state to end in, within this task's slice. True if it has. */
  private reach(doc: Text, n: number): boolean {
    if (this.stacks.length > n) return true;
    const slice = this.openSlice();
    for (let i = this.stacks.length; i <= n; i++) {
      if (slice.read >= SLICE_FLOOR && this.now() >= slice.ends) return false;
      this.read(doc, i);
      slice.read++;
    }
    return true;
  }

  // One slice per task: the first reader to need one opens it, and it closes once the task is over.
  private openSlice(): { ends: number; read: number } {
    if (this.slice === null) {
      const slice = { ends: this.now() + SLICE_MS, read: 0 };
      this.slice = slice;
      queueMicrotask(() => {
        if (this.slice === slice) this.slice = null;
      });
    }
    return this.slice;
  }

  /** Read line `n` from the state above it, keep the state it ends in, and return its tokens. */
  private read(doc: Text, n: number): IToken[] {
    const line = doc.line(n);
    const above = this.stacks[n - 1];
    if (line.length > TOKENIZE_CAP) {
      this.stacks[n] = above;
      return [];
    }
    const { tokens, ruleStack } = this.grammar.tokenizeLine(line.text, above);
    this.stacks[n] = ruleStack;
    return tokens;
  }

  /** What the character at `column` of line `n` is part of — code, on a line not reached yet. */
  typeAt(doc: Text, n: number, column: number): TokenType {
    for (const token of this.tokensAt(doc, n) ?? []) {
      if (column >= token.startIndex && column < token.endIndex) return typeOf(token.scopes);
    }
    return "other";
  }

  /**
   * Line `n` with every string, comment and regular expression blanked to spaces — or as written,
   * past `TOKENIZE_CAP` or on a line not reached yet, where none of them is known.
   *
   * This is the line an indentation rule is run against, because the rules are written to catch a
   * brace that opens a block and would otherwise catch one inside `"}}}"`. Blanking rather than
   * deleting keeps every other character where it was, so a pattern anchored to the start of the
   * line still means what it says.
   */
  bare(doc: Text, n: number): string {
    const text = doc.line(n).text;
    let out = "";
    let at = 0;
    for (const token of this.tokensAt(doc, n) ?? []) {
      if (token.startIndex > at) out += text.slice(at, token.startIndex);
      const run = text.slice(token.startIndex, token.endIndex);
      out += typeOf(token.scopes) === "other" ? run : " ".repeat(run.length);
      at = token.endIndex;
    }
    return out + text.slice(at);
  }
}

/**
 * Build the field that holds one editor's `TmDoc`.
 *
 * A field rather than a plugin because the manners are asked for from the state — an indent service
 * is handed an `IndentContext`, not a view — and one field per editor because the document it
 * follows is that editor's.
 */
export function tmDocField(grammar: IGrammar, initial: StateStack) {
  return StateField.define<TmDoc>({
    create: () => new TmDoc(grammar, initial),
    update(value, tr) {
      if (!tr.docChanged) return value;
      let first = Number.MAX_SAFE_INTEGER;
      tr.changes.iterChangedRanges((_fromA, _toA, fromB) => {
        first = Math.min(first, tr.state.doc.lineAt(fromB).number);
      });
      if (first !== Number.MAX_SAFE_INTEGER) value.forgetFrom(first);
      return value;
    },
  });
}

/** The field, once built — the handle every reader of tokens is given. */
export type TmField = ReturnType<typeof tmDocField>;
