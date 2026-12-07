use std::collections::{HashMap, HashSet};

use oxc_ast::ast::{
    ArrowFunctionBody, ArrowFunctionExpression, AssignmentExpression, AssignmentTarget,
    AssignmentTargetPropertyIdentifier, AwaitExpression, BinaryExpression, BindingIdentifier,
    BindingPattern, BindingProperty, BlockStatement, CallExpression, CatchClause, ChainElement,
    Class, ClassElement, ClassType, ComputedMemberExpression, Expression, ExpressionStatement,
    ForInStatement, ForOfStatement, ForStatement, Function, FunctionBody, IdentifierReference,
    ImportExpression, MethodDefinition, MethodDefinitionKind, ObjectExpression, ObjectProperty,
    ObjectPropertyKind, PropertyDefinition, PropertyKey, ReturnStatement, SimpleAssignmentTarget,
    Statement, StaticBlock, StaticMemberExpression, TaggedTemplateExpression, UnaryExpression,
    UpdateExpression, VariableDeclaration, VariableDeclarationKind, VariableDeclarator,
    YieldExpression,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{IsGlobalReference, Scoping, SymbolId};
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{AssignmentOperator, UnaryOperator};
use oxc_syntax::scope::ScopeFlags;

use crate::edit::SpanEditor;
use crate::parse::{
    async_body_has_unlowerable_constructs, collect_binding_identifiers, static_block_uses_super,
};
use crate::resolve::{
    ScriptQueryBindings, extract_dom_query_from_call, extract_string_literal, is_global_document,
    is_global_ident, is_global_window, is_statically_non_dom_expr, known_dom_event_from_on_prop,
    unwrap_parens,
};
use crate::{DomQuery, DomResolver, EventBinding, QmlTarget, TargetKind};

/// Shared counters and generated top-level artifacts across all scripts in `page.js`.
#[derive(Default)]
pub(crate) struct SharedRewriteState {
    pub next_uid: u32,
    pub generated_decls: Vec<String>,
    pub bindings: Vec<EventBinding>,
    /// `(qml_id, event)` -> `slot_var_name` for dynamic `.on<event> = ...`
    pub prop_handler_slots: HashMap<(String, String), String>,
    /// Set of `(qml_id, event)` pairs that need dynamic slot assignment rather than
    /// single top-level static hoisting.
    pub dynamic_on_props: HashSet<(String, String)>,
    /// Set of `(qml_id, event)` pairs whose `addEventListener` calls must go through
    /// `Eldur.listen` rather than single top-level static hoisting because the script
    /// registers multiple listeners, removes listeners, or dispatches events dynamically.
    pub dynamic_listener_events: HashSet<(String, String)>,
    /// `Analysis::reads_attributes`.
    pub reads_attributes: bool,
    /// `Analysis::needs_cascade`: `visible` alone would be undone by the next
    /// restyle, which only hears about inline `display` through `setStyle`.
    pub keeps_cascade: bool,
    /// `Analysis::dispatch_by_path`: Main.qml sets handler attributes by
    /// name, from the table page.js hands the realm.
    pub dispatch_by_path: bool,
    /// Tracks which `(qml_id, event)` pairs already have a forwarding `EventBinding`
    /// registered for `Eldur.listen` / `Eldur.dispatchEvent`.
    pub dynamic_listener_slots: HashSet<(String, String)>,
    pub redispatching_slots: Vec<String>,
    /// Every name the page's scripts declare, in any scope, or reference
    /// without declaring, and every name generated so far, so a generated
    /// name neither collides with nor hides one of them.
    pub used_names: HashSet<String>,
    /// The generated names that are the same wherever they are used, such
    /// as a param-less `catch`'s parameter, by their base.
    pub fixed_names: HashMap<String, String>,
    /// Names a script sets on the window that no classic script declares and
    /// the window does not have itself: a bare reference to one is that
    /// property, as in a browser, where the window's properties are global
    /// bindings. QML's global object takes no new properties.
    pub window_globals: HashSet<String>,
    /// Names, of those [`Self::window_globals`] leaves out, a script may
    /// have set on the window, through a parameter its function may have
    /// replaced first: a bare reference to one is that property only when
    /// the window has it.
    pub maybe_window_globals: HashSet<String>,
    /// Names the page's scripts declare a setter for, in a class or an
    /// object literal. Qt 6.12.0's V4 throws `TypeError` after running such a
    /// setter when a strict assignment names the property (`o.name = v` or
    /// `o["name"] = v`) and the setter gave the receiver a property it did not
    /// have; a key the compiler cannot see as a name, `o[("name")]`, takes
    /// the path that does not.
    pub setter_names: HashSet<String>,
    /// The page names of lazy modules' `let`, `const` and `class` bindings,
    /// and of the placeholders a cycle reads them by. Each holds
    /// [`TdzHelpers::sentinel`] until its declaration runs, as a binding in
    /// its temporal dead zone: QML takes a `let` named before its declaration
    /// in page.js for an error, so these are `var`s.
    pub tdz_names: HashSet<String>,
    pub tdz: Option<TdzHelpers>,
    /// What the page's `DOMContentLoaded` and `load` listeners and
    /// `window.onload` are kept in, named the first time any script uses
    /// them, at its top level or in a function.
    pub lifecycle: Lifecycle,
}

/// The page's `DOMContentLoaded` and `load` listener arrays, fired in that
/// order once every script has run, and `window.onload`'s variable with the
/// function the `load` array calls it by. `decls` holds the declarations of
/// the names made since the page last took them.
#[derive(Default)]
pub(crate) struct Lifecycle {
    pub ready_queue: Option<String>,
    pub load_queue: Option<String>,
    pub window_onload: Option<String>,
    pub decls: Vec<String>,
}

/// The functions page.js checks a lazy module's lexical bindings with. All
/// are function declarations, so they exist before any binding is declared.
#[derive(Clone)]
pub(crate) struct TdzHelpers {
    /// What an uninitialized binding holds: a function nothing else has.
    pub sentinel: String,
    /// Throws the `ReferenceError` of a binding read before it is initialized.
    pub error: String,
    /// `set(value, current, name)`: `value`, or that error if `current` is
    /// the sentinel; a `let` assigned before its declaration runs.
    pub set: String,
    /// `const_write(uninitialized, name)`: throws for an assignment to a
    /// `const` or an import.
    pub const_write: String,
}

/// How a binding in a lazy module's temporal dead zone may be written.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TdzKind {
    Let,
    Const,
    /// An import of one: never writable.
    Import,
}

#[derive(Clone, Copy)]
pub(crate) struct TdzBinding {
    pub kind: TdzKind,
    /// Where its own declaration ends: code after it in the function (or
    /// module top level) it is declared in, outside any nested function or
    /// class, always finds it initialized, and reads it unchecked.
    pub declared_at: Option<u32>,
    /// The function and class depth of a binding
    /// [`AstLowerer::declare_late_bindings_early`] declared at the top of its
    /// scope; `None` for a lazy module's, at its top level. Its page name is
    /// local, so it is not one of [`SharedRewriteState::tdz_names`].
    pub local: Option<(u32, u32)>,
}

impl SharedRewriteState {
    /// The first line of a function Main.qml calls with its event (a
    /// binding, without `dispatch_by_path`): the event is the host's, and the
    /// page holds the realm's (docs/spec/script-worker.md, The membrane). With
    /// `dispatch_by_path` the realm calls it from the handler table, with its own.
    pub(crate) fn host_event_entry(&self) -> &'static str {
        if self.dispatch_by_path {
            ""
        } else {
            "    event = Eldur.toRealm(event);\n"
        }
    }

    /// The page's `load` listener array, or its `DOMContentLoaded` one.
    pub(crate) fn lifecycle_queue(&mut self, load: bool) -> String {
        let named = if load {
            self.lifecycle.load_queue.clone()
        } else {
            self.lifecycle.ready_queue.clone()
        };
        if let Some(queue) = named {
            return queue;
        }
        let queue = self.alloc_fn_name(if load {
            "__eldur_load_listeners"
        } else {
            "__eldur_ready_listeners"
        });
        self.lifecycle.decls.push(format!("var {queue} = [];"));
        if load {
            self.lifecycle.load_queue = Some(queue.clone());
        } else {
            self.lifecycle.ready_queue = Some(queue.clone());
        }
        queue
    }

    /// The function the `load` listeners call `window.onload`'s handler by;
    /// `Eldur.setOnload` keeps the handler on it, and a read gets it there.
    pub(crate) fn window_onload(&mut self) -> String {
        if let Some(call) = &self.lifecycle.window_onload {
            return call.clone();
        }
        let call = self.alloc_fn_name("__eldur_call_window_onload");
        self.lifecycle.decls.push(format!(
            "function {call}() {{\n    var handler = {call}.handler;\n    if (typeof handler === \"function\") {{\n        handler.call(Eldur.window, Eldur.event(\"load\", Eldur.window, null));\n    }}\n}}"
        ));
        self.lifecycle.window_onload = Some(call.clone());
        call
    }

    pub(crate) fn fresh_id(&mut self) -> u32 {
        let id = self.next_uid;
        self.next_uid += 1;
        id
    }

    pub(crate) fn alloc_fn_name(&mut self, base: &str) -> String {
        if self.used_names.insert(base.to_string()) {
            return base.to_string();
        }
        let mut suffix = 2u32;
        loop {
            let candidate = format!("{base}_{suffix}");
            if self.used_names.insert(candidate.clone()) {
                return candidate;
            }
            suffix += 1;
        }
    }

    /// A name for `base`'s use that is the same each time it is asked for;
    /// it may stand in several scopes, as none of the page's names has it.
    pub(crate) fn fixed_name(&mut self, base: &str) -> String {
        if let Some(found) = self.fixed_names.get(base) {
            return found.clone();
        }
        let name = self.alloc_fn_name(base);
        self.fixed_names.insert(base.to_string(), name.clone());
        name
    }

    /// A temporary named `base` and a fresh number.
    pub(crate) fn fresh_temp(&mut self, base: &str) -> String {
        let id = self.fresh_id();
        self.alloc_fn_name(&format!("{base}{id}"))
    }

    /// The helpers checking lazy modules' lexical bindings, declared once.
    pub(crate) fn tdz_helpers(&mut self) -> TdzHelpers {
        if let Some(found) = &self.tdz {
            return found.clone();
        }
        let helpers = TdzHelpers {
            sentinel: self.alloc_fn_name("__eldur_tdz"),
            error: self.alloc_fn_name("__eldur_tdz_error"),
            set: self.alloc_fn_name("__eldur_tdz_set"),
            const_write: self.alloc_fn_name("__eldur_const_write"),
        };
        let TdzHelpers {
            sentinel,
            error,
            set,
            const_write,
        } = &helpers;
        self.generated_decls
            .push(format!("function {sentinel}() {{}}"));
        self.generated_decls.push(format!(
            "function {error}(name) {{\n    throw new ReferenceError(\"Cannot access '\" + name + \"' before initialization\");\n}}"
        ));
        self.generated_decls.push(format!(
            "function {set}(value, current, name) {{\n    if (current === {sentinel}) {error}(name);\n    return value;\n}}"
        ));
        self.generated_decls.push(format!(
            "function {const_write}(uninitialized, name) {{\n    if (uninitialized) {error}(name);\n    throw new TypeError(\"Assignment to constant variable.\");\n}}"
        ));
        self.tdz = Some(helpers.clone());
        helpers
    }

    /// `emitted` names a lazy module's lexical binding, or a placeholder for one.
    pub(crate) fn add_tdz_name(&mut self, emitted: &str) {
        self.tdz_helpers();
        self.tdz_names.insert(emitted.to_string());
    }

    /// `emitted`, the page name of a binding that may be uninitialized, read
    /// as `name` is in the source.
    pub(crate) fn tdz_read(&self, emitted: &str, name: &str) -> Option<String> {
        let helpers = self.tdz.as_ref()?;
        self.tdz_names.contains(emitted).then(|| {
            format!(
                "({emitted} === {} ? {}({name:?}) : {emitted})",
                helpers.sentinel, helpers.error
            )
        })
    }

    pub(crate) fn ensure_prop_handler_slot(&mut self, target: &QmlTarget, event: &str) -> String {
        let key = (target.qml_id.clone(), event.to_string());
        if let Some(existing) = self.prop_handler_slots.get(&key) {
            return existing.clone();
        }
        let safe_ev = sanitize_ident(event);
        let slot_var = self.alloc_fn_name(&format!("__eldur_prop_{safe_ev}_{}", target.qml_id));
        let fn_name = self.alloc_fn_name(&format!("__eldur_on_{safe_ev}_{}_prop", target.qml_id));
        self.generated_decls.push(format!("var {slot_var} = null;"));
        self.generated_decls.push(format!(
            "function {fn_name}(event) {{\n{}    if ({slot_var}) {{\n        {slot_var}.call(Eldur.wrap({}), event);\n    }}\n}}",
            self.host_event_entry(),
            target.qml_id
        ));
        self.bindings.push(EventBinding {
            target: target.clone(),
            event: event.to_string(),
            function: fn_name,
        });
        self.prop_handler_slots.insert(key, slot_var.clone());
        slot_var
    }

    pub(crate) fn register_dynamic_listener_slot(&mut self, target: &QmlTarget, event: &str) {
        let key = (target.qml_id.clone(), event.to_string());
        if !self.dynamic_listener_slots.insert(key) {
            return;
        }
        let uid = self.fresh_id();
        let safe_ev = sanitize_ident(event);
        let fn_name = self.alloc_fn_name(&format!("__eldur_on_{safe_ev}_{}_{uid}", target.qml_id));
        self.generated_decls.push(format!(
            "function {fn_name}(event) {{\n{}    Eldur.dispatchEvent({}, event);\n}}",
            self.host_event_entry(),
            target.qml_id
        ));
        self.bindings.push(EventBinding {
            target: target.clone(),
            event: event.to_string(),
            function: fn_name.clone(),
        });
        self.redispatching_slots.push(fn_name);
    }
}

/// Where each name bound in the code it visits is used, and whether inside a
/// function nested in that code.
struct NamedBefore<'s> {
    scoping: &'s Scoping,
    nested: u32,
    uses: Vec<(SymbolId, u32, bool)>,
}

impl<'a> Visit<'a> for NamedBefore<'_> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if let Some(symbol) = self.scoping.get_reference(it.reference_id()).symbol_id() {
            self.uses.push((symbol, it.span.start, self.nested > 0));
        }
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.nested += 1;
        walk::walk_function(self, it, flags);
        self.nested -= 1;
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.nested += 1;
        walk::walk_arrow_function_expression(self, it);
        self.nested -= 1;
    }
}

/// Adds the name of each setter `program` declares, in a class or an object
/// literal, to `names`.
pub(crate) fn collect_setter_names(
    program: &oxc_ast::ast::Program<'_>,
    names: &mut HashSet<String>,
) {
    struct Setters<'n>(&'n mut HashSet<String>);
    impl<'a> Visit<'a> for Setters<'_> {
        fn visit_method_definition(&mut self, it: &MethodDefinition<'a>) {
            if it.kind == MethodDefinitionKind::Set
                && let Some(name) = it.key.static_name()
            {
                self.0.insert(name.into_owned());
            }
            walk::walk_method_definition(self, it);
        }
        fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
            if it.kind == oxc_ast::ast::PropertyKind::Set
                && let Some(name) = it.key.static_name()
            {
                self.0.insert(name.into_owned());
            }
            walk::walk_object_property(self, it);
        }
    }
    Setters(names).visit_program(program);
}

