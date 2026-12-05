use std::collections::{HashMap, HashSet};

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    ArrowFunctionExpression, BigIntLiteral, BindingIdentifier, BindingPattern, CallExpression,
    Class, ClassElement, Expression, ForOfStatement, Function, ImportExpression, NewExpression,
    ObjectAssignmentTarget, ObjectPattern, Program, RegExpFlags, RegExpLiteral, Statement,
    StaticBlock, VariableDeclaration, VariableDeclarationKind, VariableDeclarator, WithStatement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_semantic::{IsGlobalReference, Scoping, SemanticBuilder};
use oxc_span::{SourceType, Span};
use oxc_syntax::scope::{ScopeFlags, ScopeId};

use crate::resolve::{extract_string_literal, is_global_document, is_global_window, unwrap_parens};
use crate::{Diagnostic, ScriptInput, ScriptKind, Severity};

pub(crate) struct ParsedScript<'a> {
    pub program: Program<'a>,
    pub scoping: Scoping,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TopDeclKind {
    VarOrFunc,
    Lexical,
}

pub(crate) fn source_type_for(kind: &ScriptKind) -> SourceType {
    match kind {
        ScriptKind::Classic => SourceType::script(),
        ScriptKind::Module | ScriptKind::ImportedModule => SourceType::mjs(),
        // HTML event handler attributes execute inside an implicit function body,
        // so top-level `return false` is valid syntax.
        ScriptKind::HandlerAttribute { .. } | ScriptKind::WindowHandlerAttribute { .. } => {
            SourceType::cjs()
        }
    }
}

pub(crate) fn line_for_offset(source: &str, line_offset: u32, byte_offset: usize) -> u32 {
    let clamped = byte_offset.min(source.len());
    let newlines = source.as_bytes()[..clamped]
        .iter()
        .fold(0u32, |acc, &b| acc.saturating_add(u32::from(b == b'\n')));
    line_offset.max(1).saturating_add(newlines)
}

pub(crate) fn line_for_span(input: &ScriptInput, span: Span) -> u32 {
    line_for_offset(&input.source, input.line_offset, span.start as usize)
}

pub(crate) fn parse_script<'a>(
    allocator: &'a Allocator,
    input: &'a ScriptInput,
) -> Result<ParsedScript<'a>, Vec<Diagnostic>> {
    let to_diag = |message: &str, first_offset: Option<u32>| Diagnostic {
        severity: Severity::Error,
        source: input.name.clone(),
        line: first_offset
            .map(|off| line_for_offset(&input.source, input.line_offset, off as usize))
            .or_else(|| Some(input.line_offset.max(1))),
        message: message.to_string(),
    };

    let source_type = source_type_for(&input.kind);
    let ret = Parser::new(allocator, &input.source, source_type).parse();
    if ret.panicked || !ret.diagnostics.is_empty() {
        let mut diags: Vec<Diagnostic> = ret
            .diagnostics
            .iter()
            .map(|d| to_diag(&d.message, d.labels.first().map(|l| l.offset())))
            .collect();
        if diags.is_empty() {
            diags.push(Diagnostic {
                severity: Severity::Error,
                source: input.name.clone(),
                line: Some(input.line_offset.max(1)),
                message: "JavaScript parser aborted on input".to_string(),
            });
        }
        return Err(diags);
    }

    let sem_ret = SemanticBuilder::new()
        .with_check_syntax_error(true)
        .build(&ret.program);
    if !sem_ret.diagnostics.is_empty() {
        let diags = sem_ret
            .diagnostics
            .iter()
            .map(|d| to_diag(&d.message, d.labels.first().map(|l| l.offset())))
            .collect();
        return Err(diags);
    }

    let scoping = sem_ret.semantic.into_scoping();
    Ok(ParsedScript {
        program: ret.program,
        scoping,
    })
}

/// Checks browser global scope lexical redeclaration rules across classic `<script>` tags.
///
/// In browsers, redeclaring a top-level `let`/`const`/`class` binding in a subsequent
/// classic script (or after an earlier `var`/`function` of the same name) is a `SyntaxError`
/// that aborts the offending script before any of its bindings or statements take effect.
pub(crate) struct GlobalDeclTracker {
    decls: HashMap<String, TopDeclKind>,
}

