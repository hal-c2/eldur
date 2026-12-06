//! Test support: reads QML as `eldur_qml`'s writer prints it back into a
//! `Document`, so test renderings can be written as `.qml` files. It knows
//! the writer's layout (one member per line, blocks and objects in braces),
//! not QML in general.

#![allow(dead_code)]

use eldur_qml::{Color, Document, Import, Member, Object, Value};

pub fn parse(text: &str) -> Result<Document, String> {
    let mut p = Parser {
        s: text.chars().collect(),
        i: 0,
    };
    let mut doc = Document::default();
    loop {
        p.skip_blank();
        if p.eat("//") {
            let line = p.rest_of_line();
            if doc.imports.is_empty() && doc.pragmas.is_empty() {
                doc.header
                    .push(line.strip_prefix(' ').unwrap_or(&line).to_owned());
            }
        } else if p.eat_word("pragma") {
            doc.pragmas.push(p.rest_of_line().trim().to_owned());
        } else if p.eat_word("import") {
            let line = p.rest_of_line();
            let line = line.trim();
            let (uri, alias) = match line.split_once(" as ") {
                Some((u, a)) => (u.trim(), Some(a.trim().to_owned())),
                None => (line, None),
            };
            let (uri, version) = match uri.split_once(' ') {
                Some((u, v)) if !u.starts_with('"') => (u, Some(v.trim().to_owned())),
                _ => (uri, None),
            };
            doc.imports.push(Import {
                uri: uri.to_owned(),
                version,
                alias,
            });
        } else {
            break;
        }
    }
    doc.root = p.object()?;
    p.skip_blank();
    if p.i < p.s.len() {
        return Err(p.error("text after the root object"));
    }
    Ok(doc)
}

struct Parser {
    s: Vec<char>,
    i: usize,
}

impl Parser {
    fn error(&self, what: &str) -> String {
        let line = self.s[..self.i.min(self.s.len())]
            .iter()
            .filter(|c| **c == '\n')
            .count()
            + 1;
        format!("line {line}: {what}")
    }

    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    fn skip_blank(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.i += 1;
        }
    }

    fn skip_spaces(&mut self) {
        while self.peek().is_some_and(|c| c == ' ' || c == '\t') {
            self.i += 1;
        }
    }

    fn starts(&self, s: &str) -> bool {
        s.chars()
            .enumerate()
            .all(|(k, c)| self.s.get(self.i + k) == Some(&c))
    }

    fn eat(&mut self, s: &str) -> bool {
        if self.starts(s) {
            self.i += s.chars().count();
            true
        } else {
            false
        }
    }

    fn eat_word(&mut self, w: &str) -> bool {
        let n = w.chars().count();
        if self.starts(w)
            && !self
                .s
                .get(self.i + n)
                .is_some_and(|c| c.is_alphanumeric() || *c == '_')
        {
            self.i += n;
            true
        } else {
            false
        }
    }

    fn rest_of_line(&mut self) -> String {
        let start = self.i;
        while self.peek().is_some_and(|c| c != '\n') {
            self.i += 1;
        }
        self.s[start..self.i].iter().collect()
    }

    fn name(&mut self) -> String {
        let start = self.i;
        while self
            .peek()
            .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.' || c == '$')
        {
            self.i += 1;
        }
        self.s[start..self.i].iter().collect()
    }

    fn object(&mut self) -> Result<Object, String> {
        self.skip_blank();
        let type_name = self.name();
        if type_name.is_empty() {
            return Err(self.error("expected an object"));
        }
        self.skip_spaces();
        if !self.eat("{") {
            return Err(self.error("expected `{` after the type name"));
        }
        let mut obj = Object::new(type_name);
        loop {
            self.skip_blank();
            if self.eat("}") {
                return Ok(obj);
            }
            if self.peek().is_none() {
                return Err(self.error("unclosed object"));
            }
            self.member(&mut obj)?;
        }
    }

    fn member(&mut self, obj: &mut Object) -> Result<(), String> {
        if self.eat("//") {
            let line = self.rest_of_line();
            obj.members.push(Member::Comment(
                line.strip_prefix(' ').unwrap_or(&line).to_owned(),
            ));
            return Ok(());
        }
        let mut required = false;
        let mut readonly = false;
        loop {
            if self.eat_word("required") {
                required = true;
            } else if self.eat_word("readonly") {
                readonly = true;
            } else {
                break;
            }
            self.skip_spaces();
        }
        if self.eat_word("property") {
            self.skip_spaces();
            let ty = self.name();
            self.skip_spaces();
            let name = self.name();
            self.skip_spaces();
            let value = if self.eat(":") {
                Some(self.value()?)
            } else {
                None
            };
            obj.members.push(Member::PropertyDecl {
                ty,
                name,
                value,
                readonly,
                required,
            });
            return Ok(());
        }
        if self.eat_word("signal") {
            self.skip_spaces();
            let name = self.name();
            let params = self.params();
            let params = params
                .iter()
                .filter_map(|p| p.split_once(' '))
                .map(|(t, n)| (t.to_owned(), n.trim().to_owned()))
                .collect();
            obj.members.push(Member::Signal { name, params });
            return Ok(());
        }
        if self.eat_word("function") {
            self.skip_spaces();
            let name = self.name();
            let params = self.params();
            self.skip_spaces();
            if !self.eat("{") {
                return Err(self.error("expected a function body"));
            }
            let body = self.block_lines();
            obj.members.push(Member::Function { name, params, body });
            return Ok(());
        }
        if self.eat_word("Behavior") {
            self.skip_spaces();
            self.eat_word("on");
            self.skip_spaces();
            let property = self.name();
            self.skip_spaces();
            self.eat("{");
            let animation = self.object()?;
            self.skip_blank();
            self.eat("}");
            obj.members.push(Member::Behavior {
                property,
                animation,
            });
            return Ok(());
        }
        let start = self.i;
        let name = self.name();
        self.skip_spaces();
        if self.peek() == Some('{') {
            self.i = start;
            let child = self.object()?;
            obj.members.push(Member::Child(child));
            return Ok(());
        }
        if !self.eat(":") {
            return Err(self.error(&format!("expected `:` after {name}")));
        }
        self.skip_spaces();
        if name == "id" {
            obj.id = Some(self.name());
            return Ok(());
        }
        let last = name.rsplit('.').next().unwrap_or(&name);
        let is_handler = last.len() > 2
            && last.starts_with("on")
            && last[2..].starts_with(|c: char| c.is_ascii_uppercase());
        if is_handler {
            let mut params = Vec::new();
            if self.peek() == Some('(') {
                params = self.params();
                self.skip_spaces();
                self.eat("=>");
                self.skip_spaces();
            }
            let body = if self.eat("{") {
                self.block_lines()
            } else {
                vec![self.rest_of_line().trim().to_owned()]
            };
            obj.members.push(Member::Handler { name, params, body });
            return Ok(());
        }
        let value = self.value()?;
        obj.members.push(Member::Property { name, value });
        Ok(())
    }

    fn params(&mut self) -> Vec<String> {
        self.skip_spaces();
        if !self.eat("(") {
            return Vec::new();
        }
        let start = self.i;
        while self.peek().is_some_and(|c| c != ')') {
            self.i += 1;
        }
        let inner: String = self.s[start..self.i].iter().collect();
        self.eat(")");
        inner
            .split(',')
            .map(|p| p.trim().to_owned())
            .filter(|p| !p.is_empty())
            .collect()
    }

    /// The lines up to the `}` that closes the `{` just eaten.
    fn block_lines(&mut self) -> Vec<String> {
        let start = self.i;
        let mut depth = 1;
        while let Some(c) = self.peek() {
            match c {
                '"' | '\'' => self.skip_string(),
                '{' => {
                    depth += 1;
                    self.i += 1;
                }
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    self.i += 1;
                }
                _ => self.i += 1,
            }
        }
        let inner: String = self.s[start..self.i].iter().collect();
        self.eat("}");
        inner
            .lines()
            .map(str::trim_end)
            .filter(|l| !l.trim().is_empty())
            .map(str::to_owned)
            .collect()
    }

    fn skip_string(&mut self) {
        let quote = self.s[self.i];
        self.i += 1;
        while let Some(c) = self.peek() {
            self.i += 1;
            if c == '\\' {
                self.i += 1;
            } else if c == quote {
                break;
            }
        }
    }

    fn value(&mut self) -> Result<Value, String> {
        self.skip_spaces();
        if self.eat("{") {
            return Ok(Value::Block(self.block_lines()));
        }
        if self.peek().is_some_and(|c| c.is_ascii_uppercase()) {
            let save = self.i;
            let _ = self.name();
            self.skip_spaces();
            let object = self.peek() == Some('{');
            self.i = save;
            if object {
                return Ok(Value::Object(Box::new(self.object()?)));
            }
        }
        if self.peek() == Some('[') {
            let save = self.i;
            self.i += 1;
            self.skip_spaces();
            if self.peek() == Some('\n') {
                let mut items = Vec::new();
                loop {
                    self.skip_blank();
                    if self.eat("]") {
                        return Ok(Value::List(items));
                    }
                    items.push(self.value()?);
                    self.skip_blank();
                    self.eat(",");
                }
            }
            self.i = save;
        }
        let line = self.rest_of_line();
        let t = line.trim();
        Ok(literal(t).unwrap_or_else(|| Value::Expr(t.to_owned())))
    }
}

