//! Keep only module facts and byte ranges. Resolve them after all approved files are parsed.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Module {
    pub references: Vec<Reference>,
    pub exports: BTreeMap<String, String>,
    pub forwards: BTreeMap<String, (String, String)>,
    pub calls: Vec<ImportedCall>,
    pub registrations: Vec<(String, String)>,
    pub runtime: Vec<(String, Range)>,
    pub aliases: Vec<String>,
    pub lazy: Vec<(String, String, Range)>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Reference {
    pub specifier: Option<String>,
    pub span: Range,
    pub kind: Kind,
    pub guards: Vec<Guard>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub enum Kind {
    Import,
    Dynamic,
    Require,
    Parcel,
    Turbo,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ImportedCall {
    pub owner: String,
    pub path: String,
    pub name: String,
    pub span: Range,
    pub guards: Vec<Guard>,
}

fn short(s: Option<&str>) -> Option<String> {
    s.filter(|s| !s.is_empty() && s.len() <= 512)
        .map(str::to_owned)
}

fn literal(expr: &Expression<'_>) -> Option<String> {
    match expr.get_inner_expression() {
        Expression::StringLiteral(s) => short(s.value.as_str()),
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
            short(t.quasis.first()?.value.cooked.as_ref()?.as_str())
        }
        _ => None,
    }
}

fn key(expr: &Expression<'_>) -> Option<String> {
    match expr {
        Expression::NumericLiteral(n) if n.value.fract() == 0. && n.value >= 0. => {
            Some(n.value.to_string())
        }
        _ => literal(expr),
    }
}

impl Module {
    fn source(&mut self, s: &StringLiteral<'_>) -> Option<String> {
        let specifier = short(s.value.as_str());
        self.references.push(Reference {
            specifier: specifier.clone(),
            span: [s.span.start, s.span.end],
            kind: Kind::Import,
            guards: vec![],
        });
        specifier
    }

    fn runtime_call(
        &mut self,
        call: &CallExpression<'_>,
        span: Range,
        loaders: &mut HashSet<SymbolId>,
        scope: &Scoping,
    ) {
        let Expression::StaticMemberExpression(m) = &call.callee else {
            return;
        };
        let Some(arg) = call.arguments.first().and_then(Argument::as_expression) else {
            return;
        };
        let name = m.property.name.as_str();
        if let Expression::Identifier(obj) = m.object.get_inner_expression() {
            let symbol = obj
                .reference_id
                .get()
                .and_then(|r| scope.get_reference(r).symbol_id());
            let obj = obj.name.as_str();
            if name == "e"
                && (obj == "__webpack_require__" || symbol.is_some_and(|id| loaders.contains(&id)))
                && let Some(id) = key(arg)
            {
                self.runtime.push((id, span));
            }
            if obj.starts_with("parcelRequire") && matches!(name, "load" | "loadBundle") {
                self.references.push(Reference {
                    specifier: literal(arg),
                    span,
                    kind: Kind::Parcel,
                    guards: vec![],
                });
            }
        }
        if name != "push" {
            return;
        }
        let global = match m.object.get_inner_expression() {
            Expression::AssignmentExpression(a) if a.operator.is_assign() => {
                let AssignmentTarget::StaticMemberExpression(v) = &a.left else {
                    return;
                };
                v
            }
            Expression::StaticMemberExpression(v) => v,
            _ => return,
        };
        let Expression::Identifier(host) = &global.object else {
            return;
        };
        if !matches!(host.name.as_str(), "self" | "window" | "globalThis") {
            return;
        }
        let group = global.property.name.as_str();
        let Expression::ArrayExpression(payload) = arg else {
            return;
        };
        if group.starts_with("webpackChunk")
            || group.starts_with("webpackJsonp")
            || group.starts_with("rspackChunk")
        {
            let Some(ArrayExpressionElement::ArrayExpression(ids)) = payload.elements.first()
            else {
                return;
            };
            // Webpack passes the runtime loader as argument three of a module factory.
            // Bind by semantic symbol, so an unrelated or shadowed x.e(42) is ignored.
            if let Some(ArrayExpressionElement::ObjectExpression(factories)) =
                payload.elements.get(1)
            {
                for factory in &factories.properties {
                    let params = match factory {
                        ObjectPropertyKind::ObjectProperty(p) => {
                            match p.value.get_inner_expression() {
                                Expression::ArrowFunctionExpression(f) => &f.params,
                                Expression::FunctionExpression(f) => &f.params,
                                _ => continue,
                            }
                        }
                        ObjectPropertyKind::MethodProperty(p) => &p.value.params,
                        _ => continue,
                    };
                    if let Some(sym) = params
                        .items
                        .get(2)
                        .and_then(|p| p.pattern.get_binding_identifier())
                        .and_then(|b| b.symbol_id.get())
                    {
                        loaders.insert(sym);
                    }
                }
            }
            for element in &ids.elements {
                if let Some(k) = element.as_expression().and_then(key) {
                    self.registrations.push((group.to_owned(), k));
                }
            }
        } else if group == "TURBOPACK" {
            if let Some(alias) = payload
                .elements
                .first()
                .and_then(ArrayExpressionElement::as_expression)
                .and_then(literal)
            {
                self.aliases.push(alias);
            }
            for entry in &payload.elements {
                let ArrayExpressionElement::ObjectExpression(o) = entry else {
                    continue;
                };
                for p in &o.properties {
                    let ObjectPropertyKind::ObjectProperty(p) = p else {
                        continue;
                    };
                    if !p.key.is_specific_static_name("otherChunks") {
                        continue;
                    }
                    let Expression::ArrayExpression(list) = &p.value else {
                        continue;
                    };
                    for item in &list.elements {
                        self.references.push(Reference {
                            specifier: item.as_expression().and_then(literal),
                            span: [item.span().start, item.span().end],
                            kind: Kind::Turbo,
                            guards: vec![],
                        });
                    }
                }
            }
        }
    }
}

pub(super) type Imports = HashMap<SymbolId, (String, Option<String>)>;

impl<'a> Facts<'_, 'a> {
    pub(super) fn module(
        &self,
        program: &Program<'a>,
        nodes: &HashMap<Range, String>,
    ) -> (Module, Imports) {
        let mut out = Module::default();
        let mut imports = Imports::new();
        let definition = |sym: SymbolId| {
            if self.scope.symbol_is_mutated(sym)
                || !self.scope.symbol_redeclarations(sym).is_empty()
            {
                return None;
            }
            self.declarations
                .get(&sym)
                .copied()
                .or_else(|| self.initializers.get(&sym).and_then(|v| self.target(v)))
                .and_then(|range| nodes.get(&range))
                .cloned()
        };
        for stmt in &program.body {
            match stmt {
                Statement::ImportDeclaration(d) => {
                    if d.import_kind.is_type() || d.specifiers.as_ref().is_some_and(|items| !items.is_empty() &&
                        items.iter().all(|s| matches!(s,ImportDeclarationSpecifier::ImportSpecifier(spec) if spec.import_kind.is_type()))) { continue; }
                    let Some(path) = out.source(&d.source) else {
                        continue;
                    };
                    for s in d.specifiers.iter().flatten() {
                        let (local, name) = match s {
                            ImportDeclarationSpecifier::ImportSpecifier(s) => {
                                if s.import_kind.is_type() {
                                    continue;
                                }
                                (&s.local, Some(s.imported.name().to_string()))
                            }
                            ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                                (&s.local, Some("default".into()))
                            }
                            ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                                (&s.local, None)
                            }
                        };
                        if let Some(sym) = local.symbol_id.get() {
                            imports.insert(sym, (path.clone(), name));
                        }
                    }
                }
                Statement::ExportFromDeclaration(d) => {
                    if d.export_kind.is_type()
                        || (!d.specifiers.is_empty()
                            && d.specifiers.iter().all(|s| s.export_kind.is_type()))
                    {
                        continue;
                    }
                    if let Some(path) = out.source(&d.source) {
                        for s in &d.specifiers {
                            if s.export_kind.is_type() {
                                continue;
                            }
                            out.forwards.insert(
                                s.exported.name().to_string(),
                                (path.clone(), s.local.name().to_string()),
                            );
                        }
                    }
                }
                Statement::ExportAllDeclaration(d) => {
                    if d.export_kind.is_type() {
                        continue;
                    }
                    out.source(&d.source);
                }
                Statement::ExportDeclaration(d) => {
                    let mut export = |b: &BindingIdentifier<'_>| {
                        if let Some(node) = b.symbol_id.get().and_then(definition) {
                            out.exports.insert(b.name.to_string(), node);
                        }
                    };
                    match &d.declaration {
                        Declaration::FunctionDeclaration(f) => {
                            if let Some(b) = &f.id {
                                export(b);
                            }
                        }
                        Declaration::VariableDeclaration(d) => {
                            for v in &d.declarations {
                                if let Some(b) = v.id.get_binding_identifier() {
                                    export(b);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                Statement::ExportNamedDeclaration(d) => {
                    for s in &d.specifiers {
                        if let ModuleExportName::IdentifierReference(r) = &s.local
                            && let Some(node) = self.binding(r).and_then(definition)
                        {
                            out.exports.insert(s.exported.name().to_string(), node);
                        }
                    }
                }
                Statement::ExportDefaultDeclaration(d) => {
                    let target = match &d.declaration {
                        ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                            Some(self.span(f.span))
                        }
                        expr => expr.as_expression().and_then(|e| self.target(e)),
                    };
                    if let Some(node) = target.and_then(|s| nodes.get(&s)) {
                        out.exports.insert("default".into(), node.clone());
                    }
                }
                _ => {}
            }
        }
        for (expr, guards) in &self.dynamic {
            out.references.push(Reference {
                specifier: literal(&expr.source),
                span: self.span(expr.span),
                kind: Kind::Dynamic,
                guards: guards.clone(),
            });
        }
        let mut loaders = HashSet::new();
        for site in &self.calls {
            let call = site.call;
            let span = self.span(call.span);
            if let Expression::Identifier(r) = &call.callee
                && r.name.as_str() == "require"
                && r.reference_id
                    .get()
                    .is_some_and(|id| self.scope.get_reference(id).symbol_id().is_none())
                && let [arg] = call.arguments.as_slice()
            {
                out.references.push(Reference {
                    specifier: arg.as_expression().and_then(literal),
                    span,
                    kind: Kind::Require,
                    guards: site.guards.clone(),
                });
            }
            out.runtime_call(call, span, &mut loaders, self.scope);
        }
        (out, imports)
    }

    pub(super) fn lazy_components(
        &self,
        out: &mut Module,
        graph: &mut Graph,
        source: &str,
        file: &str,
    ) {
        if self.dynamic.is_empty() {
            return;
        }
        let mut components = BTreeMap::new();
        let mut add = |graph: &mut Graph, value: &Expression<'_>, label: &str| -> Option<String> {
            let span = value.span();
            let first = self
                .dynamic
                .partition_point(|(i, _)| i.span.start < span.start);
            let (expr, _) = self.dynamic.get(first)?;
            if expr.span.end > span.end
                || self
                    .dynamic
                    .get(first + 1)
                    .is_some_and(|(next, _)| next.span.start < span.end)
            {
                return None;
            }
            let path = literal(&expr.source)?;
            let range = self.span(span);
            if let Some(node) = components.get(&range) {
                return Some(String::clone(node));
            }
            let node = graph.add(source, file, "component", label, range.into(), None);
            components.insert(range, node.clone());
            out.lazy.push((node.clone(), path, self.span(expr.span)));
            Some(node)
        };
        let mut bindings: Vec<_> = self.initializers.iter().collect();
        bindings.sort_by_key(|(_, v)| v.span().start);
        for (sym, init) in bindings {
            if let Expression::CallExpression(c) = init.get_inner_expression() {
                let name = match c.callee.get_inner_expression() {
                    Expression::Identifier(r) => r.name.as_str(),
                    Expression::StaticMemberExpression(m) => m.property.name.as_str(),
                    _ => continue,
                };
                if matches!(name, "lazy" | "defineAsyncComponent" | "dynamic") {
                    add(graph, init, self.scope.symbol_name(*sym));
                }
            }
        }
        for obj in &self.routes {
            let (mut route, mut loader) = (None, None);
            for p in &obj.properties {
                let ObjectPropertyKind::ObjectProperty(p) = p else {
                    continue;
                };
                if p.key.is_specific_static_name("path") {
                    route = literal(&p.value);
                }
                if [
                    "component",
                    "Component",
                    "loadComponent",
                    "loadChildren",
                    "lazy",
                ]
                .iter()
                .any(|k| p.key.is_specific_static_name(k))
                {
                    loader = Some(&p.value);
                }
            }
            let (Some(path), Some(value)) = (route, loader) else {
                continue;
            };
            let Some(expr) = self.original(value) else {
                continue;
            };
            let label = if let Expression::Identifier(r) = value {
                r.name.as_str()
            } else {
                "<lazy>"
            };
            let Some(component) = add(graph, expr, label) else {
                continue;
            };
            let route = graph.add(
                source,
                file,
                "route",
                &path,
                self.span(obj.span).into(),
                None,
            );
            graph
                .connect(
                    &route,
                    &component,
                    "ROUTE_COMPONENT",
                    "route_loader",
                    Evidence {
                        file,
                        source,
                        page: None,
                        locator: self.span(value.span()).into(),
                    },
                )
                .resolution = "candidate".into();
        }
    }

    pub(super) fn imported(
        &self,
        expr: &'a Expression<'a>,
        imports: &Imports,
    ) -> Option<(String, String)> {
        let (object, property) = match self.original(expr)? {
            Expression::Identifier(r) => (r, None),
            Expression::StaticMemberExpression(m) => {
                let Expression::Identifier(r) = self.original(&m.object)? else {
                    return None;
                };
                (r, Some(m.property.name.as_str()))
            }
            _ => return None,
        };
        let (path, name) = imports.get(&self.binding(object)?)?;
        match (name, property) {
            (Some(name), None) => Some((path.clone(), name.clone())),
            (None, Some(name)) => Some((path.clone(), name.to_owned())),
            _ => None,
        }
    }
}
