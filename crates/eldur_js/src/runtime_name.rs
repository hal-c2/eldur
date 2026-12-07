//! The lowered script reaches the runtime as `Eldur`, the qualifier `page.js`
//! imports it under. A page's own binding of that name would stand in for the
//! runtime wherever it is in scope, so `window.x` inside `function f(Eldur)`
//! would read the parameter's `window`. Such bindings are given a name no
//! script uses before any other pass sees the scripts, so every `Eldur` a
//! later pass writes is the runtime, a module's top level included.

use std::collections::{HashMap, HashSet};

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    AssignmentTargetPropertyIdentifier, BindingIdentifier, BindingPattern, BindingProperty,
    Declaration, ExportDeclaration, ExportSpecifier, Expression, IdentifierReference,
    ImportSpecifier, ModuleExportName, ObjectProperty,
};
use oxc_ast_visit::{Visit, walk};
use oxc_ecmascript::BoundNames;
use oxc_semantic::Scoping;
use oxc_span::{GetSpan, Span};

use crate::parse::{ParsedScript, parse_script};
use crate::{ScriptInput, ScriptKind};

const RUNTIME: &str = "Eldur";

/// A name that is a binding's and also something else's, which keeps it.
#[derive(Clone, Copy)]
enum Shorthand {
    /// `{ Eldur }`: the property's key.
    Property,
    /// `import { Eldur }`: the name the other module exports.
    Import,
    /// `export { Eldur }`: the name this module exports.
    Export,
}

struct Renames<'s> {
    source: &'s str,
    scoping: &'s Scoping,
    /// Whether a bare `Eldur` no binding here answers is a classic script's
    /// top-level one, and so renamed with it.
    global_renamed: bool,
    fresh: &'s str,
    /// Where a shorthand's name starts, and what else the name is.
    shorthand: HashMap<u32, Shorthand>,
    edits: Vec<(Span, String)>,
}

impl Renames<'_> {
    fn rename(&mut self, span: Span) {
        let fresh = self.fresh;
        let text = match self.shorthand.get(&span.start) {
            None => fresh.to_owned(),
            Some(Shorthand::Property) => format!("{RUNTIME}: {fresh}"),
            Some(Shorthand::Import) => format!("{RUNTIME} as {fresh}"),
            Some(Shorthand::Export) => format!("{fresh} as {RUNTIME}"),
        };
        self.edits.push((span, text));
    }
}

impl<'a> Visit<'a> for Renames<'_> {
    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        if it.name == RUNTIME && it.symbol_id.get().is_some() {
            self.rename(it.span);
        }
    }

    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if it.name != RUNTIME {
            return;
        }
        let symbol = it
            .reference_id
            .get()
            .and_then(|r| self.scoping.get_reference(r).symbol_id());
        if symbol.is_some() || self.global_renamed {
            self.rename(it.span);
        }
    }

    fn visit_binding_property(&mut self, it: &BindingProperty<'a>) {
        if it.shorthand {
            let ident = match &it.value {
                BindingPattern::BindingIdentifier(ident) => Some(ident),
                BindingPattern::AssignmentPattern(pattern) => match &pattern.left {
                    BindingPattern::BindingIdentifier(ident) => Some(ident),
                    _ => None,
                },
                _ => None,
            };
            if let Some(ident) = ident {
                self.shorthand.insert(ident.span.start, Shorthand::Property);
            }
        }
        walk::walk_binding_property(self, it);
    }

    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        if it.shorthand
            && let Expression::Identifier(ident) = &it.value
        {
            self.shorthand.insert(ident.span.start, Shorthand::Property);
        }
        walk::walk_object_property(self, it);
    }

    fn visit_assignment_target_property_identifier(
        &mut self,
        it: &AssignmentTargetPropertyIdentifier<'a>,
    ) {
        self.shorthand
            .insert(it.binding.span.start, Shorthand::Property);
        walk::walk_assignment_target_property_identifier(self, it);
    }

    fn visit_import_specifier(&mut self, it: &ImportSpecifier<'a>) {
        if it.imported.span() == it.local.span {
            self.shorthand
                .insert(it.local.span.start, Shorthand::Import);
        }
        walk::walk_import_specifier(self, it);
    }

    fn visit_export_specifier(&mut self, it: &ExportSpecifier<'a>) {
        // Only a local export's name is a reference; a re-export's is the
        // other module's name.
        if let ModuleExportName::IdentifierReference(local) = &it.local
            && it.exported.span() == local.span
        {
            self.shorthand.insert(local.span.start, Shorthand::Export);
        }
        walk::walk_export_specifier(self, it);
    }

    /// `export const Eldur = 1` exports the binding under its own name, so
    /// the declaration loses its `export` and an export list after it keeps
    /// each name it declares.
    fn visit_export_declaration(&mut self, it: &ExportDeclaration<'a>) {
        let declared = it.declaration.span();
        // The names this declaration binds, in its own order: a `var` may
        // have been declared before, so the symbol's first span can be
        // outside it.
        let mut names: Vec<String> = Vec::new();
        it.declaration
            .bound_names(&mut |ident| names.push(ident.name.to_string()));
        if names.iter().any(|name| name == RUNTIME) {
            let list: Vec<String> = names
                .into_iter()
                .map(|name| {
                    if name == RUNTIME {
                        format!("{} as {RUNTIME}", self.fresh)
                    } else {
                        name
                    }
                })
                .collect();
            self.edits
                .push((Span::new(it.span.start, declared.start), String::new()));
            // A variable declaration written without its `;` needs one
            // before the list; a function or a class ends at its `}`.
            let end = it.span.end;
            let ended = !matches!(it.declaration, Declaration::VariableDeclaration(_))
                || self.source.as_bytes()[end as usize - 1] == b';';
            self.edits.push((
                Span::new(end, end),
                format!(
                    "{} export {{ {} }};",
                    if ended { "" } else { ";" },
                    list.join(", ")
                ),
            ));
        }
        walk::walk_export_declaration(self, it);
    }
}

