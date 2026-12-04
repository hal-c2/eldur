//! What a classic script that only writes fixed markup into the document
//! writes. Such a script (`document.write('<map>…</map>')`) runs while the
//! page is parsed, and what it writes is parsed right after its `</script>`;
//! the converter parses that markup with the rest of the page, since the
//! drawn document has no parser to run it through later.

use oxc_allocator::Allocator;
use oxc_ast::ast::{Argument, BinaryExpression, Expression, Statement};
use oxc_parser::Parser;
use oxc_span::SourceType;
use oxc_syntax::operator::BinaryOperator;

/// The markup `source` writes when each of its statements is a
/// `document.write(…)` or `document.writeln(…)` of string literals (joined
/// with `+` or as templates without substitutions), or `None` when it does
/// anything else, does not parse, or writes a script (which would run in
/// the middle of the page's parse, before what follows it).
pub fn written_markup(source: &str) -> Option<String> {
    let allocator = Allocator::default();
    let ret = Parser::new(&allocator, source, SourceType::script()).parse();
    if ret.panicked || !ret.diagnostics.is_empty() || ret.program.body.is_empty() {
        return None;
    }
    let mut out = String::new();
    for stmt in &ret.program.body {
        let Statement::ExpressionStatement(es) = stmt else {
            return None;
        };
        let Expression::CallExpression(call) = es.expression.without_parentheses() else {
            return None;
        };
        let Expression::StaticMemberExpression(callee) = call.callee.without_parentheses() else {
            return None;
        };
        let Expression::Identifier(object) = &callee.object else {
            return None;
        };
        let line = match (object.name.as_str(), callee.property.name.as_str()) {
            ("document", "write") => false,
            ("document", "writeln") => true,
            _ => return None,
        };
        for arg in &call.arguments {
            let Some(expr) = arg_expression(arg) else {
                return None;
            };
            constant_string(expr, &mut out)?;
        }
        if line {
            out.push('\n');
        }
    }
    if out.to_ascii_lowercase().contains("<script") {
        return None;
    }
    Some(out)
}

fn arg_expression<'a, 'b>(arg: &'b Argument<'a>) -> Option<&'b Expression<'a>> {
    match arg {
        Argument::SpreadElement(_) => None,
        _ => Some(arg.to_expression()),
    }
}

fn constant_string(expr: &Expression<'_>, out: &mut String) -> Option<()> {
    match expr.without_parentheses() {
        Expression::StringLiteral(s) => {
            out.push_str(s.value.as_str());
            Some(())
        }
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
            for q in &t.quasis {
                out.push_str(q.value.cooked.as_ref()?.as_str());
            }
            Some(())
        }
        Expression::BinaryExpression(b) => concatenation(b, out),
        _ => None,
    }
}

fn concatenation(b: &BinaryExpression<'_>, out: &mut String) -> Option<()> {
    if b.operator != BinaryOperator::Addition {
        return None;
    }
    constant_string(&b.left, out)?;
    constant_string(&b.right, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_writes_give_their_markup() {
        assert_eq!(
            written_markup(r#"document.write('<map name=""><area alt="<\'>"><\/map>');"#).as_deref(),
            Some(r#"<map name=""><area alt="<'>"></map>"#)
        );
        assert_eq!(
            written_markup("document.write('<p>' + \"a\" + `b`); document.writeln('<br>')").as_deref(),
            Some("<p>ab<br>\n")
        );
    }

    #[test]
    fn anything_else_is_not_expanded() {
        assert_eq!(written_markup("document.write(x)"), None);
        assert_eq!(written_markup("document.write('a'); f()"), None);
        assert_eq!(written_markup("doc.write('a')"), None);
        assert_eq!(written_markup("document.write(`${x}`)"), None);
        assert_eq!(written_markup("document.write('a' - 'b')"), None);
        assert_eq!(written_markup(""), None);
        assert_eq!(written_markup("document.write('<SCRIPT>f()<\\/script>')"), None);
    }
}
