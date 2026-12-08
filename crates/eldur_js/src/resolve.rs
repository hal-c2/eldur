use std::collections::{HashMap, HashSet};

use oxc_ast::ast::{
    AssignmentExpression, AssignmentTarget, BindingPattern, CallExpression, ChainElement, Class,
    ComputedMemberExpression, Expression, ForOfStatement, ForStatementLeft, Function,
    IdentifierReference, Program, SimpleAssignmentTarget, Statement, StaticMemberExpression,
    TaggedTemplateExpression, UnaryExpression, VariableDeclarationKind, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{IsGlobalReference, ScopeId, Scoping, SymbolId};
use oxc_syntax::operator::UnaryOperator;
use oxc_syntax::scope::ScopeFlags;

use crate::parse::ParsedScript;
use crate::{DomQuery, ScriptInput, ScriptKind};

pub(crate) fn unwrap_parens<'a, 'b>(mut expr: &'b Expression<'a>) -> &'b Expression<'a> {
    while let Expression::ParenthesizedExpression(p) = expr {
        expr = &p.expression;
    }
    expr
}

/// Returns `true` when `expr` is statically guaranteed NOT to evaluate to a DOM
/// `Element` / `Document` / `Window` / QML `QObject` (e.g. object literals,
/// array literals, `new ...` expressions, functions, classes, primitive literals,
/// or unmutated bindings initialized from such expressions).
pub(crate) fn is_statically_non_dom_expr(
    expr: &Expression<'_>,
    scoping: &Scoping,
    non_dom_symbols: &HashSet<SymbolId>,
) -> bool {
    match unwrap_parens(expr) {
        Expression::ObjectExpression(_)
        | Expression::ArrayExpression(_)
        | Expression::NewExpression(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::FunctionExpression(_)
        | Expression::ClassExpression(_)
        | Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::TemplateLiteral(_)
        | Expression::UnaryExpression(_)
        | Expression::BinaryExpression(_)
        | Expression::UpdateExpression(_) => true,
        Expression::Identifier(ident) => ident
            .reference_id
            .get()
            .and_then(|rid| scoping.get_reference(rid).symbol_id())
            .is_some_and(|sym_id| non_dom_symbols.contains(&sym_id)),
        _ => false,
    }
}

pub(crate) fn extract_string_literal(expr: &Expression<'_>) -> Option<String> {
    match unwrap_parens(expr) {
        Expression::StringLiteral(s) => Some(s.value.to_string()),
        Expression::TemplateLiteral(tpl) if tpl.expressions.is_empty() && tpl.quasis.len() == 1 => {
            tpl.quasis
                .first()
                .and_then(|q| q.value.cooked.as_ref())
                .map(ToString::to_string)
        }
        _ => None,
    }
}

pub(crate) fn is_global_ident(expr: &Expression<'_>, name: &str, scoping: &Scoping) -> bool {
    if let Expression::Identifier(ident) = unwrap_parens(expr) {
        ident.name == name && ident.is_global_reference(scoping)
    } else {
        false
    }
}

pub(crate) fn is_global_window(expr: &Expression<'_>, scoping: &Scoping) -> bool {
    let e = unwrap_parens(expr);
    is_global_ident(e, "window", scoping)
        || is_global_ident(e, "globalThis", scoping)
        || is_global_ident(e, "self", scoping)
        || is_global_ident(e, "parent", scoping)
        || is_global_ident(e, "top", scoping)
        || is_global_ident(e, "frames", scoping)
}

/// Adds the names `program` sets as properties of the window (`window.X = v`,
/// `globalThis["X"] ??= v`, `self.X = v`) to `out`. In a browser each is a
/// global binding from then on, which any script can name bare. A function
/// called where it is written passes them in too: a parameter it never
/// assigns is its argument, the window or a string, as the analytics snippet
/// `(function(i, …, r) { i[r] = … })(window, …, 'ga')` has them.
///
/// Adds to `maybe` the names that may be set on the window or not: written
/// through a parameter given the window or a name that its function may
/// replace before the write (through its mapped `arguments` or a direct
/// `eval`), or given after a spread, which leaves its place unknown.
pub(crate) fn collect_window_property_writes_and_maybe(
    program: &Program<'_>,
    scoping: &Scoping,
    out: &mut HashSet<String>,
    maybe: &mut HashSet<String>,
) {
    #[derive(Clone, PartialEq)]
    enum Passed {
        Window,
        Name(String),
    }
    /// What a parameter may have been given, and whether it surely still
    /// holds it.
    struct Param {
        passed: Passed,
        sure: bool,
    }
    struct Writes<'s> {
        scoping: &'s Scoping,
        out: &'s mut HashSet<String>,
        maybe: &'s mut HashSet<String>,
        /// Each parameter's possible arguments: one, when it is known, or
        /// several when a spread before them leaves its place unknown.
        passed: HashMap<SymbolId, Vec<Param>>,
    }
    impl Writes<'_> {
        /// What `expr` may be, each with whether it surely is that: the
        /// window, a string, or a parameter's possible arguments. A
        /// parameter that may hold more than one surely holds none.
        fn values(&self, expr: &Expression<'_>) -> Vec<(Passed, bool)> {
            if is_global_window(expr, self.scoping) {
                return vec![(Passed::Window, true)];
            }
            if let Some(name) = extract_string_literal(expr) {
                return vec![(Passed::Name(name), true)];
            }
            let Expression::Identifier(id) = unwrap_parens(expr) else {
                return Vec::new();
            };
            let Some(params) = id
                .reference_id
                .get()
                .and_then(|r| self.scoping.get_reference(r).symbol_id())
                .and_then(|sym| self.passed.get(&sym))
            else {
                return Vec::new();
            };
            let one = params.len() == 1;
            params
                .iter()
                .map(|p| (p.passed.clone(), one && p.sure))
                .collect()
        }
        /// Whether `expr` is the window: `Some(true)` surely, `Some(false)`
        /// if it may be.
        fn is_window(&self, expr: &Expression<'_>) -> Option<bool> {
            self.values(expr)
                .into_iter()
                .find_map(|(p, sure)| matches!(p, Passed::Window).then_some(sure))
        }
        /// The names `expr` may be, each with whether it surely is that one.
        fn names(&self, expr: &Expression<'_>) -> Vec<(String, bool)> {
            self.values(expr)
                .into_iter()
                .filter_map(|(p, sure)| match p {
                    Passed::Name(n) => Some((n, sure)),
                    Passed::Window => None,
                })
                .collect()
        }
    }
    impl<'a> Visit<'a> for Writes<'_> {
        fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
            let (params, sure) = match unwrap_parens(&it.callee) {
                // `arguments[i] = v` in a sloppy function with simple
                // parameters writes the parameter too, which
                // `symbol_is_mutated` does not see.
                Expression::FunctionExpression(f) => (
                    &f.params.items[..],
                    !arguments_maps_parameters(f, given(&it.arguments), self.scoping)
                        && !f
                            .body
                            .as_ref()
                            .is_some_and(|b| calls_eval_directly(|v| v.visit_function_body(b))),
                ),
                Expression::ArrowFunctionExpression(f) => (
                    &f.params.items[..],
                    !calls_eval_directly(|v| v.visit_arrow_function_body(&f.body)),
                ),
                _ => (&[][..], true),
            };
            // A spread fills any number of parameters, none included, so an
            // argument after one may fill its own place less one for each
            // spread before it, or any later one.
            let mut spreads = 0;
            for (at, arg) in it.arguments.iter().enumerate() {
                let Some(arg) = arg.as_expression() else {
                    spreads += 1;
                    continue;
                };
                let values = self.values(arg);
                if values.is_empty() {
                    continue;
                }
                let first = at - spreads;
                let last = if spreads == 0 {
                    first + 1
                } else {
                    params.len()
                };
                for param in params.get(first..last.max(first)).unwrap_or_default() {
                    let BindingPattern::BindingIdentifier(bind) = &param.pattern else {
                        continue;
                    };
                    let Some(sym) = bind.symbol_id.get() else {
                        continue;
                    };
                    if self.scoping.symbol_is_mutated(sym) {
                        continue;
                    }
                    let possible = self.passed.entry(sym).or_default();
                    for (passed, given) in &values {
                        let sure = sure && *given && spreads == 0;
                        // An argument repeated after a spread fills the same
                        // parameter again: kept once, calls nested through
                        // such parameters would otherwise double the list
                        // at each level. It is sure only if every way it
                        // comes is.
                        match possible.iter_mut().find(|p| p.passed == *passed) {
                            Some(known) => known.sure &= sure,
                            None => possible.push(Param {
                                passed: passed.clone(),
                                sure,
                            }),
                        }
                    }
                }
            }
            walk::walk_call_expression(self, it);
        }

        fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
            let names = match &it.left {
                AssignmentTarget::StaticMemberExpression(m) => self
                    .is_window(&m.object)
                    .map(|sure| vec![(m.property.name.to_string(), sure)])
                    .unwrap_or_default(),
                AssignmentTarget::ComputedMemberExpression(m) => self
                    .is_window(&m.object)
                    .map(|window| {
                        let names = self.names(&m.expression);
                        names
                            .into_iter()
                            .map(|(name, sure)| (name, window && sure))
                            .collect()
                    })
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            for (name, sure) in names {
                if sure {
                    self.out.insert(name);
                } else {
                    self.maybe.insert(name);
                }
            }
            walk::walk_assignment_expression(self, it);
        }
    }
    Writes {
        scoping,
        out,
        maybe,
        passed: HashMap::new(),
    }
    .visit_program(program);
}