impl GlobalDeclTracker {
    pub(crate) fn new() -> Self {
        Self {
            decls: HashMap::new(),
        }
    }

    pub(crate) fn check_and_register(
        &mut self,
        input: &ScriptInput,
        program: &Program<'_>,
    ) -> Result<(), Vec<Diagnostic>> {
        if !matches!(input.kind, ScriptKind::Classic) {
            return Ok(());
        }

        let mut script_decls: Vec<(String, TopDeclKind, Span)> = Vec::new();
        for stmt in &program.body {
            match stmt {
                Statement::VariableDeclaration(vd) => {
                    let kind = match vd.kind {
                        VariableDeclarationKind::Var => TopDeclKind::VarOrFunc,
                        VariableDeclarationKind::Let
                        | VariableDeclarationKind::Const
                        | VariableDeclarationKind::Using
                        | VariableDeclarationKind::AwaitUsing => TopDeclKind::Lexical,
                    };
                    for decl in &vd.declarations {
                        let mut idents = Vec::new();
                        collect_binding_identifiers(&decl.id, &mut idents);
                        for ident in idents {
                            script_decls.push((ident.name.to_string(), kind, ident.span));
                        }
                    }
                }
                Statement::FunctionDeclaration(func) => {
                    if let Some(id) = &func.id {
                        script_decls.push((id.name.to_string(), TopDeclKind::VarOrFunc, id.span));
                    }
                }
                Statement::ClassDeclaration(cls) => {
                    if let Some(id) = &cls.id {
                        script_decls.push((id.name.to_string(), TopDeclKind::Lexical, id.span));
                    }
                }
                _ => {
                    let mut collector = HoistedVarCollector {
                        out: &mut script_decls,
                    };
                    collector.visit_statement(stmt);
                }
            }
        }

        let mut errors = Vec::new();
        for (name, kind, span) in &script_decls {
            if let Some(&prev) = self.decls.get(name.as_str())
                && (prev == TopDeclKind::Lexical || *kind == TopDeclKind::Lexical)
            {
                errors.push(Diagnostic {
                    severity: Severity::Error,
                    source: input.name.clone(),
                    line: Some(line_for_span(input, *span)),
                    message: format!("Identifier '{name}' has already been declared"),
                });
            }
        }

        if !errors.is_empty() {
            return Err(errors);
        }

        for (name, kind, _) in script_decls {
            self.decls.insert(name, kind);
        }
        Ok(())
    }
}

pub(crate) fn collect_hoisted_var_names(stmt: &Statement<'_>, out: &mut HashSet<String>) {
    let mut decls = Vec::new();
    let mut collector = HoistedVarCollector { out: &mut decls };
    collector.visit_statement(stmt);
    for (name, _, _) in decls {
        out.insert(name);
    }
}

struct HoistedVarCollector<'a> {
    out: &'a mut Vec<(String, TopDeclKind, Span)>,
}

impl<'a> Visit<'a> for HoistedVarCollector<'_> {
    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        if it.kind == VariableDeclarationKind::Var {
            for decl in &it.declarations {
                let mut idents = Vec::new();
                collect_binding_identifiers(&decl.id, &mut idents);
                for ident in idents {
                    self.out
                        .push((ident.name.to_string(), TopDeclKind::VarOrFunc, ident.span));
                }
            }
        }
        walk::walk_variable_declaration(self, it);
    }

    fn visit_function(&mut self, _it: &Function<'a>, _flags: ScopeFlags) {
        // Do not descend into function bodies; `var` inside a function is function-scoped.
    }

    fn visit_arrow_function_expression(&mut self, _it: &ArrowFunctionExpression<'a>) {
        // Do not descend into arrow function bodies.
    }

    fn visit_class(&mut self, _it: &Class<'a>) {
        // Do not descend into class bodies.
    }
}

