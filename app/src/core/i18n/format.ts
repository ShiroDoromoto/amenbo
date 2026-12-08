// Dates, times, numbers and the joining of a list — written by `Intl`, never by hand.
//
// A date's shape, a relative time's wording, a number's separators and the word between the last two
// items of a list are per-locale rules, and the platform already carries all of them. Writing them
// here would mean carrying nineteen sets: nineteen month orders, nineteen ways to say "3 days ago",
// nineteen grouping separators, nineteen ways to say "A and B". So nothing in this file spells any of
// that out — it picks the formatter and hands over the value.
//
// The locale is `dateLocale()`, the one tag the app already resolves: `config.date_locale` when it is
// set, else the one that goes with the language. It is passed as a parameter with that default so a
// test can pin it, and so a caller that already knows the locale does not resolve it twice. The one
// exception is `listLabel`, which takes the language: what it joins are words inside a sentence, and
// a sentence is written in the language the reader chose rather than in the locale their dates are.
//
// Formatters are cached because constructing one is the expensive half — these run inside render, one
// call per row — while selecting from a built one is cheap.
import type { ScheduleDto } from "../../bindings/bindings";
import { currentLang, dateLocale, type Lang } from "./lang";

/** Built once per (locale, shape). The key is the locale plus the options it was asked for. */
const dateTimeFormats = new Map<string, Intl.DateTimeFormat>();
const numberFormats = new Map<string, Intl.NumberFormat>();
const relativeFormats = new Map<string, Intl.RelativeTimeFormat>();
const listFormats = new Map<string, Intl.ListFormat>();

function dateTimeFormat(locale: string, options: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  const key = `${locale}|${JSON.stringify(options)}`;
  let f = dateTimeFormats.get(key);
  if (!f) {
    f = new Intl.DateTimeFormat(locale, options);
    dateTimeFormats.set(key, f);
  }
  return f;
}

/**
 * How this locale writes a quantity: which separator groups the thousands, and which one opens the
 * decimals. `1,234.5` in English is `1.234,5` in German and `1 234,5` in French, and Indian grouping
 * breaks at a different place again (`12,34,567`).
 *
 * Only for numbers a reader reads *as* a quantity. An id, a year and a step number are not: grouping
 * would put a separator through the middle of one.
 */
export function formatNumber(
  n: number,
  options?: Intl.NumberFormatOptions,
  locale: string = dateLocale(),
): string {
  const key = `${locale}|${options ? JSON.stringify(options) : ""}`;
  let f = numberFormats.get(key);
  if (!f) {
    f = new Intl.NumberFormat(locale, options);
    numberFormats.set(key, f);
  }
  return f.format(n);
}

/**
 * A relative time in words: `-3` days is "3 days ago", `1` day is "tomorrow".
 *
 * `numeric: "auto"` is what asks for the word where the language has one — English stops at
 * yesterday/today/tomorrow, while Japanese, German, Russian and Polish all carry a word for the day
 * after tomorrow as well. Counting the days out instead would throw those away.
 */
function relative(value: number, unit: Intl.RelativeTimeFormatUnit, locale: string): string {
  let f = relativeFormats.get(locale);
  if (!f) {
    f = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
    relativeFormats.set(locale, f);
  }
  return f.format(value, unit);
}

/**
 * The same wording from an age rather than an instant — what a backend reports when the fact it holds is
 * "this copy is that many seconds old", with no timestamp to hand.
 *
 * The unit is the largest one the gap fills, and anything shorter than a minute is "just now": the question
 * these answer is roughly how stale, not how many seconds.
 */
export function agoSecondsLabel(seconds: number, locale: string = dateLocale()): string {
  if (!Number.isFinite(seconds)) return "";
  const secs = Math.max(0, Math.floor(seconds));
  if (secs < 60) return relative(0, "second", locale);
  if (secs < 3600) return relative(-Math.floor(secs / 60), "minute", locale);
  if (secs < 86_400) return relative(-Math.floor(secs / 3600), "hour", locale);
  return relative(-Math.floor(secs / 86_400), "day", locale);
}

/**
 * Past this, "N days ago" has stopped being a date. A reader can turn "2 days ago" into a day in their
 * head; nobody turns "115 days ago" into one, so beyond a week the day itself is shown instead.
 */
const RELATIVE_UNTIL_SECONDS = 7 * 86_400;

/**
 * When something happened, for a timeline row: relative while that still reads as a time, the calendar
 * day once it does not. The unit under the threshold is the largest one the gap fills, so a reader gets
 * "2 hours ago" rather than a count of minutes.
 *
 * An unparseable timestamp renders as nothing: `Intl` throws on a `NaN`, and a broken row must not take
 * the screen down with it.
 *
 * `agoSecondsLabel` keeps the plain relative wording, because the other thing it answers ("this copy is
 * that many seconds old") never wants a day.
 */
export function whenLabel(at: string, locale: string = dateLocale(), now: number = Date.now()): string {
  const ms = new Date(at).getTime();
  if (!Number.isFinite(ms)) return "";
  const secs = (now - ms) / 1000;
  if (secs >= RELATIVE_UNTIL_SECONDS) return formatDay(new Date(ms), locale);
  return agoSecondsLabel(secs, locale);
}

/**
 * The instant itself, down to the second — what `whenLabel` rounds away. The CLI prints a comment's
 * timestamp outright, so the GUI carries it too, on the `title` of the row's when.
 */
