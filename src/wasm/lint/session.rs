//! What one lint reads: the modules that the linted file imports, and what each exports.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{Declaration, ExportDefaultDeclarationKind, ModuleExportName, Statement},
};
use oxc_syntax::symbol::SymbolId;
use wasm_bindgen::prelude::*;

use super::{
    sources::{Source, Sources},
    syntax::{Module, Node},
    unit_tests::Shape,
    values::Value,
};

/// Reads the project: `resolve(from, specifier)` gives a file, `npm:<package>` for a `#`
/// import of a package, or nothing. `read(file)` gives a file's text.
pub(super) struct Project<'j> {
    pub resolve: &'j js_sys::Function,
    pub read: &'j js_sys::Function,
}

impl Project<'_> {
    fn resolve(&self, from: &str, specifier: &str) -> Option<String> {
        let this = JsValue::NULL;
        let found = self.resolve.call2(&this, &from.into(), &specifier.into());
        found.ok()?.as_string()
    }

    fn read(&self, file: &str) -> Option<String> {
        self.read
            .call1(&JsValue::NULL, &file.into())
            .ok()?
            .as_string()
    }
}

pub(super) enum Export<'a> {
    Variable(SymbolId),
    Node(Node<'a>),
    From { source: &'a str, name: &'a str },
    Namespace(&'a str),
}

pub(super) struct Exports<'a> {
    named: HashMap<&'a str, Export<'a>>,
    pub stars: Vec<&'a str>,
}

impl<'a> Exports<'a> {
    pub fn get(&self, name: &str) -> Option<&Export<'a>> {
        self.named.get(name)
    }
}

pub(super) struct Loaded<'a> {
    pub module: Rc<Module<'a>>,
    pub exports: Exports<'a>,
}

type Key<'a> = (&'a str, &'a str);

struct Question<'a> {
    key: Key<'a>,
    /// The first question in progress that the answer assumed to have no answer.
    assumes: usize,
}

struct Provisional<'a, T> {
    answer: Option<T>,
    root: usize,
    root_key: Key<'a>,
}

/// One answer for each export of each module. A question asked again while it is being
/// answered, through a cycle of modules, has no answer yet. Answers that used this are
/// kept only until the cycle's first question is answered, so the order of the questions
/// changes no answer.
pub(super) struct Memo<'a, T> {
    settled: HashMap<Key<'a>, Option<T>>,
    provisional: HashMap<Key<'a>, Provisional<'a, T>>,
    asking: Vec<Question<'a>>,
}

impl<T> Default for Memo<'_, T> {
    fn default() -> Self {
        Self {
            settled: HashMap::new(),
            provisional: HashMap::new(),
            asking: Vec::new(),
        }
    }
}

impl<'a, T: Clone> Memo<'a, T> {
    fn assume(&mut self, root: usize) {
        for question in self.asking.iter_mut().skip(root + 1) {
            question.assumes = question.assumes.min(root);
        }
    }

    fn known(&mut self, key: Key<'a>) -> Option<Option<T>> {
        if let Some(answer) = self.settled.get(&key) {
            return Some(answer.clone());
        }
        if let Some(kept) = self.provisional.get(&key)
            && self.asking.get(kept.root).map(|question| question.key) == Some(kept.root_key)
        {
            let (root, answer) = (kept.root, kept.answer.clone());
            self.assume(root);
            return Some(answer);
        }
        let cycle = self
            .asking
            .iter()
            .position(|question| question.key == key)?;
        self.assume(cycle);
        Some(None)
    }

    pub fn once(
        memo: &RefCell<Self>,
        key: Key<'a>,
        compute: impl FnOnce() -> Option<T>,
    ) -> Option<T> {
        if let Some(answer) = memo.borrow_mut().known(key) {
            return answer;
        }
        let index = memo.borrow().asking.len();
        memo.borrow_mut().asking.push(Question {
            key,
            assumes: index,
        });
        let answer = compute();
        let mut memo = memo.borrow_mut();
        let assumes = memo.asking.pop().map_or(index, |question| question.assumes);
        if assumes < index {
            let root_key = memo.asking[assumes].key;
            memo.provisional.insert(
                key,
                Provisional {
                    answer: answer.clone(),
                    root: assumes,
                    root_key,
                },
            );
        } else {
            memo.settled.insert(key, answer.clone());
        }
        answer
    }
}

pub(super) struct Session<'a> {
    allocator: &'a Allocator,
    project: Project<'a>,
    pub sources: Sources<'a>,
    resolved: RefCell<HashMap<Key<'a>, Option<&'a str>>>,
    modules: RefCell<HashMap<&'a str, Option<Rc<Loaded<'a>>>>>,
    pub values: RefCell<Memo<'a, Value<'a>>>,
    pub shapes: RefCell<Memo<'a, Shape<'a>>>,
}

