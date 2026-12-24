//! Joins a Battle's modules into the one CommonJS script that an event pins.
//!
//! Every module is parsed, relieved of its types and placed in one shared scope in evaluation
//! order. Top-level names get the number of their module, so an import is simply the name of what
//! it imports: bindings stay live, and functions of modules that import each other are hoisted as
//! they were.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    AssignmentTargetPropertyIdentifier, BindingIdentifier, BindingProperty, Declaration,
    ExportDefaultDeclarationKind, ExportSpecifier, IdentifierReference, ImportDeclaration,
    ImportDeclarationSpecifier, ImportExpression, ImportMeta, ObjectProperty, Program, Statement,
    StringLiteral, VariableDeclarationKind,
};
use oxc_ast_visit::{Visit, walk};
use oxc_codegen::{Codegen, CodegenOptions, CommentOptions, IndentChar};
use oxc_parser::Parser;
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::{GetSpan, SourceType, Span};
use oxc_transformer::{TransformOptions, Transformer};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_files::io_fault;

const CRYPTO: &str = "node:crypto";
const SDK: &str = "@tenkacloud/coordination-plugin-sdk";
const SDK_SOURCE: &str = include_str!("../../../../packages/coordination-plugin-sdk/src/index.ts");

/// The plugin of `entry` with everything it imports, all of it from below `root`.
pub fn bundle(root: &Path, entry: &Path) -> Result<String> {
    let root = fs::canonicalize(root).map_err(|error| io_fault(root, &error))?;
    let mut graph = Graph {
        root,
        modules: Vec::new(),
        known: HashMap::new(),
        order: Vec::new(),
    };
    let entry = Location::File(graph.file(entry)?);
    let entry = graph.add(entry)?;
    graph.link(entry)
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Location {
    File(PathBuf),
    Sdk,
    /// Supplied by the engine that runs the bundle.
    Crypto,
}

/// A top-level name of a module, or what `import *` binds.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Name {
    Local(String),
    Namespace,
}

/// The number of a module and one of its names.
type Binding = (usize, Name);

struct Import {
    request: usize,
    /// `None` for `import * as`.
    name: Option<String>,
}

enum Export {
    Local(String),
    From(Import),
}

/// An occurrence of a top-level name in the code of its module.
struct Use {
    span: Span,
    name: String,
    /// `{ name }`, which has to become `{ name: renamed }`.
    shorthand: bool,
}

/// One top-level statement that is left when imports and exports are gone.
struct Item {
    span: Span,
    declares: Vec<String>,
    uses: Vec<Use>,
    /// Nobody notices its absence when no other statement uses what it declares.
    removable: bool,
}

#[derive(Default)]
struct Module {
    label: String,
    code: String,
    requests: Vec<String>,
    /// The modules that `requests` name.
    targets: Vec<usize>,
    imports: HashMap<String, Import>,
    exports: BTreeMap<String, Export>,
    stars: Vec<usize>,
    items: Vec<Item>,
    /// Text between items' tokens that disappears or changes, such as `export`.
    edits: Vec<(Span, String)>,
}

struct Graph {
    root: PathBuf,
    modules: Vec<Module>,
    known: HashMap<Location, usize>,
    /// Modules in the order in which they are evaluated.
    order: Vec<usize>,
}

impl Graph {
    fn file(&self, path: &Path) -> Result<PathBuf> {
        let file = fs::canonicalize(path).map_err(|error| io_fault(path, &error))?;
        if !file.starts_with(&self.root) {
            fail!("Coordination module leaves its catalog: {}", path.display());
        }
        Ok(file)
    }