fn literal(t: &str) -> Option<Value> {
    if t == "true" || t == "false" {
        return Some(Value::Bool(t == "true"));
    }
    if let Ok(n) = t.parse::<f64>() {
        return Some(Value::Number(n));
    }
    let inner = t.strip_prefix('"')?.strip_suffix('"')?;
    if let Some(c) = color(inner) {
        return Some(Value::Color(c));
    }
    unescape(inner).map(Value::String)
}

/// The text of a string literal the writer quoted, or `None` when the
/// quotes do not enclose one literal (`"a" + "b"`).
fn unescape(inner: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return None,
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    Some(out)
}

/// `#rrggbb` and `#aarrggbb`, as the converter writes colours.
fn color(s: &str) -> Option<Color> {
    let hex = s.strip_prefix('#')?;
    let byte = |k: usize| u8::from_str_radix(hex.get(k..k + 2)?, 16).ok();
    match hex.len() {
        6 => Some(Color::rgba(byte(0)?, byte(2)?, byte(4)?, 255)),
        8 => Some(Color::rgba(byte(2)?, byte(4)?, byte(6)?, byte(0)?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn round_trips_writer_output() {
        let text = r##"// Generated

import QtQuick
import QtQuick.Controls.Basic

Button {
    id: root
    property string eldurDomText: "Go"

    signal picked(string name)

    text: "Go"
    font.pixelSize: 13
    palette.buttonText: "#ffffff"
    background: Rectangle {
        color: "#7a4a00"
        radius: 999
    }
    implicitHeight: contentItem.implicitHeight + topPadding

    function f(a) {
        return a + 1
    }

    onClicked: root.picked("x")
    onPressedChanged: {
        console.log(1)
        console.log(2)
    }

    // <span class="dot">
    Rectangle {
        Layout.preferredWidth: 12
    }
}
"##;
        let doc = super::parse(text).expect("parses");
        assert_eq!(doc.to_qml(), text);
    }
}
