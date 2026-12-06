//! Just enough JavaScript lexing for the merge: splitting an expression
//! into literals and the text around them, and renaming ids as whole
//! identifiers outside strings.

use std::collections::BTreeMap;

use eldur_qml::{Value, quote_string};

/// A literal value the merge can bind on: a hole in an expression, a whole
/// literal property value, or (`Js`) an expression taken as a whole.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Lit {
    Num(f64),
    Str(String),
    Bool(bool),
    /// JavaScript source, compared as text.
    Js(String),
}

impl Lit {
    pub(crate) fn to_js(&self) -> String {
        match self {
            Self::Num(n) => format_number(*n),
            Self::Str(s) => quote_string(s),
            Self::Bool(b) => b.to_string(),
            Self::Js(s) => s.clone(),
        }
    }

    /// Equal as the merge compares values: numbers after the rounding the
    /// writer prints them with, so float noise is not a difference.
    pub(crate) fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Num(a), Self::Num(b)) => format_number(*a) == format_number(*b),
            _ => self == other,
        }
    }

    /// A JavaScript literal for an arg value from `capture.json`.
    pub(crate) fn from_json(v: &serde_json::Value) -> Self {
        match v {
            serde_json::Value::Bool(b) => Self::Bool(*b),
            serde_json::Value::Number(n) => n.as_f64().map_or(Self::Js(n.to_string()), Self::Num),
            serde_json::Value::String(s) => Self::Str(s.clone()),
            other => Self::Js(other.to_string()),
        }
    }

    /// The key an object literal lookup uses for this value: JavaScript
    /// converts the subscript to a string, so `1` and `"1"` are one key.
    pub(crate) fn key(&self) -> String {
        match self {
            Self::Num(n) => format_number(*n),
            Self::Str(s) => s.clone(),
            Self::Bool(b) => b.to_string(),
            Self::Js(s) => s.clone(),
        }
    }
}