    fn resolve(&self, from: &Location, request: &str) -> Result<Location> {
        match (request, from) {
            (SDK, _) => Ok(Location::Sdk),
            (CRYPTO, _) => Ok(Location::Crypto),
            (_, Location::File(importer)) if request.starts_with('.') => {
                let path = importer.with_file_name("").join(request);
                let mut candidates = vec![path.clone()];
                for suffix in [".ts", ".mts", ".js", ".mjs"] {
                    let mut name = path.clone().into_os_string();
                    name.push(suffix);
                    candidates.push(name.into());
                }
                candidates.push(path.join("index.ts"));
                candidates.push(path.join("index.js"));
                if let Some(path) = candidates.iter().find(|path| path.is_file()) {
                    return self.file(path).map(Location::File);
                }
                fail!("Coordination module was not found: {}", path.display())
            }
            _ => fail!("Unsupported local coordination import: {request}"),
        }
    }

    /// Reads the module and everything it imports, unless it is known.
    fn add(&mut self, location: Location) -> Result<usize> {
        if let Some(index) = self.known.get(&location) {
            return Ok(*index);
        }
        let mut module = match &location {
            Location::Crypto => Module {
                label: CRYPTO.into(),
                ..Module::default()
            },
            Location::Sdk => scan(SDK, SDK_SOURCE, SourceType::ts())?,
            Location::File(path) => {
                let source = fs::read_to_string(path).map_err(|error| io_fault(path, &error))?;
                let label = path.strip_prefix(&self.root).unwrap_or(path);
                let Ok(kind) = SourceType::from_path(path) else {
                    fail!("Unsupported coordination module: {}", label.display())
                };
                scan(
                    &label.display().to_string(),
                    &source,
                    kind.with_module(true),
                )?
            }
        };
        let requests = std::mem::take(&mut module.requests);
        let index = self.modules.len();
        self.known.insert(location.clone(), index);
        self.modules.push(module);
        for request in requests {
            let target = self.resolve(&location, &request)?;
            let target = self.add(target)?;
            self.modules[index].targets.push(target);
        }
        self.order.push(index);
        Ok(index)
    }

    /// What `name` refers to inside `module`, or `None` for a name it does not import.
    fn imported(&self, module: usize, name: &str) -> Result<Option<Binding>> {
        let import = self.modules[module].imports.get(name);
        import.map(|import| self.target(module, import)).transpose()
    }

    fn target(&self, module: usize, import: &Import) -> Result<Binding> {
        let target = self.modules[module].targets[import.request];
        let Some(name) = &import.name else {
            return Ok((target, Name::Namespace));
        };
        match self.export(target, name, &mut HashSet::new())? {
            Some(binding) => Ok(binding),
            None => fail!(
                "Coordination module {} imports {name}, which {} does not export.",
                self.modules[module].label,
                self.modules[target].label
            ),
        }
    }

    fn export(
        &self,
        module: usize,
        name: &str,
        visited: &mut HashSet<usize>,
    ) -> Result<Option<Binding>> {
        let source = &self.modules[module];
        if source.label == CRYPTO {
            let name = Name::Local(name.to_owned());
            return Ok(Some((module, name)));
        }
        match source.exports.get(name) {
            Some(Export::Local(local)) => {
                let binding = self.imported(module, local)?;
                Ok(binding.or_else(|| Some((module, Name::Local(local.clone())))))
            }
            Some(Export::From(import)) => self.target(module, import).map(Some),
            None if name == "default" || !visited.insert(module) => Ok(None),
            None => {
                for star in &source.stars {
                    let found = self.export(source.targets[*star], name, visited)?;
                    if found.is_some() {
                        return Ok(found);
                    }
                }
                Ok(None)
            }
        }
    }

    fn exported_names(
        &self,
        module: usize,
        visited: &mut HashSet<usize>,
        names: &mut BTreeSet<String>,
    ) {
        if visited.insert(module) {
            let source = &self.modules[module];
            names.extend(source.exports.keys().cloned());
            for star in &source.stars {
                self.exported_names(source.targets[*star], visited, names);
            }
        }
    }

    fn binding(&self, module: usize, name: &str) -> Result<Binding> {
        let imported = self.imported(module, name)?;
        Ok(imported.unwrap_or_else(|| (module, Name::Local(name.to_owned()))))
    }