/// What [`free_runtime_name`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FreedRuntimeName {
    /// Whether any script's source changed.
    pub changed: bool,
    /// The name a classic script's top-level `Eldur` has now. It is still the
    /// window's `Eldur`, which the converter hands the rewrite as
    /// [`Analysis::renamed_runtime_global`](crate::Analysis::renamed_runtime_global).
    pub global: Option<String>,
}

/// Gives every binding a page's scripts declare as `Eldur`, and each use of
/// it, a name no script uses; says what changed. A classic
/// script's top-level `Eldur` is one global, so a bare `Eldur` in another
/// script follows it. A module's top-level `Eldur` is renamed too, as a
/// runtime reference a later pass writes there would otherwise read it; what
/// the module imports and exports keeps its name.
pub fn free_runtime_name(scripts: &mut [ScriptInput]) -> FreedRuntimeName {
    // Parsing is skipped only where no identifier can be `Eldur`. One may be
    // spelled with escapes anywhere in it, `\u0045ldur` or `Eld\u{75}r`, and
    // each has a `\u`.
    if !scripts
        .iter()
        .any(|s| s.source.contains(RUNTIME) || s.source.contains("\\u"))
    {
        return FreedRuntimeName::default();
    }
    let allocator = Allocator::default();
    let parsed: Vec<Option<ParsedScript<'_>>> = scripts
        .iter()
        .map(|s| parse_script(&allocator, s).ok())
        .collect();
    let mut used: HashSet<String> = HashSet::new();
    let mut global_renamed = false;
    for (script, parsed) in scripts.iter().zip(&parsed) {
        let Some(parsed) = parsed else { continue };
        let scoping = &parsed.scoping;
        used.extend(
            scoping
                .symbol_ids()
                .map(|s| scoping.symbol_name(s).to_owned()),
        );
        used.extend(
            scoping
                .root_unresolved_references()
                .keys()
                .map(|n| n.to_string()),
        );
        global_renamed |= matches!(script.kind, ScriptKind::Classic)
            && scoping
                .get_binding(scoping.root_scope_id(), RUNTIME.into())
                .is_some();
    }
    let fresh = std::iter::once(format!("{RUNTIME}_"))
        .chain((2..).map(|n| format!("{RUNTIME}_{n}")))
        .find(|name| !used.contains(name))
        .expect("an unused name");
    let mut rewritten = Vec::with_capacity(scripts.len());
    for (script, parsed) in scripts.iter().zip(&parsed) {
        let Some(parsed) = parsed else {
            rewritten.push(None);
            continue;
        };
        let mut renames = Renames {
            source: &script.source,
            scoping: &parsed.scoping,
            global_renamed,
            fresh: &fresh,
            shorthand: HashMap::new(),
            edits: Vec::new(),
        };
        renames.visit_program(&parsed.program);
        if renames.edits.is_empty() {
            rewritten.push(None);
            continue;
        }
        renames.edits.sort_by_key(|e| std::cmp::Reverse(e.0.start));
        let mut source = script.source.clone();
        for (span, text) in &renames.edits {
            source.replace_range(span.start as usize..span.end as usize, text);
        }
        rewritten.push(Some(source));
    }
    drop(parsed);
    let mut changed = false;
    for (script, source) in scripts.iter_mut().zip(rewritten) {
        if let Some(source) = source {
            script.source = source;
            changed = true;
        }
    }
    FreedRuntimeName {
        changed,
        global: (changed && global_renamed).then_some(fresh),
    }
}
