//! Ordering by fractional index: keys that fall between other keys.
//!
//! Positions are string keys rather than array indices, and a key can always be generated *between* two
//! others, so **moving one element is complete in itself** — no other element has to be updated.
//!
//! A key is a head, an integer and a fraction, all over `a`..`z`, chosen so that lexicographic (byte)
//! order on the string is the sort order:
//!
//! - **head** — one letter giving how many digits the integer has: `n`..`z` are positive integers of 1 to
//!   13 digits, `m`..`a` negative ones of 1 to 13 digits (`m` one digit, `a` thirteen).
//! - **integer** — that many base-26 digits. Appending adds 1 to the last key's integer, and prepending
//!   takes 1 from the first's, so the ends never grow the key.
//! - **fraction** — base-26 digits after the integer, written only when a key goes between two others
//!   that leave no integer free. It never ends in `a`, the zero digit: a key ending in `a` would have no
//!   key between it and the same key without that `a`.
//!
//! The first key of an empty set is `na`, the integer zero.
//!
//! Keys written in the scheme before this one are kept by [`legacy`] for the migrations that wrote them.

pub mod legacy;

use crate::error::{Error, Result};

/// The zero digit, and the smallest.
const ZERO: u8 = b'a';
/// The largest digit.
const LAST: u8 = b'z';
/// The number of digits.
const BASE: u8 = 26;

/// The first key of an empty set: the integer zero, with no fraction.
const FIRST: &str = "na";

/// How many integer digits follow this head, or `None` when it is not a head.
fn integer_len(head: u8) -> Option<usize> {
    match head {
        b'n'..=b'z' => Some((head - b'n') as usize + 1),
        b'a'..=b'm' => Some((b'n' - head) as usize),
        _ => None,
    }
}

/// A key in this scheme, split into its integer (head included) and its fraction.
struct Parts<'a> {
    integer: &'a [u8],
    fraction: &'a [u8],
}

/// Split `key` into its integer and fraction, or `None` when it is not a key in this scheme: a letter
/// outside `a`..`z`, fewer integer digits than its head says, or a fraction ending in `a`.
fn parse(key: &str) -> Option<Parts<'_>> {
    let bytes = key.as_bytes();
    if !bytes.iter().all(u8::is_ascii_lowercase) {
        return None;
    }
    let len = integer_len(*bytes.first()?)? + 1;
    if bytes.len() < len {
        return None;
    }
    let (integer, fraction) = bytes.split_at(len);
    if fraction.last() == Some(&ZERO) {
        return None;
    }
    Some(Parts { integer, fraction })
}

/// The integer one above `integer`, or `None` past the largest (`z` and thirteen `z`s).
fn increment(integer: &[u8]) -> Option<Vec<u8>> {
    let mut out = integer.to_vec();
    for d in out[1..].iter_mut().rev() {
        if *d < LAST {
            *d += 1;
            return Some(out);
        }
        *d = ZERO;
    }
    // Every digit carried: the next head up, at the smallest integer of its length.
    let head = out[0];
    if head == LAST {
        return None;
    }
    let head = head + 1;
    let mut out = vec![head];
    out.resize(integer_len(head)? + 1, ZERO);
    Some(out)
}

/// The integer one below `integer`, or `None` below the smallest (`a` and thirteen `a`s).
fn decrement(integer: &[u8]) -> Option<Vec<u8>> {
    let mut out = integer.to_vec();
    for d in out[1..].iter_mut().rev() {
        if *d > ZERO {
            *d -= 1;
            return Some(out);
        }
        *d = LAST;
    }
    // Every digit borrowed: the next head down, at the largest integer of its length.
    let head = out[0];
    if head == ZERO {
        return None;
    }
    let head = head - 1;
    let mut out = vec![head];
    out.resize(integer_len(head)? + 1, LAST);
    Some(out)
}

/// A fraction strictly between `lo` and `hi` (`None`: no upper bound), not ending in `a`. Both are read as
/// digits after the point, so a missing digit is `a`.
fn midpoint(lo: &[u8], hi: Option<&[u8]>) -> Vec<u8> {
    if let Some(hi) = hi {
        // Keep the digits the two share, and open the gap after them.
        let n = hi
            .iter()
            .enumerate()
            .take_while(|&(i, &h)| lo.get(i).copied().unwrap_or(ZERO) == h)
            .count();
        if n > 0 {
            let mut out = hi[..n].to_vec();
            out.extend(midpoint(lo.get(n..).unwrap_or(&[]), Some(&hi[n..])));
            return out;
        }
    }
    let lo_digit = lo.first().map_or(0, |d| d - ZERO);
    let hi_digit = hi.and_then(|h| h.first()).map_or(BASE, |d| d - ZERO);
    if hi_digit - lo_digit > 1 {
        return vec![ZERO + (lo_digit + hi_digit).div_ceil(2)];
    }
    // The first digits are adjacent.
    match hi {
        // hi goes on past its first digit, so that digit alone is below hi and above lo.
        Some(h) if h.len() > 1 => h[..1].to_vec(),
        // Follow lo, and open the gap after its first digit with no upper bound.
        _ => {
            let mut out = vec![ZERO + lo_digit];
            out.extend(midpoint(lo.get(1..).unwrap_or(&[]), None));
            out
        }
    }
}