    /// What a namespace object offers.
    fn members(&self, module: usize) -> Result<Vec<(String, Binding)>> {
        let mut names = BTreeSet::new();
        self.exported_names(module, &mut HashSet::new(), &mut names);
        let mut members = Vec::new();
        for name in names {
            if let Some(binding) = self.export(module, &name, &mut HashSet::new())? {
                members.push((name, binding));
            }
        }
        Ok(members)
    }

    fn link(&self, entry: usize) -> Result<String> {
        let Some(default) = self.export(entry, "default", &mut HashSet::new())? else {
            fail!("Invalid coordination plugin.")
        };
        let reached = self.reach(default.clone())?;
        // No name of the sources may look like a numbered one.
        let mut separator = "$".to_owned();
        let numbered = |separator: &str| {
            let mut parts = self
                .modules
                .iter()
                .flat_map(|module| module.code.split(separator).skip(1));
            parts.any(|rest| rest.starts_with(|next: char| next.is_ascii_digit()))
        };
        while numbered(&separator) {
            separator.push('$');
        }
        let rename = |(module, name): &Binding| match name {
            Name::Local(name) => format!("{name}{separator}{module}"),
            Name::Namespace => format!("module{separator}{module}"),
        };
        let mut output = "\"use strict\";\n".to_owned();
        self.preamble(&reached, &rename, &mut output)?;
        for module in &self.order {
            self.print(*module, &reached, &rename, &mut output)?;
        }
        let _ = writeln!(output, "exports.default = {};", rename(&default));
        Ok(output)
    }

    /// Everything that a statement which must run can use.
    fn reach(&self, default: Binding) -> Result<Reached> {
        let mut reached = Reached::default();
        let mut waiting = vec![default];
        for (module, source) in self.modules.iter().enumerate() {
            for (index, item) in source.items.iter().enumerate() {
                if !item.removable {
                    self.enter(module, index, &mut reached, &mut waiting)?;
                }
            }
        }
        while let Some(binding) = waiting.pop() {
            if !reached.bindings.insert(binding.clone()) {
                continue;
            }
            let (module, name) = binding;
            match name {
                Name::Namespace if self.modules[module].label != CRYPTO => {
                    let members = self.members(module)?.into_iter();
                    waiting.extend(members.map(|(_, binding)| binding));
                }
                Name::Namespace => {}
                Name::Local(name) => {
                    let items = self.modules[module].items.iter().enumerate();
                    for (index, _) in items.filter(|(_, item)| item.declares.contains(&name)) {
                        self.enter(module, index, &mut reached, &mut waiting)?;
                    }
                }
            }
        }
        Ok(reached)
    }

    fn enter(
        &self,
        module: usize,
        index: usize,
        reached: &mut Reached,
        waiting: &mut Vec<Binding>,
    ) -> Result<()> {
        if reached.items.insert((module, index)) {
            for each in &self.modules[module].items[index].uses {
                waiting.push(self.binding(module, &each.name)?);
            }
        }
        Ok(())
    }

    /// What the engine supplies, and the objects that `import *` names.
    fn preamble(
        &self,
        reached: &Reached,
        rename: &dyn Fn(&Binding) -> String,
        output: &mut String,
    ) -> Result<()> {
        for binding in &reached.bindings {
            let (module, name) = binding;
            let external = self.modules[*module].label == CRYPTO;
            let renamed = rename(binding);
            match name {
                Name::Local(name) if external && name != "default" => {
                    let _ = writeln!(
                        output,
                        "const {{ {name}: {renamed} }} = require(\"{CRYPTO}\");"
                    );
                }
                _ if external => {
                    let _ = writeln!(output, "const {renamed} = require(\"{CRYPTO}\");");
                }
                Name::Local(_) => {}
                Name::Namespace => {
                    let _ = writeln!(output, "const {renamed} = {{\n\t__proto__: null,");
                    for (member, binding) in self.members(*module)? {
                        let target = rename(&binding);
                        let _ = writeln!(output, "\tget {member}() {{ return {target}; }},");
                    }
                    output.push_str("};\n");
                }
            }
        }
        Ok(())
    }