impl<'a> Session<'a> {
    pub fn new(allocator: &'a Allocator, project: Project<'a>, sources: Sources<'a>) -> Self {
        Self {
            allocator,
            project,
            sources,
            resolved: RefCell::default(),
            modules: RefCell::default(),
            values: RefCell::default(),
            shapes: RefCell::default(),
        }
    }

    fn resolve(&self, from: &'a str, specifier: &'a str) -> Option<&'a str> {
        *self
            .resolved
            .borrow_mut()
            .entry((from, specifier))
            .or_insert_with(|| {
                let found = self.project.resolve(from, specifier)?;
                Some(self.allocator.alloc_str(&found))
            })
    }

    /// The project's own module that an import in `from` names. Production source is none.
    pub fn file(&self, from: &'a str, specifier: &'a str) -> Option<&'a str> {
        self.resolve(from, specifier)
            .filter(|found| !found.starts_with("npm:"))
    }

    /// The package that a `#` import in `from` names.
    pub fn package(&self, from: &'a str, specifier: &'a str) -> Option<&'a str> {
        if !specifier.starts_with('#') {
            return None;
        }
        self.resolve(from, specifier)?.strip_prefix("npm:")
    }

    pub fn classify(&self, specifier: &str) -> Source<'a> {
        if specifier.starts_with('.') {
            return Source::Unknown;
        }
        self.sources.classify(specifier)
    }

    /// A module of the project, or nothing when it cannot be read or parsed.
    pub fn load(&self, file: &'a str) -> Option<Rc<Loaded<'a>>> {
        if let Some(known) = self.modules.borrow().get(file) {
            return known.clone();
        }
        let loaded = self.project.read(file).and_then(|text| {
            let text = self.allocator.alloc_str(&text);
            let module = Module::parse(self.allocator, file, text).ok()?;
            let exports = exports(&module);
            Some(Rc::new(Loaded {
                module: Rc::new(module),
                exports,
            }))
        });
        self.modules.borrow_mut().insert(file, loaded.clone());
        loaded
    }
}

fn exported_name<'a>(name: &'a ModuleExportName<'a>) -> &'a str {
    name.name().as_str()
}

fn exports<'a>(module: &Module<'a>) -> Exports<'a> {
    let program = module.program;
    let root = AstKind::Program(program);
    let mut exports = Exports {
        named: HashMap::new(),
        stars: Vec::new(),
    };
    let named = &mut exports.named;
    let local = |name: &str| module.find(root, name).map(Export::Variable);
    for statement in &program.body {
        match statement {
            Statement::ExportDefaultDeclaration(at) => {
                let name = match &at.declaration {
                    ExportDefaultDeclarationKind::Identifier(id) => Some(id.name.as_str()),
                    ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                        function.id.as_ref().map(|id| id.name.as_str())
                    }
                    ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                        class.id.as_ref().map(|id| id.name.as_str())
                    }
                    _ => None,
                };
                let export = name
                    .and_then(local)
                    .unwrap_or_else(|| Export::Node(module.node(&at.declaration)));
                named.insert("default", export);
            }
            Statement::ExportAllDeclaration(at) => {
                let source = at.source.value.as_str().unwrap_or_default();
                match &at.exported {
                    Some(name) => {
                        named.insert(exported_name(name), Export::Namespace(source));
                    }
                    None => exports.stars.push(source),
                }
            }
            Statement::ExportDeclaration(at) => {
                for name in declared_names(&at.declaration) {
                    if let Some(export) = local(name) {
                        named.insert(name, export);
                    }
                }
            }
            Statement::ExportNamedDeclaration(at) => {
                for specifier in &at.specifiers {
                    if let Some(export) = local(exported_name(&specifier.local)) {
                        named.insert(exported_name(&specifier.exported), export);
                    }
                }
            }
            Statement::ExportFromDeclaration(at) => {
                for specifier in &at.specifiers {
                    named.insert(
                        exported_name(&specifier.exported),
                        Export::From {
                            source: at.source.value.as_str().unwrap_or_default(),
                            name: exported_name(&specifier.local),
                        },
                    );
                }
            }
            _ => {}
        }
    }
    exports
}

fn declared_names<'a>(declaration: &'a Declaration<'a>) -> Vec<&'a str> {
    match declaration {
        Declaration::VariableDeclaration(list) => list
            .declarations
            .iter()
            .flat_map(|at| at.id.get_binding_identifiers())
            .map(|id| id.name.as_str())
            .collect(),
        _ => declaration
            .id()
            .map(|id| id.name.as_str())
            .into_iter()
            .collect(),
    }
}
