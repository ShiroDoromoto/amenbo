// What `Intl` is being asked for, pinned in a few languages that disagree with English about it.
//
// The point of these is not to re-test the platform's tables — it is to show that the right formatter
// is being asked the right question: the largest unit that fits, the word a language has for the day
// after tomorrow, the separator that groups thousands. Get the question wrong and every language is
// wrong at once, silently, because nothing falls back and nothing is missing.
import { beforeEach, describe, expect, it, vi } from "vitest";

const snap = { language: null as string | null, dateLocale: null as string | null };
vi.mock("../snapshot", () => ({ getSnapshot: () => snap }));

import {
  dueLabel, exactLabel, formatDay, formatDayTime, formatNumber, formatTimeOfDay, listLabel, monthLabel, nextAtLabel, nextAtShort,
  weekdayLabels, whenLabel,
} from "./format";
import { tf, tn } from "./index";
import { de } from "./locales/de";

const NOW = new Date("2026-06-21T12:00:00Z").getTime();
const ago = (secs: number) => new Date(NOW - secs * 1000).toISOString();

beforeEach(() => {
  snap.language = null;
  snap.dateLocale = null;
});

describe("when a timeline row happened", () => {
  it("words a recent gap in the largest unit that fits", () => {
    expect(whenLabel(ago(5), "en-US", NOW)).toBe("now");
    expect(whenLabel(ago(60), "en-US", NOW)).toBe("1 minute ago");
    expect(whenLabel(ago(120), "en-US", NOW)).toBe("2 minutes ago");
    expect(whenLabel(ago(3600), "en-US", NOW)).toBe("1 hour ago");
    expect(whenLabel(ago(86_400 * 3), "en-US", NOW)).toBe("3 days ago");
    expect(whenLabel(ago(120), "ja-JP", NOW)).toMatch(/^2\s?分前$/);
  });

  // A row written a moment ago can carry a timestamp a hair ahead of this clock. "in -0 minutes"
  // would be the tell; the gap is floored at zero instead.
  it("does not run backwards on a timestamp from just ahead", () => {
    expect(whenLabel(new Date(NOW + 2000).toISOString(), "en-US", NOW)).toBe("now");
  });

  // "115 days ago" is not a date anyone can use. Past a week the day itself is shown instead.
  it("shows the day once the relative wording has stopped being one", () => {
    expect(whenLabel(ago(86_400 * 7), "en-US", NOW)).toBe(formatDay(new Date(NOW - 86_400_000 * 7), "en-US"));
    expect(whenLabel(ago(86_400 * 115), "en-US", NOW)).toBe(formatDay(new Date(NOW - 86_400_000 * 115), "en-US"));
  });

  // `Intl` throws a RangeError on a NaN, and one unreadable row must not take the screen with it.
  it("renders nothing for a timestamp it cannot read", () => {
    expect(whenLabel("not a timestamp", "en-US", NOW)).toBe("");
    expect(exactLabel("not a timestamp", "en-US")).toBe("");
  });

  // The rounding `whenLabel` does is exactly what the title has to give back, so it carries seconds.
  it("says the instant to the second, for the title", () => {
    const label = exactLabel("2026-06-21T12:00:00Z", "en-US");
    expect(label).toMatch(/\d{1,2}:\d{2}:\d{2}/);
    expect(label).toContain("2026");
  });
});