fn is_empty_string_literal(expr: &Expression<'_>) -> bool {
    matches!(unwrap_parens(expr), Expression::StringLiteral(s) if s.value.is_empty())
}

pub(crate) fn sanitize_ident(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() { "_".to_string() } else { out }
}

pub(crate) fn resolve_query_to_single_target(
    query: &DomQuery,
    resolver: &dyn DomResolver,
) -> Option<QmlTarget> {
    match query {
        DomQuery::ById(_) => {
            let matches = resolver.resolve(query);
            if matches.len() == 1 {
                matches.into_iter().next()
            } else {
                None
            }
        }
        DomQuery::Selector(_) => resolver.resolve(query).into_iter().next(),
        DomQuery::SelectorAll(_) => None,
    }
}

/// Returns `true` when `decl` is an unmutated single-identifier binding to a pure
/// DOM query (or alias thereof) that statically resolves to a single [`QmlTarget`].
///
/// Since every reference to `decl` is rewritten directly to `target.qml_id`, keeping
/// `const btn = btn;` would collide with or shadow the QML id in `Main.qml`.
pub(crate) fn is_elidable_dom_declarator(
    decl: &VariableDeclarator<'_>,
    bindings: &ScriptQueryBindings<'_>,
    resolver: &dyn DomResolver,
) -> bool {
    let BindingPattern::BindingIdentifier(bind_id) = &decl.id else {
        return false;
    };
    let Some(sym_id) = bind_id.symbol_id.get() else {
        return false;
    };
    let Some(query) = bindings.symbol_queries.get(&sym_id) else {
        return false;
    };
    if resolve_query_to_single_target(query, resolver).is_none() {
        return false;
    }
    let Some(init) = &decl.init else {
        return false;
    };
    match unwrap_parens(init) {
        Expression::Identifier(_) => true,
        Expression::CallExpression(call) => call.arguments.len() == 1,
        _ => false,
    }
}

/// AST visitor that records DOM-to-QML and ES-syntax-lowering edits into a [`SpanEditor`].
pub(crate) struct AstLowerer<'a, 'b> {
    pub editor: SpanEditor<'a>,
    pub scoping: &'a Scoping,
    pub bindings: &'b ScriptQueryBindings<'a>,
    pub resolver: &'b dyn DomResolver,
    pub shared: &'b mut SharedRewriteState,
    /// Lexical stack of what `this` resolves to per non-arrow function boundary.
    pub this_stack: Vec<Option<QmlTarget>>,
    /// Whether the innermost function (regular or arrow) is a lowerable `async` function.
    pub async_stack: Vec<bool>,
    /// True when lowering an HTML inline handler attribute (`onclick="..."`).
    pub is_handler_attr: bool,
    /// Span of the final top-level statement in a handler attribute (so trailing
    /// `return false` becomes `event.preventDefault()` cleanly).
    pub handler_final_stmt_span: Option<Span>,
    /// Nesting depth inside functions (regular or arrow) relative to the root snippet.
    pub fn_depth: u32,
    /// Nesting depth inside classes relative to the root snippet.
    pub class_depth: u32,
    /// Nesting depth inside `for (...)` headers where variable declarations are not standalone lines.
    pub in_for_header: u32,
    /// Nesting depth inside `for (... in/of ...)` headers where a single LHS binding cannot be empty.
    pub in_for_in_of_header: u32,
    /// Nesting depth inside member/call object position where unary `!x.enabled` needs parens.
    pub member_object_depth: u32,
    /// Block-nested `var` names hoisted out of top-level blocks/loops (`fn_depth == 0 && class_depth == 0`)
    /// so they are declared at file scope in `page.js` rather than trapped inside `__eldur_init`.
    pub hoisted_top_vars: Vec<String>,
    /// Static field initializers (`ClassName.field = val;`) generated for the
    /// top-level `ClassDeclaration` the rewrite places itself, keyed by `Class::span`.
    pub post_class_static_inits: HashMap<(u32, u32), Vec<String>>,
    /// The span of the top-level class the rewrite is visiting: only its
    /// static initializers are left to the rewrite to place.
    pub top_level_class: Option<(u32, u32)>,
    /// Span starts of `Function` nodes that belong to a `MethodDefinition`, so `visit_function`
    /// leaves method header syntax (`async foo(...)`) to `visit_method_definition`.
    method_fn_spans: HashSet<(u32, u32)>,
    pub symbol_renames: HashMap<SymbolId, String>,
    /// `import("x")` specifiers naming a module this page inlines, mapped to
    /// the expression the call becomes: one resolving to that module's
    /// namespace, loading it first when it is lazy.
    pub dynamic_imports: HashMap<String, String>,
    /// Lowering a module that runs after the page has loaded: a `load` or
    /// `DOMContentLoaded` listener it adds goes to the runtime, which never
    /// fires either again, instead of running as soon as it is added.
    pub after_load: bool,
    /// The bindings of a lazy module this script reads that can be read
    /// before they are initialized: its own lexical bindings and its imports
    /// of other lazy modules' ones.
    pub tdz: HashMap<SymbolId, TdzBinding>,
    /// Span starts of the declarations [`Self::declare_late_bindings_early`]
    /// moved to the top of their scope: each is left an assignment.
    late_declarations: HashSet<u32>,
}