export function exactLabel(at: string, locale: string = dateLocale()): string {
  const d = new Date(at);
  if (!Number.isFinite(d.getTime())) return "";
  return dateTimeFormat(locale, {
    year: "numeric", month: "numeric", day: "numeric",
    hour: "2-digit", minute: "2-digit", second: "2-digit",
  }).format(d);
}

/**
 * The due chip's wording. Days are counted in whole calendar days from today, so "tomorrow" means the
 * next date rather than 24 hours from now — which is what a due date means to the person who set it. A
 * due at an instant is counted on the reader's day it falls on, and its local time follows the day.
 */
export function dueLabel(due: ScheduleDto, locale: string = dateLocale(), today: Date = new Date()): string {
  // Read on the same day `dueKind` colours the chip by, so the two never disagree about which day this is.
  const at = due.kind === "day" ? new Date(`${due.day}T00:00:00`) : new Date(due.at);
  const day = new Date(at.getFullYear(), at.getMonth(), at.getDate());
  const start = new Date(today.getFullYear(), today.getMonth(), today.getDate());
  const diff = Math.round((day.getTime() - start.getTime()) / 86_400_000);
  if (!Number.isFinite(diff)) return "";
  const rel = relative(diff, "day", locale);
  if (due.kind === "day") return rel;
  return `${rel} ${dateTimeFormat(locale, { hour: "2-digit", minute: "2-digit" }).format(at)}`;
}

/** A calendar date — the day a decision was settled on, and anything else dated to the day. */
export function formatDay(at: Date, locale: string = dateLocale()): string {
  if (!Number.isFinite(at.getTime())) return "";
  return dateTimeFormat(locale, { year: "numeric", month: "numeric", day: "numeric" }).format(at);
}

/** A day and a time, without the year — for a timestamp inside the span a reader is looking at. */
export function formatDayTime(at: Date, locale: string = dateLocale()): string {
  if (!Number.isFinite(at.getTime())) return "";
  return dateTimeFormat(locale, {
    month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit",
  }).format(at);
}

/** A time of day, hours and minutes on the reader's clock — for something that happened today or so. */
export function formatTimeOfDay(at: Date, locale: string = dateLocale()): string {
  if (!Number.isFinite(at.getTime())) return "";
  return dateTimeFormat(locale, { hour: "2-digit", minute: "2-digit" }).format(at);
}

/** Whether two instants fall on the same day, on this machine's clock. */
function sameDay(a: Date, b: Date): boolean {
  return a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();
}

/**
 * When something next happens, on the reader's clock: the time alone where it falls today, the day and
 * the time otherwise — so "09:00" is never read as today's when it is tomorrow's.
 */
export function nextAtLabel(at: string, locale: string = dateLocale(), now: Date = new Date()): string {
  const d = new Date(at);
  if (!Number.isFinite(d.getTime())) return "";
  return sameDay(d, now) ? formatTimeOfDay(d, locale) : formatDayTime(d, locale);
}

/**
 * {@link nextAtLabel} cut to fit beside a name: the time alone where it falls today, the day alone
 * otherwise. The day and the time together are wider than the space a row leaves beside its name, so
 * whoever shows this one shows {@link nextAtLabel} where there is room for it (a tooltip, say).
 */
export function nextAtShort(at: string, locale: string = dateLocale(), now: Date = new Date()): string {
  const d = new Date(at);
  if (!Number.isFinite(d.getTime())) return "";
  return sameDay(d, now)
    ? formatTimeOfDay(d, locale)
    : dateTimeFormat(locale, { month: "numeric", day: "numeric" }).format(d);
}

/** The calendar's month heading (month is 0..11, as in `getMonth`). */
export function monthLabel(year: number, month: number, locale: string = dateLocale()): string {
  return dateTimeFormat(locale, { year: "numeric", month: "long", timeZone: "UTC" })
    .format(new Date(Date.UTC(year, month, 1)));
}

/** A Sunday, so that formatting seven days from it walks a week in order. */
const WEEK_ANCHOR_SUNDAY = Date.UTC(2024, 0, 7);

/**
 * The calendar's weekday headings, in the locale's own abbreviations (`weekStart=0` starts the week
 * on Sunday). Formatted off a week that starts on a Sunday rather than named — the abbreviation is
 * two letters in some languages and three in others, and one character in Japanese and Chinese.
 */
export function weekdayLabels(weekStart = 0, locale: string = dateLocale()): string[] {
  const f = dateTimeFormat(locale, { weekday: "short", timeZone: "UTC" });
  const week = Array.from({ length: 7 }, (_, i) => f.format(new Date(WEEK_ANCHOR_SUNDAY + i * 86_400_000)));
  return [...week.slice(weekStart), ...week.slice(0, weekStart)];
}

/**
 * The names run together as this language runs a list together: "A and B" in English, "A、B" in
 * Japanese, "A und B" in German — and one name on its own, which every language writes the same way.
 *
 * It exists so a sentence that names a varying number of things needs one dictionary entry rather
 * than one per length: the template holds the sentence and this holds the joining, which is the half
 * that is a rule of the language rather than a thing to say (`AMB-T-4676`).
 */
export function listLabel(items: string[], lang: Lang = currentLang()): string {
  let f = listFormats.get(lang);
  if (!f) {
    f = new Intl.ListFormat(lang, { style: "long", type: "conjunction" });
    listFormats.set(lang, f);
  }
  return f.format(items);
}