/// Whether the body `visit` walks, or a function in it, calls `eval`
/// directly. The code that runs can assign the function's parameters, strict
/// or not, or reach them through `arguments`, unseen by the scoping. A
/// parenthesized `eval` is a direct call too (ECMA-262: a parenthesized
/// expression keeps the reference); `eval?.()` is not. One that names a
/// binding of its own other than the global `eval` is counted all the same.
fn calls_eval_directly(visit: impl FnOnce(&mut DirectEval)) -> bool {
    let mut eval = DirectEval { found: false };
    visit(&mut eval);
    eval.found
}

struct DirectEval {
    found: bool,
}

impl<'a> Visit<'a> for DirectEval {
    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        self.found |= !it.optional
            && matches!(unwrap_parens(&it.callee), Expression::Identifier(id) if id.name == "eval");
        walk::walk_call_expression(self, it);
    }
}

/// How many of a call's arguments are known to fill their own parameter: the
/// ones before the first spread.
fn given(args: &[oxc_ast::ast::Argument<'_>]) -> usize {
    args.iter()
        .take_while(|a| a.as_expression().is_some())
        .count()
}

/// Whether `f` has a mapped `arguments` object through which its parameters
/// may change: a sloppy function with simple parameters whose body (arrow
/// functions included, as they share it) writes an element of `arguments`,
/// calls through one (the callee's `this` is `arguments`), reads or deletes
/// a member that may not be its own (a getter it inherits gets `arguments`
/// as `this`), or lets `arguments` itself go anywhere but a member read.
/// `passed` is how many arguments the call surely passes.
fn arguments_maps_parameters(f: &Function<'_>, passed: usize, scoping: &Scoping) -> bool {
    struct Mentions<'s> {
        scoping: &'s Scoping,
        scope: ScopeId,
        name: Option<SymbolId>,
        /// A `var arguments` whose initializer has run by the point
        /// reached: from then on that binding holds what it was given.
        replaced: Option<SymbolId>,
        passed: usize,
        found: bool,
    }
    impl Mentions<'_> {
        /// Whether `key` is an own data property of a mapped `arguments`
        /// object (ECMA-262 CreateMappedArgumentsObject): its `length`, its
        /// `callee` and an element passed, which nothing here deletes or
        /// redefines. Any other is looked up on its prototype chain.
        fn own_key(&self, key: &str) -> bool {
            key == "length"
                || key == "callee"
                || key
                    .parse::<usize>()
                    .is_ok_and(|i| i < self.passed && i.to_string() == key)
        }
        fn own_computed_key(&self, key: &Expression<'_>) -> bool {
            match unwrap_parens(key) {
                Expression::NumericLiteral(n) => {
                    n.value >= 0.0 && n.value.fract() == 0.0 && n.value < self.passed as f64
                }
                key => extract_string_literal(key).is_some_and(|k| self.own_key(&k)),
            }
        }
        /// Whether `id` is `f`'s own `arguments` object. oxc binds no symbol
        /// to it, so a reference that resolves to a binding outside `f`, or
        /// to `f`'s own name, still names it: inside `f` that binding is
        /// hidden. A `var arguments` in `f` is that object too, as it adds no
        /// binding of its own (ECMA-262 FunctionDeclarationInstantiation).
        /// A function or lexical declaration of that name in `f` leaves `f`
        /// none, and one in a block or an arrow's parameters hides it there.
        /// Once a `var arguments = v` at the top of `f` has run, it is `v`.
        fn is_arguments(&self, id: &IdentifierReference<'_>) -> bool {
            if id.name != "arguments" {
                return false;
            }
            let Some(symbol) = id
                .reference_id
                .get()
                .and_then(|r| self.scoping.get_reference(r).symbol_id())
            else {
                return true;
            };
            if Some(symbol) == self.name {
                return true;
            }
            if Some(symbol) == self.replaced {
                return false;
            }
            let declared = self.scoping.symbol_scope_id(symbol);
            if declared == self.scope {
                let flags = self.scoping.symbol_flags(symbol);
                return !(flags.is_function() || flags.is_block_scoped() || flags.is_class());
            }
            !self.scoping.scope_is_descendant_of(declared, self.scope)
        }
        fn on_arguments(&self, e: &Expression<'_>) -> bool {
            matches!(unwrap_parens(e), Expression::Identifier(id) if self.is_arguments(id))
        }
        fn member_of_arguments(&self, e: &Expression<'_>) -> bool {
            match unwrap_parens(e) {
                Expression::StaticMemberExpression(m) => self.on_arguments(&m.object),
                Expression::ComputedMemberExpression(m) => self.on_arguments(&m.object),
                // `(arguments?.[1])()`: the parentheses keep the reference, so
                // the call's `this` is `arguments` as without the `?.`.
                Expression::ChainExpression(chain) => match &chain.expression {
                    ChainElement::StaticMemberExpression(m) => self.on_arguments(&m.object),
                    ChainElement::ComputedMemberExpression(m) => self.on_arguments(&m.object),
                    _ => false,
                },
                _ => false,
            }
        }
    }
    impl<'a> Visit<'a> for Mentions<'_> {
        // Reached only where `arguments` is not the object of a member read.
        fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
            self.found |= self.is_arguments(it);
        }
        fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
            if self.on_arguments(&it.object) {
                self.found |= !self.own_key(&it.property.name);
            } else {
                walk::walk_static_member_expression(self, it);
            }
        }
        fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'a>) {
            if self.on_arguments(&it.object) {
                self.found |= !self.own_computed_key(&it.expression);
                self.visit_expression(&it.expression);
            } else {
                walk::walk_computed_member_expression(self, it);
            }
        }
        fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
            if let Some(m) = it.as_member_expression() {
                self.found |= self.on_arguments(m.object());
            }
            walk::walk_simple_assignment_target(self, it);
        }
        fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
            self.found |= self.member_of_arguments(&it.callee);
            walk::walk_call_expression(self, it);
        }
        fn visit_tagged_template_expression(&mut self, it: &TaggedTemplateExpression<'a>) {
            self.found |= self.member_of_arguments(&it.tag);
            walk::walk_tagged_template_expression(self, it);
        }
        // An own member deleted is read from the prototype from then on.
        fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
            self.found |=
                it.operator == UnaryOperator::Delete && self.member_of_arguments(&it.argument);
            walk::walk_unary_expression(self, it);
        }
        // A nested function has its own `arguments`.
        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
    }
    let strict = f
        .scope_id
        .get()
        .is_some_and(|scope| scoping.scope_flags(scope).is_strict_mode());
    let simple = f.params.rest.is_none()
        && f.params.items.iter().all(|p| {
            p.initializer.is_none() && matches!(p.pattern, BindingPattern::BindingIdentifier(_))
        });
    // A parameter named `arguments` leaves the function no `arguments`
    // object: that name is the parameter.
    let named_param = f.params.items.iter().any(
        |p| matches!(&p.pattern, BindingPattern::BindingIdentifier(b) if b.name == "arguments"),
    );
    let (Some(body), Some(scope)) = (&f.body, f.scope_id.get()) else {
        return false;
    };
    if strict || !simple || named_param {
        return false;
    }
    let mut mentions = Mentions {
        scoping,
        scope,
        name: f.id.as_ref().and_then(|id| id.symbol_id.get()),
        replaced: None,
        passed,
        found: false,
    };
    // In source order, so that only what follows a `var arguments = v` at
    // the top of the body reads `v`: nothing after it runs before it, as a
    // nested function has its own `arguments` and an arrow is not hoisted.
    // A declarator in a block, a loop or a branch may not run.
    for statement in &body.statements {
        mentions.visit_statement(statement);
        if let Statement::VariableDeclaration(decl) = statement
            && decl.kind == VariableDeclarationKind::Var
        {
            for d in &decl.declarations {
                if let BindingPattern::BindingIdentifier(b) = &d.id
                    && b.name == "arguments"
                    && d.init.is_some()
                {
                    mentions.replaced = b.symbol_id.get();
                }
            }
        }
    }
    mentions.found
}