    fn print(
        &self,
        module: usize,
        reached: &Reached,
        rename: &dyn Fn(&Binding) -> String,
        output: &mut String,
    ) -> Result<()> {
        let source = &self.modules[module];
        let mut edits = Vec::new();
        for (index, item) in source.items.iter().enumerate() {
            if !reached.items.contains(&(module, index)) {
                continue;
            }
            for each in &item.uses {
                let renamed = rename(&self.binding(module, &each.name)?);
                let text = if each.shorthand {
                    format!("{}: {renamed}", each.name)
                } else {
                    renamed
                };
                edits.push((each.span, text));
            }
            let own = source
                .edits
                .iter()
                .filter(|(span, _)| item.span.contains_inclusive(*span));
            for (span, text) in own {
                let text = text.replace(DEFAULT, &rename(&(module, Name::Local("default".into()))));
                edits.push((*span, text));
            }
        }
        edits.sort_by_key(|(span, _)| (span.start, span.end));
        let mut edits = edits.into_iter().peekable();
        let mut titled = false;
        for (index, item) in source.items.iter().enumerate() {
            if !reached.items.contains(&(module, index)) {
                continue;
            }
            if !std::mem::replace(&mut titled, true) {
                let _ = writeln!(output, "// {}", source.label);
            }
            let mut at = item.span.start as usize;
            while let Some((span, text)) = edits.next_if(|(span, _)| span.end <= item.span.end) {
                output.push_str(&source.code[at..span.start as usize]);
                output.push_str(&text);
                at = span.end as usize;
            }
            output.push_str(&source.code[at..item.span.end as usize]);
            output.push('\n');
        }
        Ok(())
    }
}

#[derive(Default)]
struct Reached {
    bindings: BTreeSet<Binding>,
    items: HashSet<(usize, usize)>,
}

/// Stands for the module's own name of a default export that has none.
const DEFAULT: &str = "\0";

/// The module as JavaScript, and where its top-level names occur.
fn scan(label: &str, source: &str, kind: SourceType) -> Result<Module> {
    let allocator = Allocator::default();
    let code = javascript(&allocator, label, source, kind)?;
    let parsed = Parser::new(&allocator, &code, SourceType::mjs()).parse();
    if let Some(error) = parsed.diagnostics.iter().next() {
        fail!("Coordination module {label} is invalid: {error}");
    }
    let program = parsed.program;
    let analysis = SemanticBuilder::new().build(&program);
    let scoping = analysis.semantic.scoping();
    for name in ["require", "module", "exports", "__filename", "__dirname"] {
        if scoping
            .root_unresolved_references()
            .keys()
            .any(|known| *known == name)
        {
            fail!("Coordination module {label} uses {name}, which only CommonJS modules have.");
        }
    }
    let mut module = Module {
        label: label.to_owned(),
        code: code.clone(),
        ..Module::default()
    };
    for statement in &program.body {
        scan_statement(&mut module, scoping, statement)?;
    }
    Ok(module)
}

/// The source without types and comments. Syntax newer than the engine knows does not exist yet.
fn javascript(
    allocator: &Allocator,
    label: &str,
    source: &str,
    kind: SourceType,
) -> Result<String> {
    let source = allocator.alloc_str(source);
    let parsed = Parser::new(allocator, source, kind).parse();
    if let Some(error) = parsed.diagnostics.iter().next() {
        fail!("Coordination module {label} is invalid: {error}");
    }
    let mut program: Program<'_> = parsed.program;
    let scoping = SemanticBuilder::new().with_enum_eval(true).build(&program);
    let scoping = scoping.semantic.into_scoping();
    let options = TransformOptions::default();
    let transformed = Transformer::new(allocator, Path::new(label), &options)
        .build_with_scoping(scoping, &mut program);
    if let Some(error) = transformed.diagnostics.iter().next() {
        fail!("Coordination module {label} is invalid: {error}");
    }
    let options = CodegenOptions {
        comments: CommentOptions::disabled(),
        indent_char: IndentChar::Tab,
        ..CodegenOptions::default()
    };
    Ok(Codegen::new().with_options(options).build(&program).code)
}

