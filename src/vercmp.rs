//! Port of libalpm's `alpm_pkg_vercmp` / `rpmvercmp`.
use std::cmp::Ordering;

/// Compare two full pacman versions (`[epoch:]pkgver[-pkgrel]`).
pub fn vercmp(a: &str, b: &str) -> Ordering {
    if a == b {
        return Ordering::Equal;
    }
    let (ea, va, ra) = parse_evr(a);
    let (eb, vb, rb) = parse_evr(b);
    let mut r = rpmvercmp(ea, eb);
    if r == Ordering::Equal {
        r = rpmvercmp(va, vb);
        if r == Ordering::Equal
            && let (Some(ra), Some(rb)) = (ra, rb)
        {
            r = rpmvercmp(ra, rb);
        }
    }
    r
}

fn parse_evr(s: &str) -> (&str, &str, Option<&str>) {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    let (epoch, rest) = if s.as_bytes().get(digits) == Some(&b':') {
        let e = &s[..digits];
        (if e.is_empty() { "0" } else { e }, &s[digits + 1..])
    } else {
        ("0", s)
    };
    match rest.rfind('-') {
        Some(i) => (epoch, &rest[..i], Some(&rest[i + 1..])),
        None => (epoch, rest, None),
    }
}

fn rpmvercmp(a: &str, b: &str) -> Ordering {
    use Ordering::*;
    if a == b {
        return Equal;
    }
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0usize, 0usize);
    while i < a.len() && j < b.len() {
        let (si, sj) = (i, j);
        while i < a.len() && !a[i].is_ascii_alphanumeric() {
            i += 1;
        }
        while j < b.len() && !b[j].is_ascii_alphanumeric() {
            j += 1;
        }
        if i >= a.len() || j >= b.len() {
            break;
        }
        // Different separator lengths: the shorter one is older.
        if i - si != j - sj {
            return if i - si < j - sj { Less } else { Greater };
        }
        let isnum = a[i].is_ascii_digit();
        let (mut p, mut q) = (i, j);
        let class = |c: u8| {
            if isnum {
                c.is_ascii_digit()
            } else {
                c.is_ascii_alphabetic()
            }
        };
        while p < a.len() && class(a[p]) {
            p += 1;
        }
        while q < b.len() && class(b[q]) {
            q += 1;
        }
        let (mut sa, mut sb) = (&a[i..p], &b[j..q]);
        if sb.is_empty() {
            // Numeric segments are always newer than alpha segments.
            return if isnum { Greater } else { Less };
        }
        let ord = if isnum {
            while sa.first() == Some(&b'0') {
                sa = &sa[1..];
            }
            while sb.first() == Some(&b'0') {
                sb = &sb[1..];
            }
            sa.len().cmp(&sb.len()).then_with(|| sa.cmp(sb))
        } else {
            sa.cmp(sb)
        };
        if ord != Equal {
            return ord;
        }
        i = p;
        j = q;
    }
    let (one_end, two_end) = (i >= a.len(), j >= b.len());
    if one_end && two_end {
        return Equal;
    }
    if (one_end && !b[j].is_ascii_alphabetic()) || (!one_end && a[i].is_ascii_alphabetic()) {
        Less
    } else {
        Greater
    }
}

#[cfg(test)]
mod tests {
    use super::vercmp;
    use std::cmp::Ordering::*;

    #[test]
    fn matches_alpm() {
        let cases = [
            ("1.0", "1.0", Equal),
            ("1.0", "1.1", Less),
            ("1.0.1", "1.0", Greater),
            ("1.0a", "1.0", Less),
            ("1.0alpha", "1.0beta", Less),
            ("1.0", "1.0.a", Less),
            ("1.10", "1.9", Greater),
            ("1.001", "1.1", Equal),
            ("1.0-1", "1.0-2", Less),
            ("1.0-2", "1.0", Equal),
            ("1:1.0", "2.0", Greater),
            ("1:1.0-1", "1:1.0-1", Equal),
            ("6.12.1.arch1-1", "6.12.10.arch1-1", Less),
            ("2.40-1", "2.40+r3+g1234-1", Less),
        ];
        // Ordering from the vercmp(8) man page.
        let chain = [
            "1.0a", "1.0b", "1.0beta", "1.0p", "1.0pre", "1.0rc", "1.0", "1.0.a", "1.0.1",
        ];
        for w in chain.windows(2) {
            assert_eq!(vercmp(w[0], w[1]), Less, "{} < {}", w[0], w[1]);
        }
        for (a, b, want) in cases {
            assert_eq!(vercmp(a, b), want, "{a} vs {b}");
            assert_eq!(vercmp(b, a), want.reverse(), "{b} vs {a}");
        }
    }
}
