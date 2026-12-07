//! HTML's named access on the window: a name no script declares reaches the element
//! with that id. Written back into the source as the lookup it means, so that
//! the analysis and the lowering see one thing and no use of the name can slip past
//! them to a QML id, which is a raw item and not always the page's element.

use std::collections::{BTreeSet, HashSet};

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    CallExpression, Expression, ExpressionStatement, IdentifierReference, ObjectProperty,
    TaggedTemplateExpression, UnaryExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{IsGlobalReference, Scoping};
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::UnaryOperator;

use crate::parse::{ParsedScript, parse_script};
use crate::resolve::{collect_window_property_writes_and_maybe, unwrap_parens};
use crate::{Analysis, ScriptInput, ScriptKind};

/// What the global object has before named access is asked: these win over an
/// element of that name. Chromium's window and its prototype chain, one name a
/// line, from `tools/visual/window_names.mjs`.
const WINDOW_NAMES: &str = include_str!("window_names.txt");

/// Globals a blank page lacks but a page can have: `caches` in a secure
/// context, and `module`, which UMD bundles probe for. `Eldur` is the
/// runtime, which the converter's own scripts call by that name.
const MORE_WINDOW_NAMES: &[&str] = &["caches", "module", "Eldur"];

/// What QML's global object has: measured in qml6 (Qt 6.12) as the names whose
/// `typeof` does not throw in a `.pragma library` script. A page that sets one
/// of these on the window keeps the QML binding for a bare name; any other name
/// it sets there, a polyfilled browser API included, is that window property.
pub(crate) const QML_GLOBAL_NAMES: &[&str] = &[
    "Array",
    "ArrayBuffer",
    "Atomics",
    "Boolean",
    "DataView",
    "Date",
    "Error",
    "EvalError",
    "Float32Array",
    "Float64Array",
    "Function",
    "Infinity",
    "Int16Array",
    "Int32Array",
    "Int8Array",
    "JSON",
    "Map",
    "Math",
    "NaN",
    "Number",
    "Object",
    "Promise",
    "Proxy",
    "QT_TRANSLATE_NOOP",
    "QT_TRID_NOOP",
    "QT_TR_NOOP",
    "Qt",
    "RangeError",
    "ReferenceError",
    "Reflect",
    "RegExp",
    "Set",
    "SharedArrayBuffer",
    "String",
    "Symbol",
    "SyntaxError",
    "TypeError",
    "URIError",
    "URL",
    "URLSearchParams",
    "Uint16Array",
    "Uint32Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "WeakMap",
    "WeakSet",
    "XMLHttpRequest",
    "arguments",
    "console",
    "decodeURI",
    "decodeURIComponent",
    "encodeURI",
    "encodeURIComponent",
    "escape",
    "eval",
    "gc",
    "isFinite",
    "isNaN",
    "parseFloat",
    "parseInt",
    "print",
    "qsTr",
    "qsTrId",
    "qsTranslate",
    "undefined",
    "unescape",
];

struct NameUses<'s> {
    scoping: &'s Scoping,
    names: &'s HashSet<String>,
    /// Those of `names` a script may have set on the window.
    maybe: &'s HashSet<String>,
    edits: Vec<(Span, String)>,
    source: &'s str,
    /// Where an expression statement starts.
    statement_starts: HashSet<u32>,
    /// Where a call's callee or a tag that is a name starts.
    callees: HashSet<u32>,
}

/// How a name is used, which decides what stands for it.
enum Use {
    Value,
    Callee,
    Typeof,
    Delete,
}