/// The key in this scheme between two keys in it.
fn between(lo: Option<Parts<'_>>, hi: Option<Parts<'_>>) -> Option<Vec<u8>> {
    match (lo, hi) {
        (None, None) => Some(FIRST.as_bytes().to_vec()),
        (None, Some(hi)) => match decrement(hi.integer) {
            Some(integer) => Some(integer),
            // Already the smallest integer: only a fraction below hi's is left.
            None if hi.fraction.is_empty() => None,
            None => Some([hi.integer, midpoint(&[], Some(hi.fraction)).as_slice()].concat()),
        },
        (Some(lo), None) => match increment(lo.integer) {
            Some(integer) => Some(integer),
            // Already the largest integer: only a fraction above lo's is left.
            None => Some([lo.integer, midpoint(lo.fraction, None).as_slice()].concat()),
        },
        (Some(lo), Some(hi)) => {
            if lo.integer == hi.integer {
                return Some(
                    [
                        lo.integer,
                        midpoint(lo.fraction, Some(hi.fraction)).as_slice(),
                    ]
                    .concat(),
                );
            }
            match increment(lo.integer) {
                Some(integer)
                    if integer.as_slice() < [hi.integer, hi.fraction].concat().as_slice() =>
                {
                    Some(integer)
                }
                _ => Some([lo.integer, midpoint(lo.fraction, None).as_slice()].concat()),
            }
        }
    }
}