impl<'a, 'b> AstLowerer<'a, 'b> {
    /// `e` as a bare name a script may have set on the window, which the
    /// identifier lowering would read through [`maybe_window_callee`]'s
    /// guard: one the runtime does not map and no script surely set there.
    fn maybe_window_global<'e>(
        &self,
        e: &'e Expression<'a>,
    ) -> Option<&'e IdentifierReference<'a>> {
        let Expression::Identifier(id) = unwrap_parens(e) else {
            return None;
        };
        let name = id.name.as_str();
        (id.is_global_reference(self.scoping)
            && runtime_global(name).is_none()
            && !self.shared.window_globals.contains(name)
            && self.shared.maybe_window_globals.contains(name))
        .then_some(id)
    }

    pub(crate) fn new(
        source: &'a str,
        scoping: &'a Scoping,
        bindings: &'b ScriptQueryBindings<'a>,
        resolver: &'b dyn DomResolver,
        shared: &'b mut SharedRewriteState,
    ) -> Self {
        Self {
            editor: SpanEditor::new(source),
            scoping,
            bindings,
            resolver,
            shared,
            this_stack: vec![None],
            async_stack: Vec::new(),
            is_handler_attr: false,
            handler_final_stmt_span: None,
            fn_depth: 0,
            class_depth: 0,
            in_for_header: 0,
            in_for_in_of_header: 0,
            member_object_depth: 0,
            hoisted_top_vars: Vec::new(),
            post_class_static_inits: HashMap::new(),
            top_level_class: None,
            method_fn_spans: HashSet::new(),
            symbol_renames: HashMap::new(),
            dynamic_imports: HashMap::new(),
            after_load: false,
            tdz: HashMap::new(),
            late_declarations: HashSet::new(),
        }
    }

    pub(crate) fn new_handler(
        source: &'a str,
        scoping: &'a Scoping,
        bindings: &'b ScriptQueryBindings<'a>,
        resolver: &'b dyn DomResolver,
        shared: &'b mut SharedRewriteState,
        target: QmlTarget,
        handler_final_stmt_span: Option<Span>,
    ) -> Self {
        let mut lowerer = Self::new(source, scoping, bindings, resolver, shared);
        lowerer.this_stack = vec![resolver.names_items().then_some(target)];
        lowerer.is_handler_attr = true;
        lowerer.handler_final_stmt_span = handler_final_stmt_span;
        lowerer
    }

    fn tdz_binding(&self, id: &IdentifierReference<'_>) -> Option<TdzBinding> {
        let rid = id.reference_id.get()?;
        let sym_id = self.scoping.get_reference(rid).symbol_id()?;
        self.tdz.get(&sym_id).copied()
    }

    fn tdz_emitted_name(&self, id: &IdentifierReference<'_>) -> String {
        id.reference_id
            .get()
            .and_then(|rid| self.scoping.get_reference(rid).symbol_id())
            .and_then(|sym_id| self.symbol_renames.get(&sym_id))
            .map_or_else(|| id.name.to_string(), Clone::clone)
    }

    /// Whether `id` can find its binding uninitialized: anywhere but the
    /// function (or module top level) declaring it after its declaration.
    fn tdz_check(&self, id: &IdentifierReference<'_>) -> bool {
        let Some(binding) = self.tdz_binding(id) else {
            return false;
        };
        let (fn_depth, class_depth) = binding.local.unwrap_or((0, 0));
        !(self.fn_depth == fn_depth
            && self.class_depth == class_depth
            && binding.declared_at.is_some_and(|end| id.span.start >= end))
    }

    /// `id`'s binding, named `emitted` in the page, read so that it throws
    /// while uninitialized; `None` if it never is.
    fn tdz_read(&self, id: &IdentifierReference<'_>, emitted: &str) -> Option<String> {
        if self.tdz_binding(id)?.local.is_none() {
            return self.shared.tdz_read(emitted, &id.name);
        }
        let helpers = self.shared.tdz.as_ref()?;
        Some(format!(
            "({emitted} === {} ? {}({:?}) : {emitted})",
            helpers.sentinel,
            helpers.error,
            id.name.as_str()
        ))
    }

    /// `id op rhs`, `rhs` already lowered, for a binding that may be
    /// uninitialized: as a browser's, an uninitialized binding throws a
    /// `ReferenceError` (once `rhs` is evaluated, for `=`), and a `const` or
    /// an import a `TypeError`.
    fn tdz_assignment(
        &self,
        id: &IdentifierReference<'_>,
        binding: TdzBinding,
        op: AssignmentOperator,
        rhs: &str,
    ) -> String {
        let name = self.tdz_emitted_name(id);
        let source = id.name.as_str();
        let check = self.tdz_check(id);
        let read = if check {
            self.tdz_read(id, &name)
        } else {
            None
        }
        .unwrap_or_else(|| name.clone());
        let Some(helpers) = self.shared.tdz.as_ref() else {
            return format_assignment(&name, op, rhs);
        };
        let TdzHelpers {
            sentinel,
            error,
            set,
            const_write,
        } = helpers;
        if binding.kind == TdzKind::Let {
            if !check {
                return format_assignment(&name, op, rhs);
            }
            return if op == AssignmentOperator::Assign {
                format!("{name} = {set}({rhs}, {name}, {source:?})")
            } else {
                format!(
                    "({name} === {sentinel} ? {error}({source:?}) : {})",
                    format_assignment(&name, op, rhs)
                )
            };
        }
        let uninitialized = if binding.kind == TdzKind::Const && check {
            format!("{name} === {sentinel}")
        } else {
            "false".to_string()
        };
        if op == AssignmentOperator::Assign {
            return format!("({rhs}, {const_write}({uninitialized}, {source:?}))");
        }
        let fail = format!("{const_write}(false, {source:?})");
        if let Some(logic) = logical_binary_op(op) {
            format!("({read} {logic} ({rhs}, {fail}))")
        } else if let Some(bin_op) = compound_binary_op(op) {
            // The operation runs, `valueOf` and all, before the write throws.
            format!("({read} {bin_op} ({rhs}), {fail})")
        } else {
            format!("({rhs}, {fail})")
        }
    }

    /// `id` as a destructuring or `for (… of …)` target: a setter, so the
    /// value is checked as an assignment of it is, when it is assigned.
    fn tdz_target(&self, id: &IdentifierReference<'_>) -> Option<String> {
        let binding = self.tdz_binding(id)?;
        if binding.kind == TdzKind::Let && !self.tdz_check(id) {
            return None;
        }
        // The setter's parameter must not hide the binding it writes.
        let name = self.tdz_emitted_name(id);
        let mut param = "__eldur_value".to_string();
        let mut suffix = 2u32;
        while param == name {
            param = format!("__eldur_value_{suffix}");
            suffix += 1;
        }
        let write = self.tdz_assignment(id, binding, AssignmentOperator::Assign, &param);
        Some(format!("({{ set v({param}) {{ {write}; }} }}).v"))
    }

    fn tdz_update(
        &self,
        id: &IdentifierReference<'_>,
        binding: TdzBinding,
        it: &UpdateExpression<'_>,
    ) -> String {
        let name = self.tdz_emitted_name(id);
        let source = id.name.as_str();
        let check = self.tdz_check(id);
        let op = it.operator.as_str();
        let plain = if it.prefix {
            format!("{op}{name}")
        } else {
            format!("{name}{op}")
        };
        let read = if check {
            self.tdz_read(id, &name)
        } else {
            None
        };
        let Some(helpers) = self.shared.tdz.as_ref() else {
            return plain;
        };
        match (binding.kind, read) {
            (TdzKind::Let, None) => plain,
            (TdzKind::Let, Some(_)) => format!(
                "({name} === {} ? {}({source:?}) : {plain})",
                helpers.sentinel, helpers.error
            ),
            // The value is coerced as `++` or `--` would, a BigInt too,
            // before the write throws.
            (_, read) => format!(
                "(((__eldur_value) => __eldur_value{op})({}), {}(false, {source:?}))",
                read.unwrap_or(name),
                helpers.const_write
            ),
        }
    }

    pub(crate) fn bound_name<'c>(&'c self, id: &'c BindingIdentifier<'_>) -> &'c str {
        id.symbol_id
            .get()
            .and_then(|sym_id| self.symbol_renames.get(&sym_id))
            .map_or(id.name.as_str(), String::as_str)
    }

    /// What `expr` finds in the document as written, live or not.
    fn original_single_target(&self, expr: &Expression<'_>) -> Option<QmlTarget> {
        let query = self.bindings.resolve_expr(unwrap_parens(expr))?;
        let mut found = self.resolver.original(&query);
        let single = matches!(query, DomQuery::Selector(_)) || found.len() == 1;
        (single && !found.is_empty()).then(|| found.swap_remove(0))
    }

    pub(crate) fn resolve_single_target(&self, expr: &Expression<'_>) -> Option<QmlTarget> {
        let e = unwrap_parens(expr);
        if matches!(e, Expression::ThisExpression(_)) {
            return self.this_stack.last().and_then(Clone::clone);
        }
        if let Some(query) = self.bindings.resolve_expr(e) {
            return resolve_query_to_single_target(&query, self.resolver);
        }
        if let Expression::StaticMemberExpression(member) = e
            && is_global_document(&member.object, self.scoping)
        {
            match member.property.name.as_str() {
                "body" => {
                    return self
                        .resolver
                        .resolve(&DomQuery::Selector("body".to_string()))
                        .into_iter()
                        .next();
                }
                "documentElement" => {
                    return self
                        .resolver
                        .resolve(&DomQuery::Selector("html".to_string()))
                        .into_iter()
                        .next();
                }
                _ => {}
            }
        }
        None
    }

    pub(crate) fn is_known_non_dom_expr(&self, expr: &Expression<'_>) -> bool {
        let e = unwrap_parens(expr);
        if matches!(e, Expression::ThisExpression(_))
            && self.class_depth > 0
            && self.this_stack.last().is_some_and(Option::is_none)
        {
            return true;
        }
        is_statically_non_dom_expr(e, self.scoping, &self.bindings.non_dom_symbols)
    }

    /// Rewrites a function/callback expression while binding `this` inside a direct
    /// non-arrow `FunctionExpression` to `this_target`.
    /// A `DOMContentLoaded` or `load` listener added in a function or a
    /// block, before the page has loaded: added where the call runs, as at
    /// the top level, so one added before its event is dispatched is heard
    /// then and one added while or after it is not.
    fn lifecycle_listener(
        &mut self,
        ev: &str,
        target_js: &str,
        cb: &Expression<'a>,
        arguments: &[oxc_ast::ast::Argument<'a>],
    ) -> String {
        let queue = self.shared.lifecycle_queue(ev == "load");
        let cb_str = self.rewrite_listener_callback_expr(cb, None);
        let options = arguments
            .get(2)
            .and_then(|a| a.as_expression())
            .map(|o| format!(", {}", self.rewrite_listener_callback_expr(o, None)))
            .unwrap_or_default();
        format!("Eldur.queueListener({queue}, {target_js}, {ev:?}, {cb_str}{options})")
    }

    pub(crate) fn rewrite_listener_callback_expr(
        &mut self,
        expr: &Expression<'a>,
        this_target: Option<QmlTarget>,
    ) -> String {
        let unwrapped = unwrap_parens(expr);
        if let Expression::FunctionExpression(func) = unwrapped {
            self.visit_function_with_this(func, ScopeFlags::Function, this_target);
        } else {
            self.visit_expression(expr);
        }
        self.editor.extract_and_consume(expr.span())
    }

    /// An async function becomes a generator run by `Eldur.asyncRun`, unless
    /// it is one already or its body needs the function's own `super` or
    /// `arguments`.
    fn lowers_async(&self, it: &Function<'a>) -> bool {
        it.r#async
            && !it.generator
            && it.body.as_ref().is_some_and(|body| {
                !async_body_has_unlowerable_constructs(it.scope_id.get(), self.scoping, |f| {
                    f.visit_function_body(body);
                })
            })
    }

    fn visit_function_with_this(
        &mut self,
        it: &Function<'a>,
        _flags: ScopeFlags,
        bound_this: Option<QmlTarget>,
    ) {
        let is_method_fn = self.method_fn_spans.contains(&(it.span.start, it.span.end));
        let lower_async = !is_method_fn && self.lowers_async(it);

        self.this_stack.push(bound_this);
        self.async_stack.push(lower_async);
        self.fn_depth += 1;

        if let Some(id) = &it.id {
            self.visit_binding_identifier(id);
        }
        self.visit_formal_parameters(&it.params);
        if let Some(body) = &it.body {
            self.visit_function_body(body);
        }

        self.fn_depth -= 1;
        self.async_stack.pop();
        self.this_stack.pop();

        if lower_async && let Some(body) = &it.body {
            // Strip leading `async` before `function`.
            let header_end = it
                .id
                .as_ref()
                .map_or(it.params.span.start, |id| id.span.start);
            let header_span = Span::new(it.span.start, header_end);
            let header_raw = self.editor.slice(header_span);
            if let Some(stripped) = strip_leading_async_keyword(header_raw) {
                self.editor.replace(header_span, stripped);
            }

            let inner_span = Span::new(body.span.start + 1, body.span.end.saturating_sub(1));
            let body_inner = self.editor.extract_and_consume(inner_span);
            let wrapped = wrap_async_generator_body(&body_inner);
            self.editor.replace(body.span, wrapped);
        }
    }

    fn render_call_args(&mut self, args: &[oxc_ast::ast::Argument<'a>]) -> String {
        if args.is_empty() {
            return String::new();
        }
        for arg in args {
            self.visit_argument(arg);
        }
        let first_start = args.first().map_or(0, |a| a.span().start);
        let last_end = args.last().map_or(0, |a| a.span().end);
        self.editor
            .extract_and_consume(Span::new(first_start, last_end))
    }

    fn format_negated_flag(&self, qml_expr: String) -> String {
        if self.member_object_depth > 0 {
            format!("(!{qml_expr})")
        } else {
            format!("!{qml_expr}")
        }
    }

    fn rewrite_resolved_prop_read(&self, target: &QmlTarget, prop: &str) -> String {
        let id = &target.qml_id;
        match prop {
            "innerText" => format!("Eldur.getInnerText({id})"),
            "textContent" => {
                // A box has a `<id>Text` only when it has text of its own.
                if target.kind == TargetKind::Box || self.resolver.text_has_generated_parts() {
                    format!("Eldur.getText({id})")
                } else {
                    format!("{id}.text")
                }
            }
            "innerHTML" => format!("Eldur.getInnerHTML({id})"),
            "value" => match target.kind {
                TargetKind::ComboBox => format!("{id}.currentValue"),
                TargetKind::Range => format!("String({id}.value)"),
                TargetKind::Progress | TargetKind::CheckBox | TargetKind::RadioButton => {
                    format!("{id}.value")
                }
                TargetKind::File => format!("Eldur.wrap({id}).value"),
                _ => format!("{id}.text"),
            },
            "selectedIndex" => format!("{id}.currentIndex"),
            "checked" => format!("{id}.checked"),
            // `enabled` also says what a fieldset holds, which `disabled` does not.
            "disabled" if self.shared.reads_attributes => format!("Eldur.wrap({id}).disabled"),
            "disabled" => self.format_negated_flag(format!("{id}.enabled")),
            "hidden" => format!("Eldur.hiddenAttribute({id})"),
            "placeholder" => format!("{id}.placeholderText"),
            "readOnly" => format!("{id}.readOnly"),
            "offsetWidth" | "clientWidth" => format!("({id}.visible ? {id}.width : 0)"),
            "offsetHeight" | "clientHeight" => format!("({id}.visible ? {id}.height : 0)"),
            "classList" => format!("Eldur.classList({id})"),
            "className" => format!("Eldur.getClassName({id})"),
            "dataset" => format!("Eldur.dataset({id})"),
            "style" => format!("Eldur.wrap({id}).style"),
            _ => format!("Eldur.wrap({id}).{prop}"),
        }
    }

    /// `window.onload` (or `window["onload"]`) in code run at load, where it
    /// is the page's own handler; a lazy module's goes through the runtime.
    fn is_window_onload(&self, object: &Expression<'a>, prop: &str) -> bool {
        !self.after_load
            && is_global_window(object, self.scoping)
            && known_dom_event_from_on_prop(prop) == Some("load")
    }

    fn is_static_window_onload(&self, m: &StaticMemberExpression<'a>) -> bool {
        self.is_window_onload(&m.object, m.property.name.as_str())
    }

    fn is_computed_window_onload(&self, c: &ComputedMemberExpression<'a>) -> bool {
        extract_string_literal(&c.expression)
            .is_some_and(|prop| self.is_window_onload(&c.object, &prop))
    }

    /// `window.onload` as a place to assign to, for a pattern, a `for` head
    /// or `++`: an object whose `value` gets and sets the page's handler.
    fn window_onload_place(&mut self) -> String {
        let queue = self.shared.lifecycle_queue(true);
        let call = self.shared.window_onload();
        format!("Eldur.onloadRef({queue}, {call}).value")
    }

    /// Qt 6.12.0 warns `qt.qml.usedbeforedeclared` for every name used before
    /// its declaration in the text, though a function that runs later may name
    /// a binding declared after it. Each such binding among `stmts`, a function
    /// body or a block in one, is declared before the first statement instead,
    /// and its declaration left an assignment. A binding used before its
    /// declaration outside a nested function keeps it: that use is an error.
    /// A `var` moves only from the function body itself, which is its scope.
    ///
    /// A moved `let` or `const` keeps its temporal dead zone: it is declared
    /// holding [`TdzHelpers::sentinel`], and joins [`Self::tdz`], so every
    /// reference that may run before its declaration (any in a nested
    /// function or class) is checked as a lazy module's binding is, and
    /// throws `ReferenceError` until the assignment its declaration became
    /// has run. References after it in its own function are left plain.
    fn declare_late_bindings_early(&mut self, stmts: &[Statement<'a>], at: u32, is_body: bool) {
        if self.fn_depth == 0 {
            return;
        }
        let mut candidates: Vec<(
            SymbolId,
            Span,
            &BindingIdentifier<'a>,
            VariableDeclarationKind,
        )> = Vec::new();
        for stmt in stmts {
            let Statement::VariableDeclaration(decl) = stmt else {
                continue;
            };
            let is_var = decl.kind == VariableDeclarationKind::Var;
            if decl.declarations.len() != 1
                || matches!(
                    decl.kind,
                    VariableDeclarationKind::Using | VariableDeclarationKind::AwaitUsing
                )
                || (is_var && !is_body)
            {
                continue;
            }
            let declarator = &decl.declarations[0];
            let BindingPattern::BindingIdentifier(id) = &declarator.id else {
                continue;
            };
            let Some(symbol) = id.symbol_id.get() else {
                continue;
            };
            // A `const` the page writes to stays `const`, so the write still
            // throws `TypeError` (`symbol_is_mutated` is false for a `const`).
            let written = decl.kind == VariableDeclarationKind::Const
                && self
                    .scoping
                    .get_resolved_references(symbol)
                    .any(|r| r.is_write());
            if declarator.init.is_none()
                || written
                || self.scoping.symbol_span(symbol) != id.span
                || is_elidable_dom_declarator(declarator, self.bindings, self.resolver)
            {
                continue;
            }
            candidates.push((symbol, decl.span, id, decl.kind));
        }
        if candidates.is_empty() {
            return;
        }
        // An elided DOM lookup is removed with its line, and an insertion
        // before it with it; the statements it skips name nothing that stays.
        let Some(first) = stmts.iter().find(|stmt| !self.is_elided_statement(stmt)) else {
            return;
        };
        // An insertion right after the brace would be lost when an async body
        // is rewritten whole, which keeps only edits strictly inside it.
        if first.span().start <= at + 1 {
            return;
        }
        let mut uses = NamedBefore {
            scoping: self.scoping,
            nested: 0,
            uses: Vec::new(),
        };
        for stmt in stmts {
            uses.visit_statement(stmt);
        }
        let mut lexical = Vec::new();
        let mut vars = Vec::new();
        for (symbol, span, id, kind) in candidates {
            let mut early = uses
                .uses
                .iter()
                .filter(|(s, at, _)| *s == symbol && *at < span.start)
                .peekable();
            if early.peek().is_none() || !early.all(|(_, _, nested)| *nested) {
                continue;
            }
            self.late_declarations.insert(span.start);
            let name = self.bound_name(id).to_string();
            if kind == VariableDeclarationKind::Var {
                vars.push(name);
                continue;
            }
            let sentinel = self.shared.tdz_helpers().sentinel;
            lexical.push(format!("{name} = {sentinel}"));
            self.tdz.insert(
                symbol,
                TdzBinding {
                    kind: if kind == VariableDeclarationKind::Const {
                        TdzKind::Const
                    } else {
                        TdzKind::Let
                    },
                    declared_at: Some(span.end),
                    local: Some((self.fn_depth, self.class_depth)),
                },
            );
        }
        let mut declared = String::new();
        if !lexical.is_empty() {
            declared.push_str(&format!("let {}; ", lexical.join(", ")));
        }
        if !vars.is_empty() {
            declared.push_str(&format!("var {}; ", vars.join(", ")));
        }
        if !declared.is_empty() {
            let at = first.span().start;
            self.editor.replace(Span::new(at, at), declared);
        }
    }

    /// `stmt` is a declaration [`Self::visit_variable_declaration`] removes
    /// whole: every declarator an elided DOM lookup, in a function.
    fn is_elided_statement(&self, stmt: &Statement<'a>) -> bool {
        let Statement::VariableDeclaration(decl) = stmt else {
            return false;
        };
        self.fn_depth > 0
            && self.in_for_header == 0
            && decl
                .declarations
                .iter()
                .all(|d| is_elidable_dom_declarator(d, self.bindings, self.resolver))
    }

    /// `object.prop` written to is a property one of the page's setters may
    /// be for, on an object no other rewrite of a member takes over.
    fn is_page_setter_place(&self, object: &Expression<'a>, prop: &str) -> bool {
        self.shared.setter_names.contains(prop)
            && !matches!(
                prop,
                "textContent" | "innerText" | "innerHTML" | "classList" | "dataset"
            )
            && self.resolve_single_target(object).is_none()
            && !is_global_document(object, self.scoping)
            && !is_global_window(object, self.scoping)
    }

    fn try_rewrite_member_assignment(
        &mut self,
        full_span: Span,
        op: AssignmentOperator,
        member_obj: &Expression<'a>,
        prop: &str,
        right: &Expression<'a>,
    ) -> bool {
        // `window.onload <op> rhs` at load. It is set where it runs, as at the
        // top level: a handler set while `load` is dispatched is a new
        // listener it is not dispatched to. Any other operator reads through
        // `Eldur.getOnload` first, so the expression has a browser's value and
        // a logical assignment that short-circuits sets nothing.
        if self.is_window_onload(member_obj, prop) {
            let queue = self.shared.lifecycle_queue(true);
            let call = self.shared.window_onload();
            let rhs = self.rewrite_listener_callback_expr(right, None);
            let get = format!("Eldur.getOnload({call})");
            let set = |value: &str| format!("Eldur.setOnload({queue}, {call}, {value})");
            let rep = match op {
                AssignmentOperator::Assign => set(&rhs),
                AssignmentOperator::LogicalOr => format!("({get} || {})", set(&rhs)),
                AssignmentOperator::LogicalAnd => format!("({get} && {})", set(&rhs)),
                AssignmentOperator::LogicalNullish => format!("({get} ?? {})", set(&rhs)),
                _ => {
                    let binary = op.as_str().trim_end_matches('=');
                    set(&format!("{get} {binary} ({rhs})"))
                }
            };
            self.editor.replace(full_span, rep);
            return true;
        }

        // 1. `el.on<event> = rhs`
        if let Some(ev) = known_dom_event_from_on_prop(prop)
            && op == AssignmentOperator::Assign
        {
            if let Some(target) = self.resolve_single_target(member_obj) {
                if self
                    .shared
                    .dynamic_listener_events
                    .contains(&(target.qml_id.clone(), ev.to_string()))
                {
                    self.shared.register_dynamic_listener_slot(&target, ev);
                    let id = target.qml_id.clone();
                    let rhs_str = self.rewrite_listener_callback_expr(right, Some(target));
                    self.editor
                        .replace(full_span, format!("Eldur.setOn({id}, {ev:?}, {rhs_str})"));
                    return true;
                }
                let slot = self.shared.ensure_prop_handler_slot(&target, ev);
                let rhs_str = self.rewrite_listener_callback_expr(right, Some(target));
                self.editor
                    .replace(full_span, format!("{slot} = {rhs_str}"));
                return true;
            }
            if !self.is_known_non_dom_expr(member_obj) {
                self.visit_expression(member_obj);
                let obj_str = self.editor.extract_and_consume(member_obj.span());
                let rhs_str = self.rewrite_listener_callback_expr(right, None);
                self.editor.replace(
                    full_span,
                    format!("Eldur.setOn({obj_str}, {ev:?}, {rhs_str})"),
                );
                return true;
            }
        }

        // 2. `document.title <op> rhs`
        if is_global_document(member_obj, self.scoping) && prop == "title" {
            self.visit_expression(right);
            let rhs_str = self.editor.extract_and_consume(right.span());
            let replacement =
                format_setter_call_assignment("Eldur.getTitle()", op, &rhs_str, |val| {
                    format!("Eldur.setTitle({val})")
                });
            self.editor.replace(full_span, replacement);
            return true;
        }

        // 3. `el.style.<prop> <op> rhs`
        if let Expression::StaticMemberExpression(style_member) = unwrap_parens(member_obj)
            && style_member.property.name == "style"
            && let Some(target) = self.resolve_single_target(&style_member.object)
        {
            self.visit_expression(right);
            let rhs_str = self.editor.extract_and_consume(right.span());
            let id = &target.qml_id;
            let replacement = if prop == "display" && !self.shared.keeps_cascade {
                let read_expr = format!("({id}.visible ? \"\" : \"none\")");
                format_setter_call_assignment(&read_expr, op, &rhs_str, |val| {
                    format!("{id}.visible = {val} !== \"none\"")
                })
            } else {
                let read_expr = format!("Eldur.getStyle({id}, {prop:?})");
                format_setter_call_assignment(&read_expr, op, &rhs_str, |val| {
                    format!("Eldur.setStyle({id}, {prop:?}, {val})")
                })
            };
            self.editor.replace(full_span, replacement);
            return true;
        }

        // 4. `el.<prop> <op> rhs` where `el` resolves statically to a single `QmlTarget`
        if let Some(target) = self.resolve_single_target(member_obj) {
            self.visit_expression(right);
            let rhs_str = self.editor.extract_and_consume(right.span());
            let id = &target.qml_id;
            let replacement = match prop {
                // The idiom for removing a box's children, and writing an
                // already empty `Text` would not tell the runtime.
                "textContent" | "innerText"
                    if target.kind == TargetKind::Box
                        && op == AssignmentOperator::Assign
                        && is_empty_string_literal(right) =>
                {
                    format!("Eldur.setText({id}, \"\")")
                }
                // The element's `Text` may also hold what `::after` generates.
                "textContent" | "innerText"
                    if self.resolver.text_has_generated_parts()
                        && op == AssignmentOperator::Assign =>
                {
                    format!("Eldur.setText({id}, {rhs_str})")
                }
                "textContent" | "innerText" => {
                    let lhs = if target.kind == TargetKind::Box {
                        format!("{id}Text.text")
                    } else {
                        format!("{id}.text")
                    };
                    format_assignment(&lhs, op, &rhs_str)
                }
                "innerHTML" => {
                    let read_expr = format!("Eldur.getInnerHTML({id})");
                    format_setter_call_assignment(&read_expr, op, &rhs_str, |val| {
                        format!("Eldur.setInnerHTML({id}, {val})")
                    })
                }
                "value" => match target.kind {
                    TargetKind::ComboBox => {
                        let read_expr = format!("{id}.currentValue");
                        format_setter_call_assignment(&read_expr, op, &rhs_str, |val| {
                            format!("{id}.currentIndex = {id}.indexOfValue({val})")
                        })
                    }
                    TargetKind::CheckBox | TargetKind::RadioButton => {
                        format_assignment(&format!("{id}.value"), op, &rhs_str)
                    }
                    // A `<progress>` keeps what was written in its attribute and
                    // clamps what it reads, and a file input's is its files':
                    // only the runtime knows either. A `<progress>`'s and a
                    // `<meter>`'s (a target of this kind too) read as a
                    // double, so a compound assignment needs no conversion,
                    // and one to an own `value` a script defined sees that.
                    TargetKind::Progress | TargetKind::File => {
                        format_assignment(&format!("Eldur.wrap({id}).value"), op, &rhs_str)
                    }
                    // DOM values are strings; QML refuses one for a number.
                    TargetKind::Range
                        if op == AssignmentOperator::Assign
                            && rhs_str.trim().parse::<f64>().is_err() =>
                    {
                        format!("{id}.value = Number({rhs_str})")
                    }
                    TargetKind::Range if op == AssignmentOperator::Addition => {
                        format!("{id}.value = Number(String({id}.value) + ({rhs_str}))")
                    }
                    TargetKind::Range => format_assignment(&format!("{id}.value"), op, &rhs_str),
                    _ => format_assignment(&format!("{id}.text"), op, &rhs_str),
                },
                "selectedIndex" => format_assignment(&format!("{id}.currentIndex"), op, &rhs_str),
                "checked" => format_assignment(&format!("{id}.checked"), op, &rhs_str),
                // These are attributes too, and only the runtime keeps those.
                "disabled" | "hidden" if self.shared.reads_attributes => {
                    format_assignment(&format!("Eldur.wrap({id}).{prop}"), op, &rhs_str)
                }
                // `[hidden]` is a rule of the cascade the runtime answers from.
                "hidden" if self.shared.keeps_cascade => {
                    format_assignment(&format!("Eldur.wrap({id}).{prop}"), op, &rhs_str)
                }
                "disabled" => {
                    format_inverted_bool_assignment(&format!("{id}.enabled"), op, right, &rhs_str)
                }
                "hidden" => {
                    format_inverted_bool_assignment(&format!("{id}.visible"), op, right, &rhs_str)
                }
                // A media element's source is its player's, which the runtime
                // loads. A box has no `source`: an `<img>` converted to one is
                // drawn by an `Image` it holds, or will once the runtime gives
                // it one.
                "src" if matches!(target.kind, TargetKind::Media | TargetKind::Box) => {
                    format_assignment(&format!("Eldur.wrap({id}).src"), op, &rhs_str)
                }
                // An object URL is no URL QML's Image loads: the runtime
                // shows its Blob. A literal one is any other URL.
                "src"
                    if !crate::resolve::extract_string_literal(right)
                        .is_some_and(|url| !url.starts_with("blob:")) =>
                {
                    format_assignment(&format!("Eldur.wrap({id}).src"), op, &rhs_str)
                }
                "src" => format_assignment(&format!("{id}.source"), op, &rhs_str),
                "placeholder" => format_assignment(&format!("{id}.placeholderText"), op, &rhs_str),
                "readOnly" => format_assignment(&format!("{id}.readOnly"), op, &rhs_str),
                "className" => {
                    let read_expr = format!("Eldur.getClassName({id})");
                    format_setter_call_assignment(&read_expr, op, &rhs_str, |val| {
                        format!("Eldur.setClassName({id}, {val})")
                    })
                }
                _ => format_assignment(&format!("Eldur.wrap({id}).{prop}"), op, &rhs_str),
            };
            self.editor.replace(full_span, replacement);
            return true;
        }

        // 5. Unknown receiver DOM-only property write (`x.textContent <op> v`, `x.innerHTML <op> v`)
        if matches!(prop, "textContent" | "innerText" | "innerHTML")
            && !self.is_known_non_dom_expr(member_obj)
        {
            let simple_receiver = matches!(unwrap_parens(member_obj), Expression::Identifier(_));
            self.visit_expression(member_obj);
            let obj_str = self.editor.extract_and_consume(member_obj.span());
            self.visit_expression(right);
            let rhs_str = self.editor.extract_and_consume(right.span());
            let (getter, setter) = if prop == "innerHTML" {
                ("Eldur.getInnerHTML", "Eldur.setInnerHTML")
            } else {
                ("Eldur.getText", "Eldur.setText")
            };
            let replacement = if simple_receiver {
                let read_expr = format!("{getter}({obj_str})");
                format_setter_call_assignment(&read_expr, op, &rhs_str, |val| {
                    format!("{setter}({obj_str}, {val})")
                })
            } else if op == AssignmentOperator::Assign {
                format!("((__o, __v) => ({setter}(__o, __v), __v))({obj_str}, {rhs_str})")
            } else {
                let read_expr = format!("{getter}(__o)");
                let inner = format_setter_call_assignment(&read_expr, op, &rhs_str, |val| {
                    format!("{setter}(__o, {val})")
                });
                format!("((__o) => {inner})({obj_str})")
            };
            self.editor.replace(full_span, replacement);
            return true;
        }

        false
    }
}

impl<'a> Visit<'a> for AstLowerer<'a, '_> {
    fn visit_this_expression(&mut self, it: &oxc_ast::ast::ThisExpression) {
        if let Some(Some(target)) = self.this_stack.last() {
            self.editor
                .replace(it.span, format!("Eldur.wrap({})", target.qml_id));
        }
    }

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        if self.is_handler_attr
            && self.fn_depth == 0
            && let Some(arg) = &it.argument
            && let Expression::BooleanLiteral(b) = unwrap_parens(arg)
            && !b.value
        {
            let is_final = self.handler_final_stmt_span == Some(it.span);
            let raw = self.editor.slice(it.span);
            let has_semi = raw.trim_end().ends_with(';');
            let replacement = if is_final {
                if has_semi {
                    "event.preventDefault();".to_string()
                } else {
                    "event.preventDefault()".to_string()
                }
            } else {
                "{ event.preventDefault(); return; }".to_string()
            };
            self.editor.replace(it.span, replacement);
            return;
        }
        walk::walk_return_statement(self, it);
    }

    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        if let Some(sym_id) = it.symbol_id.get()
            && let Some(new_name) = self.symbol_renames.get(&sym_id)
        {
            self.editor.replace(it.span, new_name.clone());
        }
    }

    fn visit_binding_property(&mut self, it: &BindingProperty<'a>) {
        if it.shorthand {
            let bind_id = match &it.value {
                BindingPattern::BindingIdentifier(id) => Some(id.as_ref()),
                BindingPattern::AssignmentPattern(assign) => match &assign.left {
                    BindingPattern::BindingIdentifier(id) => Some(id.as_ref()),
                    _ => None,
                },
                _ => None,
            };
            if let Some(id) = bind_id {
                self.visit_binding_identifier(id);
                let rewritten = self.editor.extract_and_consume(id.span);
                if rewritten != id.name.as_str() {
                    self.editor
                        .replace(id.span, format!("{}: {rewritten}", id.name));
                }
                if let BindingPattern::AssignmentPattern(assign) = &it.value {
                    self.visit_expression(&assign.right);
                }
                return;
            }
        }
        walk::walk_binding_property(self, it);
    }

    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        if it.shorthand
            && let Expression::Identifier(id) = &it.value
        {
            self.visit_identifier_reference(id);
            let rewritten = self.editor.extract_and_consume(id.span);
            if rewritten != id.name.as_str() {
                self.editor
                    .replace(it.span, format!("{}: {rewritten}", id.name));
            }
            return;
        }
        walk::walk_object_property(self, it);
        // The function of a method starts at its parameters: its `async`,
        // before the key, is the property's.
        if it.method
            && let Expression::FunctionExpression(f) = &it.value
            && self.lowers_async(f)
        {
            let prefix_span = Span::new(it.span.start, it.key.span().start);
            if let Some(stripped) =
                remove_async_token_in_method_prefix(self.editor.slice(prefix_span))
            {
                self.editor.replace(prefix_span, stripped);
            }
        }
    }

    fn visit_assignment_target_property_identifier(
        &mut self,
        it: &AssignmentTargetPropertyIdentifier<'a>,
    ) {
        self.visit_identifier_reference(&it.binding);
        let rewritten = self.editor.extract_and_consume(it.binding.span);
        if rewritten != it.binding.name.as_str() {
            self.editor
                .replace(it.binding.span, format!("{}: {rewritten}", it.binding.name));
        }
        if let Some(init) = &it.init {
            self.visit_expression(init);
        }
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if let Some(query) = self.bindings.resolve_ident(it, false)
            && let Some(target) = resolve_query_to_single_target(&query, self.resolver)
        {
            // A value a script can keep or pass on: scripts see one kind of
            // element, however it was found. Direct accesses take the fast
            // paths and never reach here.
            self.editor
                .replace(it.span, format!("Eldur.wrap({})", target.qml_id));
            return;
        }

        if let Some(rid) = it.reference_id.get()
            && let Some(sym_id) = self.scoping.get_reference(rid).symbol_id()
            && self.tdz.contains_key(&sym_id)
        {
            let reference = self.scoping.get_reference(rid);
            let name = self.tdz_emitted_name(it);
            let text = if reference.is_write() && !reference.is_read() {
                // A destructuring or `for (… of …)` target; a plain
                // assignment or an update is checked as a whole.
                self.tdz_target(it)
            } else if reference.is_read() && self.tdz_check(it) {
                self.tdz_read(it, &name)
            } else {
                None
            };
            if let Some(text) = text {
                self.editor.replace(it.span, text);
            } else if name != it.name.as_str() {
                self.editor.replace(it.span, name);
            }
            return;
        }

        if let Some(rid) = it.reference_id.get()
            && let Some(sym_id) = self.scoping.get_reference(rid).symbol_id()
            && let Some(new_name) = self.symbol_renames.get(&sym_id)
        {
            self.editor.replace(it.span, new_name.clone());
            return;
        }

        if !it.is_global_reference(self.scoping) {
            return;
        }

        let mapped = runtime_global(it.name.as_str());
        if let Some(rep) = mapped {
            self.editor.replace(it.span, rep);
        } else if self.shared.window_globals.contains(it.name.as_str()) {
            self.editor
                .replace(it.span, format!("Eldur.window.{}", it.name));
        } else if self.shared.maybe_window_globals.contains(it.name.as_str()) {
            let name = &it.name;
            let reference = it.reference_id.get().map(|r| self.scoping.get_reference(r));
            let writes = reference.is_some_and(|r| r.is_write());
            let reads = reference.is_some_and(|r| r.is_read());
            let strict =
                reference.is_some_and(|r| self.scoping.scope_flags(r.scope_id()).is_strict_mode());
            // A sloppy write that reads nothing sets the window property, as
            // an assignment to a name nothing declares does. One that reads
            // first (`++`, `+=`, `||=`), or any strict one, is a place that
            // throws ReferenceError, as the bare name does, unless the
            // window has it. A read is what the window has of that name,
            // a property or an element, else the bare name, which throws
            // ReferenceError as in a browser.
            let text = if writes && !reads && !strict {
                format!("Eldur.window.{name}")
            } else if writes {
                maybe_window_place(name, strict)
            } else {
                maybe_window_read(name)
            };
            self.editor.replace(it.span, text);
        }
    }

    fn visit_expression_statement(&mut self, it: &ExpressionStatement<'a>) {
        walk::walk_expression_statement(self, it);
        // A statement lowered to text that starts with `(`, `[`, `` ` ``, `+`,
        // `-`, `/` or `{` would continue the expression of a line before it
        // without a semicolon (or be a block), where the source started a
        // statement. `0, ` keeps it one: nothing the statement goes on with
        // binds looser than the comma. A statement the author wrote with such
        // a start already continues that line, in the browser as here.
        let start = it.span.start;
        let hazard = |c: Option<char>| matches!(c, Some('(' | '[' | '`' | '+' | '-' | '/' | '{'));
        if !hazard(self.editor.slice(it.span).chars().next())
            && hazard(self.editor.first_char_from(start))
        {
            self.editor.prefix_at(start, "0, ");
        }
    }

    fn visit_tagged_template_expression(&mut self, it: &TaggedTemplateExpression<'a>) {
        if let Some(id) = self.maybe_window_global(&it.tag) {
            self.editor.replace(id.span, maybe_window_callee(&id.name));
            self.visit_template_literal(&it.quasi);
            return;
        }
        walk::walk_tagged_template_expression(self, it);
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        let prop = it.property.name.as_str();

        // 1. Statically resolved element property read
        if let Some(target) = self.resolve_single_target(&it.object) {
            let rep = self.rewrite_resolved_prop_read(&target, prop);
            self.editor.replace(it.span, rep);
            return;
        }

        // 2. `el.style.<prop>` read on resolved element
        if let Expression::StaticMemberExpression(style_member) = unwrap_parens(&it.object)
            && style_member.property.name == "style"
            && !matches!(prop, "setProperty" | "getPropertyValue" | "removeProperty")
            && let Some(target) = self.resolve_single_target(&style_member.object)
        {
            let id = &target.qml_id;
            let rep = if prop == "display" && !self.shared.keeps_cascade {
                format!("({id}.visible ? \"\" : \"none\")")
            } else {
                format!("Eldur.getStyle({id}, {prop:?})")
            };
            self.editor.replace(it.span, rep);
            return;
        }

        // 3. `document.<prop>` read
        if is_global_document(&it.object, self.scoping) {
            let rep = match prop {
                "title" => "Eldur.getTitle()".to_string(),
                "body" => self
                    .resolver
                    .resolve(&DomQuery::Selector("body".to_string()))
                    .into_iter()
                    .next()
                    .map_or_else(|| "Eldur.document.body".to_string(), |t| t.qml_id),
                "documentElement" => self
                    .resolver
                    .resolve(&DomQuery::Selector("html".to_string()))
                    .into_iter()
                    .next()
                    .map_or_else(
                        || "Eldur.document.documentElement".to_string(),
                        |t| t.qml_id,
                    ),
                _ => format!("Eldur.document.{prop}"),
            };
            self.editor.replace(it.span, rep);
            return;
        }

        // 4. `window.<prop>` read
        if is_global_window(&it.object, self.scoping) {
            if self.is_window_onload(&it.object, prop) {
                // What the assignments that ran kept: a value that is not an
                // object reads as `null`, as a browser's event handler does.
                let call = self.shared.window_onload();
                self.editor
                    .replace(it.span, format!("Eldur.getOnload({call})"));
                return;
            }
            let rep = match prop {
                "localStorage" => "Eldur.localStorage".to_string(),
                "sessionStorage" => "Eldur.sessionStorage".to_string(),
                "location" => "Eldur.location".to_string(),
                "history" => "Eldur.history".to_string(),
                "navigator" => "Eldur.navigator".to_string(),
                "performance" => "Eldur.performance".to_string(),
                "document" => "Eldur.document".to_string(),
                "setTimeout" => "Eldur.setTimeout".to_string(),
                "setInterval" => "Eldur.setInterval".to_string(),
                "clearTimeout" => "Eldur.clearTimeout".to_string(),
                "clearInterval" => "Eldur.clearInterval".to_string(),
                "requestAnimationFrame" => "Eldur.requestAnimationFrame".to_string(),
                "cancelAnimationFrame" => "Eldur.cancelAnimationFrame".to_string(),
                "fetch" => "Eldur.fetch".to_string(),
                "alert" => "Eldur.alert".to_string(),
                "confirm" => "Eldur.confirm".to_string(),
                "prompt" => "Eldur.prompt".to_string(),
                "atob" => "Eldur.atob".to_string(),
                "btoa" => "Eldur.btoa".to_string(),
                "matchMedia" => "Eldur.matchMedia".to_string(),
                "getComputedStyle" => "Eldur.getComputedStyle".to_string(),
                "scrollTo" => "Eldur.scrollTo".to_string(),
                "scrollBy" => "Eldur.scrollBy".to_string(),
                "scroll" => "Eldur.scroll".to_string(),
                _ => format!("Eldur.window.{prop}"),
            };
            self.editor.replace(it.span, rep);
            return;
        }

        // 5. Unknown receiver DOM-only property reads
        if matches!(
            prop,
            "textContent" | "innerText" | "innerHTML" | "classList" | "dataset"
        ) && !self.is_known_non_dom_expr(&it.object)
        {
            self.visit_expression(&it.object);
            let obj_str = self.editor.extract_and_consume(it.object.span());
            let rep = match prop {
                "textContent" => format!("Eldur.getText({obj_str})"),
                "innerText" => format!("Eldur.getInnerText({obj_str})"),
                "innerHTML" => format!("Eldur.getInnerHTML({obj_str})"),
                "classList" => format!("Eldur.classList({obj_str})"),
                "dataset" => format!("Eldur.dataset({obj_str})"),
                _ => unreachable!(),
            };
            self.editor.replace(it.span, rep);
            return;
        }

        self.member_object_depth += 1;
        self.visit_expression(&it.object);
        self.member_object_depth -= 1;
    }

    fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'a>) {
        if let Some(prop) = extract_string_literal(&it.expression)
            && self.is_window_onload(&it.object, &prop)
        {
            let call = self.shared.window_onload();
            self.editor
                .replace(it.span, format!("Eldur.getOnload({call})"));
            return;
        }

        // `el.style["color"]` read on resolved element
        if let Some(prop) = extract_string_literal(&it.expression)
            && let Expression::StaticMemberExpression(style_member) = unwrap_parens(&it.object)
            && style_member.property.name == "style"
            && let Some(target) = self.resolve_single_target(&style_member.object)
        {
            let id = &target.qml_id;
            let rep = if prop == "display" && !self.shared.keeps_cascade {
                format!("({id}.visible ? \"\" : \"none\")")
            } else {
                format!("Eldur.getStyle({id}, {prop:?})")
            };
            self.editor.replace(it.span, rep);
            return;
        }

        self.member_object_depth += 1;
        self.visit_expression(&it.object);
        self.member_object_depth -= 1;
        self.visit_expression(&it.expression);
    }

    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        if let AssignmentTarget::AssignmentTargetIdentifier(id) = &it.left
            && let Some(binding) = self.tdz_binding(id)
        {
            self.visit_expression(&it.right);
            let rhs = self.editor.extract_and_consume(it.right.span());
            let rep = self.tdz_assignment(id, binding, it.operator, &rhs);
            self.editor.replace(it.span, rep);
            return;
        }
        match &it.left {
            AssignmentTarget::StaticMemberExpression(member) => {
                if self.try_rewrite_member_assignment(
                    it.span,
                    it.operator,
                    &member.object,
                    member.property.name.as_str(),
                    &it.right,
                ) {
                    return;
                }
            }
            AssignmentTarget::ComputedMemberExpression(comp) => {
                if let Some(prop) = extract_string_literal(&comp.expression)
                    && self.try_rewrite_member_assignment(
                        it.span,
                        it.operator,
                        &comp.object,
                        &prop,
                        &it.right,
                    )
                {
                    return;
                }
            }
            _ => {}
        }

        // General logical assignment lowering (`x ??= y`, `x ||= y`, `x &&= y`)
        if it.operator.is_logical() {
            self.visit_assignment_target(&it.left);
            let lhs_str = self.editor.extract_and_consume(it.left.span());
            self.visit_expression(&it.right);
            let rhs_str = self.editor.extract_and_consume(it.right.span());
            let rep = match &it.left {
                AssignmentTarget::AssignmentTargetIdentifier(id) if !suspends(&it.right) => {
                    maybe_window_logical(&lhs_str, &id.name, it.operator, &rhs_str)
                }
                _ => None,
            }
            .unwrap_or_else(|| format_assignment(&lhs_str, it.operator, &rhs_str));
            self.editor.replace(it.span, rep);
            return;
        }

        walk::walk_assignment_expression(self, it);
    }

    // `window.onload` assigned to by a pattern, a `for` head or `++` is a
    // place whose setter is `Eldur.setOnload`; read as a value, it would be a
    // call, which is not a place.
    fn visit_simple_assignment_target(&mut self, it: &SimpleAssignmentTarget<'a>) {
        let onload = match it {
            SimpleAssignmentTarget::StaticMemberExpression(m) => self
                .is_window_onload(&m.object, m.property.name.as_str())
                .then_some(m.span),
            SimpleAssignmentTarget::ComputedMemberExpression(c) => {
                extract_string_literal(&c.expression)
                    .filter(|prop| self.is_window_onload(&c.object, prop))
                    .map(|_| c.span)
            }
            _ => None,
        };
        if let Some(span) = onload {
            let place = self.window_onload_place();
            self.editor.replace(span, place);
            return;
        }
        match it {
            SimpleAssignmentTarget::StaticMemberExpression(m)
                if self.is_page_setter_place(&m.object, m.property.name.as_str()) =>
            {
                self.member_object_depth += 1;
                self.visit_expression(&m.object);
                self.member_object_depth -= 1;
                let dot = Span::new(m.object.span().end, m.span.end);
                self.editor
                    .replace(dot, format!("[({:?})]", m.property.name.as_str()));
                return;
            }
            SimpleAssignmentTarget::ComputedMemberExpression(c)
                if extract_string_literal(&c.expression)
                    .is_some_and(|prop| self.is_page_setter_place(&c.object, &prop)) =>
            {
                self.member_object_depth += 1;
                self.visit_expression(&c.object);
                self.member_object_depth -= 1;
                let key = self.editor.slice(c.expression.span());
                self.editor.replace(c.expression.span(), format!("({key})"));
                return;
            }
            _ => {}
        }
        walk::walk_simple_assignment_target(self, it);
    }

    fn visit_update_expression(&mut self, it: &UpdateExpression<'a>) {
        if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &it.argument
            && let Some(binding) = self.tdz_binding(id)
        {
            let rep = self.tdz_update(id, binding, it);
            self.editor.replace(it.span, rep);
            return;
        }
        if let SimpleAssignmentTarget::StaticMemberExpression(member) = &it.argument
            && let Some(target) = self.resolve_single_target(&member.object)
        {
            let id = &target.qml_id;
            let prop = member.property.name.as_str();
            let lhs = match prop {
                "value" => match target.kind {
                    TargetKind::Range => format!("{id}.value"),
                    TargetKind::Progress | TargetKind::File => format!("Eldur.wrap({id}).value"),
                    _ => format!("{id}.text"),
                },
                "selectedIndex" => format!("{id}.currentIndex"),
                _ => format!("Eldur.wrap({id}).{prop}"),
            };
            let op_str = it.operator.as_str();
            let rep = if it.prefix {
                format!("{op_str}{lhs}")
            } else {
                format!("{lhs}{op_str}")
            };
            self.editor.replace(it.span, rep);
            return;
        }
        walk::walk_update_expression(self, it);
    }

    // A DOM read gives a wrapper and a resolved element is the QML item, so
    // the two only compare equal as the same wrapper.
    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        // A resolved element is a raw item, and a DOM read gives a wrapper. The
        // other side can be either: a script keeps what it resolved in a variable.
        if it.operator.is_equality()
            && (self.resolve_single_target(&it.left).is_some()
                || self.resolve_single_target(&it.right).is_some())
        {
            for side in [&it.left, &it.right] {
                self.visit_expression(side);
                // Visiting a resolved element already gave its wrapper.
                if self.resolve_single_target(side).is_some() {
                    continue;
                }
                let inner = self.editor.extract_and_consume(side.span());
                self.editor
                    .replace(side.span(), format!("Eldur.wrap({inner})"));
            }
            return;
        }
        walk::walk_binary_expression(self, it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        // `typeof` and `delete` of a name nothing declares do not throw: the
        // window property, unset or not, answers as the bare name would.
        if matches!(it.operator, UnaryOperator::Typeof | UnaryOperator::Delete)
            && let Some(id) = self.maybe_window_global(&it.argument)
        {
            self.editor
                .replace(id.span, format!("Eldur.window.{}", id.name));
            return;
        }
        if it.operator == UnaryOperator::Delete {
            // `delete window?.onload` parses, unlike an optional-chain
            // assignment, and deletes the same property.
            let onload = match unwrap_parens(&it.argument) {
                Expression::StaticMemberExpression(m) => self.is_static_window_onload(m),
                Expression::ComputedMemberExpression(c) => self.is_computed_window_onload(c),
                Expression::ChainExpression(chain) => match &chain.expression {
                    ChainElement::StaticMemberExpression(m) => self.is_static_window_onload(m),
                    ChainElement::ComputedMemberExpression(c) => self.is_computed_window_onload(c),
                    _ => false,
                },
                _ => false,
            };
            if onload {
                let call = self.shared.window_onload();
                self.editor
                    .replace(it.span, format!("Eldur.deleteOnload({call})"));
                return;
            }
        }
        if it.operator == UnaryOperator::Delete
            && let Expression::StaticMemberExpression(member) = unwrap_parens(&it.argument)
            && let Expression::StaticMemberExpression(ds_member) = unwrap_parens(&member.object)
            && ds_member.property.name == "dataset"
            && let Some(target) = self.resolve_single_target(&ds_member.object)
        {
            let rep = format!(
                "delete Eldur.dataset({}).{}",
                target.qml_id, member.property.name
            );
            self.editor.replace(it.span, rep);
            return;
        }
        walk::walk_unary_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Some(id) = self.maybe_window_global(&it.callee) {
            self.editor.replace(id.span, maybe_window_callee(&id.name));
            for arg in &it.arguments {
                self.visit_argument(arg);
            }
            return;
        }

        // 1. Direct DOM query call on global `document`
        if let Some(query) = extract_dom_query_from_call(it, self.scoping) {
            match &query {
                DomQuery::ById(_) => {
                    let matches = self.resolver.resolve(&query);
                    if matches.len() == 1 {
                        self.editor
                            .replace(it.span, format!("Eldur.wrap({})", matches[0].qml_id));
                        return;
                    }
                }
                DomQuery::Selector(_) => {
                    let matches = self.resolver.resolve(&query);
                    if let Some(first) = matches.first() {
                        self.editor
                            .replace(it.span, format!("Eldur.wrap({})", first.qml_id));
                        return;
                    }
                }
                DomQuery::SelectorAll(_) => {
                    let matches = self.resolver.resolve(&query);
                    if !matches.is_empty() {
                        let joined = matches
                            .iter()
                            .map(|t| t.qml_id.as_str())
                            .collect::<Vec<_>>()
                            .join(", ");
                        // No write can change these, but the script still
                        // expects the kind of list the method returns.
                        let kind = match unwrap_parens(&it.callee) {
                            Expression::StaticMemberExpression(m)
                                if m.property.name == "querySelectorAll" =>
                            {
                                "staticNodeList"
                            }
                            _ => "staticCollection",
                        };
                        self.editor
                            .replace(it.span, format!("Eldur.{kind}([{joined}])"));
                        return;
                    }
                }
            }
        }

        if let Expression::StaticMemberExpression(member) = unwrap_parens(&it.callee) {
            let method = member.property.name.as_str();

            // 2. `console.*`
            if is_global_ident(&member.object, "console", self.scoping) {
                let args_str = self.render_call_args(&it.arguments);
                match method {
                    "table" => {
                        self.editor
                            .replace(it.span, format!("Eldur.consoleTable({args_str})"));
                    }
                    "dir" | "group" | "groupCollapsed" | "timeLog" => {
                        self.editor
                            .replace(it.span, format!("console.log({args_str})"));
                    }
                    "groupEnd" | "countReset" | "clear" => {
                        self.editor.replace(it.span, "(void 0)");
                    }
                    _ => {
                        self.editor
                            .replace(it.span, format!("console.{method}({args_str})"));
                    }
                }
                return;
            }

            // 3. `document.write` / `document.addEventListener` / other `document.*` calls
            if is_global_document(&member.object, self.scoping) {
                if method == "write" || method == "writeln" {
                    let _ = self.render_call_args(&it.arguments);
                    self.editor
                        .replace(it.span, "Eldur.unsupported(\"document.write\")");
                    return;
                }
                if method == "addEventListener"
                    && !self.after_load
                    && let Some(ev) = it
                        .arguments
                        .first()
                        .and_then(|a| a.as_expression())
                        .and_then(extract_string_literal)
                    && matches!(ev.as_str(), "DOMContentLoaded" | "load")
                    && let Some(cb) = it.arguments.get(1).and_then(|a| a.as_expression())
                {
                    let call = self.lifecycle_listener(&ev, "Eldur.document", cb, &it.arguments);
                    self.editor.replace(it.span, call);
                    return;
                }
                let args_str = self.render_call_args(&it.arguments);
                self.editor
                    .replace(it.span, format!("Eldur.document.{method}({args_str})"));
                return;
            }

            // 4. `window.addEventListener('load'/'DOMContentLoaded', ...)`
            if is_global_window(&member.object, self.scoping)
                && method == "addEventListener"
                && !self.after_load
                && let Some(ev) = it
                    .arguments
                    .first()
                    .and_then(|a| a.as_expression())
                    .and_then(extract_string_literal)
                && matches!(ev.as_str(), "DOMContentLoaded" | "load")
                && let Some(cb) = it.arguments.get(1).and_then(|a| a.as_expression())
            {
                let call = self.lifecycle_listener(&ev, "Eldur.window", cb, &it.arguments);
                self.editor.replace(it.span, call);
                return;
            }

            // 4b. `el.style.setProperty(...)` / `getPropertyValue(...)` / `removeProperty(...)` on resolved target
            if let Expression::StaticMemberExpression(style_member) = unwrap_parens(&member.object)
                && style_member.property.name == "style"
                && matches!(
                    method,
                    "setProperty" | "getPropertyValue" | "removeProperty"
                )
                && let Some(target) = self.resolve_single_target(&style_member.object)
            {
                let id = &target.qml_id;
                let args_str = self.render_call_args(&it.arguments);
                self.editor.replace(
                    it.span,
                    format!("Eldur.wrap({id}).style.{method}({args_str})"),
                );
                return;
            }

            // 5. Method call on statically resolved single `QmlTarget`
            if let Some(target) = self.resolve_single_target(&member.object) {
                let id = &target.qml_id;
                match method {
                    "focus" => {
                        let _ = self.render_call_args(&it.arguments);
                        let has_focus_listeners = self
                            .shared
                            .dynamic_listener_events
                            .contains(&(id.clone(), "focus".to_string()))
                            || self
                                .shared
                                .dynamic_listener_events
                                .contains(&(id.clone(), "focusin".to_string()));
                        let rep = if has_focus_listeners {
                            format!("Eldur.focus({id})")
                        } else {
                            format!("{id}.forceActiveFocus()")
                        };
                        self.editor.replace(it.span, rep);
                        return;
                    }
                    "blur" => {
                        let _ = self.render_call_args(&it.arguments);
                        let has_blur_listeners = self
                            .shared
                            .dynamic_listener_events
                            .contains(&(id.clone(), "blur".to_string()))
                            || self
                                .shared
                                .dynamic_listener_events
                                .contains(&(id.clone(), "focusout".to_string()));
                        let rep = if has_blur_listeners {
                            format!("Eldur.blur({id})")
                        } else {
                            format!("{id}.focus = false")
                        };
                        self.editor.replace(it.span, rep);
                        return;
                    }
                    "getBoundingClientRect" => {
                        let _ = self.render_call_args(&it.arguments);
                        self.editor
                            .replace(it.span, format!("Eldur.getBoundingClientRect({id})"));
                        return;
                    }
                    "setAttribute" | "getAttribute" | "removeAttribute" | "hasAttribute"
                    | "toggleAttribute" => {
                        let args_str = self.render_call_args(&it.arguments);
                        let sep = if args_str.is_empty() { "" } else { ", " };
                        self.editor
                            .replace(it.span, format!("Eldur.{method}({id}{sep}{args_str})"));
                        return;
                    }
                    "addEventListener" => {
                        if let Some(ev) = it
                            .arguments
                            .first()
                            .and_then(|a| a.as_expression())
                            .and_then(extract_string_literal)
                            && let Some(cb) = it.arguments.get(1).and_then(|a| a.as_expression())
                        {
                            self.shared.register_dynamic_listener_slot(&target, &ev);
                            let ev_str = self.editor.extract_and_consume(it.arguments[0].span());
                            let cb_str =
                                self.rewrite_listener_callback_expr(cb, Some(target.clone()));
                            let mut call_args = vec![id.clone(), ev_str, cb_str];
                            for extra in it.arguments.iter().skip(2) {
                                self.visit_argument(extra);
                                call_args.push(self.editor.extract_and_consume(extra.span()));
                            }
                            // The slot above delivers these; the runtime has
                            // no way to connect to them itself.
                            let listen = if matches!(ev.as_str(), "keydown" | "keyup" | "submit") {
                                "listenBound"
                            } else {
                                "listen"
                            };
                            self.editor.replace(
                                it.span,
                                format!("Eldur.{listen}({})", call_args.join(", ")),
                            );
                            return;
                        }
                        let args_str = self.render_call_args(&it.arguments);
                        let sep = if args_str.is_empty() { "" } else { ", " };
                        self.editor
                            .replace(it.span, format!("Eldur.listen({id}{sep}{args_str})"));
                        return;
                    }
                    "removeEventListener" => {
                        let args_str = self.render_call_args(&it.arguments);
                        let sep = if args_str.is_empty() { "" } else { ", " };
                        self.editor
                            .replace(it.span, format!("Eldur.unlisten({id}{sep}{args_str})"));
                        return;
                    }
                    "dispatchEvent" => {
                        let args_str = self.render_call_args(&it.arguments);
                        let sep = if args_str.is_empty() { "" } else { ", " };
                        self.editor
                            .replace(it.span, format!("Eldur.dispatchEvent({id}{sep}{args_str})"));
                        return;
                    }
                    "appendChild"
                    | "removeChild"
                    | "insertBefore"
                    | "replaceChild"
                    | "remove"
                    | "append"
                    | "prepend"
                    | "before"
                    | "after"
                    | "replaceWith"
                    | "replaceChildren"
                    | "cloneNode"
                    | "insertAdjacentHTML"
                    | "insertAdjacentElement"
                    | "insertAdjacentText"
                    | "querySelector"
                    | "querySelectorAll"
                    | "getElementsByClassName"
                    | "getElementsByTagName"
                    | "closest"
                    | "matches"
                    | "contains"
                    | "scrollIntoView"
                    | "getAnimations"
                    | "animate"
                    | "scrollTo"
                    | "scrollBy"
                    | "click" => {
                        let args_str = self.render_call_args(&it.arguments);
                        self.editor
                            .replace(it.span, format!("Eldur.wrap({id}).{method}({args_str})"));
                        return;
                    }
                    _ => {}
                }
            }

            // 6. Unknown receiver DOM-only method calls
            if !self.is_known_non_dom_expr(&member.object)
                && matches!(
                    method,
                    "addEventListener"
                        | "removeEventListener"
                        | "dispatchEvent"
                        | "setAttribute"
                        | "getAttribute"
                        | "removeAttribute"
                        | "hasAttribute"
                        | "toggleAttribute"
                )
            {
                // A live lookup still needs the generated handler on the
                // element it finds in the document, as a resolved one has.
                let bound_event = if method == "addEventListener" {
                    it.arguments
                        .first()
                        .and_then(|a| a.as_expression())
                        .and_then(extract_string_literal)
                        .filter(|ev| {
                            let Some(target) = self.original_single_target(&member.object) else {
                                return false;
                            };
                            self.shared.register_dynamic_listener_slot(&target, ev);
                            matches!(ev.as_str(), "keydown" | "keyup" | "submit")
                        })
                } else {
                    None
                };
                self.visit_expression(&member.object);
                let obj_str = self.editor.extract_and_consume(member.object.span());
                let args_str = self.render_call_args(&it.arguments);
                let sep = if args_str.is_empty() { "" } else { ", " };
                let runtime_fn = match method {
                    "addEventListener" if bound_event.is_some() => "listenBound",
                    "addEventListener" => "listen",
                    "removeEventListener" => "unlisten",
                    other => other,
                };
                self.editor.replace(
                    it.span,
                    format!("Eldur.{runtime_fn}({obj_str}{sep}{args_str})"),
                );
                return;
            }

            if !self.is_known_non_dom_expr(&member.object)
                && matches!(
                    method,
                    "closest"
                        | "matches"
                        | "insertAdjacentHTML"
                        | "insertAdjacentElement"
                        | "insertAdjacentText"
                        | "replaceChild"
                        | "replaceWith"
                        | "replaceChildren"
                        | "cloneNode"
                        | "scrollIntoView"
                        | "getAnimations"
                        | "animate"
                        | "appendChild"
                        | "removeChild"
                        | "insertBefore"
                        | "querySelector"
                        | "querySelectorAll"
                        | "getElementsByClassName"
                        | "getElementsByTagName"
                )
            {
                self.visit_expression(&member.object);
                let obj_str = self.editor.extract_and_consume(member.object.span());
                let args_str = self.render_call_args(&it.arguments);
                self.editor.replace(
                    it.span,
                    format!("Eldur.wrap({obj_str}).{method}({args_str})"),
                );
                return;
            }
        }

        // Qt's engine sorts unstably and its `Array.prototype` can't be patched.
        if let Expression::StaticMemberExpression(member) = unwrap_parens(&it.callee)
            && member.property.name == "sort"
            && !member.optional
            && !it.optional
            && it.arguments.len() <= 1
            && !matches!(
                it.arguments.first(),
                Some(oxc_ast::ast::Argument::SpreadElement(_))
            )
        {
            self.visit_expression(&member.object);
            let object = self.editor.extract_and_consume(member.object.span());
            let compare = self.render_call_args(&it.arguments);
            let call = if compare.is_empty() {
                format!("Eldur.sort({object})")
            } else {
                format!("Eldur.sort({object}, {compare})")
            };
            self.editor.replace(it.span, call);
            return;
        }

        walk::walk_call_expression(self, it);
    }

    fn visit_object_expression(&mut self, it: &ObjectExpression<'a>) {
        let has_spread = it
            .properties
            .iter()
            .any(|p| matches!(p, ObjectPropertyKind::SpreadProperty(_)));
        if !has_spread {
            walk::walk_object_expression(self, it);
            return;
        }

        walk::walk_object_expression(self, it);

        let mut assign_args: Vec<String> = Vec::new();
        let mut current_props: Vec<String> = Vec::new();

        for (idx, prop_kind) in it.properties.iter().enumerate() {
            match prop_kind {
                ObjectPropertyKind::SpreadProperty(spread) => {
                    if idx == 0 {
                        // Start with `{}` so spreading never mutates the first source object.
                        assign_args.push("{}".to_string());
                    } else if !current_props.is_empty() {
                        assign_args.push(format!("{{ {} }}", current_props.join(", ")));
                        current_props.clear();
                    }
                    let arg_str = self.editor.extract_and_consume(spread.argument.span());
                    assign_args.push(arg_str);
                }
                ObjectPropertyKind::ObjectProperty(prop) => {
                    let prop_str = self.editor.extract_and_consume(prop.span);
                    current_props.push(prop_str);
                }
            }
        }
        if !current_props.is_empty() {
            assign_args.push(format!("{{ {} }}", current_props.join(", ")));
        }

        self.editor.replace(
            it.span,
            format!("Object.assign({})", assign_args.join(", ")),
        );
    }

    fn visit_for_statement(&mut self, it: &ForStatement<'a>) {
        if let Some(init) = &it.init {
            self.in_for_header += 1;
            self.visit_for_statement_init(init);
            self.in_for_header -= 1;
        }
        if let Some(test) = &it.test {
            self.visit_expression(test);
        }
        if let Some(update) = &it.update {
            self.visit_expression(update);
        }
        self.visit_statement(&it.body);
    }

    fn visit_for_in_statement(&mut self, it: &ForInStatement<'a>) {
        self.in_for_header += 1;
        self.in_for_in_of_header += 1;
        self.visit_for_statement_left(&it.left);
        self.in_for_in_of_header -= 1;
        self.in_for_header -= 1;
        self.visit_expression(&it.right);
        self.visit_statement(&it.body);
    }

    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        self.in_for_header += 1;
        self.in_for_in_of_header += 1;
        self.visit_for_statement_left(&it.left);
        self.in_for_in_of_header -= 1;
        self.in_for_header -= 1;
        self.visit_expression(&it.right);
        self.visit_statement(&it.body);
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        if self.late_declarations.contains(&it.span.start)
            && let [declarator] = it.declarations.as_slice()
            && let BindingPattern::BindingIdentifier(id) = &declarator.id
            && let Some(init) = &declarator.init
        {
            self.visit_expression(init);
            let value = self.editor.extract_and_consume(init.span());
            let had_semi = self.editor.slice(it.span).trim_end().ends_with(';');
            let semi = if had_semi { ";" } else { "" };
            let name = self.bound_name(id).to_string();
            self.editor
                .replace(it.span, format!("{name} = {value}{semi}"));
            return;
        }
        let hoist_top_var = !self.is_handler_attr
            && self.fn_depth == 0
            && self.class_depth == 0
            && it.kind == VariableDeclarationKind::Var;
        let can_elide = self.in_for_header == 0;
        let has_elidable = can_elide
            && it
                .declarations
                .iter()
                .any(|d| is_elidable_dom_declarator(d, self.bindings, self.resolver));
        let needs_rest_lowering = it.declarations.iter().any(|d| {
            matches!(&d.id, BindingPattern::ObjectPattern(obj) if obj.rest.is_some())
                && d.init.is_some()
        });
        if !hoist_top_var && !has_elidable && !needs_rest_lowering {
            walk::walk_variable_declaration(self, it);
            return;
        }

        walk::walk_variable_declaration(self, it);

        if hoist_top_var {
            let mut bound = Vec::new();
            for decl in &it.declarations {
                if can_elide && is_elidable_dom_declarator(decl, self.bindings, self.resolver) {
                    continue;
                }
                collect_binding_identifiers(&decl.id, &mut bound);
            }
            for id in bound {
                self.hoisted_top_vars.push(self.bound_name(id).to_string());
            }
        }

        let kw = match it.kind {
            VariableDeclarationKind::Var => "var",
            VariableDeclarationKind::Let => "let",
            VariableDeclarationKind::Const => "const",
            VariableDeclarationKind::Using | VariableDeclarationKind::AwaitUsing => "let",
        };
        let mut out_decls: Vec<String> = Vec::new();
        let mut all_ok = true;

        for decl in &it.declarations {
            if can_elide && is_elidable_dom_declarator(decl, self.bindings, self.resolver) {
                let _ = self.editor.extract_and_consume(decl.span);
                continue;
            }
            if let BindingPattern::ObjectPattern(obj) = &decl.id
                && let Some(rest) = &obj.rest
                && let Some(init) = &decl.init
            {
                let BindingPattern::BindingIdentifier(rest_ident) = &rest.argument else {
                    all_ok = false;
                    break;
                };
                let mut excluded_keys: Vec<String> = Vec::new();
                let mut regular_props: Vec<String> = Vec::new();
                for prop in &obj.properties {
                    if prop.computed {
                        all_ok = false;
                        break;
                    }
                    let Some(k) = static_property_key_name(&prop.key) else {
                        all_ok = false;
                        break;
                    };
                    excluded_keys.push(format!("{k:?}"));
                    regular_props.push(self.editor.extract_and_consume(prop.span));
                }
                if !all_ok {
                    break;
                }
                let init_str = self.editor.extract_and_consume(init.span());
                let rest_name = self.bound_name(rest_ident).to_string();
                if regular_props.is_empty() {
                    out_decls.push(format!("{rest_name} = Eldur.objectRest({init_str}, [])"));
                } else {
                    let tmp = self.shared.fresh_temp("__eldur_obj_");
                    if hoist_top_var {
                        self.hoisted_top_vars.push(tmp.clone());
                    }
                    out_decls.push(format!("{tmp} = {init_str}"));
                    if hoist_top_var {
                        out_decls.push(format!("({{ {} }} = {tmp})", regular_props.join(", ")));
                    } else {
                        out_decls.push(format!("{{ {} }} = {tmp}", regular_props.join(", ")));
                    }
                    out_decls.push(format!(
                        "{rest_name} = Eldur.objectRest({tmp}, [{}])",
                        excluded_keys.join(", ")
                    ));
                }
            } else if hoist_top_var {
                if self.in_for_in_of_header > 0 && decl.init.is_none() {
                    out_decls.push(self.editor.extract_and_consume(decl.id.span()));
                } else if decl.init.is_some() {
                    let decl_str = self.editor.extract_and_consume(decl.span);
                    if matches!(decl.id, BindingPattern::ObjectPattern(_)) {
                        out_decls.push(format!("({decl_str})"));
                    } else {
                        out_decls.push(decl_str);
                    }
                } else {
                    let _ = self.editor.extract_and_consume(decl.span);
                }
            } else {
                out_decls.push(self.editor.extract_and_consume(decl.span));
            }
        }

        if all_ok {
            let had_semi = self.editor.slice(it.span).trim_end().ends_with(';');
            let semi = if had_semi { ";" } else { "" };
            if out_decls.is_empty() {
                if self.in_for_header > 0 {
                    self.editor.replace(it.span, semi.to_string());
                } else if hoist_top_var {
                    self.editor.replace(it.span, ";");
                } else {
                    self.editor.remove_statement_line(it.span);
                }
            } else if hoist_top_var {
                self.editor
                    .replace(it.span, format!("{}{semi}", out_decls.join(", ")));
            } else {
                self.editor
                    .replace(it.span, format!("{kw} {}{semi}", out_decls.join(", ")));
            }
        }
    }

    fn visit_function_body(&mut self, it: &FunctionBody<'a>) {
        let at = it
            .directives
            .last()
            .map_or(it.span.start, |directive| directive.span.end);
        self.declare_late_bindings_early(&it.statements, at, true);
        walk::walk_function_body(self, it);
    }

    fn visit_block_statement(&mut self, it: &BlockStatement<'a>) {
        self.declare_late_bindings_early(&it.body, it.span.start, false);
        walk::walk_block_statement(self, it);
    }

    fn visit_catch_clause(&mut self, it: &CatchClause<'a>) {
        walk::walk_catch_clause(self, it);
        if it.param.is_none() {
            let header_span = Span::new(it.span.start, it.body.span.start);
            let param = self.shared.fixed_name("__eldur_err");
            self.editor
                .replace(header_span, format!("catch ({param}) "));
        }
    }

    fn visit_import_expression(&mut self, it: &ImportExpression<'a>) {
        walk::walk_import_expression(self, it);
        let source = self.editor.extract_and_consume(it.source.span());
        // A module this page inlines is already loaded: the import resolves
        // to its namespace, as a browser's does for a module in its map. The
        // promise is the page's own (`Eldur.Promise`), so `instanceof Promise`
        // holds.
        if it.options.is_none()
            && let Some(spec) = crate::resolve::extract_string_literal(&it.source)
            && let Some(call) = self.dynamic_imports.get(spec.as_str())
        {
            self.editor.replace(it.span, call.clone());
            return;
        }
        // Any other module would have to be fetched, and QML has no loader.
        let call = match &it.options {
            Some(options) => {
                let options = self.editor.extract_and_consume(options.span());
                format!("Eldur.dynamicImport({source}, {options})")
            }
            None => format!("Eldur.dynamicImport({source})"),
        };
        self.editor.replace(it.span, call);
    }

    fn visit_await_expression(&mut self, it: &AwaitExpression<'a>) {
        walk::walk_await_expression(self, it);
        if self.async_stack.last().copied() == Some(true) {
            let arg_str = self.editor.extract_and_consume(it.argument.span());
            self.editor.replace(it.span, format!("(yield ({arg_str}))"));
        }
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.visit_function_with_this(it, flags, None);
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        let lower_async = it.r#async
            && !async_body_has_unlowerable_constructs(it.scope_id.get(), self.scoping, |f| {
                f.visit_arrow_function_body(&it.body);
            });

        self.async_stack.push(lower_async);
        self.fn_depth += 1;
        self.visit_formal_parameters(&it.params);
        self.visit_arrow_function_body(&it.body);
        self.fn_depth -= 1;
        self.async_stack.pop();

        if lower_async {
            let prefix_span = Span::new(it.span.start, it.params.span.start);
            let prefix_raw = self.editor.slice(prefix_span);
            if let Some(stripped) = strip_leading_async_keyword(prefix_raw) {
                self.editor.replace(prefix_span, stripped);
            }

            match &it.body {
                ArrowFunctionBody::FunctionBody(body) => {
                    let inner_span =
                        Span::new(body.span.start + 1, body.span.end.saturating_sub(1));
                    let body_inner = self.editor.extract_and_consume(inner_span);
                    self.editor
                        .replace(body.span, wrap_async_generator_body(&body_inner));
                }
                _ => {
                    let body_span = it.body.span();
                    let expr_str = self.editor.extract_and_consume(body_span);
                    self.editor.replace(
                        body_span,
                        format!("Eldur.asyncRun(this, function*() {{ return {expr_str}; }})"),
                    );
                }
            }
        }
    }

    fn visit_method_definition(&mut self, it: &MethodDefinition<'a>) {
        self.method_fn_spans
            .insert((it.value.span.start, it.value.span.end));

        let lower_async = self.lowers_async(&it.value);

        self.visit_property_key(&it.key);

        self.this_stack.push(None);
        self.async_stack.push(lower_async);
        self.fn_depth += 1;
        self.visit_formal_parameters(&it.value.params);
        if let Some(body) = &it.value.body {
            self.visit_function_body(body);
        }
        self.fn_depth -= 1;
        self.async_stack.pop();
        self.this_stack.pop();

        if lower_async && let Some(body) = &it.value.body {
            let prefix_span = Span::new(it.span.start, it.key.span().start);
            let prefix_raw = self.editor.slice(prefix_span);
            if let Some(stripped) = remove_async_token_in_method_prefix(prefix_raw) {
                self.editor.replace(prefix_span, stripped);
            }
            let inner_span = Span::new(body.span.start + 1, body.span.end.saturating_sub(1));
            let body_inner = self.editor.extract_and_consume(inner_span);
            self.editor
                .replace(body.span, wrap_async_generator_body(&body_inner));
        }
    }

    // A field initializer's and a static block's `this` is the instance or
    // the class, never an inline handler's element; a key is the class's
    // surroundings'.
    fn visit_property_definition(&mut self, it: &PropertyDefinition<'a>) {
        self.visit_decorators(&it.decorators);
        self.visit_property_key(&it.key);
        if let Some(value) = &it.value {
            self.this_stack.push(None);
            self.visit_expression(value);
            self.this_stack.pop();
        }
    }

    fn visit_static_block(&mut self, it: &StaticBlock<'a>) {
        self.this_stack.push(None);
        walk::walk_static_block(self, it);
        self.this_stack.pop();
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        let has_unsupported_elements = it.body.body.iter().any(|el| match el {
            ClassElement::StaticBlock(sb) => static_block_uses_super(sb, self.scoping),
            ClassElement::AccessorProperty(_) => true,
            ClassElement::PropertyDefinition(p) => {
                p.computed || matches!(p.key, PropertyKey::PrivateIdentifier(_))
            }
            ClassElement::MethodDefinition(m) => {
                matches!(m.key, PropertyKey::PrivateIdentifier(_))
            }
            ClassElement::TSIndexSignature(_) => false,
        });
        let has_initializers = it.body.body.iter().any(|el| {
            matches!(
                el,
                ClassElement::PropertyDefinition(_) | ClassElement::StaticBlock(_)
            )
        });

        self.class_depth += 1;
        walk::walk_class(self, it);
        self.class_depth -= 1;

        if has_unsupported_elements || !has_initializers {
            return;
        }

        let mut instance_fields: Vec<(String, String)> = Vec::new();
        let mut static_inits: Vec<StaticInit> = Vec::new();

        for elem in &it.body.body {
            match elem {
                ClassElement::PropertyDefinition(prop) => {
                    let Some(access) = format_class_field_member_access(&prop.key) else {
                        continue;
                    };
                    let init_val = prop.value.as_ref().map_or_else(
                        || "undefined".to_string(),
                        |v| self.editor.extract_and_consume(v.span()),
                    );
                    if prop.r#static {
                        static_inits.push(StaticInit::Field(access, init_val));
                    } else {
                        instance_fields.push((access, init_val));
                    }
                    self.editor.remove_statement_line(prop.span);
                }
                ClassElement::StaticBlock(block) => {
                    if let (Some(first), Some(last)) = (block.body.first(), block.body.last()) {
                        let body = self
                            .editor
                            .extract_and_consume(Span::new(first.span().start, last.span().end));
                        static_inits.push(StaticInit::Block(body));
                    }
                    self.editor.remove_statement_line(block.span);
                }
                _ => {}
            }
        }

        if !instance_fields.is_empty() {
            let inits = instance_fields
                .iter()
                .map(|(acc, val)| format!("this{acc} = {val};"))
                .collect::<Vec<_>>()
                .join(" ");

            let existing_ctor = it.body.body.iter().find_map(|el| match el {
                ClassElement::MethodDefinition(m)
                    if m.kind == MethodDefinitionKind::Constructor =>
                {
                    Some(m.as_ref())
                }
                _ => None,
            });

            if let Some(ctor) = existing_ctor
                && let Some(ctor_body) = &ctor.value.body
            {
                let insert_pos = if it.heritage.is_some() {
                    find_super_call_stmt_end(&ctor_body.statements)
                        .unwrap_or(ctor_body.span.start + 1)
                } else {
                    ctor_body.span.start + 1
                };
                self.editor
                    .replace(Span::new(insert_pos, insert_pos), format!(" {inits}"));
            } else {
                let ctor_code = if it.heritage.is_some() {
                    let args = self.shared.fixed_name("__eldur_args");
                    format!("\n    constructor(...{args}) {{ super(...{args}); {inits} }}")
                } else {
                    format!("\n    constructor() {{ {inits} }}")
                };
                let body_open = it.body.span.start + 1;
                self.editor
                    .replace(Span::new(body_open, body_open), ctor_code);
            }
        }

        if !static_inits.is_empty() {
            if it.r#type == ClassType::ClassDeclaration
                && let Some(cls_id) = &it.id
            {
                let cls_name = self.bound_name(cls_id);
                let stmts: Vec<String> = static_inits.iter().map(|i| i.render(cls_name)).collect();
                let span = (it.span.start, it.span.end);
                if self.top_level_class == Some(span) {
                    self.post_class_static_inits.insert(span, stmts);
                } else {
                    // Nested in a function or block, nothing else places
                    // them: they follow the class where it stands.
                    self.editor.replace(
                        Span::new(it.span.end, it.span.end),
                        format!(" {}", stmts.join(" ")),
                    );
                }
            } else {
                let cls_str = self.editor.extract_and_consume(it.span);
                // A named class expression's initializers see its own name,
                // so the class is held under that name.
                let tmp = match &it.id {
                    Some(id) => self.bound_name(id).to_owned(),
                    None => self.shared.fresh_temp("__eldurCls_"),
                };
                let inits = static_inits
                    .iter()
                    .map(|i| i.render(&tmp))
                    .collect::<Vec<_>>()
                    .join(" ");
                // An arrow, so `extends this.Base` and computed keys still see
                // the enclosing `this` and `arguments`.
                self.editor.replace(
                    it.span,
                    format!("(() => {{ const {tmp} = {cls_str}; {inits} return {tmp}; }})()"),
                );
            }
        }
    }
}

