//! INT-380. Text a person typed or stored, cut for display.
//!
//! `&s[..57]` cuts at a byte count and panics when byte 57 is inside a character: a command with
//! an accented letter in it, a decision with an em dash, a title with an arrow. A shell, a chat or
//! a browser that panics on that is closed by it. These two cut at the byte count the display has
//! room for and back up to the nearest character boundary, so the result is never longer than
//! asked and never splits a character. For ASCII they are the same cut as the byte slice.

/// The longest prefix of `s` that is at most `max` bytes and ends on a character boundary.
pub fn clip(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// The longest suffix of `s` that is at most `max` bytes and starts on a character boundary.
pub fn clip_tail(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut start = s.len() - max;
    while !s.is_char_boundary(start) {
        start += 1;
    }
    &s[start..]
}

#[cfg(test)]
mod tests {
    use super::{clip, clip_tail};

    const MIXED: &str = "a\u{e9}b\u{2014}c\u{1f600}d plain ascii \u{e9}\u{e9}\u{e9}";

    #[test]
    fn int380_text_clip_of_ascii_is_the_byte_slice() {
        let s = "abcdefghij";
        for max in 0..=12 {
            assert_eq!(clip(s, max), &s[..max.min(s.len())]);
            assert_eq!(clip_tail(s, max), &s[s.len() - max.min(s.len())..]);
        }
    }

    #[test]
    fn int380_text_clip_backs_up_to_a_character_boundary() {
        // a (1) + e-acute (2) + b (1) + em dash (3) + c (1) + emoji (4)
        let s = "a\u{e9}b\u{2014}c\u{1f600}";
        assert_eq!(clip(s, 1), "a");
        assert_eq!(clip(s, 2), "a", "byte 2 is inside the e-acute");
        assert_eq!(clip(s, 3), "a\u{e9}");
        assert_eq!(clip(s, 5), "a\u{e9}b", "byte 5 is inside the em dash");
        assert_eq!(clip(s, 7), "a\u{e9}b\u{2014}");
        assert_eq!(clip(s, 8), "a\u{e9}b\u{2014}c");
        assert_eq!(
            clip(s, 11),
            "a\u{e9}b\u{2014}c",
            "byte 11 is inside the emoji"
        );
        assert_eq!(clip(s, 12), s);
        assert_eq!(clip("\u{e9}", 1), "", "nothing fits");
    }

    #[test]
    fn int380_text_clip_tail_starts_on_a_character_boundary() {
        let s = "a\u{e9}b\u{2014}c\u{1f600}";
        assert_eq!(clip_tail(s, 4), "\u{1f600}");
        assert_eq!(clip_tail(s, 5), "c\u{1f600}");
        assert_eq!(
            clip_tail(s, 7),
            "c\u{1f600}",
            "byte 5 is inside the em dash"
        );
        assert_eq!(clip_tail(s, 8), "\u{2014}c\u{1f600}");
        assert_eq!(clip_tail(s, 11), "\u{e9}b\u{2014}c\u{1f600}");
        assert_eq!(clip_tail(s, 12), s);
        assert_eq!(clip_tail("\u{e9}", 1), "", "nothing fits");
    }

    #[test]
    fn int380_text_clip_never_panics_and_never_exceeds_the_count() {
        for max in 0..=MIXED.len() + 3 {
            let head = clip(MIXED, max);
            let tail = clip_tail(MIXED, max);
            assert!(head.len() <= max && tail.len() <= max);
            assert!(MIXED.starts_with(head) && MIXED.ends_with(tail));
            if max < MIXED.len() {
                // nothing more would have fit: the next character is too wide
                let next = MIXED[head.len()..].chars().next().unwrap();
                assert!(head.len() + next.len_utf8() > max);
                let prev = MIXED[..MIXED.len() - tail.len()]
                    .chars()
                    .next_back()
                    .unwrap();
                assert!(tail.len() + prev.len_utf8() > max);
            }
        }
    }

    #[test]
    fn int380_text_clip_of_text_that_fits_is_the_text() {
        assert_eq!(clip("", 5), "");
        assert_eq!(clip("\u{e9}\u{e9}", 4), "\u{e9}\u{e9}");
        assert_eq!(clip_tail("", 5), "");
        assert_eq!(clip_tail("\u{e9}\u{e9}", 4), "\u{e9}\u{e9}");
    }
}