describe("the due chip", () => {
  // Local noon, so the day is the same one whatever timezone the test runs in.
  const today = new Date(2026, 5, 21, 12, 0, 0);

  const day = (d: string) => ({ kind: "day", day: d }) as const;
  // An instant at a local time, so the day it falls on is the same whatever timezone the test runs in.
  const at = (h: number, m: number, d = 21) => ({ kind: "at", at: new Date(2026, 5, d, h, m).toISOString() }) as const;

  it("counts whole calendar days, so tomorrow is the next date", () => {
    expect(dueLabel(day("2026-06-21"), "en-US", today)).toBe("today");
    expect(dueLabel(day("2026-06-22"), "en-US", today)).toBe("tomorrow");
    expect(dueLabel(day("2026-06-20"), "en-US", today)).toBe("yesterday");
    expect(dueLabel(day("2026-06-23"), "en-US", today)).toBe("in 2 days");
    expect(dueLabel(day("2026-06-18"), "en-US", today)).toBe("3 days ago");
  });

  // The reason the wording is not counted out by hand: several of the nineteen have a word here that
  // English does not, and writing "in 2 days" in every language would throw it away.
  it("takes the word a language has for the day after tomorrow", () => {
    expect(dueLabel(day("2026-06-23"), "ja-JP", today)).toBe("明後日");
    expect(dueLabel(day("2026-06-23"), "de-DE", today)).toBe("übermorgen");
  });

  // The chip colours an instant by the reader's day it falls on (`dueKind`); the wording has to cut the
  // same way, or a late time would read "tomorrow" under a chip coloured for today.
  it("words an instant by the reader's day it falls on, and adds its time", () => {
    expect(dueLabel(at(23, 0), "en-US", today)).toMatch(/^today 11:00\sPM$/);
    expect(dueLabel(at(9, 30, 22), "ja-JP", today)).toBe("明日 09:30");
  });

  it("renders nothing for a date it cannot read", () => {
    expect(dueLabel(day(""), "en-US", today)).toBe("");
  });
});

describe("a quantity", () => {
  it("is grouped the way the locale groups one", () => {
    expect(formatNumber(1_234_567, undefined, "en-US")).toBe("1,234,567");
    expect(formatNumber(1_234_567, undefined, "de-DE")).toBe("1.234.567");
    // Indian grouping does not break every three digits, which is the case a hand-written
    // "insert a comma every three" gets wrong.
    expect(formatNumber(1_234_567, undefined, "hi-IN")).toBe("12,34,567");
  });

  it("takes the locale's decimal separator", () => {
    const opts = { minimumFractionDigits: 1, maximumFractionDigits: 1 };
    expect(formatNumber(1.5, opts, "en-US")).toBe("1.5");
    expect(formatNumber(1.5, opts, "de-DE")).toBe("1,5");
  });

  // Every number a sentence interpolates is a quantity, so the one place they all pass through does
  // this — no caller has to remember to.
  it("is formatted on its way into a sentence", () => {
    // The words come from the language and the digits from the locale, and they are separate
    // answers — so the German number survives a sentence German has no translation for. The two
    // keys are taken out of the German dictionary to make that state, since the language is
    // translated in full.
    snap.language = "de";
    const held = { more: de.ui["cal.more"], tasks: de.ui["act.nTasks.other"] };
    delete de.ui["cal.more"];
    delete de.ui["act.nTasks.other"];
    try {
      expect(tf("cal.more", { n: 1234 })).toBe("+1.234 more");
      expect(tn("act.nTasks", 1234)).toBe("1.234 tasks");
    } finally {
      de.ui["cal.more"] = held.more;
      de.ui["act.nTasks.other"] = held.tasks;
    }
  });
});

describe("a date", () => {
  // Built from local parts, so the day under test is the day the formatter sees whatever timezone
  // this runs in.
  const at = new Date(2026, 5, 21, 15, 30, 0);

  it("is written in the locale's order", () => {
    expect(formatDay(at, "en-US")).toBe("6/21/2026");
    expect(formatDay(at, "ja-JP")).toBe("2026/6/21");
  });

  it("renders nothing when it cannot be read", () => {
    expect(formatDay(new Date("nope"), "en-US")).toBe("");
    expect(formatDayTime(new Date("nope"), "en-US")).toBe("");
  });

  it("carries the day and the time, and leaves out the year", () => {
    const written = formatDayTime(at, "en-US");
    expect(written).toMatch(/^6\/21, \d{2}:\d{2}/);
    expect(written).not.toContain("2026");
  });

  it("carries the time of day alone, hours and minutes", () => {
    expect(formatTimeOfDay(at, "ja-JP")).toBe("15:30");
    expect(formatTimeOfDay(new Date("nope"), "ja-JP")).toBe("");
  });
});

