//! Joins separately compiled kernels into one. Arguments are matched by component type, not by number.
//!
//! Each `#[per_atom]` function is compiled into a kernel of its own, which takes each argument as a buffer of one
//! value. Joining copies the functions into one module, points their arguments at shared variables, and writes WGSL
//! for the main function: it loads an atom's values, calls each function in turn (looping over lasers where needed),
//! and stores what they wrote.
use super::graph::Kind;
use super::register_plan;
use crate::record::{Condition, Key, Stage};
use naga::{
    valid::{Capabilities, GlobalUse, ValidationFlags, Validator},
    AddressSpace, Expression, GlobalVariable, Handle, Module, ResourceBinding, StorageAccess,
};
use std::{
    any::TypeId,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
};

fn parse(spv: &[u8]) -> Module {
    naga::front::spv::parse_u8_slice(spv, &Default::default()).unwrap()
}

/// Copies everything in `src` into `dst`. Both were compiled separately, so each has its own numbering of types,
/// constants, variables and functions. Types are merged by structure, which is what lets stages from different
/// crates agree on a column.
fn merge(dst: &mut Module, src: &Module) {
    use naga::{ArraySize, Statement, TypeInner};
    let sp = naga::Span::default();
    let mut ty = HashMap::new();
    for (h, t) in src.types.iter() {
        let mut t = t.clone();
        match &mut t.inner {
            TypeInner::Pointer { base, .. } => *base = ty[base],
            TypeInner::Array { base, size, .. } => {
                assert!(!matches!(size, ArraySize::Pending(_)));
                *base = ty[base]
            }
            TypeInner::BindingArray { base, .. } => *base = ty[base],
            TypeInner::Struct { members, .. } => {
                for m in members {
                    m.ty = ty[&m.ty];
                }
            }
            _ => {}
        }
        ty.insert(h, dst.types.insert(t, sp));
    }
    assert!(src.overrides.is_empty());
    // Constants and global expressions refer to each other, but only backwards.
    let mut expr = HashMap::new();
    let mut konst = HashMap::new();
    for (h, e) in src.global_expressions.iter() {
        let e = match e.clone() {
            Expression::ZeroValue(t) => Expression::ZeroValue(ty[&t]),
            Expression::Compose { ty: t, components } => Expression::Compose {
                ty: ty[&t],
                components: components.iter().map(|c| expr[c]).collect(),
            },
            Expression::Splat { size, value } => Expression::Splat {
                size,
                value: expr[&value],
            },
            Expression::Constant(c) => {
                let k = &src.constants[c];
                Expression::Constant(*konst.entry(c).or_insert_with(|| {
                    dst.constants.append(
                        naga::Constant {
                            name: None,
                            ty: ty[&k.ty],
                            init: expr[&k.init],
                        },
                        sp,
                    )
                }))
            }
            e @ Expression::Literal(_) => e,
            e => panic!("unexpected global expression {:?}", e),
        };
        expr.insert(h, dst.global_expressions.append(e, sp));
    }
    for (c, k) in src.constants.iter() {
        konst.entry(c).or_insert_with(|| {
            dst.constants.append(
                naga::Constant {
                    name: None,
                    ty: ty[&k.ty],
                    init: expr[&k.init],
                },
                sp,
            )
        });
    }
    let mut var = HashMap::new();
    for (h, g) in src.global_variables.iter() {
        let g = GlobalVariable {
            ty: ty[&g.ty],
            init: g.init.map(|i| expr[&i]),
            ..g.clone()
        };
        var.insert(h, dst.global_variables.append(g, sp));
    }
    let mut func: HashMap<Handle<naga::Function>, Handle<naga::Function>> = HashMap::new();
    fn calls(b: &mut naga::Block, func: &HashMap<Handle<naga::Function>, Handle<naga::Function>>) {
        for s in b.iter_mut() {
            match s {
                Statement::Call { function, .. } => *function = func[function],
                Statement::Block(b) => calls(b, func),
                Statement::If { accept, reject, .. } => {
                    calls(accept, func);
                    calls(reject, func)
                }
                Statement::Switch { cases, .. } => {
                    for c in cases {
                        calls(&mut c.body, func)
                    }
                }
                Statement::Loop {
                    body, continuing, ..
                } => {
                    calls(body, func);
                    calls(continuing, func)
                }
                _ => {}
            }
        }
    }
    let copy = |f: &naga::Function, func: &HashMap<_, _>| {
        let mut f = f.clone();
        for a in &mut f.arguments {
            a.ty = ty[&a.ty];
        }
        if let Some(r) = &mut f.result {
            r.ty = ty[&r.ty];
        }
        for (_, l) in f.local_variables.iter_mut() {
            l.ty = ty[&l.ty];
        }
        for (_, e) in f.expressions.iter_mut() {
            match e {
                Expression::Constant(c) => *c = konst[c],
                Expression::ZeroValue(t)
                | Expression::Compose { ty: t, .. }
                | Expression::AtomicResult { ty: t, .. } => *t = ty[t],
                Expression::GlobalVariable(g) => *g = var[g],
                Expression::CallResult(h) => *h = func[h],
                _ => {}
            }
        }
        calls(&mut f.body, func);
        f
    };
    for (h, f) in src.functions.iter() {
        let g = copy(f, &func);
        func.insert(h, dst.functions.append(g, sp));
    }
    for e in &src.entry_points {
        let g = copy(&e.function, &func);
        dst.entry_points.push(naga::EntryPoint {
            function: g,
            ..e.clone()
        });
    }
}