pub(crate) fn collect_binding_identifiers<'a, 'b>(
    pattern: &'b BindingPattern<'a>,
    out: &mut Vec<&'b BindingIdentifier<'a>>,
) {
    match pattern {
        BindingPattern::BindingIdentifier(id) => out.push(id),
        BindingPattern::ObjectPattern(obj) => {
            for prop in &obj.properties {
                collect_binding_identifiers(&prop.value, out);
            }
            if let Some(rest) = &obj.rest {
                collect_binding_identifiers(&rest.argument, out);
            }
        }
        BindingPattern::ArrayPattern(arr) => {
            for elem in arr.elements.iter().flatten() {
                collect_binding_identifiers(elem, out);
            }
            if let Some(rest) = &arr.rest {
                collect_binding_identifiers(&rest.argument, out);
            }
        }
        BindingPattern::AssignmentPattern(assign) => {
            collect_binding_identifiers(&assign.left, out);
        }
    }
}

/// Checks whether an `async` function body contains constructs (`super` or
/// unshadowed `arguments`) that cannot be lowered into an inner `function*()`.
pub(crate) fn async_body_has_unlowerable_constructs(
    func_scope_id: Option<ScopeId>,
    scoping: &Scoping,
    body_fn: impl FnOnce(&mut AsyncHazardFinder<'_>),
) -> bool {
    let mut finder = AsyncHazardFinder {
        scoping,
        func_scope_id,
        nested_non_arrow_depth: 0,
        has_hazard: false,
    };
    body_fn(&mut finder);
    finder.has_hazard
}

/// A static block runs as a function called with the class as `this`,
/// where `super` would not reach the class's parent.
pub(crate) fn static_block_uses_super(block: &StaticBlock<'_>, scoping: &Scoping) -> bool {
    async_body_has_unlowerable_constructs(block.scope_id.get(), scoping, |finder| {
        for stmt in &block.body {
            finder.visit_statement(stmt);
        }
    })
}

pub(crate) struct AsyncHazardFinder<'a> {
    scoping: &'a Scoping,
    func_scope_id: Option<ScopeId>,
    nested_non_arrow_depth: u32,
    has_hazard: bool,
}

impl<'a> Visit<'a> for AsyncHazardFinder<'_> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.nested_non_arrow_depth += 1;
        walk::walk_function(self, it, flags);
        self.nested_non_arrow_depth -= 1;
    }

    fn visit_super(&mut self, _it: &oxc_ast::ast::Super) {
        if self.nested_non_arrow_depth == 0 {
            self.has_hazard = true;
        }
    }

    fn visit_identifier_reference(&mut self, it: &oxc_ast::ast::IdentifierReference<'a>) {
        if self.nested_non_arrow_depth == 0 && it.name == "arguments" {
            let shadowed_in_async = it
                .reference_id
                .get()
                .and_then(|rid| self.scoping.get_reference(rid).symbol_id())
                .is_some_and(|sid| {
                    let decl_scope = self.scoping.symbol_scope_id(sid);
                    self.func_scope_id.is_some_and(|fs| {
                        decl_scope == fs || self.scoping.scope_is_descendant_of(decl_scope, fs)
                    })
                });
            if !shadowed_in_async {
                self.has_hazard = true;
            }
        }
    }
}

/// Scans a parsed script for JS engine or browser features that QML 6.11
/// does not support (or only stubs) and returns [`Severity::Unsupported`]
/// diagnostics, and a [`Severity::Error`] for syntax QML's engine cannot parse
/// and the rewrite does not lower: page.js is one script to QML, so such a
/// script is left out, as a browser without the syntax fails only that script.
pub(crate) fn collect_unsupported_diagnostics(
    input: &ScriptInput,
    program: &Program<'_>,
    scoping: &Scoping,
    scripts: &[ScriptInput],
) -> Vec<Diagnostic> {
    let mut checker = UnsupportedChecker {
        input,
        scoping,
        scripts,
        async_depth: 0,
        lowered_rest: HashSet::new(),
        diagnostics: Vec::new(),
    };
    checker.visit_program(program);
    checker.diagnostics
}

