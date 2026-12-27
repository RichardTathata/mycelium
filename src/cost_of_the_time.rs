//! The time a key was stolen, as a person gives it to `mycelium identity revoke` and `mycelium tls revoke`, and what a wrong one
//! costs.

/// What a wrong time costs, printed before a key is called stolen.
pub const COST_OF_THE_TIME: &str = "\
--stolen-since is the last moment the key was certainly safe. Both mistakes cost something:
  too late   what a thief signed between the theft and that time counts as the node's own, and nothing can show it
  too early  honest records the node signed with that key after it count for nothing; they can be made again
So in doubt give an early time: the last login or backup you are sure of, or the day before the first thing that looked
wrong. An earlier time can be given later. A later one changes nothing.";

/// Read `text` as a time: milliseconds since 1970, or UTC as `2026-12-26`, `2026-12-26T09:30Z` or `2026-12-26T09:30:15Z`.
/// A local time is refused, since the operator's zone is not the reader's.
pub fn parse_time(text: &str) -> Result<u64, String> {
    let refused = || format!("`{text}` is not a time: give UTC as 2026-12-26T09:30Z, a date as 2026-12-26 (its first moment), or milliseconds since 1970");
    if text.len() > 10 && text.bytes().all(|b| b.is_ascii_digit()) {
        return text.parse().map_err(|_| refused());
    }
    let (date, clock) = text.split_once('T').map_or((text, None), |(d, c)| (d, Some(c)));
    let number = |s: &str, digits: usize| (s.len() == digits && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<u64>().ok()).flatten();
    let mut parts = date.split('-');
    let (Some(y), Some(m), Some(d), None) = (
        parts.next().and_then(|s| number(s, 4)), parts.next().and_then(|s| number(s, 2)), parts.next().and_then(|s| number(s, 2)), parts.next(),
    ) else { return Err(refused()) };
    let leap = |y: u64| y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400));
    let length = [31, if leap(y) { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if y < 1970 || !(1..=12).contains(&m) || d == 0 || d > length[m as usize - 1] {
        return Err(refused());
    }
    let seconds = match clock {
        None => 0,
        Some(c) => {
            let mut parts = c.strip_suffix('Z').ok_or_else(refused)?.split(':');
            let two = |s: Option<&str>| s.and_then(|s| number(s, 2));
            let (Some(h), Some(min)) = (two(parts.next()), two(parts.next())) else { return Err(refused()) };
            let sec = match parts.next() { None => 0, s => two(s).ok_or_else(refused)? };
            if h > 23 || min > 59 || sec > 59 || parts.next().is_some() {
                return Err(refused());
            }
            h * 3_600 + min * 60 + sec
        }
    };
    let days: u64 = (1970..y).map(|y| if leap(y) { 366 } else { 365 }).sum::<u64>() + length[..m as usize - 1].iter().sum::<u64>() + d - 1;
    Ok((days * 86_400 + seconds) * 1_000)
}
