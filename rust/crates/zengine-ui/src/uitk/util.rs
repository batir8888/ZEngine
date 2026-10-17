//! C library behaviour the C++ UI Toolkit relies on: `strtod`/`atoi` prefix parsing, `%g` formatting, UTF-8 steps.

/// Length of the longest prefix of `s` (after leading whitespace) that `strtod` would accept.
fn float_prefix(s: &str) -> &str {
    let t = s.trim_start();
    let b = t.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let digits_start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let mut mantissa = i > digits_start;
    if i < b.len() && b[i] == b'.' {
        let j = i + 1;
        let mut k = j;
        while k < b.len() && b[k].is_ascii_digit() {
            k += 1;
        }
        if k > j || mantissa {
            mantissa = true;
            i = k;
        }
    }
    if !mantissa {
        // inf / nan
        let lower = t[digits_start..].to_ascii_lowercase();
        for word in ["infinity", "inf", "nan"] {
            if lower.starts_with(word) {
                return &t[..digits_start + word.len()];
            }
        }
        return "";
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut k = i + 1;
        if k < b.len() && (b[k] == b'+' || b[k] == b'-') {
            k += 1;
        }
        let ds = k;
        while k < b.len() && b[k].is_ascii_digit() {
            k += 1;
        }
        if k > ds {
            i = k;
        }
    }
    &t[..i]
}

/// `strtod(s, nullptr)`: the number at the start of `s`, 0 when there is none.
pub fn strtod(s: &str) -> f64 {
    float_prefix(s).parse::<f64>().unwrap_or(0.0)
}

/// `strtof(s, nullptr)`.
pub fn strtof(s: &str) -> f32 {
    strtod(s) as f32
}

/// `strtod` that must consume the whole string (`end && *end == '\0'`).
pub fn strtod_full(s: &str) -> Option<f64> {
    let p = float_prefix(s);
    if p.len() != s.trim_start().len() || p.is_empty() {
        return None;
    }
    p.parse::<f64>().ok()
}

/// `atoi(s)`.
pub fn atoi(s: &str) -> i32 {
    let t = s.trim_start();
    let b = t.as_bytes();
    let mut i = 0;
    let neg = if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
        b[0] == b'-'
    } else {
        false
    };
    let mut v: i64 = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        v = (v * 10 + (b[i] - b'0') as i64).min(i64::from(i32::MAX) + 1);
        i += 1;
    }
    let v = if neg { -v } else { v };
    v.clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

fn strip_zeros(s: &mut String) {
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
}