struct UnsupportedChecker<'a> {
    input: &'a ScriptInput,
    scoping: &'a Scoping,
    /// The page's scripts, so an `import()` of one of its modules, which the
    /// rewrite resolves, is not reported.
    scripts: &'a [ScriptInput],
    async_depth: u32,
    /// Object patterns whose rest the rewrite lowers, by span start.
    lowered_rest: HashSet<u32>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> UnsupportedChecker<'a> {
    fn report(&mut self, span: Span, msg: impl Into<String>) {
        self.diagnostics.push(Diagnostic {
            severity: Severity::Unsupported,
            source: self.input.name.clone(),
            line: Some(line_for_span(self.input, span)),
            message: msg.into(),
        });
    }

    /// Syntax QML's engine cannot parse (measured in qml6): the script is left out.
    fn unparsable(&mut self, span: Span, msg: &str) {
        self.diagnostics.push(Diagnostic {
            severity: Severity::Error,
            source: self.input.name.clone(),
            line: Some(line_for_span(self.input, span)),
            message: format!("{msg}: QML cannot parse it, so this script is left out"),
        });
    }

    fn check_regex_pattern_and_flags(&mut self, span: Span, pattern: &str, flags_str: &str) {
        if flags_str.contains('s') || flags_str.contains('d') || flags_str.contains('v') {
            self.report(
                span,
                format!("RegExp flags '{flags_str}' use features unsupported by QML's JS engine"),
            );
        }
        if let Some(reason) = detect_unsupported_regex_syntax(pattern) {
            self.report(span, reason);
        }
    }
}