/// A class's static field or static block, run in textual order once the
/// class exists, as QML's JS engine has neither.
enum StaticInit {
    /// The member access (`.name`, `["key"]`) and the initializer.
    Field(String, String),
    /// The block's statements, run with the class as `this`.
    Block(String),
}

impl StaticInit {
    fn render(&self, class: &str) -> String {
        match self {
            // A static field's `this` is the class.
            Self::Field(access, value) if value.contains("this") => {
                format!("{class}{access} = (function() {{ return ({value}); }}).call({class});")
            }
            Self::Field(access, value) => format!("{class}{access} = {value};"),
            Self::Block(body) => format!("(function() {{ {body} }}).call({class});"),
        }
    }
}

/// What the runtime gives a page for a global name QML lacks or has another
/// meaning for.
fn runtime_global(name: &str) -> Option<&'static str> {
    match name {
        "setTimeout" => Some("Eldur.setTimeout"),
        "setInterval" => Some("Eldur.setInterval"),
        "clearTimeout" => Some("Eldur.clearTimeout"),
        "clearInterval" => Some("Eldur.clearInterval"),
        "requestAnimationFrame" => Some("Eldur.requestAnimationFrame"),
        "cancelAnimationFrame" => Some("Eldur.cancelAnimationFrame"),
        "queueMicrotask" => Some("Eldur.queueMicrotask"),
        "Promise" => Some("Eldur.Promise"),
        "structuredClone" => Some("Eldur.structuredClone"),
        "performance" => Some("Eldur.performance"),
        "localStorage" => Some("Eldur.localStorage"),
        "sessionStorage" => Some("Eldur.sessionStorage"),
        "fetch" => Some("Eldur.fetch"),
        "alert" => Some("Eldur.alert"),
        "confirm" => Some("Eldur.confirm"),
        "prompt" => Some("Eldur.prompt"),
        "atob" => Some("Eldur.atob"),
        "btoa" => Some("Eldur.btoa"),
        "matchMedia" => Some("Eldur.matchMedia"),
        "location" => Some("Eldur.location"),
        "history" => Some("Eldur.history"),
        "navigator" => Some("Eldur.navigator"),
        "Event" => Some("Eldur.Event"),
        "Option" => Some("Eldur.Option"),
        "FormData" => Some("Eldur.FormData"),
        "URLSearchParams" => Some("Eldur.URLSearchParams"),
        "AbortController" => Some("Eldur.AbortController"),
        "CustomEvent" => Some("Eldur.CustomEvent"),
        "EventTarget" => Some("Eldur.EventTarget"),
        "KeyboardEvent" => Some("Eldur.KeyboardEvent"),
        "MouseEvent" => Some("Eldur.MouseEvent"),
        "PointerEvent" => Some("Eldur.PointerEvent"),
        "FocusEvent" => Some("Eldur.FocusEvent"),
        "InputEvent" => Some("Eldur.InputEvent"),
        "WheelEvent" => Some("Eldur.WheelEvent"),
        "MutationObserver" => Some("Eldur.MutationObserver"),
        "Node" => Some("Eldur.Node"),
        "NodeFilter" => Some("Eldur.NodeFilter"),
        "SVGLength" => Some("Eldur.SVGLength"),
        "Range" => Some("Eldur.Range"),
        "ResizeObserver" => Some("Eldur.ResizeObserver"),
        "IntersectionObserver" => Some("Eldur.IntersectionObserver"),
        "HTMLElement" => Some("Eldur.HTMLElement"),
        "HTMLMediaElement" => Some("Eldur.HTMLMediaElement"),
        "HTMLVideoElement" => Some("Eldur.HTMLVideoElement"),
        "HTMLAudioElement" => Some("Eldur.HTMLAudioElement"),
        "MediaStream" => Some("Eldur.MediaStream"),
        "MediaStreamTrack" => Some("Eldur.MediaStreamTrack"),
        "MediaDeviceInfo" => Some("Eldur.MediaDeviceInfo"),
        "MediaDevices" => Some("Eldur.MediaDevices"),
        "DOMException" => Some("Eldur.DOMException"),
        "RTCPeerConnection" => Some("Eldur.RTCPeerConnection"),
        "RTCDataChannel" => Some("Eldur.RTCDataChannel"),
        "RTCSessionDescription" => Some("Eldur.RTCSessionDescription"),
        "RTCIceCandidate" => Some("Eldur.RTCIceCandidate"),
        "RTCPeerConnectionIceEvent" => Some("Eldur.RTCPeerConnectionIceEvent"),
        "RTCDataChannelEvent" => Some("Eldur.RTCDataChannelEvent"),
        "RTCRtpSender" => Some("Eldur.RTCRtpSender"),
        "RTCRtpReceiver" => Some("Eldur.RTCRtpReceiver"),
        "RTCRtpTransceiver" => Some("Eldur.RTCRtpTransceiver"),
        "RTCTrackEvent" => Some("Eldur.RTCTrackEvent"),
        "RTCSctpTransport" => Some("Eldur.RTCSctpTransport"),
        "RTCError" => Some("Eldur.RTCError"),
        "RTCErrorEvent" => Some("Eldur.RTCErrorEvent"),
        "PromiseRejectionEvent" => Some("Eldur.PromiseRejectionEvent"),
        "Blob" => Some("Eldur.Blob"),
        "File" => Some("Eldur.File"),
        "FileReader" => Some("Eldur.FileReader"),
        "ProgressEvent" => Some("Eldur.ProgressEvent"),
        // The engine's URL with the object URL methods; the runtime
        // cannot name its own `URL` without hiding the engine's.
        "URL" => Some("Eldur.window.URL"),
        "Element" => Some("Eldur.Element"),
        "CharacterData" => Some("Eldur.CharacterData"),
        "Text" => Some("Eldur.Text"),
        "CDATASection" => Some("Eldur.CDATASection"),
        "Comment" => Some("Eldur.Comment"),
        "ProcessingInstruction" => Some("Eldur.ProcessingInstruction"),
        "Document" => Some("Eldur.Document"),
        "DocumentFragment" => Some("Eldur.DocumentFragment"),
        "DocumentType" => Some("Eldur.DocumentType"),
        "Attr" => Some("Eldur.Attr"),
        "NodeList" => Some("Eldur.NodeList"),
        "HTMLCollection" => Some("Eldur.HTMLCollection"),
        "Window" => Some("Eldur.Window"),
        "Animation" => Some("Eldur.Animation"),
        "customElements" => Some("Eldur.customElements"),
        "getComputedStyle" => Some("Eldur.getComputedStyle"),
        "scrollTo" => Some("Eldur.scrollTo"),
        "scrollBy" => Some("Eldur.scrollBy"),
        "scroll" => Some("Eldur.scroll"),
        "innerWidth" => Some("Eldur.window.innerWidth"),
        "innerHeight" => Some("Eldur.window.innerHeight"),
        "scrollX" => Some("Eldur.window.scrollX"),
        "scrollY" => Some("Eldur.window.scrollY"),
        "pageXOffset" => Some("Eldur.window.pageXOffset"),
        "pageYOffset" => Some("Eldur.window.pageYOffset"),
        "devicePixelRatio" => Some("Eldur.window.devicePixelRatio"),
        "document" => Some("Eldur.document"),
        // A page is the top-level browsing context: its parent, its top
        // and its frames collection are its window.
        "window" | "globalThis" | "self" | "parent" | "top" | "frames" => Some("Eldur.window"),
        _ => None,
    }
}

