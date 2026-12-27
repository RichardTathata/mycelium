//! **Tests only:** the bytes pinned in `tests/fixtures/wire/`, for this crate's tests and `mycelium`'s.

/// What this release sends, written by `generate.py` beside it.
pub const THIS_RELEASE: &str = include_str!("../../tests/fixtures/wire/13.txt");
/// What a released 2.46.0 node sent: a capture.
pub const FROM_2_46: &str = include_str!("../../tests/fixtures/wire/2.46.0.txt");

/// The lines of `fixture` whose name begins with `prefix`, as (the rest of the name, the bytes).
pub fn read(fixture: &str, prefix: &str) -> Vec<(String, Vec<u8>)> {
    let line = |l: &str| {
        let (name, hex) = l.split_once(' ')?;
        let bytes = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        Some((name.strip_prefix(prefix)?.to_string(), bytes))
    };
    fixture.lines().filter(|l| !l.starts_with('#')).filter_map(line).collect()
}