impl<'a> Visit<'a> for UnsupportedChecker<'_> {
    fn visit_big_int_literal(&mut self, it: &BigIntLiteral<'a>) {
        self.unparsable(it.span, "a BigInt literal");
    }

    fn visit_reg_exp_literal(&mut self, it: &RegExpLiteral<'a>) {
        let mut flags = String::new();
        if it.regex.flags.contains(RegExpFlags::S) {
            flags.push('s');
        }
        if it.regex.flags.contains(RegExpFlags::D) {
            flags.push('d');
        }
        if it.regex.flags.contains(RegExpFlags::V) {
            flags.push('v');
        }
        if !flags.is_empty() {
            self.unparsable(it.span, &format!("RegExp literal flags '{flags}'"));
        }
        if let Some(reason) = detect_unsupported_regex_syntax(it.regex.pattern.text.as_str()) {
            self.report(it.span, reason);
        }
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let BindingPattern::ObjectPattern(obj) = &it.id
            && it.init.is_some()
            && obj
                .rest
                .as_ref()
                .is_some_and(|r| matches!(r.argument, BindingPattern::BindingIdentifier(_)))
            && obj
                .properties
                .iter()
                .all(|p| !p.computed && p.key.static_name().is_some())
        {
            self.lowered_rest.insert(obj.span.start);
        }
        walk::walk_variable_declarator(self, it);
    }

    fn visit_object_pattern(&mut self, it: &ObjectPattern<'a>) {
        if it.rest.is_some() && !self.lowered_rest.contains(&it.span.start) {
            self.unparsable(it.span, "object rest in this position");
        }
        walk::walk_object_pattern(self, it);
    }

    fn visit_object_assignment_target(&mut self, it: &ObjectAssignmentTarget<'a>) {
        if it.rest.is_some() {
            self.unparsable(it.span, "object rest in an assignment");
        }
        walk::walk_object_assignment_target(self, it);
    }

    fn visit_import_expression(&mut self, it: &ImportExpression<'a>) {
        // The rewrite reports the rare page module it still cannot resolve.
        if dynamic_import_of_page_module(self.input, it, self.scripts).is_some() {
            walk::walk_import_expression(self, it);
            return;
        }
        let what = match extract_string_literal(&it.source) {
            Some(spec) => format!("import('{spec}')"),
            None => "import() of a computed specifier".to_string(),
        };
        self.report(
            it.span,
            format!(
                "dynamic {what} cannot load a module in QML: the promise rejects as for a missing module"
            ),
        );
        walk::walk_import_expression(self, it);
    }

    fn visit_with_statement(&mut self, it: &WithStatement<'a>) {
        self.report(it.span, "'with' statement is not supported in QML");
        walk::walk_with_statement(self, it);
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        if it.r#await {
            self.unparsable(it.span, "'for await...of'");
        }
        walk::walk_for_of_statement(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if it.r#async && it.generator {
            self.unparsable(it.span, "an async generator function");
        } else if it.r#async
            && let Some(body) = &it.body
            && async_body_has_unlowerable_constructs(it.scope_id.get(), self.scoping, |finder| {
                finder.visit_function_body(body);
            })
        {
            self.unparsable(
                it.span,
                "an async function using 'super' or 'arguments', which cannot be lowered",
            );
        }

        let prev = self.async_depth;
        if it.r#async {
            self.async_depth += 1;
        } else {
            self.async_depth = 0;
        }
        walk::walk_function(self, it, flags);
        self.async_depth = prev;
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        if it.r#async
            && async_body_has_unlowerable_constructs(it.scope_id.get(), self.scoping, |finder| {
                finder.visit_arrow_function_body(&it.body);
            })
        {
            self.unparsable(
                it.span,
                "an async arrow function using 'super' or 'arguments', which cannot be lowered",
            );
        }

        let prev = self.async_depth;
        if it.r#async {
            self.async_depth += 1;
        } else {
            self.async_depth = 0;
        }
        walk::walk_arrow_function_expression(self, it);
        self.async_depth = prev;
    }

    fn visit_await_expression(&mut self, it: &oxc_ast::ast::AwaitExpression<'a>) {
        if self.async_depth == 0 {
            self.report(it.span, "top-level 'await' is not supported in QML scripts");
        }
        walk::walk_await_expression(self, it);
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        for elem in &it.body.body {
            match elem {
                ClassElement::StaticBlock(sb) if static_block_uses_super(sb, self.scoping) => {
                    self.unparsable(
                        sb.span,
                        "a class static block using 'super', which cannot be lowered",
                    );
                }
                ClassElement::StaticBlock(_) => {}
                ClassElement::AccessorProperty(acc) => {
                    self.unparsable(acc.span, "a class 'accessor' field");
                }
                ClassElement::PropertyDefinition(prop) => {
                    if matches!(prop.key, oxc_ast::ast::PropertyKey::PrivateIdentifier(_)) {
                        self.unparsable(prop.span, "a private class field");
                    } else if prop.computed {
                        self.unparsable(
                            prop.span,
                            "a computed class field, which cannot be lowered",
                        );
                    }
                }
                ClassElement::MethodDefinition(method) => {
                    if matches!(method.key, oxc_ast::ast::PropertyKey::PrivateIdentifier(_)) {
                        self.unparsable(method.span, "a private class method");
                    }
                }
                ClassElement::TSIndexSignature(_) => {}
            }
        }
        walk::walk_class(self, it);
    }

    fn visit_identifier_reference(&mut self, it: &oxc_ast::ast::IdentifierReference<'a>) {
        if !it.is_global_reference(self.scoping) {
            return;
        }
        if let Some(msg) = unsupported_global_diagnostic(it.name.as_str(), false) {
            self.report(it.span, msg);
        }
    }

    fn visit_static_member_expression(&mut self, it: &oxc_ast::ast::StaticMemberExpression<'a>) {
        // The runtime's media devices are real ones, not a stub; the
        // navigator's other parts still are.
        if it.property.name == "mediaDevices"
            && is_global_or_window_member(&it.object, "navigator", self.scoping)
        {
            return;
        }
        if is_global_window(&it.object, self.scoping)
            && let Some(msg) = unsupported_global_diagnostic(it.property.name.as_str(), true)
        {
            self.report(it.span, msg);
        }
        walk::walk_static_member_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        let callee = unwrap_parens(&it.callee);
        if is_global_or_window_member(callee, "RegExp", self.scoping) {
            check_regexp_ctor_args(self, it.span, &it.arguments);
        } else if let Expression::StaticMemberExpression(member) = callee
            && is_global_document(&member.object, self.scoping)
            && (member.property.name == "write" || member.property.name == "writeln")
        {
            self.report(it.span, "document.write() is not supported in QML");
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        let callee = unwrap_parens(&it.callee);
        if is_global_or_window_member(callee, "RegExp", self.scoping) {
            check_regexp_ctor_args(self, it.span, &it.arguments);
        }
        if is_global_or_window_member(callee, "RTCPeerConnection", self.scoping) {
            self.report(
                it.span,
                "RTCPeerConnection needs Ljós's Ljos.WebRtc module; under qml6 it throws NotSupportedError",
            );
        }
        walk::walk_new_expression(self, it);
    }
}