/// Whether a read of `name`, a name a script may have set on the window,
/// finds it there: a property of the window, or else an element of that id,
/// one of the window's named properties (HTML §7.2.2.3). `in` sees no
/// element, as the window's proxy traps `get` alone; a get of a name the
/// window has no property of runs no getter, and finds the element if any.
fn maybe_window_has(name: &str) -> String {
    format!("\"{name}\" in Eldur.window || Eldur.window.{name} !== undefined")
}

/// A read of `name`, a name a script may have set on the window: what the
/// window has of that name, else the bare name, which throws ReferenceError
/// as in a browser.
fn maybe_window_read(name: &str) -> String {
    let has = maybe_window_has(name);
    format!("({has} ? Eldur.window.{name} : {name})")
}

/// A callee for a bare call of `name`, a name a script may have set on the
/// window: the window's property, called on the window, as for a name a
/// script surely set there. Without one, the object made from the bare name
/// throws ReferenceError, as the call would in a browser.
fn maybe_window_callee(name: &str) -> String {
    let has = maybe_window_has(name);
    format!("({has} ? Eldur.window : {{ {name}: {name} }}).{name}")
}

/// A place for a write of `name`, a name a script may have set on the window,
/// that reads it first or is strict: the window's property when the window
/// has one, else one whose accessors use the bare name, which throws
/// ReferenceError as in a browser. The object is chosen before anything the
/// write evaluates runs, as the bare name is resolved first (ECMA-262
/// ResolveBinding); a read through the getter throws before the right-hand
/// side runs, and a strict write through the setter after it (PutValue).
/// The setter reads the name rather than writing it: Qt answers a write to
/// an unknown global with a generic Error, not ReferenceError. A sloppy
/// place is the window's where a read finds an element of that id, which the
/// write then shadows; Chromium throws ReferenceError at a strict write of
/// such a name, as at one of a name nothing has.
fn maybe_window_place(name: &str, strict: bool) -> String {
    let has = if strict {
        format!("\"{name}\" in Eldur.window")
    } else {
        maybe_window_has(name)
    };
    format!(
        "({has} ? Eldur.window : \
         {{ get {name}() {{ return {name}; }}, set {name}({name}_) {{ {name}; }} }}).{name}"
    )
}

