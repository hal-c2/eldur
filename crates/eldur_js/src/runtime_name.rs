//! The lowered script reaches the runtime as `Eldur`, the qualifier `page.js`
//! imports it under. A page's own binding of that name would stand in for the
//! runtime wherever it is in scope, so `window.x` inside `function f(Eldur)`
//! would read the parameter's `window`. Such bindings are given a name no
//! script uses before any other pass sees the scripts.

use std::collections::HashSet;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    AssignmentTargetPropertyIdentifier, BindingIdentifier, BindingPattern, BindingProperty,
    Expression, IdentifierReference, ObjectProperty,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{Scoping, SymbolId};
use oxc_span::Span;

use crate::parse::{ParsedScript, parse_script};
use crate::{ScriptInput, ScriptKind};

const RUNTIME: &str = "Eldur";

struct Renames<'s> {
    scoping: &'s Scoping,
    module: bool,
    /// Whether a bare `Eldur` no binding here answers is a classic script's
    /// top-level one, and so renamed with it.
    global_renamed: bool,
    fresh: &'s str,
    /// Where a shorthand property's name starts: the key has to stay.
    shorthand: HashSet<u32>,
    edits: Vec<(Span, String)>,
}

impl Renames<'_> {
    fn renames(&self, symbol: SymbolId) -> bool {
        // A module's own top-level names are renamed by the bundler, which
        // keeps what it exports under its name.
        !(self.module && self.scoping.symbol_scope_id(symbol) == self.scoping.root_scope_id())
    }

    fn rename(&mut self, span: Span) {
        let text = if self.shorthand.contains(&span.start) {
            format!("{RUNTIME}: {}", self.fresh)
        } else {
            self.fresh.to_owned()
        };
        self.edits.push((span, text));
    }
}

impl<'a> Visit<'a> for Renames<'_> {
    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        if it.name == RUNTIME && it.symbol_id.get().is_some_and(|s| self.renames(s)) {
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
        let renamed = match symbol {
            Some(symbol) => self.renames(symbol),
            None => self.global_renamed,
        };
        if renamed {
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
                self.shorthand.insert(ident.span.start);
            }
        }
        walk::walk_binding_property(self, it);
    }

    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        if it.shorthand
            && let Expression::Identifier(ident) = &it.value
        {
            self.shorthand.insert(ident.span.start);
        }
        walk::walk_object_property(self, it);
    }

    fn visit_assignment_target_property_identifier(
        &mut self,
        it: &AssignmentTargetPropertyIdentifier<'a>,
    ) {
        self.shorthand.insert(it.binding.span.start);
        walk::walk_assignment_target_property_identifier(self, it);
    }
}

/// Gives every binding a page's scripts declare as `Eldur`, and each use of
/// it, a name no script uses; says whether any source changed. A classic
/// script's top-level `Eldur` is one global, so a bare `Eldur` in another
/// script follows it; a module's, or an imported module's, top-level names
/// are left to the bundler.
pub fn free_runtime_name(scripts: &mut [ScriptInput]) -> bool {
    // Parsing is skipped only where no identifier can be `Eldur`. One may be
    // spelled with escapes anywhere in it, `\u0045ldur` or `Eld\u{75}r`, and
    // each has a `\u`.
    if !scripts
        .iter()
        .any(|s| s.source.contains(RUNTIME) || s.source.contains("\\u"))
    {
        return false;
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
            scoping: &parsed.scoping,
            module: script.kind.is_module(),
            global_renamed,
            fresh: &fresh,
            shorthand: HashSet::new(),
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
    changed
}