impl Module {
    fn request(&mut self, source: &StringLiteral<'_>) -> usize {
        self.requests.push(source.value.display().to_string());
        self.requests.len() - 1
    }

    fn import(&mut self, declaration: &ImportDeclaration<'_>) {
        let request = self.request(&declaration.source);
        for specifier in declaration.specifiers.iter().flatten() {
            let (local, name) = match specifier {
                ImportDeclarationSpecifier::ImportSpecifier(named) => {
                    (&named.local, Some(named.imported.name().to_string()))
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(default) => {
                    (&default.local, Some("default".to_owned()))
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(all) => (&all.local, None),
            };
            let import = Import { request, name };
            self.imports.insert(local.name.to_string(), import);
        }
    }

    fn export_from(&mut self, source: &StringLiteral<'_>, specifiers: &[ExportSpecifier<'_>]) {
        let request = self.request(source);
        for specifier in specifiers {
            let import = Import {
                request,
                name: Some(specifier.local.name().to_string()),
            };
            let exported = specifier.exported.name().to_string();
            self.exports.insert(exported, Export::From(import));
        }
    }

    fn export_local(&mut self, exported: &str, local: &str) {
        let export = Export::Local(local.to_owned());
        self.exports.insert(exported.to_owned(), export);
    }
}

fn scan_statement(module: &mut Module, scoping: &Scoping, statement: &Statement<'_>) -> Result<()> {
    let span = statement.span();
    match statement {
        Statement::ImportDeclaration(declaration) => module.import(declaration),
        Statement::ExportFromDeclaration(declaration) => {
            module.export_from(&declaration.source, &declaration.specifiers);
        }
        Statement::ExportAllDeclaration(declaration) => {
            let request = module.request(&declaration.source);
            match &declaration.exported {
                None => module.stars.push(request),
                Some(exported) => {
                    let import = Import {
                        request,
                        name: None,
                    };
                    let exported = exported.name().to_string();
                    module.exports.insert(exported, Export::From(import));
                }
            }
        }
        Statement::ExportNamedDeclaration(declaration) => {
            for specifier in &declaration.specifiers {
                let (local, exported) = (specifier.local.name(), specifier.exported.name());
                module.export_local(&exported, &local);
            }
        }
        Statement::ExportDeclaration(declaration) => {
            let keyword = Span::new(span.start, declaration.declaration.span().start);
            module.edits.push((keyword, String::new()));
            let item = item(module, scoping, statement)?;
            for name in &item.declares {
                module.export_local(name, name);
            }
            module.items.push(item);
        }
        Statement::ExportDefaultDeclaration(declaration) => {
            let kind = &declaration.declaration;
            let keywords = Span::new(span.start, kind.span().start);
            let named = match kind {
                ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                    if function.id.is_none() {
                        let at = Span::empty(function.params.span.start);
                        module.edits.push((at, format!(" {DEFAULT}")));
                    }
                    module.edits.push((keywords, String::new()));
                    function.id.as_ref()
                }
                ExportDefaultDeclarationKind::ClassDeclaration(class) if class.id.is_some() => {
                    module.edits.push((keywords, String::new()));
                    class.id.as_ref()
                }
                _ => {
                    module.edits.push((keywords, format!("const {DEFAULT} = ")));
                    let end = Span::new(kind.span().end, span.end);
                    module.edits.push((end, ";".into()));
                    None
                }
            };
            let local = named
                .map_or("default", |name| name.name.as_str())
                .to_owned();
            let mut item = item(module, scoping, statement)?;
            if named.is_none() {
                item.declares.push(local.clone());
            }
            module.export_local("default", &local);
            module.items.push(item);
        }
        _ => {
            let item = item(module, scoping, statement)?;
            module.items.push(item);
        }
    }
    Ok(())
}