/// A logical assignment to a [`maybe_window_place`]: the object is chosen
/// once, as the name is resolved once (ECMA-262 §13.15.2), so a getter that
/// deletes the window's property still has the write land on the window.
/// The caller keeps a right-hand side that [`suspends`] out: it cannot move
/// into the arrow that holds the object, and keeps choosing it twice. A
/// strict one keeps choosing it twice as well: its write checks the binding
/// again (PutValue), and throws ReferenceError when the getter deleted the
/// name.
fn maybe_window_logical(
    lhs: &str,
    name: &str,
    op: AssignmentOperator,
    rhs: &str,
) -> Option<String> {
    let logic = logical_binary_op(op)?;
    let object = lhs.strip_suffix(&format!(".{name}"))?;
    if format!("{object}.{name}") != maybe_window_place(name, false) {
        return None;
    }
    Some(format!(
        "((__eldurPlace) => __eldurPlace.{name} {logic} (__eldurPlace.{name} = {rhs}))({object})"
    ))
}

/// Whether `expr` awaits or yields in the function it is written in. Its
/// own functions' are theirs, and lowering writes a `yield` only for an
/// `await`, so the source tells; a name such as `yieldValue` doesn't.
fn suspends(expr: &Expression<'_>) -> bool {
    struct Suspends(bool);
    impl<'a> Visit<'a> for Suspends {
        fn visit_await_expression(&mut self, _: &AwaitExpression<'a>) {
            self.0 = true;
        }
        fn visit_yield_expression(&mut self, _: &YieldExpression<'a>) {
            self.0 = true;
        }
        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
        fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    }
    let mut found = Suspends(false);
    found.visit_expression(expr);
    found.0
}