fn unsupported_global_diagnostic(name: &str, window_qualified: bool) -> Option<&'static str> {
    match name {
        "BigInt" => Some("BigInt is not supported by QML's JS engine"),
        "Intl" => Some("Intl is not supported by QML's JS engine"),
        "Worker" => Some("Worker is not supported in QML"),
        "location" => Some(if window_qualified {
            "'window.location' is only stubbed in QML"
        } else {
            "'location' is only stubbed in QML"
        }),
        "history" => Some(if window_qualified {
            "'window.history' is only stubbed in QML"
        } else {
            "'history' is only stubbed in QML"
        }),
        "navigator" => Some(if window_qualified {
            "'window.navigator' is only stubbed in QML"
        } else {
            "'navigator' is only stubbed in QML"
        }),
        "eval" => Some("'eval' bypasses static DOM rewriting in QML"),
        "Function" => Some("'Function' constructor bypasses static DOM rewriting in QML"),
        "confirm" => Some("synchronous 'confirm()' cannot block in QML"),
        "prompt" => Some("synchronous 'prompt()' cannot block in QML"),
        _ => None,
    }
}

fn is_global_or_window_member(expr: &Expression<'_>, name: &str, scoping: &Scoping) -> bool {
    match unwrap_parens(expr) {
        Expression::Identifier(id) => id.name == name && id.is_global_reference(scoping),
        Expression::StaticMemberExpression(member) => {
            member.property.name == name && is_global_window(&member.object, scoping)
        }
        _ => false,
    }
}