impl NameUses<'_> {
    fn names(&self, ident: &IdentifierReference<'_>) -> bool {
        ident.is_global_reference(self.scoping) && self.names.contains(ident.name.as_str())
    }

    /// What stands for `ident`, a name meaning an element. One a script may
    /// have set on the window is that property when the window has it, as
    /// the window's own properties come before named access, and the element
    /// otherwise; a call of it is made on the window, as a bare call of a
    /// window property is.
    fn text(&self, ident: &IdentifierReference<'_>, used: &Use) -> String {
        let name = &ident.name;
        let element = self.lookup(ident);
        let window = self
            .maybe
            .contains(name.as_str())
            .then(|| self.window_at(ident));
        let Some(window) = window else {
            return match used {
                // `typeof` of a name nothing answers to is "undefined", not
                // "object".
                Use::Typeof => format!("({element} || undefined)"),
                // Named access gives no own property of the window, so its
                // `delete` deletes nothing; the lookup still answers `true`.
                Use::Value | Use::Callee | Use::Delete => element,
            };
        };
        let text = match used {
            Use::Value => format!("(\"{name}\" in {window} ? {window}.{name} : {element})"),
            Use::Callee => {
                format!("(\"{name}\" in {window} ? {window} : {{ {name}: {element} }}).{name}")
            }
            Use::Typeof => {
                format!("(\"{name}\" in {window} ? {window}.{name} : ({element} || undefined))")
            }
            // The window's own property goes, and the name is the element
            // again; without one, nothing goes, as in a browser.
            Use::Delete => format!("{window}.{name}"),
        };
        // After a line without a semicolon, a statement starting with `(`
        // would be a call of that line's value.
        if self.statement_starts.contains(&ident.span.start) {
            format!("0, {text}")
        } else {
            text
        }
    }

    /// The element `ident` names, looked up in the page's document. The
    /// page's own `document` is kept where nothing hides it, as the analysis
    /// reads a lookup on it for an element it can name statically; where a
    /// binding hides it, the runtime's document, which no page binding hides.
    fn lookup(&self, ident: &IdentifierReference<'_>) -> String {
        let hidden = ident.reference_id.get().is_some_and(|r| {
            let scope = self.scoping.get_reference(r).scope_id();
            self.scoping
                .find_binding(scope, "document".into())
                .is_some()
        });
        let document = if hidden { "Eldur.document" } else { "document" };
        format!("{document}.getElementById(\"{}\")", ident.name)
    }

    /// A name for the window that no binding hides where `ident` is. The
    /// page's own names come first, as they read best; where bindings hide
    /// all of them, the runtime's window, which the lowering names a page's
    /// `window` by anyway, still answers.
    fn window_at(&self, ident: &IdentifierReference<'_>) -> &'static str {
        let Some(reference) = ident.reference_id.get() else {
            return "Eldur.window";
        };
        let scope = self.scoping.get_reference(reference).scope_id();
        ["window", "globalThis", "self"]
            .into_iter()
            .find(|w| self.scoping.find_binding(scope, (*w).into()).is_none())
            .unwrap_or("Eldur.window")
    }
}

