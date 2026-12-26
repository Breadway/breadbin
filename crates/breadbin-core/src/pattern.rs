//! Patterns for names, such as `*.[pP]ng`.

/// Whether a name fits. Capitals do not count, since `A.JPG` is a picture too.
pub fn fits(pattern: &str, name: &str) -> bool {
    let small = |text: &str| text.to_lowercase().chars().collect::<Vec<_>>();
    let (pattern, name) = (small(pattern), small(name));
    let (mut p, mut n) = (0, 0);
    // Where to go on if what follows the last * does not fit.
    let mut retry = None;
    loop {
        if pattern.get(p) == Some(&'*') {
            p += 1;
            retry = Some((p, n));
            continue;
        }
        let next = name.get(n).and_then(|c| one(&pattern[p..], *c));
        if let Some(length) = next {
            (p, n) = (p + length, n + 1);
        } else if p == pattern.len() && n == name.len() {
            return true;
        } else {
            match retry {
                Some((after, from)) if from < name.len() => {
                    retry = Some((after, from + 1));
                    (p, n) = (after, from + 1);
                }
                _ => return false,
            }
        }
    }
}

/// How much of the pattern this one letter fits, if it does.
fn one(pattern: &[char], letter: char) -> Option<usize> {
    match pattern.first()? {
        '?' => Some(1),
        '\\' if pattern.len() > 1 => (pattern[1] == letter).then_some(2),
        '[' => {
            let not = matches!(pattern.get(1), Some('!' | '^'));
            let start = 1 + usize::from(not);
            // One that comes first is a letter like any other.
            let end = (start + 1..pattern.len()).find(|i| pattern[*i] == ']');
            let Some(end) = end else {
                return (letter == '[').then_some(1);
            };
            let (mut i, mut found) = (start, false);
            while i < end {
                if i + 2 < end && pattern[i + 1] == '-' {
                    found |= (pattern[i]..=pattern[i + 2]).contains(&letter);
                    i += 3;
                } else {
                    found |= pattern[i] == letter;
                    i += 1;
                }
            }
            (found != not).then_some(end + 1)
        }
        other => (*other == letter).then_some(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_fit_patterns() {
        for (pattern, name) in [
            ("*", ""),
            ("*", "anything"),
            ("*.png", "A.PNG"),
            ("*.[pP][nN][gG]", "a.b.png"),
            ("*a*b*c", "xxaybzbcc"),
            ("?.[0-9]", "x.7"),
            ("[!a]", "b"),
            ("[]]", "]"),
            ("a[b", "a[b"),
            (r"\*", "*"),
        ] {
            assert!(fits(pattern, name), "{pattern} {name}");
        }
        for (pattern, name) in [
            ("", "a"),
            ("*.png", "png"),
            ("*.png", "a.png.txt"),
            ("?", ""),
            ("[!a]", "a"),
            (r"\*", "a"),
            ("*a*b*c", "abcabd"),
        ] {
            assert!(!fits(pattern, name), "{pattern} {name}");
        }
        // Must not take for ever.
        assert!(!fits(&"*a".repeat(40), &"a".repeat(39)));
    }
}
