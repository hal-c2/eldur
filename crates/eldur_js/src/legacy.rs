//! Sloppy-mode literal forms QML's engine refuses.
//!
//! A browser runs a classic script in sloppy mode, where `"\02"` (a legacy
//! octal escape), `"\8"` and `010` (a legacy octal number) are valid. QML
//! compiles a JavaScript resource as strict code, which makes each a syntax
//! error that fails the whole of `page.js`. Each is written here as the
//! strict form of the same value before anything else reads the script, so
//! the rest of the rewrite sees ordinary literals. Lines never move: no
//! replacement holds a line break.
//!
//! A named function expression's name is an immutable binding inside it, to
//! which a sloppy write does nothing; QML's engine lets it through. Such a
//! write becomes the value the assignment has.

use std::collections::HashSet;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    AssignmentExpression, AssignmentTarget, Function, FunctionType, IdentifierReference,
    NumericLiteral, Program, SimpleAssignmentTarget, StringLiteral, UpdateExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_semantic::{Scoping, SemanticBuilder, SymbolId};
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::UpdateOperator;
use oxc_syntax::scope::ScopeFlags;

use crate::ScriptInput;
use crate::parse::source_type_for;

/// `input` with its legacy octal escapes and numbers in strict form, or
/// `None` when it has none (or does not parse: the parse proper reports that).
pub(crate) fn strict_literals(input: &ScriptInput) -> Option<String> {
    // Cheap tests first: no form can occur without one of these.
    let literals = input.source.contains('\\') || has_leading_zero_number(&input.source);
    let names = input.source.contains("function");
    if !literals && !names {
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
    if literals {
        finder.visit_program(&ret.program);
    }
    if names {
        finder
            .edits
            .extend(name_writes(&input.source, &ret.program));
    }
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

/// The edits that make each sloppy write to a named function expression's
/// own name the value the write has, without the write.
fn name_writes(source: &str, program: &Program<'_>) -> Vec<(Span, String)> {
    let scoping = SemanticBuilder::new()
        .build(program)
        .semantic
        .into_scoping();
    let mut names = NameWrites {
        source,
        scoping: &scoping,
        names: HashSet::new(),
        strict: vec![
            scoping
                .scope_flags(scoping.root_scope_id())
                .contains(ScopeFlags::StrictMode),
        ],
        edits: Vec::new(),
    };
    names.visit_program(program);
    names.edits
}

struct NameWrites<'s> {
    source: &'s str,
    scoping: &'s Scoping,
    /// The bindings of named function expressions' names.
    names: HashSet<SymbolId>,
    /// Whether the code being visited is strict, innermost function last.
    strict: Vec<bool>,
    edits: Vec<(Span, String)>,
}

impl NameWrites<'_> {
    /// Whether `id` is a sloppy write to a function expression's name.
    fn is_name(&self, id: &IdentifierReference<'_>) -> bool {
        !self.strict.last().copied().unwrap_or(false)
            && id
                .reference_id
                .get()
                .and_then(|r| self.scoping.get_reference(r).symbol_id())
                .is_some_and(|s| self.names.contains(&s))
    }

    /// `from..to` as `text`, keeping the line breaks it held.
    fn replace(&mut self, from: u32, to: u32, text: String) {
        let breaks: String = self.source[from as usize..to as usize]
            .chars()
            .filter(|&c| c == '\n')
            .collect();
        self.edits.push((Span::new(from, to), text + &breaks));
    }
}

impl<'a> Visit<'a> for NameWrites<'_> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if it.r#type == FunctionType::FunctionExpression
            && let Some(id) = &it.id
            && let Some(symbol) = id.symbol_id.get()
        {
            self.names.insert(symbol);
        }
        let strict = it.scope_id.get().is_some_and(|scope| {
            self.scoping
                .scope_flags(scope)
                .contains(ScopeFlags::StrictMode)
        });
        self.strict.push(strict);
        walk::walk_function(self, it, flags);
        self.strict.pop();
    }

    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        if let AssignmentTarget::AssignmentTargetIdentifier(id) = &it.left
            && self.is_name(id)
        {
            let right = it.right.span();
            let op = it.operator.as_str().trim_end_matches('=');
            let open = if op.is_empty() {
                "(".to_string()
            } else {
                format!("({} {op} (", id.name)
            };
            self.replace(it.span.start, right.start, open);
            let close = if op.is_empty() { ")" } else { "))" };
            self.edits
                .push((Span::new(right.end, right.end), close.to_string()));
        }
        walk::walk_assignment_expression(self, it);
    }

    fn visit_update_expression(&mut self, it: &UpdateExpression<'a>) {
        if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &it.argument
            && self.is_name(id)
        {
            // The value read, as a number; nothing is stored.
            let text = match (it.prefix, it.operator) {
                (false, _) => format!("(+{})", id.name),
                (true, UpdateOperator::Increment) => format!("(+{} + 1)", id.name),
                (true, UpdateOperator::Decrement) => format!("(+{} - 1)", id.name),
            };
            self.replace(it.span.start, it.span.end, text);
        }
    }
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
        return Some(octal_value(raw));
    }
    let trimmed = raw.trim_start_matches('0');
    Some(if trimmed.is_empty() || trimmed.starts_with('.') {
        format!("0{trimmed}")
    } else {
        trimmed.to_string()
    })
}