impl<'a> Visit<'a> for NameUses<'_> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if self.names(it) {
            let used = if self.callees.contains(&it.span.start) {
                Use::Callee
            } else {
                Use::Value
            };
            self.edits.push((it.span, self.text(it, &used)));
        }
    }

    fn visit_expression_statement(&mut self, it: &ExpressionStatement<'a>) {
        self.statement_starts.insert(it.span.start);
        walk::walk_expression_statement(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::Identifier(ident) = unwrap_parens(&it.callee) {
            self.callees.insert(ident.span.start);
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_tagged_template_expression(&mut self, it: &TaggedTemplateExpression<'a>) {
        if let Expression::Identifier(ident) = unwrap_parens(&it.tag) {
            self.callees.insert(ident.span.start);
        }
        walk::walk_tagged_template_expression(self, it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        let used = match it.operator {
            UnaryOperator::Typeof => Some(Use::Typeof),
            UnaryOperator::Delete => Some(Use::Delete),
            _ => None,
        };
        if let Some(used) = used
            && let Expression::Identifier(ident) = unwrap_parens(&it.argument)
            && self.names(ident)
        {
            // A `delete` keeps its operand's parentheses: without them
            // `delete(X)` would run into what replaces `X`.
            let span = match used {
                Use::Delete => ident.span,
                _ => it.argument.span(),
            };
            self.edits.push((span, self.text(ident, &used)));
            return;
        }
        walk::walk_unary_expression(self, it);
    }

    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        if it.shorthand
            && let Expression::Identifier(ident) = &it.value
            && self.names(ident)
        {
            let span = ident.span;
            let key = &self.source[span.start as usize..span.end as usize];
            self.edits
                .push((span, format!("{key}: {}", self.text(ident, &Use::Value))));
            return;
        }
        walk::walk_object_property(self, it);
    }
}

/// Writes every use of a name meaning an element as its lookup; says whether any
/// source changed, and so whether `analysis` has to be taken again.
///
/// A name means an element when nothing declares or assigns it, the window has no
/// such property (its own or one a script sets), and an element can have it as an id: `ids` is what the page
/// wrote, and the script may write more. When a script computes an id, any such
/// name can be one, so an undeclared name reads as null rather than throwing.
/// A name a script may have set on the window, or not, is read from the
/// window when it has it and is the element otherwise.
pub fn resolve_named_elements(
    scripts: &mut [ScriptInput],
    ids: &BTreeSet<String>,
    analysis: &Analysis,
) -> bool {
    let allocator = Allocator::default();
    let parsed: Vec<Option<ParsedScript<'_>>> = scripts
        .iter()
        .map(|s| parse_script(&allocator, s).ok())
        .collect();
    let mut taken: HashSet<String> = WINDOW_NAMES
        .lines()
        .chain(QML_GLOBAL_NAMES.iter().copied())
        .chain(MORE_WINDOW_NAMES.iter().copied())
        .map(str::to_owned)
        .collect();
    let mut free: HashSet<String> = HashSet::new();
    let mut maybe: HashSet<String> = HashSet::new();
    for (script, parsed) in scripts.iter().zip(&parsed) {
        let Some(parsed) = parsed else { continue };
        let scoping = &parsed.scoping;
        for (name, refs) in scoping.root_unresolved_references() {
            free.insert(name.to_string());
            if refs.iter().any(|&r| scoping.get_reference(r).is_write()) {
                taken.insert(name.to_string());
            }
        }
        if matches!(script.kind, ScriptKind::Classic) {
            for sym in scoping.iter_bindings_in(scoping.root_scope_id()) {
                taken.insert(scoping.symbol_name(sym).to_string());
            }
        }
        // The window's own properties come before named access.
        collect_window_property_writes_and_maybe(&parsed.program, scoping, &mut taken, &mut maybe);
    }
    let names: HashSet<String> = free
        .into_iter()
        .filter(|n| {
            !taken.contains(n)
                && (ids.contains(n)
                    || analysis.written_ids.contains(n)
                    || analysis.writes_computed_id)
        })
        .collect();
    if names.is_empty() {
        return false;
    }
    let mut changed = false;
    let mut rewritten = Vec::with_capacity(scripts.len());
    for (script, parsed) in scripts.iter().zip(&parsed) {
        let Some(parsed) = parsed else {
            rewritten.push(None);
            continue;
        };
        let mut uses = NameUses {
            scoping: &parsed.scoping,
            names: &names,
            maybe: &maybe,
            edits: Vec::new(),
            source: &script.source,
            statement_starts: HashSet::new(),
            callees: HashSet::new(),
        };
        uses.visit_program(&parsed.program);
        uses.edits.sort_by_key(|e| std::cmp::Reverse(e.0.start));
        let mut source = script.source.clone();
        for (span, text) in &uses.edits {
            source.replace_range(span.start as usize..span.end as usize, text);
        }
        changed |= !uses.edits.is_empty();
        rewritten.push(Some(source));
    }
    drop(parsed);
    for (script, source) in scripts.iter_mut().zip(rewritten) {
        if let Some(source) = source {
            script.source = source;
        }
    }
    changed
}