/// Return a new key strictly between `lo` and `hi` (`lo < result < hi`).
///
/// - `lo = None` — before the first element
/// - `hi = None` — after the last element
/// - both `None` — the first key in an empty set
///
/// A bound written in the scheme before this one is placed by the midpoint of the two whole strings
/// instead, read as fractions; [`legacy`] is not called. The store's keys are rewritten in this scheme at
/// v167 (`store_engine::migrate`), so such a bound is one that reached a row some other way. Either way the
/// result is checked against both bounds, and when no key fits strictly between them (`lo >= hi`, or
/// `hi` with no key below it such as `"a"`) this is an error: it never returns a key equal to a bound.
pub fn key_between(lo: Option<&str>, hi: Option<&str>) -> Result<String> {
    let none_fits = || {
        Error::invalid(format!(
            "no order key fits between {} and {}",
            lo.map_or("the start".to_string(), |k| format!("'{k}'")),
            hi.map_or("the end".to_string(), |k| format!("'{k}'")),
        ))
    };
    if let (Some(l), Some(h)) = (lo, hi) {
        if l >= h {
            return Err(none_fits());
        }
    }

    let lo_parts = lo.map(parse);
    let hi_parts = hi.map(parse);
    let key = if lo_parts.as_ref().is_some_and(Option::is_none)
        || hi_parts.as_ref().is_some_and(Option::is_none)
    {
        // A bound in the earlier scheme: take the midpoint of the whole strings, read as fractions. The
        // digits are `a`..`z` only.
        let lowercase =
            |k: Option<&str>| k.is_none_or(|k| k.bytes().all(|b| b.is_ascii_lowercase()));
        if !lowercase(lo) || !lowercase(hi) {
            return Err(none_fits());
        }
        let bytes = midpoint(lo.unwrap_or("").as_bytes(), hi.map(str::as_bytes));
        String::from_utf8(bytes).expect("order keys are a..z")
    } else {
        let bytes = between(lo_parts.flatten(), hi_parts.flatten()).ok_or_else(none_fits)?;
        String::from_utf8(bytes).expect("order keys are a..z")
    };

    if key.is_empty()
        || lo.is_some_and(|l| key.as_str() <= l)
        || hi.is_some_and(|h| key.as_str() >= h)
    {
        return Err(none_fits());
    }
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_between(lo: Option<&str>, hi: Option<&str>) -> String {
        let k = key_between(lo, hi).unwrap_or_else(|e| panic!("{lo:?}..{hi:?}: {e}"));
        if let Some(l) = lo {
            assert!(k.as_str() > l, "{k:?} must be greater than {l:?}");
        }
        if let Some(h) = hi {
            assert!(k.as_str() < h, "{k:?} must be less than {h:?}");
        }
        assert!(
            parse(&k).is_some()
                || lo.is_some_and(|l| parse(l).is_none())
                || hi.is_some_and(|h| parse(h).is_none())
        );
        k
    }

    #[test]
    fn first_key_is_integer_zero() {
        assert_eq!(assert_between(None, None), "na");
    }

    #[test]
    fn append_and_prepend_step_the_integer() {
        assert_eq!(assert_between(Some("na"), None), "nb");
        assert_eq!(assert_between(None, Some("na")), "mz");
        assert_eq!(assert_between(Some("nz"), None), "oaa");
        assert_eq!(assert_between(None, Some("oaa")), "nz");
        assert_eq!(assert_between(Some("mz"), None), "na");
        assert_eq!(assert_between(None, Some("ma")), "lzz");
        assert_eq!(assert_between(Some("lzz"), None), "ma");
    }

    #[test]
    fn between_adjacent_integers_uses_the_fraction() {
        assert_eq!(assert_between(Some("na"), Some("nb")), "nan");
        assert_eq!(assert_between(Some("na"), Some("nc")), "nb");
        assert_eq!(assert_between(Some("nan"), Some("nb")), "nau");
    }

    #[test]
    fn no_fraction_ends_in_a() {
        let mut hi = "nb".to_string();
        for _ in 0..200 {
            let k = assert_between(Some("na"), Some(&hi));
            assert_ne!(k.as_bytes().last(), Some(&b'a'), "{k:?}");
            hi = k;
        }
    }

    #[test]
    fn bounds_holding_a_with_nothing_between_are_errors() {
        // Nothing sorts strictly between these: the earlier scheme returned hi itself.
        for (lo, hi) in [
            (None, Some("a")),
            (Some("b"), Some("ba")),
            (Some("m"), Some("ma")),
        ] {
            assert!(key_between(lo, hi).is_err(), "{lo:?}..{hi:?}");
        }
    }

    #[test]
    fn bounds_out_of_order_are_errors() {
        assert!(key_between(Some("nb"), Some("na")).is_err());
        assert!(key_between(Some("na"), Some("na")).is_err());
        assert!(key_between(Some("m"), Some("m")).is_err());
    }

    #[test]
    fn the_ends_of_the_range() {
        let smallest = format!("a{}", "a".repeat(13));
        assert!(key_between(None, Some(&smallest)).is_err());
        assert_eq!(
            assert_between(None, Some(&format!("{smallest}n"))),
            format!("{smallest}h")
        );
        let largest = format!("z{}", "z".repeat(13));
        assert_eq!(assert_between(Some(&largest), None), format!("{largest}n"));
    }

    #[test]
    fn earlier_scheme_bounds_still_place_or_error() {
        // A key from the earlier scheme that reaches a row after v167 still places, or is an error.
        assert_eq!(assert_between(None, Some("m")), "g");
        assert_eq!(assert_between(Some("m"), None), "t");
        assert_eq!(assert_between(Some("m"), Some("t")), "q");
        assert_eq!(assert_between(Some("b"), Some("bb")), "ban");
        assert_eq!(assert_between(Some("na"), Some("t")), "q");
        assert!(key_between(Some("b"), Some("baa")).is_err());
        assert!(key_between(Some("M"), None).is_err());
    }

    #[test]
    fn sequential_append_keeps_order() {
        let mut keys: Vec<String> = Vec::new();
        let mut last: Option<String> = None;
        for _ in 0..1000 {
            let k = assert_between(last.as_deref(), None);
            last = Some(k.clone());
            keys.push(k);
        }
        let mut sorted = keys.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(keys, sorted);
        // Appending only steps the integer: no fraction is written.
        assert!(keys
            .iter()
            .all(|k| parse(k).is_some_and(|p| p.fraction.is_empty())));
    }

    #[test]
    fn sequential_prepend_keeps_order() {
        let mut keys: Vec<String> = Vec::new();
        let mut first: Option<String> = None;
        for _ in 0..1000 {
            let k = assert_between(None, first.as_deref());
            first = Some(k.clone());
            keys.insert(0, k);
        }
        let mut sorted = keys.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(keys, sorted);
        assert!(keys
            .iter()
            .all(|k| parse(k).is_some_and(|p| p.fraction.is_empty())));
    }

    #[test]
    fn repeated_inserts_into_the_same_gap_stay_ordered() {
        // Always just after lo, and always just before hi.
        let (lo, hi) = ("na", "nb");
        let mut after_lo = hi.to_string();
        let mut before_hi = lo.to_string();
        for _ in 0..200 {
            after_lo = assert_between(Some(lo), Some(&after_lo));
            before_hi = assert_between(Some(&before_hi), Some(hi));
        }
    }

    #[test]
    fn every_key_lands_in_its_place() {
        // Insert at shifting positions and check the whole list stays strictly ascending.
        let mut keys: Vec<String> = vec![assert_between(None, None)];
        for i in 0..500usize {
            let at = (i * 7) % (keys.len() + 1);
            let lo = at.checked_sub(1).map(|j| keys[j].as_str());
            let hi = keys.get(at).map(String::as_str);
            let k = assert_between(lo, hi);
            keys.insert(at, k);
        }
        assert!(keys.windows(2).all(|w| w[0] < w[1]));
    }
}