/// printf `%.<prec>g`.
pub fn fmt_g_prec(v: f64, prec: usize, alt: bool) -> String {
    if v.is_nan() {
        return if v.is_sign_negative() { "-nan".into() } else { "nan".into() };
    }
    if v.is_infinite() {
        return if v < 0.0 { "-inf".into() } else { "inf".into() };
    }
    let p = prec.max(1);
    if v == 0.0 {
        let mut s = if v.is_sign_negative() { "-0".to_string() } else { "0".to_string() };
        if alt && p > 1 {
            s.push('.');
            s.push_str(&"0".repeat(p - 1));
        }
        return s;
    }
    let e = format!("{:.*e}", p - 1, v);
    let (mant, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let x: i32 = exp.parse().unwrap_or(0);
    if x < -4 || x >= p as i32 {
        let mut m = mant.to_string();
        if !alt {
            strip_zeros(&mut m);
        }
        format!("{}e{}{:02}", m, if x < 0 { '-' } else { '+' }, x.abs())
    } else {
        let decimals = (p as i32 - 1 - x).max(0) as usize;
        let mut s = format!("{:.*}", decimals, v);
        if !alt {
            strip_zeros(&mut s);
        }
        s
    }
}

/// printf `%g`.
pub fn fmt_g(v: f64) -> String {
    fmt_g_prec(v, 6, false)
}

/// A printf-style format with one floating point (or integer) conversion, as used by `NumericField::format`
/// ("%g", "%.3f", "%d", "x = %.2f px", ...). Unsupported conversions fall back to `%g`.
pub fn c_format(fmt: &str, v: f64) -> String {
    let mut out = String::new();
    let b = fmt.as_bytes();
    let mut i = 0;
    let mut used = false;
    while i < b.len() {
        if b[i] != b'%' {
            let start = i;
            while i < b.len() && b[i] != b'%' {
                i += 1;
            }
            out.push_str(&fmt[start..i]);
            continue;
        }
        if i + 1 < b.len() && b[i + 1] == b'%' {
            out.push('%');
            i += 2;
            continue;
        }
        // %[flags][width][.prec][length]conv
        let mut j = i + 1;
        let mut plus = false;
        let mut alt = false;
        let mut zero = false;
        let mut left = false;
        let mut space = false;
        while j < b.len() && b"+-#0 ".contains(&b[j]) {
            match b[j] {
                b'+' => plus = true,
                b'#' => alt = true,
                b'0' => zero = true,
                b'-' => left = true,
                _ => space = true,
            }
            j += 1;
        }
        let ws = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        let width: usize = fmt[ws..j].parse().unwrap_or(0);
        let mut prec: Option<usize> = None;
        if j < b.len() && b[j] == b'.' {
            j += 1;
            let ps = j;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            prec = Some(fmt[ps..j].parse().unwrap_or(0));
        }
        while j < b.len() && b"hlLqjzt".contains(&b[j]) {
            j += 1;
        }
        let conv = if j < b.len() { b[j] } else { b'g' };
        j = (j + 1).min(b.len());
        let mut s = if used {
            String::new()
        } else {
            used = true;
            match conv {
                b'f' | b'F' => format!("{:.*}", prec.unwrap_or(6), v),
                b'e' | b'E' => {
                    let e = format!("{:.*e}", prec.unwrap_or(6), v);
                    let (m, x) = e.split_once('e').unwrap_or((&e, "0"));
                    let x: i32 = x.parse().unwrap_or(0);
                    let s = format!("{}e{}{:02}", m, if x < 0 { '-' } else { '+' }, x.abs());
                    if conv == b'E' { s.to_uppercase() } else { s }
                }
                b'd' | b'i' | b'u' => format!("{}", v as i64),
                b'x' => format!("{:x}", v as i64),
                b'X' => format!("{:X}", v as i64),
                _ => {
                    let s = fmt_g_prec(v, prec.unwrap_or(6), alt);
                    if conv == b'G' { s.to_uppercase() } else { s }
                }
            }
        };
        if !s.starts_with('-') && !s.is_empty() {
            if plus {
                s.insert(0, '+');
            } else if space {
                s.insert(0, ' ');
            }
        }
        if s.len() < width {
            let pad = width - s.len();
            if left {
                s.push_str(&" ".repeat(pad));
            } else if zero {
                let sign = if s.starts_with(['-', '+', ' ']) { 1 } else { 0 };
                s.insert_str(sign, &"0".repeat(pad));
            } else {
                s.insert_str(0, &" ".repeat(pad));
            }
        }
        out.push_str(&s);
        i = j;
    }
    out
}

/// Decodes the code point at byte `i` (a char boundary) and advances `i` past it.
pub fn next_cp(s: &str, i: &mut usize) -> u32 {
    match s[*i..].chars().next() {
        Some(c) => {
            *i += c.len_utf8();
            c as u32
        }
        None => {
            *i += 1;
            0
        }
    }
}

/// Start of the code point before byte `i`.
pub fn prev_cp_index(s: &str, i: usize) -> usize {
    if i == 0 {
        return 0;
    }
    let b = s.as_bytes();
    let mut i = i - 1;
    while i > 0 && (b[i] & 0xC0) == 0x80 {
        i -= 1;
    }
    i
}

/// Byte offset after the code point at `i`.
pub fn next_cp_index(s: &str, i: usize) -> usize {
    let b = s.as_bytes();
    if i >= b.len() {
        return b.len();
    }
    let mut i = i + 1;
    while i < b.len() && (b[i] & 0xC0) == 0x80 {
        i += 1;
    }
    i
}

/// UTF-8 encoding of a code point (invalid ones become U+FFFD).
pub fn utf8(cp: u32) -> String {
    char::from_u32(cp).unwrap_or('\u{FFFD}').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printf_like() {
        assert_eq!(fmt_g(0.0), "0");
        assert_eq!(fmt_g(1.0), "1");
        assert_eq!(fmt_g(-2.0), "-2");
        assert_eq!(fmt_g(3.5), "3.5");
        assert_eq!(fmt_g(0.1), "0.1");
        assert_eq!(fmt_g(1234567.0), "1.23457e+06");
        assert_eq!(fmt_g(0.00001), "1e-05");
        assert_eq!(fmt_g(78.666_664), "78.6667");
        assert_eq!(c_format("%.2f", 1.005), "1.00");
        assert_eq!(c_format("%d px", 4.7), "4 px");
        assert_eq!(strtod("12.5px"), 12.5);
        assert_eq!(strtod(" -3"), -3.0);
        assert_eq!(strtod("abc"), 0.0);
        assert_eq!(strtod_full("4.5"), Some(4.5));
        assert_eq!(strtod_full("4.5x"), None);
        assert_eq!(atoi("42abc"), 42);
    }
}