pub(crate) fn is_global_document(expr: &Expression<'_>, scoping: &Scoping) -> bool {
    let e = unwrap_parens(expr);
    if is_global_ident(e, "document", scoping) {
        return true;
    }
    if let Expression::StaticMemberExpression(member) = e {
        return member.property.name == "document" && is_global_window(&member.object, scoping);
    }
    false
}

/// Recognizes literal DOM queries on unshadowed `document`:
/// `getElementById`, `querySelector`, `querySelectorAll`,
/// `getElementsByClassName`, `getElementsByTagName`.
pub(crate) fn extract_dom_query(expr: &Expression<'_>, scoping: &Scoping) -> Option<DomQuery> {
    let Expression::CallExpression(call) = unwrap_parens(expr) else {
        return None;
    };
    extract_dom_query_from_call(call, scoping)
}

pub(crate) fn extract_dom_query_from_call(
    call: &CallExpression<'_>,
    scoping: &Scoping,
) -> Option<DomQuery> {
    let Expression::StaticMemberExpression(member) = unwrap_parens(&call.callee) else {
        return None;
    };
    if !is_global_document(&member.object, scoping) {
        return None;
    }
    let first_arg = call.arguments.first()?.as_expression()?;
    let lit = extract_string_literal(first_arg)?;
    match member.property.name.as_str() {
        "getElementById" => Some(DomQuery::ById(lit)),
        "querySelector" => Some(DomQuery::Selector(lit)),
        "querySelectorAll" => Some(DomQuery::SelectorAll(lit)),
        "getElementsByClassName" => {
            let classes: Vec<&str> = lit.split_whitespace().collect();
            if classes.is_empty() {
                None
            } else {
                Some(DomQuery::SelectorAll(format!(".{}", classes.join("."))))
            }
        }
        "getElementsByTagName" => {
            let trimmed = lit.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(DomQuery::SelectorAll(trimmed.to_string()))
            }
        }
        _ => None,
    }
}