fn item(module: &Module, scoping: &Scoping, statement: &Statement<'_>) -> Result<Item> {
    let mut names = Names {
        scoping,
        shorthands: HashSet::new(),
        declares: Vec::new(),
        uses: Vec::new(),
        unsupported: None,
    };
    names.visit_statement(statement);
    if let Some(name) = names.unsupported {
        fail!(
            "Unsupported local coordination import: {name} in {}",
            module.label
        );
    }
    let declaration = match statement {
        Statement::ExportDeclaration(export) => Some(&export.declaration),
        _ => statement.as_declaration(),
    };
    Ok(Item {
        span: statement.span(),
        removable: declaration.is_some_and(removable),
        declares: names.declares,
        uses: names.uses,
    })
}

/// Declares names and does nothing else, whatever the names it mentions stand for.
fn removable(declaration: &Declaration<'_>) -> bool {
    match declaration {
        Declaration::FunctionDeclaration(_) => true,
        Declaration::VariableDeclaration(variables) => {
            variables.kind == VariableDeclarationKind::Const
                && variables.declarations.iter().all(|variable| {
                    let value = variable
                        .init
                        .as_ref()
                        .map(|value| value.without_parentheses());
                    variable.id.is_binding_identifier()
                        && value.is_some_and(|value| value.is_literal() || value.is_function())
                })
        }
        _ => false,
    }
}

/// Finds the top-level names in one statement.
struct Names<'s> {
    scoping: &'s Scoping,
    /// Where a property's key is also its value.
    shorthands: HashSet<u32>,
    declares: Vec<String>,
    uses: Vec<Use>,
    unsupported: Option<&'static str>,
}

impl Names<'_> {
    fn found(&mut self, span: Span, name: &str) {
        let shorthand = self.shorthands.contains(&span.start);
        self.uses.push(Use {
            span,
            name: name.to_owned(),
            shorthand,
        });
    }
}

impl<'a> Visit<'a> for Names<'_> {
    fn visit_binding_identifier(&mut self, it: &BindingIdentifier<'a>) {
        if self.scoping.symbol_scope_id(it.symbol_id()) == self.scoping.root_scope_id() {
            if !self.declares.iter().any(|name| name == it.name.as_str()) {
                self.declares.push(it.name.to_string());
            }
            self.found(it.span, &it.name);
        }
    }
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        let symbol = self.scoping.get_reference(it.reference_id()).symbol_id();
        let root = self.scoping.root_scope_id();
        if symbol.is_some_and(|symbol| self.scoping.symbol_scope_id(symbol) == root) {
            self.found(it.span, &it.name);
        }
    }
    fn visit_object_property(&mut self, it: &ObjectProperty<'a>) {
        if it.shorthand {
            self.shorthands.insert(it.span.start);
        }
        walk::walk_object_property(self, it);
    }
    fn visit_binding_property(&mut self, it: &BindingProperty<'a>) {
        if it.shorthand {
            self.shorthands.insert(it.span.start);
        }
        walk::walk_binding_property(self, it);
    }
    fn visit_assignment_target_property_identifier(
        &mut self,
        it: &AssignmentTargetPropertyIdentifier<'a>,
    ) {
        self.shorthands.insert(it.span.start);
        walk::walk_assignment_target_property_identifier(self, it);
    }
    fn visit_import_expression(&mut self, _: &ImportExpression<'a>) {
        self.unsupported = Some("import()");
    }
    fn visit_import_meta(&mut self, _: &ImportMeta) {
        self.unsupported = Some("import.meta");
    }
}