struct Entry {
    index: usize,
    name: String,
    args: BTreeMap<usize, (Handle<GlobalVariable>, bool, bool)>,
}
/// Every kernel there is, from all crates.
pub struct Library {
    module: Module,
    entries: Vec<Entry>,
}

/// One piece of data in a joined kernel. Other entities are told apart by group too: fields and lasers both have a `Position`.
pub type Data = (Key, Option<TypeId>);
pub fn data(s: &Stage, a: usize) -> Data {
    let k = s.args[a].key;
    (
        k,
        matches!(k, Key::Other(_)).then(|| s.over.as_ref().unwrap().group),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Buf {
    Data(Data),
    /// Number of entities in the group, then which functions run on each
    Runs(TypeId),
    /// Whether each atom is alive, and which components that only some atoms have it has
    Has,
    /// `AtomNumber` of each atom
    Number,
}
/// The bit of `Has` for an atom that exists
/// Words of presence bits per slot. Bit 0 is set if the slot holds an atom, and each other bit if the atom has a
/// certain component.
pub const HAS_WORDS: usize = 4;
pub struct Joined {
    pub wgsl: String,
    pub bufs: Vec<Buf>,
    pub written: Vec<Data>,
    /// Values of each atom that the kernel reads from memory
    pub loaded: Vec<Data>,
    /// Values of each atom, linked or not, that the kernel writes but does not store, as their register scope is
    /// [Kernel](super::graph::RegisterScope::Kernel)
    pub kernel_scoped: Vec<Data>,
}

/// The numbers inside a struct, in order, as paths from a variable of that type.
fn fields(text: &str, ty: &str) -> Vec<String> {
    let key = format!("struct {ty} {{");
    let Some(at) = text.find(&key) else {
        return vec![String::new()];
    };
    let body = &text[at + key.len()..][..text[at + key.len()..].find('}').unwrap()];
    body.lines()
        .filter_map(|l| l.trim().trim_end_matches(',').split_once(": "))
        .flat_map(|(n, t)| {
            let n = n.rsplit(' ').next().unwrap().to_string();
            fields(text, t).into_iter().map(move |f| format!(".{n}{f}"))
        })
        .collect()
}

/// What the joiner must know besides the functions themselves.
pub struct Context<'a> {
    /// The bit of each component that only some atoms have
    pub bits: &'a HashMap<TypeId, u32>,
    /// Linked values already written in this step, by an earlier kernel
    pub earlier: &'a HashSet<Data>,
    /// Values of atoms, linked or not, whose register scope at the end of the kernel is
    /// [Persisted](super::graph::RegisterScope::Persisted): something may read them later, so they are stored.
    pub persisted: &'a BTreeSet<Data>,
    /// The flag [RemovalRequested](crate::destructor::RemovalRequested), once something can raise it. Kernels skip
    /// atoms whose flag is raised.
    pub removal_requested: Option<Data>,
}

type Functions = HashMap<Handle<naga::Function>, Handle<naga::Function>>;
/// Points a function at other variables and helpers. Returns whether there was anything to change.
fn fix(
    f: &mut naga::Function,
    vars: &HashMap<Handle<GlobalVariable>, Handle<GlobalVariable>>,
    calls: &Functions,
) -> bool {
    let mut any = false;
    for (_, e) in f.expressions.iter_mut() {
        match e {
            Expression::GlobalVariable(h) => {
                if let Some(c) = vars.get(h) {
                    *h = *c;
                    any = true;
                }
            }
            Expression::CallResult(h) => {
                if let Some(c) = calls.get(h) {
                    *h = *c;
                    any = true;
                }
            }
            _ => {}
        }
    }
    fn walk(b: &mut naga::Block, calls: &Functions, any: &mut bool) {
        use naga::Statement::*;
        for s in b.iter_mut() {
            match s {
                Call { function, .. } => {
                    if let Some(c) = calls.get(function) {
                        *function = *c;
                        *any = true;
                    }
                }
                Block(b) => walk(b, calls, any),
                If { accept, reject, .. } => {
                    walk(accept, calls, any);
                    walk(reject, calls, any);
                }
                Loop {
                    body, continuing, ..
                } => {
                    walk(body, calls, any);
                    walk(continuing, calls, any);
                }
                Switch { cases, .. } => {
                    for c in cases {
                        walk(&mut c.body, calls, any)
                    }
                }
                _ => {}
            }
        }
    }
    walk(&mut f.body, calls, &mut any);
    any
}

impl Library {
    pub fn new(spv: &[Vec<u8>]) -> Self {
        let mut module = parse(&spv[0]);
        for s in &spv[1..] {
            merge(&mut module, &parse(s));
        }
        let info = Validator::new(ValidationFlags::all(), Capabilities::SHADER_INT64)
            .validate(&module)
            .unwrap();
        let entries = module
            .entry_points
            .iter()
            .enumerate()
            .map(|(index, e)| {
                let uses = info.get_entry_point(index);
                let args = module
                    .global_variables
                    .iter()
                    .filter(|(h, _)| !uses[*h].is_empty())
                    .filter_map(|(h, g)| {
                        g.binding.map(|b| {
                            (
                                b.binding as usize,
                                (
                                    h,
                                    uses[h].contains(GlobalUse::READ),
                                    uses[h].contains(GlobalUse::WRITE),
                                ),
                            )
                        })
                    })
                    .collect();
                Entry {
                    index,
                    name: format!("::{}", e.name),
                    args,
                }
            })
            .collect();
        Library { module, entries }
    }
    fn entry(&self, s: &Stage) -> &Entry {
        let end: String = format!("::{}", s.name)
            + &s.types.iter().map(|t| format!("::{t}")).collect::<String>()
            + "::kernel";
        self.entries.iter().find(|e| e.name.ends_with(&end)).unwrap_or_else(|| {
            let t = s.types.join(", ");
            panic!("`{}` has no GPU kernel{}. Add `{}_kernel!({t})` to a crate of kernels, or use the CPU backend",
                s.name, if t.is_empty() { String::new() } else { format!(" for `{t}`") }, s.name)
        })
    }
    pub fn check(&self, s: &Stage) {
        self.entry(s);
    }

    pub fn join(&self, stages: &[Stage], cx: &Context) -> Joined {
        let mut m = self.module.clone();
        let entries: Vec<&Entry> = stages.iter().map(|s| self.entry(s)).collect();
        // One variable for each piece of data, shared by all the functions. The compiler may use one variable for unrelated
        // arguments of different kernels, so the mapping belongs to a kernel.
        let mut vars: BTreeMap<Data, (usize, Handle<GlobalVariable>)> = BTreeMap::new();
        let mut remaps: HashMap<usize, HashMap<Handle<GlobalVariable>, Handle<GlobalVariable>>> =
            HashMap::new();
        for (s, e) in stages.iter().zip(&entries) {
            for (&a, (h, ..)) in &e.args {
                let n = vars.len();
                let d = data(s, a);
                let v = match vars.get(&d) {
                    Some(v) => v.1,
                    None => {
                        let mut g = m.global_variables[*h].clone();
                        g.name = Some(format!("data_{n}_v")); // keeps `append` from merging
                        let v = m.global_variables.append(g, Default::default());
                        vars.insert(d, (n, v));
                        v
                    }
                };
                assert!(
                    m.global_variables[v].ty == m.global_variables[*h].ty,
                    "kernels disagree on the layout of `{}`",
                    s.args[a].name
                );
                remaps.entry(e.index).or_default().insert(*h, v);
            }
        }
        let helpers: Vec<_> = m.functions.iter().map(|(h, f)| (h, f.clone())).collect();
        let name = |d: &Data| {
            format!(
                "{}{}_v",
                match d.0 {
                    Key::Atom(_) => 'a',
                    Key::Linked(_) => 'l',
                    Key::Other(_) => 'o',
                    Key::Resource(_) => 'r',
                    Key::Field(_) => 'f',
                    Key::Random => 'x',
                },
                vars[d].0
            )
        };
        let mut bufs = vec![];
        for (d, (_, h)) in &vars {
            let g = &mut m.global_variables[*h];
            g.name = Some(name(d));
            // Kernels read resources and fields straight from their buffers.
            if matches!(d.0, Key::Resource(_) | Key::Field(_)) {
                g.binding = Some(ResourceBinding {
                    group: 0,
                    binding: bufs.len() as u32,
                });
                g.space = AddressSpace::Storage {
                    access: StorageAccess::LOAD,
                };
                bufs.push(Buf::Data(*d));
            } else {
                g.space = AddressSpace::Private;
                g.binding = None;
            }
        }
        let mut calls = naga::Block::new();
        let mut done = HashSet::new();
        for e in &entries {
            if !done.insert(e.index) {
                continue;
            }
            // Copy the helpers that use arguments directly. They come before their callers.
            let mut copied = HashMap::new();
            for (h, f) in &helpers {
                let mut f = f.clone();
                if fix(&mut f, &remaps[&e.index], &copied) {
                    copied.insert(*h, m.functions.append(f, Default::default()));
                }
            }
            let mut f = m.entry_points[e.index].function.clone();
            fix(&mut f, &remaps[&e.index], &copied);
            f.name = Some(format!("stage_{}_f", e.index));
            let h = m.functions.append(f, Default::default());
            calls.push(
                naga::Statement::Call {
                    function: h,
                    arguments: vec![],
                    result: None,
                },
                Default::default(),
            );
        }
        let mut root = m.entry_points[0].clone();
        root.name = "root".into();
        root.function = naga::Function {
            name: Some("root".into()),
            body: calls,
            ..Default::default()
        };
        m.entry_points = vec![root];
        naga::compact::compact(&mut m, naga::compact::KeepUnused::No);
        let info = Validator::new(ValidationFlags::all(), Capabilities::SHADER_INT64)
            .validate(&m)
            .unwrap();
        let text =
            naga::back::wgsl::write_string(&m, &info, naga::back::wgsl::WriterFlags::empty())
                .unwrap();
        let mut wgsl = text[..text.rfind("@compute").unwrap()].to_string();
        let ty = |d: &Data| {
            let key = format!("var<private> {}: ", name(d));
            let at = text.find(&key).unwrap() + key.len();
            text[at..at + text[at..].find(';').unwrap()].to_string()
        };
        let mut bind = |b: Buf, name: String, access: &str, ty: String| {
            if bufs.contains(&b) {
                return;
            }
            wgsl.push_str(&format!(
                "@group(0) @binding({}) var<storage, {access}> {name}: {ty};\n",
                bufs.len()
            ));
            bufs.push(b);
        };

        // Which atoms a function applies to
        fn render(c: &Condition, bits: &HashMap<TypeId, u32>) -> String {
            let list = |v: &[Condition], op: &str, empty: &str| {
                if v.is_empty() {
                    empty.to_string()
                } else {
                    format!(
                        "({})",
                        v.iter()
                            .map(|c| render(c, bits))
                            .collect::<Vec<_>>()
                            .join(op)
                    )
                }
            };
            match c {
                // Components without a bit belong to every atom.
                Condition::Has(t) => match bits.get(t) {
                    Some(b) => format!(
                        "(((has_b[i * {HAS_WORDS}u + {}u] >> {}u) & 1u) != 0u)",
                        b / 32,
                        b % 32
                    ),
                    None => "true".into(),
                },
                Condition::Not(c) => format!("!{}", render(c, bits)),
                Condition::All(v) => list(v, " && ", "true"),
                Condition::Any(v) => list(v, " || ", "false"),
            }
        }
        let applies: Vec<Option<String>> = stages
            .iter()
            .map(|s| {
                let mut all: Vec<Condition> = s
                    .args
                    .iter()
                    .filter_map(|a| {
                        if let Key::Atom(t) = a.key {
                            Some(Condition::Has(t))
                        } else {
                            None
                        }
                    })
                    .collect();
                all.push(s.filter.clone());
                let mut used = vec![];
                all.iter().for_each(|c| c.components(&mut used));
                used.iter().any(|t| cx.bits.contains_key(t)).then(|| {
                    // Leave out what is true for all atoms.
                    let parts: BTreeSet<String> = all
                        .iter()
                        .map(|c| render(c, cx.bits))
                        .filter(|c| c != "true" && c != "(true)")
                        .collect();
                    parts.into_iter().collect::<Vec<_>>().join(" && ")
                })
            })
            .collect();
        let access = |i: usize| {
            entries[i]
                .args
                .iter()
                .map(move |(&a, (_, r, w))| (data(&stages[i], a), *r, *w))
        };
        let is = |d: &Data, f: fn(&Key) -> bool| f(&d.0);
        let (atom, linked, other) = (
            |k: &Key| matches!(k, Key::Atom(_)),
            |k: &Key| matches!(k, Key::Linked(_)),
            |k: &Key| matches!(k, Key::Other(_)),
        );

        // What must be loaded for each atom, and what must be stored
        let functions: Vec<_> = (0..stages.len())
            .map(|i| register_plan::FunctionUses {
                kind: match stages[i].clear {
                    true => Kind::ClearValues,
                    false => Kind::PerAtomGpu,
                },
                values: access(i)
                    .filter(|x| is(&x.0, atom))
                    .map(|(value, reads, writes)| register_plan::ValueUse {
                        value,
                        reads,
                        writes,
                    })
                    .collect(),
            })
            .collect();
        let register_plan::Plan {
            load,
            store,
            mut kernel_scoped,
        } = register_plan::plan(&functions, cx.persisted);
        let mut written: BTreeSet<Data> = store.keys().copied().collect();
        for d in load.union(&written) {
            bind(
                Buf::Data(*d),
                format!("buf_{}", name(d)),
                if written.contains(d) {
                    "read_write"
                } else {
                    "read"
                },
                format!("array<{}>", ty(d)),
            );
        }
        bind(Buf::Has, "has_b".into(), "read", "array<u32>".into());
        // If a function of this kernel uses the flag, it is already bound, as its struct of one number.
        let skip_removed = match cx.removal_requested {
            Some(d) => {
                let field = match load.contains(&d) || written.contains(&d) {
                    true => fields(&text, &ty(&d)).remove(0),
                    false => String::new(),
                };
                bind(
                    Buf::Data(d),
                    format!("buf_{}", name(&d)),
                    "read",
                    "array<u32>".into(),
                );
                format!("  if u32(buf_{}[i]{field}) != 0u {{ return; }}\n", name(&d))
            }
            None => String::new(),
        };
        let random = vars.keys().find(|d| d.0 == Key::Random);
        if random.is_some() {
            bind(Buf::Number, "number_b".into(), "read", "array<u32>".into());
        }
        if random.is_some() {
            bind(
                Buf::Data((Key::Random, None)),
                "random_b".into(),
                "read",
                "array<u32>".into(),
            );
        }

        let mut body = String::new();
        let mut arrays = BTreeMap::new();
        let mut known: HashSet<Data> = cx.earlier.clone();
        let mut in_array: HashSet<Data> = HashSet::new();
        let words = stages.len().div_ceil(32);
        let mut at = 0;
        while at < stages.len() {
            let call = |i: usize| {
                let mut c = format!("stage_{}_f();", entries[i].index);
                if let Some(d) = entries[i]
                    .args
                    .keys()
                    .map(|a| data(&stages[i], *a))
                    .find(|d| d.0 == Key::Random)
                {
                    // The fields of `RandomKey`: seed, stream, atom, step, lane, rounds
                    let lane = if stages[i].over.is_some() {
                        "j + 1u"
                    } else {
                        "0u"
                    };
                    let values = [
                        "random_b[0]".into(),
                        format!("{}u", stages[i].stream),
                        "number_b[i]".into(),
                        "random_b[1]".into(),
                        lane.into(),
                        "random_b[2]".into(),
                    ];
                    let set: String = fields(&text, &ty(&d))
                        .iter()
                        .zip(values)
                        .map(|(f, v): (_, String)| format!("{}{f} = {v}; ", name(&d)))
                        .collect();
                    c = set + &c;
                }
                c
            };
            let Some(over) = &stages[at].over else {
                body += &match &applies[at] {
                    Some(c) => format!("  if {c} {{ {} }}\n", call(at)),
                    None => format!("  {}\n", call(at)),
                };
                at += 1;
                continue;
            };
            // Neighbours share a loop over the same group, until one uses a value of the atom that another is still adding to.
            let (mut read, mut wrote) = (BTreeSet::new(), BTreeSet::new());
            let mut end = at;
            while end < stages.len()
                && stages[end]
                    .over
                    .as_ref()
                    .is_some_and(|o| o.group == over.group)
            {
                let (r, w): (BTreeSet<Data>, BTreeSet<Data>) = (
                    access(end)
                        .filter(|x| x.1 && is(&x.0, atom))
                        .map(|x| x.0)
                        .collect(),
                    access(end)
                        .filter(|x| x.2 && is(&x.0, atom))
                        .map(|x| x.0)
                        .collect(),
                );
                if !wrote.is_disjoint(&r) || !wrote.is_disjoint(&w) || !read.is_disjoint(&w) {
                    break;
                }
                read.extend(r);
                wrote.extend(w);
                end += 1;
            }
            let runs = format!(
                "runs_{}_b",
                stages
                    .iter()
                    .position(|s| s.over.as_ref().is_some_and(|o| o.group == over.group))
                    .unwrap()
            );
            bind(
                Buf::Runs(over.group),
                runs.clone(),
                "read",
                "array<u32>".into(),
            );
            body += &format!("  for (var j = 0u; j < {runs}[0]; j++) {{\n");
            let here: BTreeSet<(Data, bool)> = (at..end)
                .flat_map(|i| access(i).map(|(d, _, w)| (d, w)))
                .collect();
            let keys: BTreeSet<Data> = here.iter().map(|x| x.0).collect();
            for d in keys.iter().filter(|d| is(d, other)) {
                bind(
                    Buf::Data(*d),
                    format!("buf_{}", name(d)),
                    "read",
                    format!("array<{}>", ty(d)),
                );
                body += &format!("    {0} = buf_{0}[j];\n", name(d));
            }
            let limit = stages[at..end]
                .iter()
                .filter_map(|s| s.over.as_ref().unwrap().limit)
                .max();
            for d in keys.iter().filter(|d| is(d, linked)) {
                // A function may skip this laser, so nothing must be left over from the one before.
                body += &if in_array.contains(d) {
                    format!("    {0} = arr_{0}[j];\n", name(d))
                } else if known.contains(d) {
                    bind(
                        Buf::Data(*d),
                        format!("buf_{}", name(d)),
                        "read_write",
                        format!("array<{}>", ty(d)),
                    );
                    format!(
                        "    {0} = buf_{0}[i * {1}u + j];\n",
                        name(d),
                        limit.unwrap()
                    )
                } else {
                    format!("    {} = {}();\n", name(d), ty(d))
                };
            }
            for w in 0..words {
                body += &format!("    let run_{w}_w = {runs}[1u + j * {words}u + {w}u];\n");
            }
            for i in at..end {
                let on = format!("((run_{}_w >> {}u) & 1u) != 0u", i / 32, i % 32);
                body += &format!(
                    "    if {on}{} {{ {} }}\n",
                    applies[i]
                        .as_ref()
                        .map(|c| format!(" && {c}"))
                        .unwrap_or_default(),
                    call(i)
                );
            }
            for d in here.iter().filter(|x| x.1 && is(&x.0, linked)).map(|x| x.0) {
                if (end..stages.len()).any(|i| access(i).any(|x| x.0 == d)) {
                    arrays.insert(d, limit.unwrap());
                    in_array.insert(d);
                    body += &format!("    arr_{0}[j] = {0};\n", name(&d));
                }
                if cx.persisted.contains(&d) {
                    bind(
                        Buf::Data(d),
                        format!("buf_{}", name(&d)),
                        "read_write",
                        format!("array<{}>", ty(&d)),
                    );
                    body += &format!(
                        "    buf_{0}[i * {1}u + j] = {0};\n",
                        name(&d),
                        limit.unwrap()
                    );
                }
                if cx.persisted.contains(&d) {
                    written.insert(d);
                } else {
                    kernel_scoped.insert(d);
                }
                known.insert(d);
            }
            body += "  }\n";
            at = end;
        }
        for (d, n) in &arrays {
            wgsl += &format!("var<private> arr_{}: array<{}, {n}>;\n", name(d), ty(d));
        }
        let l: String = load
            .iter()
            .map(|d| format!("  {0} = buf_{0}[i];\n", name(d)))
            .collect();
        let s: String = store
            .iter()
            .map(|(d, guard)| {
                let set = format!("buf_{0}[i] = {0};", name(d));
                match guard.and_then(|g| applies[g].as_ref()) {
                    Some(c) => format!("  if {c} {{ {set} }}\n"),
                    None => format!("  {set}\n"),
                }
            })
            .collect();
        wgsl += &format!("\n@compute @workgroup_size(256)\nfn main(@builtin(global_invocation_id) id: vec3<u32>) {{\n  let i = id.x;\n  if i >= arrayLength(&has_b) / {HAS_WORDS}u {{ return; }}\n  if (has_b[i * {HAS_WORDS}u] & 1u) == 0u {{ return; }}\n{skip_removed}{l}{body}{s}}}\n");
        Joined {
            wgsl,
            bufs,
            loaded: load.into_iter().collect(),
            written: written.into_iter().collect(),
            kernel_scoped: kernel_scoped.into_iter().collect(),
        }
    }
}
