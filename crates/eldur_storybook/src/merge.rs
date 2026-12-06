//! Alignment, bindings, signals and structure (§4.2–4.5). The crate docs
//! say what each rule is; this file says how.

use std::collections::{BTreeMap, BTreeSet};

use eldur_qml::{Document, Import, Member, Object, Value};

use crate::bind::{ArgInfo, Binder, Bound, Note, Variation};
use crate::expr::{
    Lit, Token, assigns_member, free_names, map_names, paren, rename_ids, rename_object,
    rename_value, tokenize,
};
use crate::names;
use crate::{
    ArgKind, ArgProperty, ArgSignal, ArgType, CaptureRequest, ComponentSpec, Diagnostic, Merged,
    Rendering, Severity,
};

/// Merges the renderings of one component into one parameterised component.
///
/// `base` is the args story at its base args; each of `samples` changes one
/// arg (named by its `varied`, or worked out from its `args`). Samples that
/// change no explorable arg, or several, are left out with a note: a
/// combination of args is not merged yet.
#[must_use]
pub fn merge(spec: &ComponentSpec, base: &Rendering, samples: &[Rendering]) -> Merged {
    let mut m = Merger::new(spec, base, samples);
    let document = m.run();
    m.requests.sort();
    let properties = (0..m.args.len())
        .map(|a| ArgProperty {
            arg: m.args[a].name.clone(),
            property: m.prop_name(a).to_owned(),
            ty: m.decl_type(a).0,
            kind: m.args[a].kind,
        })
        .collect();
    Merged {
        document,
        diagnostics: m.diagnostics,
        capture_requests: m.requests,
        properties,
        signals: m.arg_signals,
    }
}

fn explorable(kind: ArgKind) -> bool {
    matches!(
        kind,
        ArgKind::Boolean | ArgKind::Enum | ArgKind::String | ArgKind::Number
    )
}

/// The value an arg the args story leaves out, and has no default, stands
/// for in the merged component.
fn kind_default(ty: &ArgType) -> serde_json::Value {
    match ty.kind {
        ArgKind::Boolean => serde_json::Value::Bool(false),
        ArgKind::Number => serde_json::Value::from(0),
        // Unset is `undefined` in the story, which is none of the options:
        // the first may draw something the story does not (Carbon's
        // `renderIcon: Add`).
        ArgKind::Enum => serde_json::Value::Null,
        _ => serde_json::Value::String(String::new()),
    }
}

/// A child as found in one rendering: the comments before it are the
/// converter's description of its element.
struct Entry<'a> {
    obj: &'a Object,
    comments: Vec<String>,
    path: Option<Vec<usize>>,
}

/// An object across renderings, before its own children are aligned.
struct Proto<'a> {
    objs: Vec<Option<&'a Object>>,
    paths: Vec<Option<Vec<usize>>>,
    comments: Vec<String>,
}