fn compound_binary_op(op: AssignmentOperator) -> Option<&'static str> {
    match op {
        AssignmentOperator::Addition => Some("+"),
        AssignmentOperator::Subtraction => Some("-"),
        AssignmentOperator::Multiplication => Some("*"),
        AssignmentOperator::Division => Some("/"),
        AssignmentOperator::Remainder => Some("%"),
        AssignmentOperator::Exponential => Some("**"),
        AssignmentOperator::ShiftLeft => Some("<<"),
        AssignmentOperator::ShiftRight => Some(">>"),
        AssignmentOperator::ShiftRightZeroFill => Some(">>>"),
        AssignmentOperator::BitwiseOR => Some("|"),
        AssignmentOperator::BitwiseXOR => Some("^"),
        AssignmentOperator::BitwiseAnd => Some("&"),
        _ => None,
    }
}

fn logical_binary_op(op: AssignmentOperator) -> Option<&'static str> {
    match op {
        AssignmentOperator::LogicalNullish => Some("??"),
        AssignmentOperator::LogicalOr => Some("||"),
        AssignmentOperator::LogicalAnd => Some("&&"),
        _ => None,
    }
}

fn format_setter_call_assignment<F>(
    read_expr: &str,
    op: AssignmentOperator,
    rhs_str: &str,
    make_call: F,
) -> String
where
    F: Fn(&str) -> String,
{
    let write_iife = |val_expr: &str| {
        let write_stmt = make_call("__v");
        format!("((__v) => ({write_stmt}, __v))({val_expr})")
    };
    if let Some(logic) = logical_binary_op(op) {
        let write_expr = write_iife(rhs_str);
        format!("{read_expr} {logic} {write_expr}")
    } else if let Some(bin_op) = compound_binary_op(op) {
        let combined = format!("{read_expr} {bin_op} ({rhs_str})");
        write_iife(&combined)
    } else {
        write_iife(rhs_str)
    }
}