/// Maps `onclick` -> `Some("click")`, `onkeydown` -> `Some("keydown")`, etc.
pub(crate) fn known_dom_event_from_on_prop(prop: &str) -> Option<&'static str> {
    match prop {
        "onclick" => Some("click"),
        "ondblclick" => Some("dblclick"),
        "oncontextmenu" => Some("contextmenu"),
        "onmousedown" => Some("mousedown"),
        "onmouseup" => Some("mouseup"),
        "onmousemove" => Some("mousemove"),
        "onmouseenter" => Some("mouseenter"),
        "onmouseleave" => Some("mouseleave"),
        "onmouseover" => Some("mouseover"),
        "onmouseout" => Some("mouseout"),
        "onpointerdown" => Some("pointerdown"),
        "onpointermove" => Some("pointermove"),
        "onpointerup" => Some("pointerup"),
        "onpointercancel" => Some("pointercancel"),
        "onpointerenter" => Some("pointerenter"),
        "onpointerleave" => Some("pointerleave"),
        "ontouchstart" => Some("touchstart"),
        "ontouchmove" => Some("touchmove"),
        "ontouchend" => Some("touchend"),
        "ontouchcancel" => Some("touchcancel"),
        "onwheel" => Some("wheel"),
        "onkeydown" => Some("keydown"),
        "onkeyup" => Some("keyup"),
        "onkeypress" => Some("keypress"),
        "oninput" => Some("input"),
        "onchange" => Some("change"),
        "onsubmit" => Some("submit"),
        "onreset" => Some("reset"),
        "onfocus" => Some("focus"),
        "onblur" => Some("blur"),
        "onfocusin" => Some("focusin"),
        "onfocusout" => Some("focusout"),
        "onscroll" => Some("scroll"),
        "ontransitionrun" => Some("transitionrun"),
        "ontransitionstart" => Some("transitionstart"),
        "ontransitionend" => Some("transitionend"),
        "ontransitioncancel" => Some("transitioncancel"),
        "onanimationstart" => Some("animationstart"),
        "onanimationiteration" => Some("animationiteration"),
        "onanimationend" => Some("animationend"),
        "onanimationcancel" => Some("animationcancel"),
        "onresize" => Some("resize"),
        "onload" => Some("load"),
        "onerror" => Some("error"),
        "ondragstart" => Some("dragstart"),
        "ondrag" => Some("drag"),
        "ondragenter" => Some("dragenter"),
        "ondragover" => Some("dragover"),
        "ondragleave" => Some("dragleave"),
        "ondrop" => Some("drop"),
        "onbeforeunload" => Some("beforeunload"),
        "onunload" => Some("unload"),
        "onpagehide" => Some("pagehide"),
        "onpopstate" => Some("popstate"),
        "onhashchange" => Some("hashchange"),
        _ => None,
    }
}