enum PSlot<'a> {
    One(Proto<'a>),
    Shapes(Vec<Proto<'a>>),
}

struct Node<'a> {
    index: usize,
    type_name: String,
    objs: Vec<Option<&'a Object>>,
    provs: Vec<Option<String>>,
    comments: Vec<String>,
    path: String,
    children: Vec<Slot<'a>>,
    /// Inline objects (`background: Rectangle {}`) aligned like children;
    /// one whose type changes has shapes.
    values: Vec<(String, Slot<'a>)>,
    id: Option<String>,
}

enum Slot<'a> {
    One(Node<'a>),
    Shapes(Vec<Node<'a>>),
}

enum Root<'a> {
    One(Node<'a>),
    Shapes(Vec<Node<'a>>),
}

/// The converter's `<tag id=".." class="a b">` comment, as a key.
fn describe(comments: &[String]) -> (Option<String>, Option<String>) {
    let Some(c) = comments
        .iter()
        .rev()
        .find(|c| c.starts_with('<') && c.ends_with('>'))
    else {
        return (None, None);
    };
    let inner = &c[1..c.len() - 1];
    let tag = inner
        .split(|ch: char| ch.is_whitespace())
        .next()
        .map(str::to_owned);
    let class = inner.split_once("class=\"").and_then(|(_, rest)| {
        rest.split('"')
            .next()
            .and_then(|cls| cls.split_whitespace().next())
            .map(str::to_owned)
    });
    (tag, class)
}

type Key = (String, Option<String>, Option<String>);

fn key_of(obj: &Object, comments: &[String]) -> Key {
    let (tag, class) = describe(comments);
    (obj.type_name.clone(), tag, class)
}

fn proto_key(p: &Proto<'_>) -> Key {
    let obj = p
        .objs
        .iter()
        .flatten()
        .next()
        .expect("a proto has an object");
    key_of(obj, &p.comments)
}

/// Longest common subsequence of two sequences under `eq`, as index pairs.
fn lcs(n: usize, m: usize, eq: impl Fn(usize, usize) -> bool) -> Vec<(usize, usize)> {
    let mut table = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[i][j] = if eq(i, j) {
                table[i + 1][j + 1] + 1
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < n && j < m {
        if eq(i, j) && table[i][j] == table[i + 1][j + 1] + 1 {
            out.push((i, j));
            i += 1;
            j += 1;
        } else if table[i + 1][j] >= table[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

fn child_entries<'a>(obj: &'a Object, path: Option<&Vec<usize>>) -> Vec<Entry<'a>> {
    let mut out = Vec::new();
    let mut pending = Vec::new();
    let mut index = 0;
    for m in &obj.members {
        match m {
            Member::Comment(c) => pending.push(c.clone()),
            Member::Child(child) => {
                out.push(Entry {
                    obj: child,
                    comments: std::mem::take(&mut pending),
                    path: path.map(|p| {
                        let mut p = p.clone();
                        p.push(index);
                        p
                    }),
                });
                index += 1;
            }
            _ => {}
        }
    }
    out
}

fn known_default(name: &str) -> Option<Value> {
    Some(match name {
        "visible" | "enabled" => Value::Bool(true),
        "opacity" | "scale" => Value::Number(1.0),
        "rotation"
        | "z"
        | "x"
        | "y"
        | "radius"
        | "Layout.leftMargin"
        | "Layout.rightMargin"
        | "Layout.topMargin"
        | "Layout.bottomMargin"
        | "Layout.margins" => Value::Number(0.0),
        "clip" | "font.bold" | "font.italic" | "font.underline" | "font.strikeout"
        | "Layout.fillWidth" | "Layout.fillHeight" => Value::Bool(false),
        "text" => Value::String(String::new()),
        "anchors.margins"
        | "anchors.horizontalCenterOffset"
        | "anchors.verticalCenterOffset"
        | "anchors.baselineOffset" => Value::Number(0.0),
        // A side's margin is the common one until it is set.
        "anchors.leftMargin"
        | "anchors.rightMargin"
        | "anchors.topMargin"
        | "anchors.bottomMargin" => Value::expr("anchors.margins"),
        _ => return None,
    })
}

/// A property's default on an object of `type_name`, where the merge knows
/// it: what [`known_default`] knows for any type, and what depends on the
/// type or is attached.
fn typed_default(type_name: &str, name: &str) -> Option<Value> {
    if let Some(v) = known_default(name) {
        return Some(v);
    }
    match name {
        // These compute no implicit size of their own; a `Text`, an `Image`
        // or a control does, which only Qt knows.
        "implicitWidth" | "implicitHeight"
            if matches!(type_name, "Item" | "Rectangle" | "MouseArea") =>
        {
            Some(Value::Number(0.0))
        }
        "Accessible.ignored" => Some(Value::Bool(false)),
        n if n.starts_with("Layout.") => loader_default(n).map(|js| match js.parse::<f64>() {
            Ok(v) => Value::Number(v),
            Err(_) => Value::expr(js),
        }),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum MemberKey {
    Decl(String),
    Signal(String),
    Prop(String),
    Function(String),
    Handler(String),
    Behavior(String),
}

fn member_key(m: &Member) -> Option<MemberKey> {
    Some(match m {
        Member::PropertyDecl { name, .. } => MemberKey::Decl(name.clone()),
        Member::Signal { name, .. } => MemberKey::Signal(name.clone()),
        Member::Property { name, .. } => MemberKey::Prop(name.clone()),
        Member::Function { name, .. } => MemberKey::Function(name.clone()),
        Member::Handler { name, .. } => MemberKey::Handler(name.clone()),
        Member::Behavior { property, .. } => MemberKey::Behavior(property.clone()),
        Member::Child(_) | Member::Comment(_) => return None,
    })
}

fn find_member<'o>(obj: &'o Object, key: &MemberKey) -> Option<&'o Member> {
    obj.members
        .iter()
        .find(|m| member_key(m).as_ref() == Some(key))
}

/// Literals and text of a value, when it is one the merge can split.
fn value_tokens(v: &Value) -> Option<Vec<Token>> {
    Some(match v {
        Value::Expr(s) => tokenize(s),
        Value::String(s) => vec![Token::Lit(Lit::Str(s.clone()))],
        Value::Number(n) => vec![Token::Lit(Lit::Num(*n))],
        Value::Bool(b) => vec![Token::Lit(Lit::Bool(*b))],
        Value::Color(c) => vec![Token::Lit(Lit::Str(c.to_qml_string()))],
        Value::List(_) | Value::Object(_) | Value::Block(_) => return None,
    })
}

fn value_lit(v: &Value) -> Option<Lit> {
    Some(match v {
        Value::Expr(s) => Lit::Js(s.clone()),
        Value::String(s) => Lit::Str(s.clone()),
        Value::Number(n) => Lit::Num(*n),
        Value::Bool(b) => Lit::Bool(*b),
        Value::Color(c) => Lit::Str(c.to_qml_string()),
        Value::List(_) | Value::Object(_) | Value::Block(_) => return None,
    })
}

fn same_skeleton(toks: &[(usize, Vec<Token>)]) -> bool {
    let first = &toks[0].1;
    toks.iter().all(|(_, t)| {
        t.len() == first.len()
            && t.iter().zip(first).all(|(a, b)| match (a, b) {
                (Token::Text(x), Token::Text(y)) => x == y,
                (Token::Lit(_), Token::Lit(_)) => true,
                _ => false,
            })
    })
}

fn value_js(v: &Value) -> String {
    match v {
        Value::Bool(b) => b.to_string(),
        Value::Expr(s) => s.clone(),
        other => value_lit(other).map_or_else(String::new, |l| l.to_js()),
    }
}

struct Merger<'a> {
    spec: &'a ComponentSpec,
    renderings: Vec<&'a Rendering>,
    variations: Vec<Option<Variation>>,
    args: Vec<ArgInfo>,
    /// Indexes into `args` of the explorable args, by arg name.
    arg_index: BTreeMap<String, usize>,
    diagnostics: Vec<Diagnostic>,
    requests: Vec<CaptureRequest>,
    next_index: usize,
    used_ids: BTreeSet<String>,
    renames: Vec<BTreeMap<String, String>>,
    root_id: String,
    /// Component ids of shapes, by node index.
    shape_components: BTreeMap<usize, String>,
    /// Ids given to `Loader`s whose element had none, so that what is
    /// inside a shape can be reached; dropped again where nothing uses them.
    given_loader_ids: BTreeSet<String>,
    /// (event, signal) to wire, by node index.
    wiring: BTreeMap<usize, Vec<(String, String)>>,
    /// Args some binding depends on.
    used_args: BTreeSet<usize>,
    /// Properties set only in some renderings that were reported.
    reported_partial: BTreeSet<String>,
    /// Signals the root declares.
    signals: Vec<String>,
    /// The signal of each action arg, the root's own included.
    arg_signals: Vec<ArgSignal>,
    /// The id of a slot's `Loader`, by its first shape's node index.
    slot_loaders: BTreeMap<usize, String>,
    /// (Loader id, shape id) by shape node index.
    shape_scopes: BTreeMap<usize, (String, String)>,
    /// Inside a shape: its Loader's id is its own.
    scope: Vec<(String, String)>,
    loaders: Vec<LoaderInfo>,
    had_components: bool,
    /// (property, value, when) of the object being emitted: properties set
    /// in some renderings only whose default only Qt knows, which a
    /// `Binding` sets while they are set and gives back otherwise.
    pending_bindings: Vec<(String, Value, String)>,
}

/// A `Loader` with an id, for what refers to it from outside (`mirror`).
struct LoaderInfo {
    id: String,
    /// (shape id, QML type, declared property types) per shape.
    shapes: Vec<(String, String, BTreeMap<String, String>)>,
}

impl<'a> Merger<'a> {
    fn new(spec: &'a ComponentSpec, base: &'a Rendering, samples: &'a [Rendering]) -> Self {
        let mut m = Merger {
            spec,
            renderings: vec![base],
            variations: vec![None],
            args: Vec::new(),
            arg_index: BTreeMap::new(),
            diagnostics: Vec::new(),
            requests: Vec::new(),
            next_index: 0,
            used_ids: BTreeSet::new(),
            renames: Vec::new(),
            root_id: "root".to_owned(),
            shape_components: BTreeMap::new(),
            given_loader_ids: BTreeSet::new(),
            wiring: BTreeMap::new(),
            used_args: BTreeSet::new(),
            reported_partial: BTreeSet::new(),
            signals: Vec::new(),
            arg_signals: Vec::new(),
            slot_loaders: BTreeMap::new(),
            shape_scopes: BTreeMap::new(),
            scope: Vec::new(),
            loaders: Vec::new(),
            had_components: false,
            pending_bindings: Vec::new(),
        };
        for (name, ty) in &spec.arg_types {
            if !explorable(ty.kind) {
                continue;
            }
            let value = base
                .args
                .get(name)
                .or(ty.default.as_ref())
                .cloned()
                .unwrap_or_else(|| kind_default(ty));
            m.arg_index.insert(name.clone(), m.args.len());
            m.args.push(ArgInfo {
                name: name.clone(),
                kind: ty.kind,
                // Set once the root's id and the property names are known.
                reference: String::new(),
                base: Lit::from_json(&value),
                options: match ty.kind {
                    ArgKind::Enum => ty.options.iter().flatten().map(Lit::from_json).collect(),
                    _ => Vec::new(),
                },
            });
        }
        // The sample each kept rendering is, to name it.
        let mut kept: Vec<usize> = Vec::new();
        for (k, sample) in samples.iter().enumerate() {
            let Some(v) = m.variation_of(k, sample) else {
                continue;
            };
            // The capture's pair samples repeat a one-arg sample where the
            // other arg is at its base. Merged again, a repeat is aligned on
            // its own and may take another slot for the same element than
            // its first did, which then shows twice at those args.
            let earlier = m
                .variations
                .iter()
                .skip(1)
                .zip(&kept)
                .find_map(|(w, &j)| w.as_ref().filter(|w| w.same(&v)).map(|_| j));
            if let Some(j) = earlier {
                m.diag(
                    Severity::Info,
                    format!("{} sample {}", spec.name, k + 1),
                    format!("has the args of sample {}; left out", j + 1),
                );
                continue;
            }
            kept.push(k);
            m.renderings.push(sample);
            m.variations.push(Some(v));
        }
        m.renames = vec![BTreeMap::new(); m.renderings.len()];
        m
    }

    fn diag(&mut self, severity: Severity, subject: impl Into<String>, message: impl Into<String>) {
        self.diagnostics.push(Diagnostic {
            severity,
            subject: subject.into(),
            message: message.into(),
        });
    }

    /// Which arg a sample changed, and to what; for a pair sample (two args
    /// changed, none said to vary), both.
    fn variation_of(&mut self, k: usize, sample: &Rendering) -> Option<Variation> {
        let base = self.renderings[0];
        let differs = |name: &str, a: usize| {
            let v = sample.args.get(name).map(Lit::from_json);
            v.is_some_and(|v| !v.same(&self.args[a].base))
        };
        let changed: Vec<String> = self
            .arg_index
            .iter()
            .filter(|(name, a)| differs(name, **a))
            .map(|(n, _)| n.clone())
            .collect();
        let subject = format!("{} sample {}", self.spec.name, k + 1);
        let name = match &sample.varied {
            Some(v) => {
                if !self.arg_index.contains_key(v) {
                    self.diag(
                        Severity::Warning,
                        subject,
                        format!("varies {v}, which is not an arg the merge explores; left out"),
                    );
                    return None;
                }
                if changed.iter().any(|c| c != v) {
                    let others: Vec<&str> = changed
                        .iter()
                        .filter(|c| *c != v)
                        .map(String::as_str)
                        .collect();
                    self.diag(
                        Severity::Warning,
                        subject.clone(),
                        format!(
                            "is said to vary {v} but also changes {}; taken as varying {v} alone",
                            others.join(", ")
                        ),
                    );
                }
                v.clone()
            }
            None => match changed.as_slice() {
                [one] => one.clone(),
                [] => {
                    self.diag(Severity::Info, subject, "has the base args; left out");
                    return None;
                }
                [x, y] => {
                    // A pair sample (§3): it corrects the one-arg bindings
                    // where both args are set.
                    let value_of = |name: &String, a: usize| {
                        sample
                            .args
                            .get(name)
                            .map(Lit::from_json)
                            .unwrap_or_else(|| self.args[a].base.clone())
                    };
                    let (ax, ay) = (self.arg_index[x], self.arg_index[y]);
                    let ((a, na), (b, nb)) = if ax < ay {
                        ((ax, x), (ay, y))
                    } else {
                        ((ay, y), (ax, x))
                    };
                    return Some(Variation {
                        arg: a,
                        value: value_of(na, a),
                        also: Some((b, value_of(nb, b))),
                    });
                }
                several => {
                    let (last, rest) = several.split_last().expect("three or more");
                    self.diag(
                        Severity::Info,
                        subject,
                        format!(
                            "combines {} and {last}; only pairs are merged, so it is left out",
                            rest.join(", ")
                        ),
                    );
                    return None;
                }
            },
        };
        let a = self.arg_index[&name];
        let value = sample
            .args
            .get(&name)
            .map(Lit::from_json)
            .unwrap_or_else(|| self.args[a].base.clone());
        if value.same(&self.args[a].base) {
            self.diag(
                Severity::Info,
                subject,
                format!("leaves {name} at its base value; left out"),
            );
            return None;
        }
        let _ = base;
        Some(Variation {
            arg: a,
            value,
            also: None,
        })
    }

    fn n(&self) -> usize {
        self.renderings.len()
    }

    fn run(&mut self) -> Document {
        let root = self.align_roots();
        let mut root = root;
        self.assign_ids(&mut root);
        self.name_args(&root);
        self.plan_signals(&root);
        let mut object = self.emit_root(&root);
        self.finish_root(&mut object, &root);
        self.mirror(&mut object);
        self.reach_across(&mut object);
        self.drop_unused_loader_ids(&mut object);
        self.report_unused_args();

        let mut doc = Document::new(object);
        doc.header = vec![format!(
            "Generated by Eldur from the Storybook component {}: {} renderings merged.",
            self.spec.name,
            self.n()
        )];
        for r in &self.renderings {
            for p in &r.document.pragmas {
                if !doc.pragmas.contains(p) {
                    doc.pragmas.push(p.clone());
                }
            }
            for i in &r.document.imports {
                doc.import(i.clone());
            }
        }
        if self.had_components {
            doc.import(Import::module("QtQuick"));
            // A shape's Component reads the root's args and the ids around it.
            let bound = "ComponentBehavior: Bound".to_owned();
            if !doc.pragmas.contains(&bound) {
                doc.pragmas.push(bound);
            }
        }
        doc
    }

    // ---- alignment ----

    fn align_roots(&mut self) -> Root<'a> {
        let n = self.n();
        let mut groups: Vec<(String, Proto<'a>)> = Vec::new();
        for r in 0..n {
            let obj = &self.renderings[r].document.root;
            let at = match groups.iter().position(|(t, _)| *t == obj.type_name) {
                Some(at) => at,
                None => {
                    groups.push((
                        obj.type_name.clone(),
                        Proto {
                            objs: vec![None; n],
                            paths: vec![None; n],
                            comments: Vec::new(),
                        },
                    ));
                    groups.len() - 1
                }
            };
            groups[at].1.objs[r] = Some(obj);
            groups[at].1.paths[r] = Some(Vec::new());
        }
        let name = self.spec.name.clone();
        if groups.len() == 1 {
            let (_, proto) = groups.pop().expect("one group");
            return Root::One(self.build(proto, &name));
        }
        let types: Vec<String> = groups.iter().map(|(t, _)| t.clone()).collect();
        self.diag(
            Severity::Warning,
            name.clone(),
            format!(
                "is {} depending on its args, which cannot be aligned; each is a Component and a \
                 Loader picks one",
                one_of(&types.iter().map(String::as_str).collect::<Vec<_>>())
            ),
        );
        let shapes = groups
            .into_iter()
            .map(|(t, p)| self.build(p, &format!("{name}.{t}")))
            .collect();
        Root::Shapes(shapes)
    }

    fn build(&mut self, proto: Proto<'a>, path: &str) -> Node<'a> {
        let n = self.n();
        let present: Vec<usize> = (0..n).filter(|r| proto.objs[*r].is_some()).collect();
        let rep = proto.objs[present[0]].expect("present");
        let provs: Vec<Option<String>> = (0..n)
            .map(|r| {
                let p = proto.paths[r].as_ref()?;
                self.renderings[r]
                    .provenance
                    .iter()
                    .find(|(q, _)| q == p)
                    .map(|(_, id)| id.clone())
            })
            .collect();
        let mut slots: Vec<PSlot<'a>> = Vec::new();
        for (k, &r) in present.iter().enumerate() {
            let obj = proto.objs[r].expect("present");
            let entries = child_entries(obj, proto.paths[r].as_ref());
            if k == 0 {
                slots = entries
                    .into_iter()
                    .map(|e| PSlot::One(Self::proto_from(e, r, n)))
                    .collect();
            } else {
                slots = Self::align_into(slots, entries, r, n);
            }
        }
        let index = self.next_index;
        self.next_index += 1;
        let mut children = Vec::new();
        for slot in slots {
            children.push(match slot {
                PSlot::One(p) => {
                    let child_path = Self::child_path(path, &p);
                    Slot::One(self.build(p, &child_path))
                }
                PSlot::Shapes(ps) => Slot::Shapes(
                    ps.into_iter()
                        .map(|p| {
                            let child_path = Self::child_path(path, &p);
                            self.build(p, &child_path)
                        })
                        .collect(),
                ),
            });
        }
        // Inline objects: a property whose value is an object in every
        // rendering that sets it, with shapes when its type changes.
        let mut values = Vec::new();
        let mut names: Vec<String> = Vec::new();
        for &r in &present {
            for m in &proto.objs[r].expect("present").members {
                if let Member::Property {
                    name,
                    value: Value::Object(_),
                } = m
                    && !names.contains(name)
                {
                    names.push(name.clone());
                }
            }
        }
        for name in names {
            let mut objs: Vec<Option<&'a Object>> = vec![None; n];
            let mut types = BTreeSet::new();
            let mut plain = false;
            for &r in &present {
                match proto.objs[r].expect("present").get(&name) {
                    Some(Value::Object(o)) => {
                        types.insert(o.type_name.clone());
                        objs[r] = Some(o);
                    }
                    Some(_) => plain = true,
                    None => {}
                }
            }
            if plain {
                continue;
            }
            let sub_path = format!("{path}.{name}");
            let slot = if types.len() == 1 {
                let sub = Proto {
                    objs,
                    paths: vec![None; n],
                    comments: Vec::new(),
                };
                Slot::One(self.build(sub, &sub_path))
            } else {
                let mut shapes = Vec::new();
                for t in types {
                    let sub = Proto {
                        objs: objs
                            .iter()
                            .map(|o| o.filter(|o| o.type_name == t))
                            .collect(),
                        paths: vec![None; n],
                        comments: Vec::new(),
                    };
                    shapes.push(self.build(sub, &sub_path));
                }
                // The base's shape first, as children's shapes are.
                shapes.sort_by_key(|s| s.objs.iter().position(Option::is_some));
                Slot::Shapes(shapes)
            };
            values.push((name, slot));
        }
        Node {
            index,
            type_name: rep.type_name.clone(),
            objs: proto.objs,
            provs,
            comments: proto.comments,
            path: path.to_owned(),
            children,
            values,
            id: None,
        }
    }

    fn child_path(parent: &str, p: &Proto<'_>) -> String {
        let obj = p
            .objs
            .iter()
            .flatten()
            .next()
            .expect("a proto has an object");
        format!(
            "{parent}.{}",
            obj.id.clone().unwrap_or_else(|| obj.type_name.clone())
        )
    }

    fn proto_from(e: Entry<'a>, r: usize, n: usize) -> Proto<'a> {
        let mut objs = vec![None; n];
        let mut paths = vec![None; n];
        objs[r] = Some(e.obj);
        paths[r] = e.path;
        Proto {
            objs,
            paths,
            comments: e.comments,
        }
    }

    fn attach(p: &mut Proto<'a>, e: Entry<'a>, r: usize) {
        p.objs[r] = Some(e.obj);
        p.paths[r] = e.path;
    }

    fn slot_match(slot: &PSlot<'_>, key: &Key) -> bool {
        match slot {
            PSlot::One(p) => proto_key(p) == *key,
            PSlot::Shapes(ps) => ps.iter().any(|p| proto_key(p) == *key),
        }
    }

    /// The tag and first class the slot's element was made from.
    fn slot_element(slot: &PSlot<'_>) -> (Option<String>, Option<String>) {
        let p = match slot {
            PSlot::One(p) => p,
            PSlot::Shapes(ps) => &ps[0],
        };
        let (_, tag, class) = proto_key(p);
        (tag, class)
    }

    /// Adds one rendering's children to the union of the earlier ones.
    fn align_into(
        slots: Vec<PSlot<'a>>,
        entries: Vec<Entry<'a>>,
        r: usize,
        n: usize,
    ) -> Vec<PSlot<'a>> {
        let keys: Vec<Key> = entries.iter().map(|e| key_of(e.obj, &e.comments)).collect();
        let pairs = lcs(slots.len(), entries.len(), |i, j| {
            Self::slot_match(&slots[i], &keys[j])
        });
        let mut out = Vec::new();
        let mut slots: Vec<Option<PSlot<'a>>> = slots.into_iter().map(Some).collect();
        let mut entries: Vec<Option<Entry<'a>>> = entries.into_iter().map(Some).collect();
        let (mut si, mut ei) = (0, 0);
        let ends = pairs
            .iter()
            .copied()
            .chain(std::iter::once((slots.len(), entries.len())));
        for (pi, pj) in ends {
            let gap_slots: Vec<PSlot<'a>> = (si..pi).filter_map(|i| slots[i].take()).collect();
            let gap_entries: Vec<Entry<'a>> = (ei..pj).filter_map(|j| entries[j].take()).collect();
            Self::fill_gap(&mut out, gap_slots, gap_entries, r, n);
            if pi < slots.len() {
                let mut slot = slots[pi].take().expect("each slot once");
                let entry = entries[pj].take().expect("each entry once");
                let key = &keys[pj];
                match &mut slot {
                    PSlot::One(p) => Self::attach(p, entry, r),
                    PSlot::Shapes(ps) => {
                        let p = ps
                            .iter_mut()
                            .find(|p| proto_key(p) == *key)
                            .expect("matched a shape");
                        Self::attach(p, entry, r);
                    }
                }
                out.push(slot);
            }
            si = pi + 1;
            ei = pj + 1;
        }
        out
    }

    /// Children between two matched ones: one on each side made from the same
    /// tag, or with the same first class, is one element (a changed class,
    /// or a changed tag or QML type: shapes), when nothing else in the gap
    /// could be it; anything else is present in some renderings only. So an
    /// element that changes shape next to one that only some renderings
    /// have is still one element.
    fn fill_gap(
        out: &mut Vec<PSlot<'a>>,
        gap_slots: Vec<PSlot<'a>>,
        gap_entries: Vec<Entry<'a>>,
        r: usize,
        n: usize,
    ) {
        let slot_keys: Vec<_> = gap_slots.iter().map(Self::slot_element).collect();
        let entry_keys: Vec<_> = gap_entries
            .iter()
            .map(|e| {
                let (_, tag, class) = key_of(e.obj, &e.comments);
                (tag, class)
            })
            .collect();
        let same = |i: usize, j: usize| {
            let ((st, sc), (et, ec)) = (&slot_keys[i], &entry_keys[j]);
            st == et || (ec.is_some() && sc == ec)
        };
        let unique = |i: usize, j: usize| {
            same(i, j)
                && (0..gap_entries.len()).filter(|&k| same(i, k)).count() == 1
                && (0..gap_slots.len()).filter(|&k| same(k, j)).count() == 1
        };
        let pairs = lcs(gap_slots.len(), gap_entries.len(), unique);
        let mut slots: Vec<Option<PSlot<'a>>> = gap_slots.into_iter().map(Some).collect();
        let mut entries: Vec<Option<Entry<'a>>> = gap_entries.into_iter().map(Some).collect();
        let (mut si, mut ei) = (0, 0);
        let ends = pairs
            .iter()
            .copied()
            .chain(std::iter::once((slots.len(), entries.len())));
        for (pi, pj) in ends {
            out.extend((si..pi).filter_map(|i| slots[i].take()));
            out.extend(
                (ei..pj)
                    .filter_map(|j| entries[j].take())
                    .map(|e| PSlot::One(Self::proto_from(e, r, n))),
            );
            if pi < slots.len() {
                let mut slot = slots[pi].take().expect("each slot once");
                let entry = entries[pj].take().expect("each entry once");
                match &mut slot {
                    PSlot::One(p) if proto_key(p).0 == entry.obj.type_name => {
                        Self::attach(p, entry, r);
                    }
                    PSlot::One(_) => {
                        let PSlot::One(p) = slot else { unreachable!() };
                        slot = PSlot::Shapes(vec![p, Self::proto_from(entry, r, n)]);
                    }
                    PSlot::Shapes(ps) => {
                        match ps
                            .iter_mut()
                            .find(|p| proto_key(p).0 == entry.obj.type_name)
                        {
                            Some(p) => Self::attach(p, entry, r),
                            None => ps.push(Self::proto_from(entry, r, n)),
                        }
                    }
                }
                out.push(slot);
            }
            si = pi + 1;
            ei = pj + 1;
        }
    }

    // ---- ids ----

    fn assign_ids(&mut self, root: &mut Root<'a>) {
        match root {
            Root::One(node) => {
                // The root's id is what bindings read args through.
                let id = node
                    .objs
                    .iter()
                    .flatten()
                    .find_map(|o| o.id.clone())
                    .unwrap_or_else(|| "root".to_owned());
                self.root_id = id.clone();
                self.used_ids.insert(id.clone());
                for r in 0..self.n() {
                    if let Some(Some(old)) = node.objs[r].map(|o| o.id.clone()) {
                        self.renames[r].insert(old, id.clone());
                    }
                }
                node.id = Some(id);
                self.assign_below(node, true);
                self.assign_below(node, false);
            }
            Root::Shapes(shapes) => {
                self.used_ids.insert("root".to_owned());
                self.used_ids.insert("shapeLoader".to_owned());
                for shape in shapes.iter_mut() {
                    let base = names::lower_camel(&shape.type_name);
                    let id = self.unique(&format!("{base}Shape"));
                    for r in 0..self.n() {
                        if let Some(Some(old)) = shape.objs[r].map(|o| o.id.clone()) {
                            self.renames[r].insert(old, id.clone());
                        }
                    }
                    shape.id = Some(id);
                    let component = self.unique(&format!("{base}Component"));
                    self.shape_components.insert(shape.index, component);
                }
                for shape in shapes.iter_mut() {
                    self.assign_below(shape, true);
                }
                for shape in shapes.iter_mut() {
                    self.assign_below(shape, false);
                }
            }
        }
    }

    fn unique(&mut self, want: &str) -> String {
        let mut id = want.to_owned();
        let mut k = 2;
        while self.used_ids.contains(&id) || eldur_qml::is_reserved(&id) {
            id = format!("{want}{k}");
            k += 1;
        }
        self.used_ids.insert(id.clone());
        id
    }

    /// Ids for the objects under `node`: the base's first (`base_pass`), so
    /// they are kept as they are, then the others'.
    fn assign_below(&mut self, node: &mut Node<'a>, base_pass: bool) {
        self.assign_nested(node, base_pass);
        let slots = node
            .values
            .iter_mut()
            .map(|(_, s)| s)
            .chain(node.children.iter_mut());
        for slot in slots {
            match slot {
                Slot::One(child) => {
                    self.assign_one(child, base_pass);
                    self.assign_below(child, base_pass);
                }
                Slot::Shapes(shapes) => {
                    self.assign_shapes(shapes, base_pass);
                    for shape in shapes.iter_mut() {
                        self.assign_below(shape, base_pass);
                    }
                }
            }
        }
    }

    /// Ids of the objects a node's values hold whole (`transform:
    /// [Rotation { id: turn }]`, a `Behavior`'s animation): they are copied
    /// with the value, so two copies of one subtree would repeat them.
    fn assign_nested(&mut self, node: &Node<'a>, base_pass: bool) {
        let slots: BTreeSet<&str> = node.values.iter().map(|(n, _)| n.as_str()).collect();
        let renderings = if base_pass { 0..1 } else { 0..self.n() };
        for r in renderings {
            let Some(obj) = node.objs.get(r).copied().flatten() else {
                continue;
            };
            let mut ids = Vec::new();
            nested_ids(obj, &slots, &mut ids);
            for old in ids {
                if self.renames[r].contains_key(&old) {
                    continue;
                }
                let id = self.unique(&old);
                // The same object in the renderings that share this node.
                for k in 0..self.n() {
                    let Some(other) = node.objs.get(k).copied().flatten() else {
                        continue;
                    };
                    let mut theirs = Vec::new();
                    nested_ids(other, &slots, &mut theirs);
                    if theirs.contains(&old) && !self.renames[k].contains_key(&old) {
                        self.renames[k].insert(old.clone(), id.clone());
                    }
                }
            }
        }
    }

    fn assign_one(&mut self, child: &mut Node<'a>, base_pass: bool) {
        if child.id.is_some() {
            return;
        }
        let want = if base_pass {
            child.objs[0].and_then(|o| o.id.clone())
        } else {
            child.objs.iter().flatten().find_map(|o| o.id.clone())
        };
        if let Some(want) = want {
            let id = self.unique(&want);
            for r in 0..self.n() {
                if let Some(Some(old)) = child.objs[r].map(|o| o.id.clone()) {
                    self.renames[r].insert(old, id.clone());
                }
            }
            child.id = Some(id);
        }
    }

    /// The `Loader` of a slot with shapes takes the element's id, so what
    /// refers to the element from outside refers to the `Loader`; each shape
    /// gets an id of its own (`emailTextArea`), which what is inside it uses.
    fn assign_shapes(&mut self, shapes: &mut [Node<'a>], base_pass: bool) {
        let key = shapes[0].index;
        if !self.shape_components.contains_key(&key) {
            for shape in shapes.iter() {
                let base = names::lower_camel(&shape.type_name);
                let id = self.unique(&format!("{base}Component"));
                self.shape_components.insert(shape.index, id);
            }
        }
        if self.slot_loaders.contains_key(&key) {
            return;
        }
        let want = if base_pass {
            shapes
                .iter()
                .find_map(|s| s.objs[0].and_then(|o| o.id.clone()))
        } else {
            shapes
                .iter()
                .find_map(|s| s.objs.iter().flatten().find_map(|o| o.id.clone()))
        };
        let Some(want) = want else { return };
        let loader = self.unique(&want);
        self.slot_loaders.insert(key, loader.clone());
        for shape in shapes.iter_mut() {
            let id = self.unique(&format!("{loader}{}", shape.type_name));
            for r in 0..self.n() {
                if let Some(Some(old)) = shape.objs[r].map(|o| o.id.clone()) {
                    self.renames[r].insert(old, loader.clone());
                }
            }
            self.shape_scopes
                .insert(shape.index, (loader.clone(), id.clone()));
            shape.id = Some(id);
        }
    }

    // ---- names ----

    fn root_type(root: &Root<'_>) -> String {
        match root {
            Root::One(n) => n.type_name.clone(),
            Root::Shapes(_) => "Item".to_owned(),
        }
    }

    fn root_decls(root: &Root<'_>) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        if let Root::One(n) = root {
            for o in n.objs.iter().flatten() {
                for m in &o.members {
                    if let Member::PropertyDecl { name, .. } | Member::Signal { name, .. } = m {
                        out.insert(name.clone());
                    }
                }
            }
        }
        out
    }

    fn name_args(&mut self, root: &Root<'a>) {
        let root_type = Self::root_type(root);
        let declared = Self::root_decls(root);
        let mut taken: BTreeSet<String> = BTreeSet::new();
        for a in 0..self.args.len() {
            let is_string = self.args[a].kind == ArgKind::String;
            let arg = self.args[a].name.clone();
            let natural = names::natural_property(&arg, is_string);
            let clash = names::taken_on(&root_type, &natural)
                || declared.contains(&natural)
                || taken.contains(&natural);
            let name = if clash {
                let mut p = names::prefixed(&self.spec.name, &natural);
                while taken.contains(&p) || declared.contains(&p) {
                    p.push('_');
                }
                self.diag(
                    Severity::Info,
                    format!("{}.{arg}", self.spec.name),
                    format!("is the property {p}: {natural} is taken on the root ({root_type})"),
                );
                p
            } else {
                natural
            };
            taken.insert(name.clone());
            self.args[a].reference = format!("{}.{name}", self.root_id);
        }
    }

    fn prop_name(&self, a: usize) -> &str {
        self.args[a]
            .reference
            .split_once('.')
            .map_or("", |(_, n)| n)
    }

    // ---- signals ----

    /// Every merged object some rendering made from the element `node_id`:
    /// several when the element's QML type changes (shapes).
    fn find_nodes<'n>(root: &'n Root<'a>, node_id: &str) -> Vec<&'n Node<'a>> {
        fn walk<'n, 'a>(node: &'n Node<'a>, id: &str, out: &mut Vec<&'n Node<'a>>) {
            if node.provs.iter().any(|p| p.as_deref() == Some(id)) {
                out.push(node);
            }
            for slot in &node.children {
                match slot {
                    Slot::One(c) => walk(c, id, out),
                    Slot::Shapes(cs) => cs.iter().for_each(|c| walk(c, id, out)),
                }
            }
        }
        let mut out = Vec::new();
        match root {
            Root::One(n) => walk(n, node_id, &mut out),
            Root::Shapes(ns) => ns.iter().for_each(|n| walk(n, node_id, &mut out)),
        }
        out
    }

    /// Signal declarations for the root, in action order.
    fn plan_signals(&mut self, root: &Root<'a>) {
        let root_type = Self::root_type(root);
        let declared = Self::root_decls(root);
        let props: BTreeSet<String> = (0..self.args.len())
            .map(|a| self.prop_name(a).to_owned())
            .collect();
        let mut actions: Vec<(String, Option<(String, String)>)> = Vec::new();
        for a in &self.spec.actions {
            if !actions.iter().any(|(arg, _)| *arg == a.arg) {
                actions.push((a.arg.clone(), Some((a.event.clone(), a.node.clone()))));
            }
        }
        for (name, ty) in &self.spec.arg_types {
            if ty.kind == ArgKind::Action && !actions.iter().any(|(arg, _)| arg == name) {
                actions.push((name.clone(), None));
            }
        }
        let mut signals: Vec<String> = Vec::new();
        for (arg, probe) in actions {
            let natural = names::signal_name(&arg);
            let subject = format!("{}.{arg}", self.spec.name);
            let targets: Vec<usize> = probe
                .as_ref()
                .map(|(_, node)| Self::find_nodes(root, node))
                .unwrap_or_default()
                .iter()
                .map(|n| n.index)
                .collect();
            let on_root = matches!(root, Root::One(r) if targets == [r.index]);
            if on_root && names::has_signal(&root_type, &natural) {
                self.diag(
                    Severity::Info,
                    subject,
                    format!("is the root {root_type}'s own signal {natural}"),
                );
                self.arg_signals.push(ArgSignal {
                    arg,
                    signal: natural,
                });
                continue;
            }
            let clash = names::taken_on(&root_type, &natural)
                || declared.contains(&natural)
                || props.contains(&natural)
                || props.iter().any(|p| format!("{p}Changed") == natural)
                || signals.contains(&natural);
            let name = if clash {
                let p = names::prefixed(&self.spec.name, &natural);
                self.diag(
                    Severity::Info,
                    subject.clone(),
                    format!("is the signal {p}: {natural} is taken on the root ({root_type})"),
                );
                p
            } else {
                natural
            };
            signals.push(name.clone());
            self.arg_signals.push(ArgSignal {
                arg: arg.clone(),
                signal: name.clone(),
            });
            match probe {
                Some((event, _)) if !targets.is_empty() => {
                    for t in targets {
                        self.wiring
                            .entry(t)
                            .or_default()
                            .push((event.clone(), name.clone()));
                    }
                }
                Some((event, node)) => self.diag(
                    Severity::Warning,
                    subject,
                    format!(
                        "fired on {event} at {node}, which no merged object comes from; signal \
                         {name} is declared but not connected"
                    ),
                ),
                None => self.diag(
                    Severity::Warning,
                    subject,
                    format!("was never seen to fire; signal {name} is declared but not connected"),
                ),
            }
        }
        self.signals = signals;
    }

    // ---- emitting ----

    fn emit_root(&mut self, root: &Root<'a>) -> Object {
        match root {
            Root::One(node) => {
                let all = vec![true; self.n()];
                self.emit(node, &all)
            }
            Root::Shapes(shapes) => {
                let all = vec![true; self.n()];
                let mut item = Object::new("Item").with_id(self.root_id.clone());
                item.set("implicitWidth", Value::expr("shapeLoader.implicitWidth"));
                item.set("implicitHeight", Value::expr("shapeLoader.implicitHeight"));
                let mut loader = self.emit_shapes(shapes, &all, &self.spec.name.clone(), false);
                if let Some(given) = loader.id.take() {
                    self.given_loader_ids.remove(&given);
                    // What reads the given id reads `shapeLoader`.
                    replace_reference(&mut loader, &given, "shapeLoader");
                }
                loader.id = Some("shapeLoader".to_owned());
                loader.set("anchors.fill", Value::expr("parent"));
                item.push_child(loader);
                item
            }
        }
    }

    fn present(node: &Node<'_>) -> Vec<bool> {
        node.objs.iter().map(Option::is_some).collect()
    }

    /// `visible:` for an object present in `present` of the `parent`
    /// renderings, or `None` when it is in all of them.
    fn presence(&mut self, present: &[bool], parent: &[bool], path: &str) -> Option<String> {
        let values: Vec<(usize, Lit)> = (0..self.n())
            .filter(|r| parent[*r])
            .map(|r| (r, Lit::Bool(present[r])))
            .collect();
        match self.bind(&values, path) {
            Bound::Same(_) => None,
            Bound::Expr { js, .. } => Some(js),
        }
    }

    fn bind(&mut self, values: &[(usize, Lit)], path: &str) -> Bound {
        let binder = Binder {
            args: &self.args,
            variations: &self.variations,
        };
        let mut notes: Vec<Note> = Vec::new();
        let bound = binder.bind(values, &mut notes);
        for (severity, message) in notes {
            self.diag(severity, path, message);
        }
        if let Bound::Expr { args, .. } = &bound {
            self.used_args.extend(args.iter().copied());
            for (i, &a) in args.iter().enumerate() {
                for &b in &args[i + 1..] {
                    if !self.pair_sampled(a, b) {
                        self.conflict(a, b, path);
                    }
                }
            }
        }
        bound
    }

    /// Whether pair samples of `a` and `b` (`a` first in argTypes order)
    /// were merged, so their combination is known rather than guessed.
    fn pair_sampled(&self, a: usize, b: usize) -> bool {
        self.variations
            .iter()
            .flatten()
            .any(|v| v.arg == a && v.also.as_ref().is_some_and(|(x, _)| *x == b))
    }

    fn conflict(&mut self, a: usize, b: usize, path: &str) {
        let (an, bn) = (self.args[a].name.clone(), self.args[b].name.clone());
        self.diag(
            Severity::Warning,
            path,
            format!("depends on {an} and {bn}; their combination was not sampled, so {bn} decides"),
        );
        let pair = [an, bn];
        match self.requests.iter_mut().find(|r| r.args == pair) {
            Some(req) => {
                if !req.properties.iter().any(|p| p == path) {
                    req.properties.push(path.to_owned());
                }
            }
            None => self.requests.push(CaptureRequest {
                component: self.spec.name.clone(),
                args: pair,
                properties: vec![path.to_owned()],
            }),
        }
    }

    fn emit(&mut self, node: &Node<'a>, _parent: &[bool]) -> Object {
        let n = self.n();
        let present = Self::present(node);
        let mut obj = Object::new(node.type_name.clone());
        obj.id = node.id.clone();

        // An object value's emit runs inside this one's member loop.
        let outer_bindings = std::mem::take(&mut self.pending_bindings);
        // Member keys, in the first rendering's order, then any others'.
        let mut keys: Vec<MemberKey> = Vec::new();
        for o in node.objs.iter().flatten() {
            for m in &o.members {
                if let Some(k) = member_key(m)
                    && !keys.contains(&k)
                {
                    keys.push(k);
                }
            }
        }
        for key in keys {
            let mut found: Vec<(usize, Member)> = Vec::new();
            let mut missing: Vec<usize> = Vec::new();
            for r in 0..n {
                let Some(o) = node.objs[r] else { continue };
                match find_member(o, &key) {
                    Some(m) => found.push((r, self.rename_member(m, r))),
                    None => missing.push(r),
                }
            }
            if let Some(member) = self.merge_member(node, &key, found, &missing) {
                obj.members.push(member);
            }
        }
        let bindings = std::mem::replace(&mut self.pending_bindings, outer_bindings);

        // Children.
        let mut free_comments: Vec<String> = Vec::new();
        if let Some(rep) = node.objs.iter().flatten().next() {
            // Comments after the last child stay at the end.
            let mut trailing = Vec::new();
            for m in &rep.members {
                match m {
                    Member::Comment(c) => trailing.push(c.clone()),
                    Member::Child(_) => trailing.clear(),
                    _ => {}
                }
            }
            free_comments = trailing;
        }
        for slot in &node.children {
            match slot {
                Slot::One(child) => {
                    let mut c = self.emit(child, &present);
                    let child_present = Self::present(child);
                    if let Some(cond) = self.presence(&child_present, &present, &child.path) {
                        and_visible(&mut c, &cond);
                    }
                    for comment in &child.comments {
                        obj.members.push(Member::Comment(comment.clone()));
                    }
                    obj.members.push(Member::Child(c));
                }
                Slot::Shapes(shapes) => {
                    let path = format!("{}.{}", node.path, shapes[0].type_name);
                    let loader = self.emit_shapes(shapes, &present, &path, true);
                    for comment in &shapes[0].comments {
                        obj.members.push(Member::Comment(comment.clone()));
                    }
                    obj.members.push(Member::Child(loader));
                }
            }
        }
        for c in free_comments {
            obj.members.push(Member::Comment(c));
        }
        if !bindings.is_empty() {
            self.push_bindings(&mut obj, node, bindings);
        }
        if let Some(wires) = self.wiring.get(&node.index).cloned() {
            for (event, signal) in wires {
                self.wire(&mut obj, &node.path, &event, &signal);
            }
        }
        obj
    }

    fn rename_member(&self, m: &Member, r: usize) -> Member {
        let renamed = Self::rename_with(m, &self.renames[r]);
        if self.scope.is_empty() {
            return renamed;
        }
        let scope: BTreeMap<String, String> = self.scope.iter().cloned().collect();
        Self::rename_with(&renamed, &scope)
    }

    fn rename_with(m: &Member, renames: &BTreeMap<String, String>) -> Member {
        match m {
            Member::PropertyDecl {
                ty,
                name,
                value,
                readonly,
                required,
            } => Member::PropertyDecl {
                ty: ty.clone(),
                name: name.clone(),
                value: value.as_ref().map(|v| rename_value(v, renames)),
                readonly: *readonly,
                required: *required,
            },
            Member::Property { name, value } => Member::Property {
                name: name.clone(),
                value: rename_value(value, renames),
            },
            Member::Function { name, params, body } => Member::Function {
                name: name.clone(),
                params: params.clone(),
                body: body.iter().map(|l| rename_ids(l, renames)).collect(),
            },
            Member::Handler { name, params, body } => Member::Handler {
                name: name.clone(),
                params: params.clone(),
                body: body.iter().map(|l| rename_ids(l, renames)).collect(),
            },
            Member::Behavior {
                property,
                animation,
            } => Member::Behavior {
                property: property.clone(),
                animation: rename_object(animation, renames),
            },
            other => other.clone(),
        }
    }

    fn merge_member(
        &mut self,
        node: &Node<'a>,
        key: &MemberKey,
        found: Vec<(usize, Member)>,
        missing: &[usize],
    ) -> Option<Member> {
        let first = found.first()?.1.clone();
        match key {
            MemberKey::Prop(name) => {
                let path = format!("{}.{name}", node.path);
                if let Some((_, slot)) = node.values.iter().find(|(n, _)| n == name) {
                    let value = match slot {
                        Slot::One(sub) => {
                            let sub_present = Self::present(sub);
                            self.emit(sub, &sub_present)
                        }
                        Slot::Shapes(shapes) => {
                            let present = Self::present(node);
                            self.emit_shapes(shapes, &present, &path, true)
                        }
                    };
                    return Some(Member::Property {
                        name: name.clone(),
                        value: Value::Object(Box::new(value)),
                    });
                }
                let mut values: Vec<(usize, Value)> = found
                    .into_iter()
                    .filter_map(|(r, m)| match m {
                        Member::Property { value, .. } => Some((r, value)),
                        _ => None,
                    })
                    .collect();
                let set: Vec<bool> = (0..self.n())
                    .map(|r| values.iter().any(|(k, _)| *k == r))
                    .collect();
                if !self.fill_missing(&mut values, missing, &node.type_name, name) {
                    if names::is_item(&node.type_name) {
                        let present = Self::present(node);
                        if let Some(when) = self.presence(&set, &present, &path) {
                            let value = self.merge_values(&path, values);
                            self.pending_bindings.push((name.clone(), value, when));
                            return None;
                        }
                    }
                    self.partial_unknown(&path);
                }
                let value = self.merge_values(&path, values);
                Some(Member::Property {
                    name: name.clone(),
                    value,
                })
            }
            MemberKey::Decl(name) => {
                let path = format!("{}.{name}", node.path);
                let Member::PropertyDecl {
                    ty,
                    readonly,
                    required,
                    ..
                } = first
                else {
                    return Some(first);
                };
                let values: Vec<(usize, Value)> = found
                    .into_iter()
                    .filter_map(|(r, m)| match m {
                        Member::PropertyDecl { value: Some(v), .. } => Some((r, v)),
                        _ => None,
                    })
                    .collect();
                // Where a property is not declared, nothing reads it: the
                // renderings without it do not constrain its value.
                let value = if values.is_empty() {
                    None
                } else {
                    Some(self.merge_values(&path, values))
                };
                Some(Member::PropertyDecl {
                    ty,
                    name: name.clone(),
                    value,
                    readonly,
                    required,
                })
            }
            MemberKey::Signal(_) => Some(first),
            MemberKey::Function(name) | MemberKey::Handler(name) | MemberKey::Behavior(name) => {
                if found.iter().any(|(_, m)| *m != first) {
                    self.diag(
                        Severity::Warning,
                        format!("{}.{name}", node.path),
                        "differs between renderings and cannot be bound; the first rendering's \
                         is kept",
                    );
                }
                Some(first)
            }
        }
    }

    /// A property set in some renderings only takes its Qt default in the
    /// others where the merge knows it; whether it did (or had nothing to
    /// fill).
    fn fill_missing(
        &mut self,
        values: &mut Vec<(usize, Value)>,
        missing: &[usize],
        type_name: &str,
        name: &str,
    ) -> bool {
        if missing.is_empty() || values.is_empty() {
            return true;
        }
        let Some(default) = typed_default(type_name, name) else {
            return false;
        };
        for &r in missing {
            values.push((r, default.clone()));
        }
        values.sort_by_key(|(r, _)| *r);
        true
    }

    fn partial_unknown(&mut self, path: &str) {
        if self.reported_partial.insert(path.to_owned()) {
            self.diag(
                Severity::Warning,
                path,
                "is set in some renderings only and its default is not known; the \
                 renderings without it take the bound value",
            );
        }
    }

    /// A `Binding` child per property whose default only Qt knows. Inside a
    /// `Binding`, a bare name is the Binding's own or the component root's,
    /// so what the value read of the target's is read through its id, which
    /// the object is given when it has none.
    fn push_bindings(
        &mut self,
        obj: &mut Object,
        node: &Node<'a>,
        bindings: Vec<(String, Value, String)>,
    ) {
        let id = match &obj.id {
            Some(id) => id.clone(),
            None => {
                let id = self.unique(&format!("bound{}", node.type_name));
                obj.id = Some(id.clone());
                id
            }
        };
        let declared: BTreeSet<String> = node
            .objs
            .iter()
            .flatten()
            .flat_map(|o| o.members.iter())
            .filter_map(|m| match m {
                Member::PropertyDecl { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        let qualify = |js: &str| {
            map_names(js, |word, _| {
                (!self.used_ids.contains(word)
                    && (declared.contains(word) || names::has_property(&node.type_name, word)))
                .then(|| format!("{id}.{word}"))
            })
        };
        for (name, value, when) in bindings {
            let value = match value {
                Value::Expr(js) => Value::Expr(qualify(&js)),
                other => other,
            };
            obj.push_child(
                Object::new("Binding")
                    .prop("target", Value::expr(id.clone()))
                    .prop("property", Value::string(name))
                    .prop("value", value)
                    .prop("when", Value::expr(when)),
            );
        }
    }

    fn merge_values(&mut self, path: &str, values: Vec<(usize, Value)>) -> Value {
        let rep = values[0].1.clone();
        if values.iter().all(|(_, v)| *v == rep) {
            return rep;
        }
        let toks: Option<Vec<(usize, Vec<Token>)>> = values
            .iter()
            .map(|(r, v)| value_tokens(v).map(|t| (*r, t)))
            .collect();
        if let Some(toks) = toks
            && same_skeleton(&toks)
        {
            let len = toks[0].1.len();
            let mut parts: Vec<String> = Vec::new();
            let mut changed = false;
            for k in 0..len {
                match &toks[0].1[k] {
                    Token::Text(t) => parts.push(t.clone()),
                    Token::Lit(_) => {
                        let hole: Vec<(usize, Lit)> = toks
                            .iter()
                            .map(|(r, t)| match &t[k] {
                                Token::Lit(l) => (*r, l.clone()),
                                Token::Text(_) => unreachable!("same skeleton"),
                            })
                            .collect();
                        match self.bind(&hole, path) {
                            Bound::Same(l) => parts.push(l.to_js()),
                            Bound::Expr { js, .. } => {
                                changed = true;
                                parts.push(if len == 1 { js } else { paren(&js) });
                            }
                        }
                    }
                }
            }
            return if changed {
                Value::Expr(parts.concat())
            } else {
                rep
            };
        }
        let lits: Option<Vec<(usize, Lit)>> = values
            .iter()
            .map(|(r, v)| value_lit(v).map(|l| (*r, l)))
            .collect();
        match lits {
            Some(lits) => match self.bind(&lits, path) {
                Bound::Same(_) => rep,
                Bound::Expr { js, .. } => Value::Expr(js),
            },
            None => {
                self.diag(
                    Severity::Warning,
                    path,
                    "differs between renderings in a way that cannot be bound; the first \
                     rendering's value is kept",
                );
                rep
            }
        }
    }

    /// A `Loader` over one `Component` per shape. The Components are
    /// declared inside the Loader, so that a shape sees the ids around the
    /// slot (the control whose `contentItem` it is), as it did before it was
    /// a Component. Where the slot sits and how big it is (`Layout.*`,
    /// `anchors.*`, and with `move_size` its geometry) is the Loader's: the
    /// Loader is what sits in the parent now, and it sizes what it loads.
    fn emit_shapes(
        &mut self,
        shapes: &[Node<'a>],
        parent: &[bool],
        path: &str,
        move_size: bool,
    ) -> Object {
        let n = self.n();
        let mut loader = Object::new("Loader");
        loader.id = self.slot_loaders.get(&shapes[0].index).cloned();
        if loader.id.is_none() {
            // A shape's ids are reached through its Loader's (`reach_across`).
            let base = names::lower_camel(&shapes[0].type_name);
            let id = self.unique(&format!("{base}Loader"));
            self.given_loader_ids.insert(id.clone());
            loader.id = Some(id);
        }
        let mut emitted = Vec::new();
        let mut info = Vec::new();
        for shape in shapes {
            let present = Self::present(shape);
            let scoped = self.shape_scopes.get(&shape.index).cloned();
            if let Some(s) = &scoped {
                self.scope.push(s.clone());
            }
            let obj = self.emit(shape, &present);
            if scoped.is_some() {
                self.scope.pop();
            }
            let decls = obj
                .members
                .iter()
                .filter_map(|m| match m {
                    Member::PropertyDecl { ty, name, .. } => Some((name.clone(), ty.clone())),
                    _ => None,
                })
                .collect();
            if let Some(id) = &obj.id {
                info.push((id.clone(), obj.type_name.clone(), decls));
            }
            emitted.push((shape, obj));
        }
        if let Some(id) = &loader.id {
            self.loaders.push(LoaderInfo {
                id: id.clone(),
                shapes: info,
            });
        }
        self.had_components = true;
        let component_ids: Vec<String> = emitted
            .iter()
            .map(|(shape, _)| {
                self.shape_components
                    .get(&shape.index)
                    .cloned()
                    .unwrap_or_else(|| "shapeComponent".to_owned())
            })
            .collect();
        let moved = self.place_loader(&mut loader, &mut emitted, &component_ids, move_size, path);
        let mut selector: Vec<(usize, Lit)> = Vec::new();
        let mut union = vec![false; n];
        let mut components = Vec::new();
        for ((shape, mut obj), component_id) in emitted.into_iter().zip(component_ids) {
            obj.members
                .retain(|m| !matches!(m, Member::Property { name, .. } if moved.contains(name)));
            // A shape that read its own `Layout.topMargin` (the converter's
            // carry does) reads the Loader's, which holds it now. Its own
            // `width` is still its own: the Loader gives it its size.
            if let Some(id) = &loader.id {
                for name in moved.iter().filter(|m| m.starts_with("Layout.")) {
                    replace_own_reference(&mut obj, name, &format!("{id}.{name}"));
                }
            }
            for (r, seen) in union.iter_mut().enumerate() {
                if shape.objs[r].is_some() {
                    *seen = true;
                    selector.push((r, Lit::Js(component_id.clone())));
                }
            }
            let mut component = Object::new("Component").with_id(component_id);
            component.push_child(obj);
            components.push(component);
        }
        selector.sort_by_key(|(r, _)| *r);
        let source = match self.bind(&selector, path) {
            Bound::Same(l) => l.to_js(),
            Bound::Expr { js, .. } => js,
        };
        loader.set("sourceComponent", Value::Expr(source));
        for c in components {
            loader.push_child(c);
        }
        if let Some(cond) = self.presence(&union, parent, path) {
            and_visible(&mut loader, &cond);
        }
        if parent.iter().filter(|p| **p).count() > 0 && shapes.len() > 1 && path != self.spec.name {
            let types: Vec<&str> = shapes.iter().map(|s| s.type_name.as_str()).collect();
            // The slot is named by its Loader's id, the element's, rather than
            // by whichever shape was seen first.
            // An id `emit_shapes` made up names nothing the reader knows.
            let own = loader
                .id
                .as_ref()
                .filter(|id| !self.given_loader_ids.contains(*id));
            let subject = match (own, path.rsplit_once('.')) {
                (Some(id), Some((parent, _))) => format!("{parent}.{id}"),
                _ => path.to_owned(),
            };
            self.diag(
                Severity::Warning,
                subject,
                format!(
                    "is {} depending on its args; each is a Component and a Loader picks one",
                    one_of(&types)
                ),
            );
        }
        loader
    }

    /// Moves where the shapes sit and how big they are onto the Loader, and
    /// gives the names moved. A property the shapes set alike is set as it
    /// is; one they set differently, or some of them only, asks which shape
    /// is loaded, a shape without it taking its default (for a size, its
    /// implicit one). A property that reads what only the shape has stays
    /// with the shape.
    fn place_loader(
        &mut self,
        loader: &mut Object,
        emitted: &mut [(&Node<'a>, Object)],
        component_ids: &[String],
        move_size: bool,
        path: &str,
    ) -> Vec<String> {
        let placed = |name: &str| {
            name.starts_with("Layout.")
                || name.starts_with("anchors.")
                || (move_size && matches!(name, "x" | "y" | "z" | "width" | "height"))
        };
        let mut names: Vec<String> = Vec::new();
        for (_, obj) in emitted.iter() {
            for m in &obj.members {
                if let Member::Property { name, .. } = m
                    && placed(name)
                    && !names.contains(name)
                {
                    names.push(name.clone());
                }
            }
        }
        let mut moved = Vec::new();
        for name in names {
            let values: Vec<Option<Value>> =
                emitted.iter().map(|(_, o)| o.get(&name).cloned()).collect();
            let present: Vec<&Value> = values.iter().flatten().collect();
            if !present.iter().all(|v| self.placeable(v)) {
                if matches!(name.as_str(), "width" | "height")
                    && present
                        .iter()
                        .any(|v| matches!(v, Value::Expr(e) if free_names(e).contains("parent")))
                {
                    self.diag(
                        Severity::Warning,
                        format!("{path}.{name}"),
                        "comes from the shape's parent, which inside a Loader is the Loader, \
                         but reads what only the shape has, so it stays with the shape and the \
                         Loader may have no size",
                    );
                }
                continue;
            }
            let first = present[0].clone();
            let value = if values.iter().all(|v| v.as_ref() == Some(&first)) {
                first
            } else {
                let per: Option<Vec<String>> = values
                    .iter()
                    .map(|v| match v {
                        Some(v) => Some(value_js(v)),
                        None => loader_default(&name),
                    })
                    .collect();
                match per {
                    Some(per) if per.iter().all(|js| *js == per[0]) => Value::Expr(per[0].clone()),
                    Some(per) => {
                        // The shapes that set it are asked for, those that
                        // take the default are what is left.
                        let mut order: Vec<usize> = (0..per.len()).collect();
                        order.sort_by_key(|&k| values[k].is_none());
                        let last = order[order.len() - 1];
                        let mut js = per[last].clone();
                        for &k in order[..order.len() - 1].iter().rev() {
                            let branch = |v: &str| {
                                if v.contains('?') {
                                    format!("({v})")
                                } else {
                                    v.to_owned()
                                }
                            };
                            js = format!(
                                "sourceComponent === {} ? {} : {}",
                                component_ids[k],
                                branch(&per[k]),
                                branch(&js)
                            );
                        }
                        Value::Expr(js)
                    }
                    None => {
                        self.diag(
                            Severity::Warning,
                            format!("{path}.{name}"),
                            "is set by some of the shapes only and its default is not known; \
                             the first shape's is kept for all",
                        );
                        first
                    }
                }
            };
            loader.set(&name, value);
            moved.push(name);
        }
        moved
    }

    /// Whether a shape's value means the same on its Loader: it reads only
    /// ids, `parent` (the Loader's is the shape's was) and sizes (the
    /// Loader's are its item's).
    fn placeable(&self, v: &Value) -> bool {
        match v {
            Value::Number(_) | Value::Bool(_) | Value::String(_) => true,
            Value::Expr(e) => free_names(e).iter().all(|name| {
                matches!(
                    name.as_str(),
                    "parent"
                        | "Math"
                        | "Number"
                        | "Qt"
                        | "Infinity"
                        | "NaN"
                        | "undefined"
                        | "null"
                        | "true"
                        | "false"
                        | "implicitWidth"
                        | "implicitHeight"
                        | "width"
                        | "height"
                ) || self.used_ids.contains(name)
            }),
            _ => false,
        }
    }

    /// An id is not seen outside the `Component` it is declared in, so a
    /// read of one from outside its shape goes through the shape's Loader:
    /// `mark.x` becomes `face.mark?.x`, `face` declares `property Item
    /// mark`, and the shape keeps it up to date with a `Binding`. Through
    /// nested Loaders each passes it up from the one inside it. The read is
    /// optional, as the shape is there only once loaded and only while it
    /// is the one loaded.
    fn reach_across(&mut self, root: &mut Object) {
        let ours: BTreeSet<String> = self.shape_components.values().cloned().collect();
        let mut ids: BTreeMap<String, Scoped> = BTreeMap::new();
        let mut loader_of: BTreeMap<String, String> = BTreeMap::new();
        index_scopes(root, &mut Vec::new(), &ours, &mut ids, &mut loader_of);
        let mut code = String::new();
        collect_code(root, &mut code);
        let mut needs: BTreeSet<(Vec<String>, String)> = BTreeSet::new();
        qualify_tree(root, &mut Vec::new(), &ours, &ids, &loader_of, &mut needs);
        let mut fed: BTreeSet<(String, String)> = BTreeSet::new();
        for (chain, id) in needs {
            let Some(scoped) = ids.get(&id) else { continue };
            let reads = member_reads(&code, &id);
            let ty = if names::is_known(&scoped.type_name)
                && reads
                    .iter()
                    .all(|m| names::has_property(&scoped.type_name, m))
            {
                scoped.type_name.clone()
            } else {
                "var".to_owned()
            };
            for (j, component) in chain.iter().enumerate() {
                if !fed.insert((component.clone(), id.clone())) {
                    continue;
                }
                let Some(loader_id) = loader_of.get(component).cloned() else {
                    continue;
                };
                let value = match chain.get(j + 1).and_then(|next| loader_of.get(next)) {
                    Some(inner) => format!("{inner}.{id}"),
                    None => id.clone(),
                };
                if let Some(loader) = find_by_id(root, &loader_id) {
                    loader.members.insert(
                        0,
                        Member::PropertyDecl {
                            ty: ty.clone(),
                            name: id.clone(),
                            value: None,
                            readonly: false,
                            required: false,
                        },
                    );
                }
                if let Some(shape) =
                    find_by_id(root, component).and_then(|c| c.children_mut().next())
                {
                    shape.push_child(
                        Object::new("Binding")
                            .prop("target", Value::expr(loader_id.clone()))
                            .prop("property", Value::string(id.clone()))
                            .prop("value", Value::expr(value)),
                    );
                }
            }
        }
    }

    /// The ids `emit_shapes` gave Loaders that nothing reads.
    fn drop_unused_loader_ids(&mut self, root: &mut Object) {
        let mut code = String::new();
        collect_code(root, &mut code);
        let read: BTreeSet<String> = code.lines().flat_map(free_names).collect();
        for id in std::mem::take(&mut self.given_loader_ids) {
            if !read.contains(&id)
                && let Some(loader) = find_by_id(root, &id)
            {
                loader.id = None;
            }
        }
    }

    /// What refers to a slot's element from outside refers to its `Loader`:
    /// a member the `Loader` does not have (`email.eldurCarry`) is declared
    /// on it and kept up to date by a `Binding` in each shape that has it,
    /// which `qmllint` can check where `email.item.eldurCarry` it cannot.
    fn mirror(&mut self, object: &mut Object) {
        let mut text = String::new();
        collect_code(object, &mut text);
        for info in std::mem::take(&mut self.loaders) {
            let members = member_reads(&text, &info.id);
            for m in members {
                // `email.Layout.topMargin` is an attached property, which the
                // Loader has as it is.
                if names::has_property("Loader", &m) || m.starts_with(char::is_uppercase) {
                    continue;
                }
                let types: BTreeSet<&String> = info
                    .shapes
                    .iter()
                    .filter_map(|(_, _, d)| d.get(&m))
                    .collect();
                let ty = match types.iter().next() {
                    Some(t) if types.len() == 1 => (*t).clone(),
                    _ => "var".to_owned(),
                };
                if let Some(loader) = find_by_id(object, &info.id) {
                    loader.members.insert(
                        0,
                        Member::PropertyDecl {
                            ty,
                            name: m.clone(),
                            value: None,
                            readonly: false,
                            required: false,
                        },
                    );
                }
                let mut fed = false;
                for (shape_id, type_name, decls) in &info.shapes {
                    if !decls.contains_key(&m) && !names::has_property(type_name, &m) {
                        continue;
                    }
                    if let Some(shape) = find_by_id(object, shape_id) {
                        let binding = Object::new("Binding")
                            .prop("target", Value::expr(info.id.clone()))
                            .prop("property", Value::string(m.clone()))
                            .prop("value", Value::expr(format!("{shape_id}.{m}")));
                        shape.push_child(binding);
                        fed = true;
                    }
                }
                if !fed {
                    self.diag(
                        Severity::Warning,
                        format!("{}.{m}", info.id),
                        "is read from outside its Loader, and no shape has it",
                    );
                }
            }
        }
    }

    /// Emits `signal` from the object's handler for `event`.
    fn wire(&mut self, obj: &mut Object, path: &str, event: &str, signal: &str) {
        let call = format!("{}.{signal}()", self.root_id);
        if let Some(handler) = handler_for(&obj.type_name, event) {
            add_handler(obj, &handler, &call);
            return;
        }
        if matches!(event, "click" | "pointerup" | "mouseup") {
            // An object with no click of its own gets one from a TapHandler;
            // the converter's own TapHandler, when it wrote one, is reused.
            let existing = obj.members.iter_mut().find_map(|m| match m {
                Member::Child(c) if c.type_name == "TapHandler" => Some(c),
                _ => None,
            });
            match existing {
                Some(tap) => add_handler(tap, "onTapped", &call),
                None => {
                    let mut tap = Object::new("TapHandler");
                    add_handler(&mut tap, "onTapped", &call);
                    obj.push_child(tap);
                }
            }
            return;
        }
        self.diag(
            Severity::Warning,
            path,
            format!(
                "has no handler for {event} as a {}; signal {signal} is declared but not \
                 connected",
                obj.type_name
            ),
        );
    }

    /// Argument declarations, signals, and `enabled` for `disabled`.
    fn finish_root(&mut self, object: &mut Object, root: &Root<'a>) {
        let root_type = Self::root_type(root);
        let mut decls: Vec<Member> = Vec::new();
        let mut native: Vec<(usize, String)> = Vec::new();
        for a in 0..self.args.len() {
            let name = self.prop_name(a).to_owned();
            let arg = &self.args[a];
            // A prefixed arg whose only effect on the root's own property of
            // the plain name is to be it (`text: root.buttonText`) is that
            // property.
            let natural = names::natural_property(&arg.name, arg.kind == ArgKind::String);
            if name != natural
                && matches!(object.get(&natural), Some(Value::Expr(e)) if *e == arg.reference)
                && names::has_property(&root_type, &natural)
            {
                native.push((a, natural));
                continue;
            }
            let (ty, value) = self.decl_type(a);
            decls.push(Member::PropertyDecl {
                ty,
                name,
                value: Some(value),
                readonly: false,
                required: false,
            });
        }
        for (a, natural) in native {
            let old = self.args[a].reference.clone();
            let new = format!("{}.{natural}", self.root_id);
            let base = lit_value(&self.args[a].base);
            object.set(&natural, base);
            replace_reference(object, &old, &new);
            self.diag(
                Severity::Info,
                format!("{}.{}", self.spec.name, self.args[a].name),
                format!("is the root {root_type}'s own {natural}"),
            );
            self.args[a].reference = new;
        }
        if let Some(&a) = self.arg_index.get("disabled")
            && self.args[a].kind == ArgKind::Boolean
            && names::is_control(&root_type)
        {
            object.set(
                "enabled",
                Value::Expr(format!("!{}", self.args[a].reference)),
            );
        }
        let signals: Vec<Member> = self
            .signals
            .iter()
            .map(|s| Member::Signal {
                name: s.clone(),
                params: Vec::new(),
            })
            .collect();
        let mut members = decls;
        members.extend(signals);
        members.append(&mut object.members);
        object.members = members;
        for (name, ty) in &self.spec.arg_types {
            if ty.kind == ArgKind::Unsupported {
                self.diag(
                    Severity::Info,
                    format!("{}.{name}", self.spec.name),
                    "is of a kind the capture does not explore (object, array, colour, date or \
                     node), so it is not exposed",
                );
            }
        }
    }

    fn decl_type(&self, a: usize) -> (String, Value) {
        let arg = &self.args[a];
        let value = lit_value(&arg.base);
        // `null`, an object or an array in the args story: a typed property
        // cannot hold it (`property string x: null` does not load).
        if matches!(value, Value::Expr(_)) {
            return ("var".to_owned(), value);
        }
        let ty = match arg.kind {
            ArgKind::Boolean => "bool",
            ArgKind::String => "string",
            ArgKind::Number => "real",
            _ => {
                let options = self
                    .spec
                    .arg_types
                    .iter()
                    .find(|(n, _)| *n == arg.name)
                    .and_then(|(_, t)| t.options.clone())
                    .unwrap_or_default();
                if options.iter().all(serde_json::Value::is_string) {
                    "string"
                } else if options.iter().all(serde_json::Value::is_number) {
                    "real"
                } else {
                    "var"
                }
            }
        };
        (ty.to_owned(), value)
    }

    fn report_unused_args(&mut self) {
        for a in 0..self.args.len() {
            if self.used_args.contains(&a) {
                continue;
            }
            let sampled = self
                .variations
                .iter()
                .flatten()
                .any(|v| v.arg == a || v.also.as_ref().is_some_and(|(x, _)| *x == a));
            let message = if sampled {
                "changes nothing in its samples; its property is declared and nothing reads it"
            } else {
                "was not sampled; its property is declared and nothing reads it"
            };
            let subject = format!("{}.{}", self.spec.name, self.args[a].name);
            self.diag(Severity::Info, subject, message);
        }
    }
}

fn lit_value(l: &Lit) -> Value {
    match l {
        Lit::Num(n) => Value::Number(*n),
        Lit::Str(s) => Value::String(s.clone()),
        Lit::Bool(b) => Value::Bool(*b),
        Lit::Js(s) => Value::Expr(s.clone()),
    }
}

/// What a Loader's property is where the shape loaded does not set it.
fn loader_default(name: &str) -> Option<String> {
    let js = match name {
        "width" => "implicitWidth",
        "height" => "implicitHeight",
        "anchors.fill"
        | "anchors.centerIn"
        | "anchors.left"
        | "anchors.right"
        | "anchors.top"
        | "anchors.bottom"
        | "anchors.horizontalCenter"
        | "anchors.verticalCenter"
        | "anchors.baseline" => "undefined",
        "Layout.preferredWidth"
        | "Layout.preferredHeight"
        | "Layout.horizontalStretchFactor"
        | "Layout.verticalStretchFactor" => "-1",
        "Layout.minimumWidth" | "Layout.minimumHeight" | "Layout.alignment" => "0",
        "Layout.maximumWidth" | "Layout.maximumHeight" => "Number.POSITIVE_INFINITY",
        "Layout.rowSpan" | "Layout.columnSpan" => "1",
        n => return known_default(n).map(|v| value_js(&v)),
    };
    Some(js.to_owned())
}

/// `face.mark?.visible` is `undefined` while the shape is not loaded, which
/// a `bool` property refuses with a warning: a read of a member whose
/// default is known falls back to it, `(face.mark?.visible ?? true)`. The
/// parentheses are needed: `??` may not be mixed with `&&` or `||`.
fn with_defaults(src: &str, prefixes: &BTreeSet<String>) -> String {
    let mut out = String::new();
    let mut rest = src;
    // The earliest read first, whichever id it is of.
    while let Some((at, prefix)) = prefixes
        .iter()
        .filter_map(|p| rest.find(p.as_str()).map(|at| (at, p)))
        .min()
    {
        let before = rest[..at].chars().next_back();
        let tail = &rest[at + prefix.len()..];
        let len = tail
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .unwrap_or(tail.len());
        let member = &tail[..len];
        let next = tail[len..].trim_start().chars().next();
        let plain = before.is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '.'))
            && !matches!(next, Some('(' | '.' | '[' | '?'));
        match member_default(member).filter(|_| plain && len > 0) {
            Some(default) => {
                out.push_str(&rest[..at]);
                out.push_str(&format!("({prefix}{member} ?? {default})"));
            }
            None => out.push_str(&rest[..at + prefix.len() + len]),
        }
        rest = &rest[at + prefix.len() + len..];
    }
    out.push_str(rest);
    out
}

/// A member's value on an object that is not there, where it is known.
fn member_default(name: &str) -> Option<String> {
    match name {
        "width" | "height" | "implicitWidth" | "implicitHeight" => Some("0".to_owned()),
        n => known_default(n).map(|v| value_js(&v)),
    }
}

/// Where an id is declared: inside which of the merge's Components,
/// outermost first.
struct Scoped {
    chain: Vec<String>,
    type_name: String,
}

/// The merge's own Components (`ours`) are a `Loader`'s children; others
/// (a converter's delegate) are left as they are.
fn our_component<'o>(c: &'o Object, ours: &BTreeSet<String>) -> Option<&'o str> {
    (c.type_name == "Component")
        .then_some(c.id.as_deref())
        .flatten()
        .filter(|id| ours.contains(*id))
}

fn index_scopes(
    obj: &Object,
    chain: &mut Vec<String>,
    ours: &BTreeSet<String>,
    ids: &mut BTreeMap<String, Scoped>,
    loader_of: &mut BTreeMap<String, String>,
) {
    if let Some(id) = &obj.id {
        ids.insert(
            id.clone(),
            Scoped {
                chain: chain.clone(),
                type_name: obj.type_name.clone(),
            },
        );
    }
    for m in &obj.members {
        match m {
            Member::Child(c) => match our_component(c, ours) {
                Some(cid) => {
                    if let Some(l) = &obj.id {
                        loader_of.insert(cid.to_owned(), l.clone());
                    }
                    ids.insert(
                        cid.to_owned(),
                        Scoped {
                            chain: chain.clone(),
                            type_name: "Component".to_owned(),
                        },
                    );
                    chain.push(cid.to_owned());
                    for inner in c.children() {
                        index_scopes(inner, chain, ours, ids, loader_of);
                    }
                    chain.pop();
                }
                None => index_scopes(c, chain, ours, ids, loader_of),
            },
            Member::Property {
                value: Value::Object(o),
                ..
            } => index_scopes(o, chain, ours, ids, loader_of),
            Member::Behavior { animation, .. } => {
                index_scopes(animation, chain, ours, ids, loader_of);
            }
            _ => {}
        }
    }
}

/// Rewrites, in the code of `obj` and below, each read of an id declared in
/// a Component the reader is not inside, and records what must be passed
/// up: the Components from the outermost the reader is outside of to the
/// id's own, and the id.
fn qualify_tree(
    obj: &mut Object,
    chain: &mut Vec<String>,
    ours: &BTreeSet<String>,
    ids: &BTreeMap<String, Scoped>,
    loader_of: &BTreeMap<String, String>,
    needs: &mut BTreeSet<(Vec<String>, String)>,
) {
    let mut fix = |src: &str, chain: &[String]| -> String {
        let mut optional_reads = BTreeSet::new();
        let out = map_names(src, |word, after| {
            let scoped = ids.get(word)?;
            let common = scoped
                .chain
                .iter()
                .zip(chain)
                .take_while(|(a, b)| a == b)
                .count();
            if common == scoped.chain.len() {
                return None;
            }
            let loader = loader_of.get(&scoped.chain[common])?;
            needs.insert((scoped.chain[common..].to_vec(), word.to_owned()));
            let optional = after.first() == Some(&'.') && !assigns_member(after);
            if optional {
                optional_reads.insert(format!("{loader}.{word}?."));
            }
            Some(format!(
                "{loader}.{word}{}",
                if optional { "?" } else { "" }
            ))
        });
        with_defaults(&out, &optional_reads)
    };
    fn fix_value(v: &mut Value, chain: &[String], fix: &mut impl FnMut(&str, &[String]) -> String) {
        match v {
            Value::Expr(e) => *e = fix(e, chain),
            Value::Block(lines) => {
                for l in lines {
                    *l = fix(l, chain);
                }
            }
            Value::List(items) => {
                for i in items {
                    fix_value(i, chain, fix);
                }
            }
            _ => {}
        }
    }
    for m in &mut obj.members {
        match m {
            Member::Property { value: v, .. } | Member::PropertyDecl { value: Some(v), .. } => {
                fix_value(v, chain, &mut fix);
            }
            Member::Function { body, .. } | Member::Handler { body, .. } => {
                for l in body {
                    *l = fix(l, chain);
                }
            }
            _ => {}
        }
    }
    for m in &mut obj.members {
        match m {
            Member::Child(c) => match our_component(c, ours).map(str::to_owned) {
                Some(cid) => {
                    chain.push(cid);
                    for inner in c.children_mut() {
                        qualify_tree(inner, chain, ours, ids, loader_of, needs);
                    }
                    chain.pop();
                }
                None => qualify_tree(c, chain, ours, ids, loader_of, needs),
            },
            Member::Property {
                value: Value::Object(o),
                ..
            } => qualify_tree(o, chain, ours, ids, loader_of, needs),
            Member::Behavior { animation, .. } => {
                qualify_tree(animation, chain, ours, ids, loader_of, needs);
            }
            _ => {}
        }
    }
}

/// The ids in `obj`'s values that are not slots of their own (`slots`):
/// objects in lists, a value object the merge keeps whole, a `Behavior`'s
/// animation, and everything inside them.
fn nested_ids(obj: &Object, slots: &BTreeSet<&str>, out: &mut Vec<String>) {
    fn all_ids(obj: &Object, out: &mut Vec<String>) {
        if let Some(id) = &obj.id {
            out.push(id.clone());
        }
        for m in &obj.members {
            match m {
                Member::Child(c) => all_ids(c, out),
                Member::Behavior { animation, .. } => all_ids(animation, out),
                Member::Property { value, .. }
                | Member::PropertyDecl {
                    value: Some(value), ..
                } => in_value(value, out),
                _ => {}
            }
        }
    }
    fn in_value(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::List(items) => items.iter().for_each(|i| in_value(i, out)),
            Value::Object(o) => all_ids(o, out),
            _ => {}
        }
    }
    for m in &obj.members {
        match m {
            Member::Behavior { animation, .. } => all_ids(animation, out),
            Member::Property { name, value } if !slots.contains(name.as_str()) => {
                in_value(value, out);
            }
            Member::PropertyDecl {
                value: Some(value), ..
            } => in_value(value, out),
            _ => {}
        }
    }
}

/// `Item or a Rectangle` → `an Item or a Rectangle`.
fn one_of(types: &[&str]) -> String {
    types
        .iter()
        .map(|t| {
            let article = if t.starts_with(['A', 'E', 'I', 'O', 'U']) {
                "an"
            } else {
                "a"
            };
            format!("{article} {t}")
        })
        .collect::<Vec<_>>()
        .join(" or ")
}

/// `visible: cond`, and-ed with a `visible` the object already has; on an
/// object that is no Item and so has no `visible` (a pointer handler,
/// `Connections`, `Shortcut`), `enabled` instead.
fn and_visible(obj: &mut Object, cond: &str) {
    let name = if obj.type_name.ends_with("Handler")
        || matches!(obj.type_name.as_str(), "Connections" | "Shortcut")
    {
        "enabled"
    } else {
        "visible"
    };
    let value = match obj.get(name) {
        None | Some(Value::Bool(true)) => Value::Expr(cond.to_owned()),
        Some(Value::Bool(false)) => Value::Bool(false),
        Some(v) => Value::Expr(format!("{} && {}", paren(cond), paren(&value_js(v)))),
    };
    obj.set(name, value);
}

/// The handler on a Qt type that fires for a DOM event, when it has one.
fn handler_for(type_name: &str, event: &str) -> Option<String> {
    let candidates: &[&str] = match event {
        "click" | "pointerup" | "mouseup" => &["clicked"],
        "change" => &[
            "toggled",
            "activated",
            "editingFinished",
            "moved",
            "valueModified",
        ],
        "input" => &["textEdited", "moved", "valueModified"],
        "dblclick" => &["doubleClicked"],
        _ => &[],
    };
    candidates
        .iter()
        .find(|s| names::has_signal(type_name, s))
        .map(|s| {
            let mut h = String::from("on");
            let mut chars = s.chars();
            if let Some(c) = chars.next() {
                h.extend(c.to_uppercase());
            }
            h.push_str(chars.as_str());
            h
        })
}

fn add_handler(obj: &mut Object, name: &str, call: &str) {
    for m in &mut obj.members {
        if let Member::Handler { name: n, body, .. } = m
            && n == name
        {
            body.push(call.to_owned());
            return;
        }
    }
    obj.members.push(Member::Handler {
        name: name.to_owned(),
        params: Vec::new(),
        body: vec![call.to_owned()],
    });
}

/// Replaces `old` (`root.buttonText`) with `new` in every expression, as a
/// whole reference.
fn replace_reference(obj: &mut Object, old: &str, new: &str) {
    replace_in(obj, old, new, true);
}

/// As [`replace_reference`], in the object's own members only: its
/// children's `Layout.*` are their own.
fn replace_own_reference(obj: &mut Object, old: &str, new: &str) {
    replace_in(obj, old, new, false);
}

fn replace_in(obj: &mut Object, old: &str, new: &str, deep: bool) {
    fn fix(s: &str, old: &str, new: &str) -> String {
        let mut out = String::new();
        let mut rest = s;
        while let Some(at) = rest.find(old) {
            let before_ok = !rest[..at]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.');
            let after = &rest[at + old.len()..];
            let after_ok = !after
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric() || c == '_');
            out.push_str(&rest[..at]);
            out.push_str(if before_ok && after_ok { new } else { old });
            rest = after;
        }
        out.push_str(rest);
        out
    }
    fn value(v: &mut Value, old: &str, new: &str) {
        match v {
            Value::Expr(e) => *e = fix(e, old, new),
            Value::Block(lines) => {
                for l in lines {
                    *l = fix(l, old, new);
                }
            }
            Value::List(items) => {
                for i in items {
                    value(i, old, new);
                }
            }
            Value::Object(o) => replace_reference(o, old, new),
            _ => {}
        }
    }
    for m in &mut obj.members {
        match m {
            Member::Property { value: v, .. } | Member::PropertyDecl { value: Some(v), .. } => {
                value(v, old, new);
            }
            Member::Function { body, .. } | Member::Handler { body, .. } => {
                for l in body {
                    *l = fix(l, old, new);
                }
            }
            Member::Child(c) if deep => replace_reference(c, old, new),
            Member::Behavior { animation, .. } => replace_reference(animation, old, new),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;

/// The text of every expression, handler and function in the tree.
fn collect_code(obj: &Object, out: &mut String) {
    fn value(v: &Value, out: &mut String) {
        match v {
            Value::Expr(e) => {
                out.push_str(e);
                out.push('\n');
            }
            Value::Block(lines) => {
                for l in lines {
                    out.push_str(l);
                    out.push('\n');
                }
            }
            Value::List(items) => items.iter().for_each(|i| value(i, out)),
            Value::Object(o) => collect_code(o, out),
            _ => {}
        }
    }
    for m in &obj.members {
        match m {
            Member::Property { value: v, .. } | Member::PropertyDecl { value: Some(v), .. } => {
                value(v, out);
            }
            Member::Function { body, .. } | Member::Handler { body, .. } => {
                for l in body {
                    out.push_str(l);
                    out.push('\n');
                }
            }
            Member::Child(c) => collect_code(c, out),
            Member::Behavior { animation, .. } => collect_code(animation, out),
            _ => {}
        }
    }
}

/// Members read as `id.member` (not called) in `code`, outside strings.
fn member_reads(code: &str, id: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for token in tokenize(code) {
        let Token::Text(text) = token else { continue };
        let mut rest = text.as_str();
        let mut before: Option<char> = None;
        while let Some(at) = rest.find(id) {
            let prev = rest[..at].chars().next_back().or(before);
            let after = &rest[at + id.len()..];
            let boundary =
                !prev.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.' || c == '$');
            if boundary && let Some(tail) = after.strip_prefix('.') {
                let name: String = tail
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                let called = tail[name.len()..].trim_start().starts_with('(');
                if !name.is_empty() && !called {
                    out.insert(name);
                }
            }
            before = rest[..at + id.len()].chars().next_back();
            rest = after;
        }
    }
    out
}

fn find_by_id<'o>(obj: &'o mut Object, id: &str) -> Option<&'o mut Object> {
    if obj.id.as_deref() == Some(id) {
        return Some(obj);
    }
    for m in &mut obj.members {
        let found = match m {
            Member::Child(c) => find_by_id(c, id),
            Member::Property {
                value: Value::Object(o),
                ..
            } => find_by_id(o, id),
            _ => None,
        };
        if found.is_some() {
            return found;
        }
    }
    None
}