/// Octal digits as the number JavaScript reads them: the exact value when
/// it is an integer `u128` holds, which a decimal literal gives back
/// exactly, and otherwise that value rounded once to the nearest double.
fn octal_value(digits: &str) -> String {
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return "0".to_owned();
    }
    if let Ok(value) = u128::from_str_radix(digits, 8) {
        return value.to_string();
    }
    // 42 digits are at most 126 bits and, the first not being 0, at least
    // 124: the bits the double keeps and the one that rounds it are all
    // in `head`, and a 1 in its lowest bit for any digit past it stands
    // for what lies beyond, so a value only past a half rounds up.
    const HEAD: usize = 42;
    let (head, past) = digits.split_at(HEAD);
    let mut head = u128::from_str_radix(head, 8).unwrap_or(u128::MAX);
    if past.bytes().any(|b| b != b'0') {
        head |= 1;
    }
    // Scaling by a power of two is exact until it overflows, and a
    // double's exponent ends at 1024 bits however many digits are left.
    let shift = (past.len() * 3).min(1100) as i32;
    let value = head as f64 * 2f64.powi(shift);
    if value.is_infinite() {
        // Infinity as a literal: no name a page could have bound.
        "1e999".to_owned()
    } else {
        format!("{value:e}")
    }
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

    fn classic(source: &str) -> Option<String> {
        strict_literals(&ScriptInput {
            source: source.to_string(),
            name: "inline script #1".to_string(),
            kind: crate::ScriptKind::Classic,
            line_offset: 1,
            imports: Vec::new(),
        })
    }

    #[test]
    fn a_write_to_a_function_expressions_name_becomes_its_value() {
        assert_eq!(
            classic("(function f() { f = 1; f += g(2); f++; --f; })").as_deref(),
            Some("(function f() { (1); (f + (g(2))); (+f); (+f - 1); })")
        );
        // Its line breaks stay where they were.
        assert_eq!(
            classic("(function f() { f =\n 1; })").as_deref(),
            Some("(function f() { (\n1); })")
        );
    }

    #[test]
    fn other_writes_to_such_a_name_stay() {
        // A declaration's name, one the body declares again, strict code's.
        assert_eq!(classic("function f() { f = 1; }"), None);
        assert_eq!(classic("(function f() { var f; f = 1; })"), None);
        assert_eq!(classic("(function f() { 'use strict'; f = 1; })"), None);
        assert_eq!(classic("'use strict'; (function f() { f = 1; })"), None);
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

    /// A legacy octal literal past `u64` is still a number: its exact value
    /// rounded to the nearest double, ties to even, as V8 reads it
    /// (`node -e 'console.log(0400…001)'` for each expected value).
    #[test]
    fn legacy_octal_numbers_of_any_length_become_decimal() {
        let as_js = |raw: &str| {
            let text = strict_number(raw).expect("rewritten");
            assert!(
                text.bytes()
                    .all(|b| b.is_ascii_digit() || b == b'e' || b == b'.'),
                "{text}"
            );
            text.parse::<f64>().expect("a decimal literal")
        };
        assert_eq!(strict_number("00").as_deref(), Some("0"));
        assert_eq!(strict_number("000017").as_deref(), Some("15"));
        // 2^64 + 1: an integer, so written exactly.
        assert_eq!(
            strict_number("02000000000000000000001").as_deref(),
            Some("18446744073709551617")
        );
        assert_eq!(as_js("0777777777777777777777777"), 4.722366482869645e21);
        // (2^53 + 1) * 2^135: halfway between two doubles, so to the even one;
        // with a 1 in the last digit, past the half, so up.
        let halfway = format!("0{}{}", "400000000000000001", "0".repeat(45));
        assert_eq!(as_js(&halfway), 3.9231885846166755e56);
        let past = format!("0{}{}1", "400000000000000001", "0".repeat(44));
        assert_eq!(as_js(&past), 3.923188584616676e56);
        assert_eq!(as_js(&format!("0{}", "7".repeat(400))), f64::INFINITY);
    }
}