pub(crate) fn normalize_handler_event(event: &str) -> &str {
    if event == "online" {
        "online"
    } else {
        event.strip_prefix("on").unwrap_or(event)
    }
}

pub(crate) fn kebab_to_camel(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut upper_next = false;
    for ch in s.chars() {
        if ch == '-' {
            upper_next = true;
        } else if upper_next {
            for up in ch.to_uppercase() {
                out.push(up);
            }
            upper_next = false;
        } else {
            out.push(ch);
        }
    }
    out
}

/// Resolves an ES module import specifier against the slice of [`ScriptInput`]s
/// provided to the converter. The converter's answer for the importer
/// ([`ScriptInput::imports`]) is final: the module it read, or nothing for a
/// file it could not read, which then rejects as in a browser rather than
/// binding to a file of the same name elsewhere. A specifier it did not answer
/// (a caller with no converter) is matched by name: a module is preferred to a
/// classic script of the same name, and the most exact match wins, the name
/// itself, then the path the specifier makes beside its importer, then a name
/// ending in the specifier's path, the shortest first.
pub(crate) fn resolve_module_specifier(
    importer: &ScriptInput,
    specifier: &str,
    scripts: &[ScriptInput],
) -> Option<usize> {
    if let Some((_, answer)) = importer.imports.iter().find(|(spec, _)| spec == specifier) {
        let name = answer.as_deref()?;
        let named = |module: bool| {
            scripts
                .iter()
                .position(|s| is_loadable(s) && s.kind.is_module() == module && s.name == name)
        };
        return named(true).or_else(|| named(false));
    }
    let importer_name = importer.name.as_str();
    let ranked = |pick: &dyn Fn(&ScriptInput) -> bool| {
        let found = |module: bool| {
            scripts
                .iter()
                .position(|s| is_loadable(s) && s.kind.is_module() == module && pick(s))
        };
        found(true).or_else(|| found(false))
    };
    if let Some(exact) = ranked(&|s| s.name == specifier) {
        return Some(exact);
    }

    if specifier.starts_with("http://")
        || specifier.starts_with("https://")
        || specifier.starts_with("data:")
        || specifier.starts_with("blob:")
    {
        return None;
    }

    // Bare specifiers (neither `./`, `../`, nor `/`) only match if a ScriptInput
    // was explicitly named with that exact bare path or filename.
    let is_relative_or_abs =
        specifier.starts_with("./") || specifier.starts_with("../") || specifier.starts_with('/');
    if !is_relative_or_abs {
        return None;
    }

    let rel = normalize_rel_path(importer_name, specifier);
    if let Some(idx) = ranked(&|s| {
        let norm = normalize_slashes(&s.name);
        norm.trim_start_matches("./").trim_start_matches('/') == rel || norm == rel
    }) {
        return Some(idx);
    }

    let stripped_spec = specifier.trim_start_matches("./").trim_start_matches('/');
    if stripped_spec.is_empty() {
        return None;
    }
    let mut best: Option<(bool, usize, usize)> = None;
    for (idx, candidate) in scripts.iter().enumerate() {
        if !is_loadable(candidate) {
            continue;
        }
        let cand_norm = normalize_slashes(&candidate.name);
        let cand_stripped = cand_norm.trim_start_matches("./").trim_start_matches('/');
        let ends_in_spec = cand_stripped == stripped_spec
            || cand_stripped
                .strip_suffix(stripped_spec)
                .is_some_and(|prefix| prefix.ends_with('/'));
        if !ends_in_spec {
            continue;
        }
        let rank = (!candidate.kind.is_module(), cand_stripped.len(), idx);
        if best.is_none_or(|b| rank < b) {
            best = Some(rank);
        }
    }
    best.map(|(_, _, idx)| idx)
}