describe("when something next happens", () => {
  const now = new Date(2026, 11, 9, 10, 0);

  it("carries the time alone where it falls today", () => {
    expect(nextAtLabel(new Date(2026, 11, 9, 13, 32).toISOString(), "ja-JP", now)).toBe("13:32");
  });

  it("carries the day as well where it does not", () => {
    const later = new Date(2026, 11, 10, 9, 0);
    expect(nextAtLabel(later.toISOString(), "ja-JP", now)).toBe(formatDayTime(later, "ja-JP"));
    expect(nextAtLabel(later.toISOString(), "ja-JP", now)).toContain("09:00");
    expect(nextAtLabel(later.toISOString(), "ja-JP", now)).not.toBe("09:00");
  });

  it("renders nothing for what is not a timestamp", () => {
    expect(nextAtLabel("nope", "ja-JP", now)).toBe("");
  });
});

// What fits beside a row's name: the time where it is today, the day alone where it is not.
describe("when something next happens, cut to fit beside a name", () => {
  const now = new Date(2026, 11, 9, 10, 0);

  it("carries the time alone where it falls today", () => {
    expect(nextAtShort(new Date(2026, 11, 9, 13, 32).toISOString(), "ja-JP", now)).toBe("13:32");
  });

  it("carries the day alone where it does not", () => {
    expect(nextAtShort(new Date(2026, 11, 10, 9, 0).toISOString(), "ja-JP", now)).toBe("12/10");
  });

  it("renders nothing for what is not a timestamp", () => {
    expect(nextAtShort("nope", "ja-JP", now)).toBe("");
  });
});

describe("the calendar's headings", () => {
  it("name the month the way the language names it", () => {
    expect(monthLabel(2026, 5, "ja-JP")).toBe("2026年6月");
    expect(monthLabel(2026, 5, "en-US")).toBe("June 2026");
    expect(monthLabel(2026, 5, "de-DE")).toBe("Juni 2026");
  });

  it("walk the week from Sunday, and rotate by weekStart", () => {
    expect(weekdayLabels(0, "ja-JP")).toEqual(["日", "月", "火", "水", "木", "金", "土"]);
    expect(weekdayLabels(1, "ja-JP")).toEqual(["月", "火", "水", "木", "金", "土", "日"]);
    expect(weekdayLabels(0, "en-US")[0]).toBe("Sun");
  });
});

// The whole reason `dateLocale()` is the default parameter and not `currentLang()`: the setting is
// there for the reader whose dates are shaped unlike their language's, and it has to reach the
// formatters or it reaches nothing.
describe("the locale the formatters default to", () => {
  it("is config.date_locale when it is set", () => {
    snap.language = "ja";
    snap.dateLocale = "en-US";
    expect(formatDay(new Date(2026, 5, 21, 12, 0, 0))).toBe("6/21/2026");
  });

  it("is the language's own when it is not", () => {
    snap.language = "ja";
    expect(monthLabel(2026, 5)).toBe("2026年6月");
  });
});

// A list is joined by a rule of the language, not by a separator kept in nineteen dictionaries: the
// word between the last two items is "and" in English, nothing at all in Japanese, and each language
// puts its own commas in (`AMB-T-4676`).
describe("names run together as a list", () => {
  it("takes the language, not the date locale", () => {
    snap.language = "ja";
    snap.dateLocale = "en-US";
    expect(listLabel(["Gemini CLI", "OpenCode"])).toBe("Gemini CLI、OpenCode");
  });

  it("puts the language's own word between the last two", () => {
    expect(listLabel(["Gemini CLI", "OpenCode"], "en")).toBe("Gemini CLI and OpenCode");
    expect(listLabel(["Gemini CLI", "OpenCode"], "de")).toBe("Gemini CLI und OpenCode");
    expect(listLabel(["Gemini CLI", "OpenCode", "Cursor"], "en"))
      .toBe("Gemini CLI, OpenCode, and Cursor");
  });

  it("writes one name as the name", () => {
    expect(listLabel(["Gemini CLI"], "en")).toBe("Gemini CLI");
  });
});