fn format_inverted_bool_assignment(
    qml_lhs: &str,
    op: AssignmentOperator,
    right_ast: &Expression<'_>,
    rhs_str: &str,
) -> String {
    let inv = negate_js_expr(right_ast, rhs_str);
    if let Some(logic) = logical_binary_op(op) {
        let read_expr = if op == AssignmentOperator::LogicalNullish {
            format!("(!{qml_lhs})")
        } else {
            format!("!{qml_lhs}")
        };
        format!("{read_expr} {logic} !({qml_lhs} = {inv})")
    } else if let Some(bin_op) = compound_binary_op(op) {
        format!("!({qml_lhs} = !((!{qml_lhs}) {bin_op} ({rhs_str})))")
    } else {
        format!("!({qml_lhs} = {inv})")
    }
}

fn format_assignment(lhs: &str, op: AssignmentOperator, rhs_str: &str) -> String {
    if let Some(logic) = logical_binary_op(op) {
        format!("{lhs} {logic} ({lhs} = {rhs_str})")
    } else {
        format!("{lhs} {} {rhs_str}", op.as_str())
    }
}

pub(crate) fn negate_js_expr(ast_expr: &Expression<'_>, rendered: &str) -> String {
    match unwrap_parens(ast_expr) {
        Expression::BooleanLiteral(b) => {
            if b.value {
                "false".to_string()
            } else {
                "true".to_string()
            }
        }
        e if is_atomic_or_call_expr(e) => format!("!{rendered}"),
        _ => format!("!({rendered})"),
    }
}

fn is_atomic_or_call_expr(expr: &Expression<'_>) -> bool {
    matches!(
        expr,
        Expression::Identifier(_)
            | Expression::BooleanLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::StringLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::TemplateLiteral(_)
            | Expression::ArrayExpression(_)
            | Expression::ObjectExpression(_)
            | Expression::ParenthesizedExpression(_)
            | Expression::CallExpression(_)
            | Expression::StaticMemberExpression(_)
            | Expression::ComputedMemberExpression(_)
            | Expression::PrivateFieldExpression(_)
            | Expression::ThisExpression(_)
            | Expression::UnaryExpression(_)
    )
}

pub(crate) fn static_property_key_name(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
        PropertyKey::StringLiteral(s) => Some(s.value.to_string()),
        PropertyKey::NumericLiteral(n) => Some(n.value.to_string()),
        _ => None,
    }
}

fn format_class_field_member_access(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(format!(".{}", id.name)),
        PropertyKey::StringLiteral(s) => Some(format!("[{:?}]", s.value.as_str())),
        PropertyKey::NumericLiteral(n) => Some(format!("[{}]", n.value)),
        _ => None,
    }
}

fn find_super_call_stmt_end(stmts: &[Statement<'_>]) -> Option<u32> {
    for stmt in stmts {
        if let Statement::ExpressionStatement(es) = stmt
            && let Expression::CallExpression(call) = unwrap_parens(&es.expression)
            && matches!(unwrap_parens(&call.callee), Expression::Super(_))
        {
            return Some(stmt.span().end);
        }
    }
    None
}

fn strip_leading_async_keyword(raw: &str) -> Option<String> {
    let trimmed = raw.trim_start();
    let rest = trimmed.strip_prefix("async")?;
    let leading_ws = &raw[..raw.len() - trimmed.len()];
    Some(format!("{leading_ws}{}", rest.trim_start()))
}

fn remove_async_token_in_method_prefix(raw: &str) -> Option<String> {
    // Handles `async `, `static async `, etc.
    let idx = raw.find("async")?;
    let before = &raw[..idx];
    let after = raw[idx + "async".len()..].trim_start();
    Some(format!("{before}{after}"))
}

fn wrap_async_generator_body(body_inner: &str) -> String {
    if body_inner.contains('\n') {
        format!("{{\n    return Eldur.asyncRun(this, function*() {{{body_inner}}});\n}}")
    } else {
        let trimmed = body_inner.trim();
        if trimmed.is_empty() {
            "{ return Eldur.asyncRun(this, function*() {}); }".to_string()
        } else {
            format!("{{ return Eldur.asyncRun(this, function*() {{ {trimmed} }}); }}")
        }
    }
}