/// A script a specifier can name: a file or inline script, not a handler.
fn is_loadable(script: &ScriptInput) -> bool {
    !matches!(
        script.kind,
        ScriptKind::HandlerAttribute { .. } | ScriptKind::WindowHandlerAttribute { .. }
    )
}

fn normalize_slashes(path: &str) -> String {
    path.replace('\\', "/")
}

fn normalize_rel_path(importer_name: &str, specifier: &str) -> String {
    let spec_norm = normalize_slashes(specifier);
    let imp_norm = normalize_slashes(importer_name);
    let mut parts: Vec<&str> = Vec::new();
    if !spec_norm.starts_with('/')
        && let Some((dir, _)) = imp_norm.rsplit_once('/')
    {
        for seg in dir.split('/') {
            if !seg.is_empty() && seg != "." {
                parts.push(seg);
            }
        }
    }
    for seg in spec_norm.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// Collects top-level variables in classic scripts that are bound once across
/// the entire page to a static [`DomQuery`] and never mutated or redeclared.
pub(crate) fn build_cross_script_query_map(
    scripts: &[(usize, &ScriptInput, &ParsedScript<'_>)],
) -> HashMap<String, DomQuery> {
    let mut mutated_globals: HashSet<String> = HashSet::new();
    let mut decl_counts: HashMap<String, usize> = HashMap::new();

    for (_, input, parsed) in scripts {
        let scoping = &parsed.scoping;
        // Record any unresolved global writes (`btn = ...`) across classic/handler scripts.
        for (name, ref_ids) in scoping.root_unresolved_references() {
            for &rid in ref_ids {
                if scoping.get_reference(rid).is_write() {
                    mutated_globals.insert(name.to_string());
                }
            }
        }
        if matches!(input.kind, ScriptKind::Classic) {
            for sym_id in scoping.iter_bindings_in(scoping.root_scope_id()) {
                let name = scoping.symbol_name(sym_id).to_string();
                *decl_counts.entry(name.clone()).or_insert(0) += 1;
                if scoping.symbol_is_mutated(sym_id)
                    || !scoping.symbol_redeclarations(sym_id).is_empty()
                {
                    mutated_globals.insert(name);
                }
            }
        }
    }

    let mut result = HashMap::new();
    for (_, input, parsed) in scripts {
        if !matches!(input.kind, ScriptKind::Classic) {
            continue;
        }
        let scoping = &parsed.scoping;
        let root_scope = scoping.root_scope_id();
        for stmt in &parsed.program.body {
            let Statement::VariableDeclaration(vd) = stmt else {
                continue;
            };
            for decl in &vd.declarations {
                let BindingPattern::BindingIdentifier(bind_id) = &decl.id else {
                    continue;
                };
                let Some(sym_id) = bind_id.symbol_id.get() else {
                    continue;
                };
                if scoping.symbol_scope_id(sym_id) != root_scope {
                    continue;
                }
                let name = bind_id.name.as_str();
                if decl_counts.get(name).copied() != Some(1) || mutated_globals.contains(name) {
                    continue;
                }
                if let Some(init) = &decl.init
                    && let Some(query) = extract_dom_query(init, scoping)
                {
                    result.insert(name.to_string(), query);
                }
            }
        }
    }
    result
}

/// Per-script resolution table mapping single-assignment `SymbolId`s (both
/// top-level and inside functions) to their [`DomQuery`].
pub(crate) struct ScriptQueryBindings<'a> {
    scoping: &'a Scoping,
    is_global_scope_shared: bool,
    /// Single-bound variables (`const btn = document.getElementById('b')`).
    pub symbol_queries: HashMap<SymbolId, DomQuery>,
    /// Loop / `.forEach` element parameters over a `SelectorAll` query
    /// (used by `analyze` to record writes and listeners on collection items).
    pub collection_item_queries: HashMap<SymbolId, DomQuery>,
    /// Unmutated local/module/script symbols initialized to expressions that
    /// statically cannot be DOM nodes (object literals, arrays, `new ...`, functions,
    /// classes, primitive literals).
    pub non_dom_symbols: HashSet<SymbolId>,
    /// `(copy, original)` for each `const b = a;`, which shares `a`'s query.
    aliases: Vec<(SymbolId, SymbolId)>,
    cross_script: &'a HashMap<String, DomQuery>,
}

impl<'a> ScriptQueryBindings<'a> {
    pub(crate) fn build(
        input: &ScriptInput,
        program: &Program<'_>,
        scoping: &'a Scoping,
        cross_script: &'a HashMap<String, DomQuery>,
    ) -> Self {
        let is_global_scope_shared = matches!(
            input.kind,
            ScriptKind::Classic
                | ScriptKind::HandlerAttribute { .. }
                | ScriptKind::WindowHandlerAttribute { .. }
        );
        let mut collector = BindingCollector {
            scoping,
            is_global_scope_shared,
            cross_script,
            direct: HashMap::new(),
            aliases: Vec::new(),
            collection_items: HashMap::new(),
            non_dom_symbols: HashSet::new(),
        };
        collector.visit_program(program);

        // Resolve transitive single-assignment aliases (`const b = a;`).
        for _ in 0..8 {
            let mut progressed = false;
            for &(dst, src) in &collector.aliases {
                if !collector.direct.contains_key(&dst)
                    && let Some(q) = collector.direct.get(&src).cloned()
                {
                    collector.direct.insert(dst, q);
                    progressed = true;
                }
                if collector.non_dom_symbols.contains(&src) && collector.non_dom_symbols.insert(dst)
                {
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
        }

        // Second quick pass for collection loops (`items.forEach(...)` / `for (const el of items)`)
        // where `items` was bound to a `SelectorAll` variable!
        let collection_items = {
            let mut loop_collector = CollectionLoopCollector {
                scoping,
                is_global_scope_shared,
                direct: &collector.direct,
                cross_script,
                collection_items: collector.collection_items,
            };
            loop_collector.visit_program(program);
            loop_collector.collection_items
        };

        Self {
            scoping,
            is_global_scope_shared,
            symbol_queries: collector.direct,
            collection_item_queries: collection_items,
            non_dom_symbols: collector.non_dom_symbols,
            aliases: collector.aliases,
            cross_script,
        }
    }

    /// Stops resolving `symbols`, and every copy of them, to their elements:
    /// each is then a variable holding what its lookup returned when it ran.
    pub(crate) fn forget(&mut self, symbols: impl IntoIterator<Item = SymbolId>) {
        let mut gone: HashSet<SymbolId> = symbols.into_iter().collect();
        loop {
            let before = gone.len();
            for &(copy, original) in &self.aliases {
                if gone.contains(&original) {
                    gone.insert(copy);
                }
            }
            if gone.len() == before {
                break;
            }
        }
        self.symbol_queries.retain(|sym, _| !gone.contains(sym));
    }

    /// Resolves `expr` to a [`DomQuery`] when it is either a direct query call
    /// or a variable bound once to a [`DomQuery`].
    pub(crate) fn resolve_expr(&self, expr: &Expression<'_>) -> Option<DomQuery> {
        let e = unwrap_parens(expr);
        if let Some(q) = extract_dom_query(e, self.scoping) {
            return Some(q);
        }
        if let Expression::Identifier(ident) = e {
            return self.resolve_ident(ident, false);
        }
        None
    }

    /// Resolves `expr` for static analysis, additionally including `.forEach` /
    /// `for..of` element parameters over `SelectorAll` queries.
    pub(crate) fn resolve_expr_for_analysis(&self, expr: &Expression<'_>) -> Option<DomQuery> {
        let e = unwrap_parens(expr);
        if let Some(q) = extract_dom_query(e, self.scoping) {
            return Some(q);
        }
        if let Expression::Identifier(ident) = e {
            return self.resolve_ident(ident, true);
        }
        None
    }

    pub(crate) fn resolve_ident(
        &self,
        ident: &IdentifierReference<'_>,
        include_collection_items: bool,
    ) -> Option<DomQuery> {
        if let Some(rid) = ident.reference_id.get()
            && let Some(sym_id) = self.scoping.get_reference(rid).symbol_id()
        {
            if let Some(q) = self.symbol_queries.get(&sym_id) {
                return Some(q.clone());
            }
            if include_collection_items && let Some(q) = self.collection_item_queries.get(&sym_id) {
                return Some(q.clone());
            }
            return None;
        }
        if self.is_global_scope_shared {
            return self.cross_script.get(ident.name.as_str()).cloned();
        }
        None
    }
}

struct BindingCollector<'a> {
    scoping: &'a Scoping,
    is_global_scope_shared: bool,
    cross_script: &'a HashMap<String, DomQuery>,
    direct: HashMap<SymbolId, DomQuery>,
    aliases: Vec<(SymbolId, SymbolId)>,
    collection_items: HashMap<SymbolId, DomQuery>,
    non_dom_symbols: HashSet<SymbolId>,
}

impl<'a> Visit<'a> for BindingCollector<'_> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if let Some(id) = &it.id
            && let Some(sym_id) = id.symbol_id.get()
            && !self.scoping.symbol_is_mutated(sym_id)
            && self.scoping.symbol_redeclarations(sym_id).is_empty()
        {
            self.non_dom_symbols.insert(sym_id);
        }
        walk::walk_function(self, it, flags);
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        if let Some(id) = &it.id
            && let Some(sym_id) = id.symbol_id.get()
            && !self.scoping.symbol_is_mutated(sym_id)
            && self.scoping.symbol_redeclarations(sym_id).is_empty()
        {
            self.non_dom_symbols.insert(sym_id);
        }
        walk::walk_class(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let BindingPattern::BindingIdentifier(bind_id) = &it.id
            && let Some(sym_id) = bind_id.symbol_id.get()
            && !self.scoping.symbol_is_mutated(sym_id)
            && self.scoping.symbol_redeclarations(sym_id).is_empty()
            && let Some(init) = &it.init
        {
            if let Some(q) = extract_dom_query(init, self.scoping) {
                self.direct.insert(sym_id, q);
            } else if let Expression::Identifier(rhs_id) = unwrap_parens(init) {
                if let Some(rid) = rhs_id.reference_id.get()
                    && let Some(rhs_sym) = self.scoping.get_reference(rid).symbol_id()
                {
                    if !self.scoping.symbol_is_mutated(rhs_sym)
                        && self.scoping.symbol_redeclarations(rhs_sym).is_empty()
                    {
                        self.aliases.push((sym_id, rhs_sym));
                    }
                } else if self.is_global_scope_shared
                    && let Some(q) = self.cross_script.get(rhs_id.name.as_str())
                {
                    self.direct.insert(sym_id, q.clone());
                }
            } else if is_statically_non_dom_expr(init, self.scoping, &self.non_dom_symbols) {
                self.non_dom_symbols.insert(sym_id);
            }
        }
        walk::walk_variable_declarator(self, it);
    }
}

struct CollectionLoopCollector<'a> {
    scoping: &'a Scoping,
    is_global_scope_shared: bool,
    direct: &'a HashMap<SymbolId, DomQuery>,
    cross_script: &'a HashMap<String, DomQuery>,
    collection_items: HashMap<SymbolId, DomQuery>,
}

impl CollectionLoopCollector<'_> {
    fn resolve_collection(&self, expr: &Expression<'_>) -> Option<DomQuery> {
        let e = unwrap_parens(expr);
        if let Some(q @ DomQuery::SelectorAll(_)) = extract_dom_query(e, self.scoping) {
            return Some(q);
        }
        if let Expression::Identifier(ident) = e {
            if let Some(rid) = ident.reference_id.get()
                && let Some(sym_id) = self.scoping.get_reference(rid).symbol_id()
            {
                if let Some(q @ DomQuery::SelectorAll(_)) = self.direct.get(&sym_id) {
                    return Some(q.clone());
                }
                return None;
            }
            if self.is_global_scope_shared
                && let Some(q @ DomQuery::SelectorAll(_)) =
                    self.cross_script.get(ident.name.as_str())
            {
                return Some(q.clone());
            }
        }
        None
    }
}