/// Numbers as `eldur_qml`'s writer prints them: integers without `.0`, at
/// most six decimals, so a merged literal reads like a converted one.
pub(crate) fn format_number(n: f64) -> String {
    if !n.is_finite() {
        return if n.is_nan() {
            "NaN".to_owned()
        } else if n > 0.0 {
            "Infinity".to_owned()
        } else {
            "-Infinity".to_owned()
        };
    }
    if n == n.trunc() && n.abs() < 1e15 {
        return format!("{}", n as i64);
    }
    let rounded = (n * 1e6).round() / 1e6;
    let s = format!("{rounded}");
    if s.contains('e') { format!("{n}") } else { s }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Token {
    /// Text that is not a literal: identifiers, punctuation, whitespace,
    /// template literals and comments, verbatim.
    Text(String),
    Lit(Lit),
}

/// Splits an expression into literals (numbers, quoted strings, `true` and
/// `false`) and the text between them. Adjacent text is joined, so two
/// expressions have the same skeleton exactly when their `Text` tokens are
/// equal one by one.
pub(crate) fn tokenize(src: &str) -> Vec<Token> {
    let chars: Vec<char> = src.chars().collect();
    let mut out: Vec<Token> = Vec::new();
    let mut text = String::new();
    let mut i = 0;
    let flush = |text: &mut String, out: &mut Vec<Token>| {
        if !text.is_empty() {
            out.push(Token::Text(std::mem::take(text)));
        }
    };
    while i < chars.len() {
        let c = chars[i];
        if c == '"' || c == '\'' {
            let (value, end) = read_string(&chars, i);
            flush(&mut text, &mut out);
            out.push(Token::Lit(Lit::Str(value)));
            i = end;
        } else if c == '`' {
            // A template literal's `${}` parts are code; it is kept whole,
            // as text, rather than lexed half-way.
            let start = i;
            i += 1;
            while i < chars.len() && chars[i] != '`' {
                if chars[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i = (i + 1).min(chars.len());
            text.extend(&chars[start..i]);
        } else if c == '/' && chars.get(i + 1) == Some(&'/') {
            text.extend(&chars[i..]);
            i = chars.len();
        } else if c.is_ascii_digit()
            || (c == '.' && chars.get(i + 1).is_some_and(char::is_ascii_digit))
        {
            let start = i;
            if c == '0' && matches!(chars.get(i + 1), Some('x' | 'X' | 'b' | 'B' | 'o' | 'O')) {
                // Hex and friends stay text: they are flags and codes, not
                // sizes, and a fit over them would mean nothing.
                i += 2;
                while i < chars.len() && chars[i].is_ascii_alphanumeric() {
                    i += 1;
                }
                text.extend(&chars[start..i]);
                continue;
            }
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                let mut j = i + 1;
                if j < chars.len() && (chars[j] == '+' || chars[j] == '-') {
                    j += 1;
                }
                if j < chars.len() && chars[j].is_ascii_digit() {
                    i = j;
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let literal: String = chars[start..i].iter().collect();
            match literal.parse::<f64>() {
                Ok(n) => {
                    flush(&mut text, &mut out);
                    out.push(Token::Lit(Lit::Num(n)));
                }
                Err(_) => text.push_str(&literal),
            }
        } else if is_ident_start(c) {
            let start = i;
            while i < chars.len() && is_ident_part(chars[i]) {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let after_dot = preceded_by_dot(&chars, start);
            match word.as_str() {
                "true" | "false" if !after_dot => {
                    flush(&mut text, &mut out);
                    out.push(Token::Lit(Lit::Bool(word == "true")));
                }
                _ => text.push_str(&word),
            }
        } else {
            text.push(c);
            i += 1;
        }
    }
    flush(&mut text, &mut out);
    out
}

fn read_string(chars: &[char], start: usize) -> (String, usize) {
    let quote = chars[start];
    let mut value = String::new();
    let mut i = start + 1;
    while i < chars.len() && chars[i] != quote {
        if chars[i] == '\\' && i + 1 < chars.len() {
            i += 1;
            match chars[i] {
                'n' => value.push('\n'),
                'r' => value.push('\r'),
                't' => value.push('\t'),
                'u' => {
                    let hex: String = chars[i + 1..(i + 5).min(chars.len())].iter().collect();
                    if let Some(c) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                        value.push(c);
                        i += 4;
                    } else {
                        value.push('u');
                    }
                }
                other => value.push(other),
            }
        } else {
            value.push(chars[i]);
        }
        i += 1;
    }
    (value, (i + 1).min(chars.len()))
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '$'
}

fn is_ident_part(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// `a.b`: `b` is a member, not a name in scope. `a?.b` too.
fn preceded_by_dot(chars: &[char], start: usize) -> bool {
    let mut j = start;
    while j > 0 && chars[j - 1].is_whitespace() {
        j -= 1;
    }
    j > 0 && chars[j - 1] == '.' && !(j > 1 && chars[j - 2] == '.')
}

/// Renames ids in JavaScript source: whole identifiers that are not a
/// member access (`x.foo`), not inside a string or a comment. Template
/// literals are renamed inside, as their `${}` parts are code and their text
/// rarely names an id.
pub(crate) fn rename_ids(src: &str, renames: &BTreeMap<String, String>) -> String {
    if renames.is_empty() {
        return src.to_owned();
    }
    map_names(src, |word, _| renames.get(word).cloned())
}

/// Calls `f` with each name in scope in `src` (an identifier that is not a
/// member, outside strings and comments) and the source after it; where
/// `f` gives a replacement, the name is replaced.
pub(crate) fn map_names(src: &str, mut f: impl FnMut(&str, &[char]) -> Option<String>) -> String {
    let chars: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' || c == '\'' {
            let (_, end) = read_string(&chars, i);
            out.extend(&chars[i..end]);
            i = end;
        } else if c == '/' && chars.get(i + 1) == Some(&'/') {
            out.extend(&chars[i..]);
            break;
        } else if is_ident_start(c) {
            let start = i;
            while i < chars.len() && is_ident_part(chars[i]) {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            // An object literal's key (`{ root: 1 }`) is not a name either,
            // but the converter writes none, and telling one from a ternary's
            // `a ? b : c` needs a parser; members are what matter.
            match (!preceded_by_dot(&chars, start))
                .then(|| f(&word, &chars[i..]))
                .flatten()
            {
                Some(to) => out.push_str(&to),
                None => out.push_str(&word),
            }
        } else if c.is_ascii_digit() {
            // `1e5`'s `e` is not an identifier.
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '.') {
                out.push(chars[i]);
                i += 1;
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// The names in scope that `src` reads (see [`map_names`]).
pub(crate) fn free_names(src: &str) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    map_names(src, |word, _| {
        out.insert(word.to_owned());
        None
    });
    out
}

/// Whether `after`, the source after a name, assigns to a member of it
/// (`.x = 1`, `.x += 1`, `.x++`) rather than reading one.
pub(crate) fn assigns_member(after: &[char]) -> bool {
    if after.first() != Some(&'.') {
        return false;
    }
    let mut i = 1;
    while i < after.len() && is_ident_part(after[i]) {
        i += 1;
    }
    while i < after.len() && after[i].is_whitespace() {
        i += 1;
    }
    let rest: String = after[i..after.len().min(i + 4)].iter().collect();
    if rest.starts_with("++") || rest.starts_with("--") {
        return true;
    }
    let op_end = rest
        .find(|c: char| {
            !matches!(
                c,
                '+' | '-' | '*' | '/' | '%' | '&' | '|' | '^' | '<' | '>' | '?'
            )
        })
        .unwrap_or(rest.len());
    rest[op_end..].starts_with('=') && !rest[op_end..].starts_with("==") && {
        // `<=`, `>=` compare; `<<=`, `>>=` assign.
        let op = &rest[..op_end];
        !matches!(op, "<" | ">") && !(op.is_empty() && rest[1..].starts_with('>'))
    }
}

/// Renames ids in every expression of a value, objects inside it included.
pub(crate) fn rename_value(value: &Value, renames: &BTreeMap<String, String>) -> Value {
    match value {
        Value::Expr(e) => Value::Expr(rename_ids(e, renames)),
        Value::Block(lines) => Value::Block(lines.iter().map(|l| rename_ids(l, renames)).collect()),
        Value::List(items) => Value::List(items.iter().map(|v| rename_value(v, renames)).collect()),
        Value::Object(o) => Value::Object(Box::new(rename_object(o, renames))),
        other => other.clone(),
    }
}

pub(crate) fn rename_object(
    obj: &eldur_qml::Object,
    renames: &BTreeMap<String, String>,
) -> eldur_qml::Object {
    use eldur_qml::Member;
    let mut out = obj.clone();
    if let Some(id) = &obj.id
        && let Some(to) = renames.get(id)
    {
        out.id = Some(to.clone());
    }
    for m in &mut out.members {
        match m {
            Member::PropertyDecl { value: Some(v), .. } | Member::Property { value: v, .. } => {
                *v = rename_value(v, renames);
            }
            Member::Function { body, .. } | Member::Handler { body, .. } => {
                for line in body.iter_mut() {
                    *line = rename_ids(line, renames);
                }
            }
            Member::Behavior { animation, .. } => *animation = rename_object(animation, renames),
            Member::Child(c) => *c = rename_object(c, renames),
            Member::PropertyDecl { value: None, .. }
            | Member::Signal { .. }
            | Member::Comment(_) => {}
        }
    }
    out
}

/// Whether `js` needs parentheses to be an operand: anything but a literal,
/// a name, or a member chain of names.
pub(crate) fn needs_parens(js: &str) -> bool {
    let t = js.trim();
    if t.is_empty() {
        return false;
    }
    if (t.starts_with('"') && t.ends_with('"') && t.len() >= 2 && !t[1..t.len() - 1].contains('"'))
        || t.parse::<f64>().is_ok()
    {
        return t.starts_with('-');
    }
    !t.chars().all(|c| is_ident_part(c) || c == '.')
}

pub(crate) fn paren(js: &str) -> String {
    if needs_parens(js) {
        format!("({js})")
    } else {
        js.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenize_splits_literals_from_text() {
        let tokens = tokenize("Math.min(implicitWidth, 120) + \"px\" + true");
        assert_eq!(
            tokens,
            vec![
                Token::Text("Math.min(implicitWidth, ".into()),
                Token::Lit(Lit::Num(120.0)),
                Token::Text(") + ".into()),
                Token::Lit(Lit::Str("px".into())),
                Token::Text(" + ".into()),
                Token::Lit(Lit::Bool(true)),
            ]
        );
    }

    #[test]
    fn identifiers_with_digits_and_hex_stay_text() {
        assert_eq!(tokenize("x1 + 0xff"), vec![Token::Text("x1 + 0xff".into())]);
    }

    #[test]
    fn free_names_are_names_in_scope() {
        let names = free_names("parent.width + Math.ceil(mark?.x) + \"label\" // other");
        assert_eq!(
            names.into_iter().collect::<Vec<_>>(),
            vec!["Math", "mark", "parent"]
        );
    }

    #[test]
    fn member_assignments_are_told_from_reads() {
        let after = |s: &str| s.chars().collect::<Vec<_>>();
        assert!(assigns_member(&after(".x = 1")));
        assert!(assigns_member(&after(".x += 1")));
        assert!(assigns_member(&after(".x++")));
        assert!(assigns_member(&after(".x >>= 1")));
        assert!(!assigns_member(&after(".x == 1")));
        assert!(!assigns_member(&after(".x <= 1")));
        assert!(!assigns_member(&after(".x >= 1")));
        assert!(!assigns_member(&after(".x => 1")));
        assert!(!assigns_member(&after(".x + 1")));
        assert!(!assigns_member(&after(" + 1")));
    }

    #[test]
    fn rename_is_whole_identifier_outside_strings_and_members() {
        let renames = BTreeMap::from([("label".to_owned(), "text1".to_owned())]);
        assert_eq!(
            rename_ids(
                "label.width + labels + other.label + \"label\" + label",
                &renames
            ),
            "text1.width + labels + other.label + \"label\" + text1"
        );
    }
}