fn check_regexp_ctor_args(
    checker: &mut UnsupportedChecker<'_>,
    span: Span,
    args: &[oxc_ast::ast::Argument<'_>],
) {
    let pat = args
        .first()
        .and_then(|a| a.as_expression())
        .and_then(extract_string_literal)
        .unwrap_or_default();
    let flags = args
        .get(1)
        .and_then(|a| a.as_expression())
        .and_then(extract_string_literal)
        .unwrap_or_default();
    if !pat.is_empty() || !flags.is_empty() {
        checker.check_regex_pattern_and_flags(span, &pat, &flags);
    }
}

fn detect_unsupported_regex_syntax(pattern: &str) -> Option<&'static str> {
    let bytes = pattern.as_bytes();
    let mut i = 0;
    let mut in_char_class = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                // Skip escaped character.
                i += 2;
                continue;
            }
            b'[' if !in_char_class => {
                in_char_class = true;
            }
            b']' if in_char_class => {
                in_char_class = false;
            }
            b'(' if !in_char_class
                && bytes.get(i + 1) == Some(&b'?')
                && bytes.get(i + 2) == Some(&b'<') =>
            {
                return match bytes.get(i + 3) {
                    Some(b'=' | b'!') => {
                        Some("RegExp lookbehind assertions are not supported by QML's JS engine")
                    }
                    _ => Some("RegExp named capture groups are not supported by QML's JS engine"),
                };
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The page module `import(...)` names, when its specifier is a string literal
/// with no options and it resolves to one of the page's module scripts: one the
/// converter inlines, so the import can resolve to its namespace.
pub(crate) fn dynamic_import_of_page_module(
    importer: &ScriptInput,
    it: &ImportExpression<'_>,
    scripts: &[ScriptInput],
) -> Option<usize> {
    if it.options.is_some() {
        return None;
    }
    let spec = extract_string_literal(&it.source)?;
    crate::resolve::resolve_module_specifier(importer, &spec, scripts)
        .filter(|&idx| scripts[idx].kind.is_module())
}

/// The modules a script asks for, in source order, each once: a module's
/// static `import`/`export ... from` specifiers, and any script's `import()`
/// specifiers that are literal strings. A script that does not parse asks for
/// nothing; its parse errors are reported where it is converted.
pub(crate) fn module_requests(input: &ScriptInput) -> Vec<String> {
    let allocator = Allocator::default();
    let ret = Parser::new(&allocator, &input.source, source_type_for(&input.kind)).parse();
    if ret.panicked {
        return Vec::new();
    }
    let mut finder = RequestFinder::default();
    if input.kind.is_module() {
        for stmt in &ret.program.body {
            let source = match stmt {
                Statement::ImportDeclaration(d) => Some(&d.source),
                Statement::ExportAllDeclaration(d) => Some(&d.source),
                Statement::ExportFromDeclaration(d) => Some(&d.source),
                _ => None,
            };
            if let Some(source) = source {
                finder
                    .requests
                    .push((source.span.start, source.value.to_string()));
            }
        }
    }
    finder.visit_program(&ret.program);
    finder.requests.sort_by_key(|(at, _)| *at);
    let mut seen = std::collections::HashSet::new();
    finder
        .requests
        .into_iter()
        .filter_map(|(_, spec)| seen.insert(spec.clone()).then_some(spec))
        .collect()
}

/// See [`crate::frame_requests`].
pub(crate) fn frame_requests(input: &ScriptInput) -> Vec<String> {
    literal_sets(input, |name| matches!(name, "src" | "data"), true)
}

/// See [`crate::handler_sources`].
pub(crate) fn handler_sources(input: &ScriptInput) -> Vec<String> {
    literal_sets(
        input,
        |name| {
            name.len() > 2
                && name
                    .get(..2)
                    .is_some_and(|on| on.eq_ignore_ascii_case("on"))
        },
        false,
    )
}

/// The literal values a script gives the attributes `wanted` accepts through
/// `setAttribute`, and, when `properties`, through assigning the property of
/// the same name, in source order, each once.
fn literal_sets(input: &ScriptInput, wanted: fn(&str) -> bool, properties: bool) -> Vec<String> {
    let allocator = Allocator::default();
    let ret = Parser::new(&allocator, &input.source, source_type_for(&input.kind)).parse();
    if ret.panicked {
        return Vec::new();
    }
    let mut finder = LiteralSetFinder {
        wanted,
        properties,
        found: Vec::new(),
    };
    finder.visit_program(&ret.program);
    let mut seen = std::collections::HashSet::new();
    finder
        .found
        .into_iter()
        .filter(|value| seen.insert(value.clone()))
        .collect()
}

struct LiteralSetFinder {
    wanted: fn(&str) -> bool,
    properties: bool,
    found: Vec<String>,
}

impl<'a> Visit<'a> for LiteralSetFinder {
    fn visit_assignment_expression(&mut self, it: &oxc_ast::ast::AssignmentExpression<'a>) {
        if self.properties
            && it.operator == oxc_syntax::operator::AssignmentOperator::Assign
            && let oxc_ast::ast::AssignmentTarget::StaticMemberExpression(member) = &it.left
            && (self.wanted)(member.property.name.as_str())
            && let Some(value) = extract_string_literal(&it.right)
        {
            self.found.push(value);
        }
        walk::walk_assignment_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Some(member) = it.callee.as_member_expression()
            && member.static_property_name() == Some("setAttribute")
            && let [name, value] = it.arguments.as_slice()
            && let (Some(name), Some(value)) = (
                name.as_expression().and_then(extract_string_literal),
                value.as_expression().and_then(extract_string_literal),
            )
            && (self.wanted)(&name.to_ascii_lowercase())
        {
            self.found.push(value);
        }
        walk::walk_call_expression(self, it);
    }
}

#[derive(Default)]
struct RequestFinder {
    requests: Vec<(u32, String)>,
}

impl<'a> Visit<'a> for RequestFinder {
    fn visit_import_expression(&mut self, it: &ImportExpression<'a>) {
        if let Some(spec) = extract_string_literal(&it.source) {
            self.requests.push((it.span.start, spec));
        }
        walk::walk_import_expression(self, it);
    }
}
