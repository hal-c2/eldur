//! Sloppy-mode literal forms QML's engine refuses.
//!
//! A browser runs a classic script in sloppy mode, where `"\02"` (a legacy
//! octal escape), `"\8"` and `010` (a legacy octal number) are valid. QML
//! compiles a JavaScript resource as strict code, which makes each a syntax
//! error that fails the whole of `page.js`. Each is written here as the
//! strict form of the same value before anything else reads the script, so
//! the rest of the rewrite sees ordinary literals. Lines never move: no
//! replacement holds a line break.

use oxc_allocator::Allocator;
use oxc_ast::ast::{NumericLiteral, StringLiteral};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::Span;

use crate::ScriptInput;
use crate::parse::source_type_for;

/// `input` with its legacy octal escapes and numbers in strict form, or
/// `None` when it has none (or does not parse: the parse proper reports that).
pub(crate) fn strict_literals(input: &ScriptInput) -> Option<String> {
    // Cheap test first: neither form can occur without one of these.
    if !input.source.contains('\\') && !has_leading_zero_number(&input.source) {
        return None;
    }
    let allocator = Allocator::default();
    let ret = Parser::new(&allocator, &input.source, source_type_for(&input.kind)).parse();
    if ret.panicked || !ret.diagnostics.is_empty() {
        return None;
    }
    let mut finder = Finder {
        source: &input.source,
        edits: Vec::new(),
    };
    finder.visit_program(&ret.program);
    if finder.edits.is_empty() {
        return None;
    }
    finder.edits.sort_by_key(|(span, _)| span.start);
    let mut out = String::with_capacity(input.source.len());
    let mut at = 0usize;
    for (span, text) in finder.edits {
        let (start, end) = (span.start as usize, span.end as usize);
        if start < at {
            continue;
        }
        out.push_str(&input.source[at..start]);
        out.push_str(&text);
        at = end;
    }
    out.push_str(&input.source[at..]);
    Some(out)
}

fn has_leading_zero_number(source: &str) -> bool {
    let bytes = source.as_bytes();
    bytes.windows(2).enumerate().any(|(i, w)| {
        w[0] == b'0'
            && w[1].is_ascii_digit()
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'.'))
    })
}

struct Finder<'s> {
    source: &'s str,
    edits: Vec<(Span, String)>,
}

impl<'a> Visit<'a> for Finder<'_> {
    fn visit_string_literal(&mut self, it: &StringLiteral<'a>) {
        let raw = &self.source[it.span.start as usize..it.span.end as usize];
        if let Some(text) = strict_string(raw) {
            self.edits.push((it.span, text));
        }
        walk::walk_string_literal(self, it);
    }

    fn visit_numeric_literal(&mut self, it: &NumericLiteral<'a>) {
        let raw = &self.source[it.span.start as usize..it.span.end as usize];
        if let Some(text) = strict_number(raw) {
            self.edits.push((it.span, text));
        }
    }
}

/// A string literal's source text (quotes included) with each legacy
/// octal escape (`\1`, `\02`, `\377`) as `\xNN` and each `\8`, `\9` as
/// the digit itself, which is what they mean in sloppy code.
fn strict_string(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut changed = false;
    let mut i = 0usize;
    let mut copied = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'\\' || i + 1 >= bytes.len() {
            i += 1;
            continue;
        }
        let c = bytes[i + 1];
        let digit = |k: usize| bytes.get(k).copied().filter(|b| (b'0'..=b'7').contains(b));
        let replacement = match c {
            b'0' if !bytes.get(i + 2).is_some_and(u8::is_ascii_digit) => None,
            b'0'..=b'7' => {
                // LegacyOctalEscapeSequence: a ZeroToThree takes up to two more
                // octal digits, a FourToSeven one more.
                let most = if c <= b'3' { 3 } else { 2 };
                let mut value = u32::from(c - b'0');
                let mut len = 1;
                while len < most {
                    match digit(i + 1 + len) {
                        Some(d) => {
                            value = value * 8 + u32::from(d - b'0');
                            len += 1;
                        }
                        None => break,
                    }
                }
                Some((format!("\\x{value:02x}"), len))
            }
            b'8' | b'9' => Some(((c as char).to_string(), 1)),
            _ => None,
        };
        match replacement {
            Some((text, len)) => {
                out.push_str(&raw[copied..i]);
                out.push_str(&text);
                i += 1 + len;
                copied = i;
                changed = true;
            }
            // Whatever follows the backslash is part of this escape, even
            // another backslash.
            None => i += 2,
        }
    }
    if !changed {
        return None;
    }
    out.push_str(&raw[copied..]);
    Some(out)
}

/// A legacy octal number (`010`) as its decimal value, and a decimal one
/// written with a leading zero (`08`, `09.5`) without it.
fn strict_number(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    if bytes.len() < 2 || bytes[0] != b'0' || !bytes[1].is_ascii_digit() {
        return None;
    }
    if bytes.iter().all(|b| (b'0'..=b'7').contains(b)) {
        let value = u64::from_str_radix(raw, 8).ok()?;
        return Some(value.to_string());
    }
    let trimmed = raw.trim_start_matches('0');
    Some(if trimmed.is_empty() || trimmed.starts_with('.') {
        format!("0{trimmed}")
    } else {
        trimmed.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn octal_escapes_become_hex_escapes() {
        assert_eq!(strict_string(r#""1\02""#).as_deref(), Some(r#""1\x02""#));
        assert_eq!(
            strict_string(r#"'\377\400'"#).as_deref(),
            Some(r#"'\xff\x200'"#)
        );
        assert_eq!(
            strict_string(r#""\1\7\08""#).as_deref(),
            Some(r#""\x01\x07\x008""#)
        );
        assert_eq!(strict_string(r#""\8\9""#).as_deref(), Some(r#""89""#));
    }

    #[test]
    fn strict_escapes_are_left_alone() {
        assert_eq!(strict_string(r#""\0""#), None);
        assert_eq!(strict_string(r#""\0x\n\\1\x41""#), None);
        assert_eq!(strict_string(r#""a\\""#), None);
    }

    #[test]
    fn legacy_octal_numbers_become_decimal() {
        assert_eq!(strict_number("010").as_deref(), Some("8"));
        assert_eq!(strict_number("0777").as_deref(), Some("511"));
        assert_eq!(strict_number("08").as_deref(), Some("8"));
        assert_eq!(strict_number("09.5").as_deref(), Some("9.5"));
        assert_eq!(strict_number("0"), None);
        assert_eq!(strict_number("0.5"), None);
        assert_eq!(strict_number("0x10"), None);
        assert_eq!(strict_number("10"), None);
    }
}