impl<'a> Visit<'a> for CollectionLoopCollector<'_> {
    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(member) = unwrap_parens(&it.callee)
            && member.property.name == "forEach"
            && let Some(query) = self.resolve_collection(&member.object)
            && let Some(first_arg) = it.arguments.first().and_then(|a| a.as_expression())
        {
            let first_param = match unwrap_parens(first_arg) {
                Expression::ArrowFunctionExpression(arrow) => arrow.params.items.first(),
                Expression::FunctionExpression(func) => func.params.items.first(),
                _ => None,
            };
            if let Some(param) = first_param
                && let BindingPattern::BindingIdentifier(bind_id) = &param.pattern
                && let Some(sym_id) = bind_id.symbol_id.get()
                && !self.scoping.symbol_is_mutated(sym_id)
            {
                self.collection_items.insert(sym_id, query);
            }
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        if let Some(query) = self.resolve_collection(&it.right)
            && let ForStatementLeft::VariableDeclaration(vd) = &it.left
            && let Some(decl) = vd.declarations.first()
            && let BindingPattern::BindingIdentifier(bind_id) = &decl.id
            && let Some(sym_id) = bind_id.symbol_id.get()
            && !self.scoping.symbol_is_mutated(sym_id)
        {
            self.collection_items.insert(sym_id, query);
        }
        walk::walk_for_of_statement(self, it);
    }
}
