pub mod modules;
use crate::{
    graph::{Evidence, Graph, Guard, Range, id},
    source::Result,
};
use oxc_allocator::Allocator;
use oxc_ast::{AstKind, ast::*};
use oxc_ast_visit::Visit;
use oxc_parser::Source;
use oxc_semantic::{Scoping, SemanticBuilder, SymbolId};
use oxc_span::{GetSpan, SourceType, Span};
use std::collections::{HashMap, HashSet};

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Listener {
    pub selector: String,
    pub by_id: bool,
    pub event: String,
    pub handler: String,
    pub span: Range,
    pub owner: String,
    pub guards: Vec<Guard>,
    pub capture: Option<bool>,
    pub once: Option<bool>,
    pub property: bool,
    pub document: bool,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Unit {
    pub module: modules::Module,
    pub listeners: Vec<Listener>,
    pub incomplete: bool,
    pub globals: Vec<(String, String)>,
}

struct FunctionInfo {
    span: Range,
    parent: Option<Range>,
    name: String,
    kind: &'static str,
    params: Vec<Option<SymbolId>>,
}

struct Site<'a> {
    owner: Option<Range>,
    call: &'a CallExpression<'a>,
    guards: Vec<Guard>,
}

struct Property<'a> {
    owner: Option<Range>,
    assignment: &'a AssignmentExpression<'a>,
    guards: Vec<Guard>,
}

struct Facts<'s, 'a> {
    scope: &'s Scoping,
    offset: u32,
    functions: Vec<FunctionInfo>,
    owners: Vec<Range>,
    calls: Vec<Site<'a>>,
    dynamic: Vec<(&'a ImportExpression<'a>, Vec<Guard>)>,
    routes: Vec<&'a ObjectExpression<'a>>,
    properties: Vec<Property<'a>>,
    guards: Vec<(Option<Range>, Guard)>,
    declarations: HashMap<SymbolId, Range>,
    initializers: HashMap<SymbolId, &'a Expression<'a>>,
    labels: HashMap<Range, (String, &'static str)>,
}

impl<'a> Facts<'_, 'a> {
    fn span(&self, s: Span) -> Range {
        [s.start + self.offset, s.end + self.offset]
    }

    fn binding(&self, name: &IdentifierReference<'_>) -> Option<SymbolId> {
        let symbol = self
            .scope
            .get_reference(name.reference_id.get()?)
            .symbol_id()?;
        (!self.scope.symbol_is_mutated(symbol)
            && self.scope.symbol_redeclarations(symbol).is_empty())
        .then_some(symbol)
    }

    fn original(&self, mut expr: &'a Expression<'a>) -> Option<&'a Expression<'a>> {
        let mut seen = HashSet::new();
        for _ in 0..32 {
            expr = expr.get_inner_expression();
            let Expression::Identifier(name) = expr else {
                return Some(expr);
            };
            let Some(symbol) = self.binding(name) else {
                return Some(expr);
            };
            if !seen.insert(symbol) {
                return None;
            }
            let Some(init) = self.initializers.get(&symbol) else {
                return Some(expr);
            };
            expr = init;
        }
        None
    }

    fn target(&self, expr: &'a Expression<'a>) -> Option<Range> {
        match self.original(expr)? {
            Expression::FunctionExpression(f) => Some(self.span(f.span)),
            Expression::ArrowFunctionExpression(f) => Some(self.span(f.span)),
            Expression::Identifier(name) => self.declarations.get(&self.binding(name)?).copied(),
            _ => None,
        }
    }

    fn active_guards(&self) -> Vec<Guard> {
        self.guards
            .iter()
            .filter(|(owner, _)| *owner == self.owners.last().copied())
            .map(|(_, guard)| *guard)
            .collect()
    }

    fn enter_function(
        &mut self,
        span: Span,
        name: Option<&str>,
        kind: &'static str,
        params: &FormalParameters<'_>,
    ) {
        let span = self.span(span);
        let (label, form) = self
            .labels
            .remove(&span)
            .unwrap_or_else(|| (name.unwrap_or("<anonymous>").to_owned(), kind));
        let params = params
            .items
            .iter()
            .map(|p| {
                if p.initializer.is_some() {
                    return None;
                }
                p.pattern.get_binding_identifier()?.symbol_id.get()
            })
            .collect();
        self.functions.push(FunctionInfo {
            span,
            parent: self.owners.last().copied(),
            name: label,
            kind: form,
            params,
        });
        self.owners.push(span);
    }

    fn branch(&mut self, test: Span, negated: bool) {
        self.guards.push((
            self.owners.last().copied(),
            Guard {
                span: self.span(test),
                negated,
            },
        ));
    }

    fn method(&mut self, key: &PropertyKey<'a>, span: Span) {
        let label = match key {
            PropertyKey::StaticIdentifier(i) => i.name.as_str(),
            _ => "<method>",
        };
        self.labels
            .insert(self.span(span), (label.into(), "method"));
    }
}

impl<'a> Visit<'a> for Facts<'_, 'a> {
    fn enter_node(&mut self, node: AstKind<'a>) {
        match node {
            AstKind::VariableDeclarator(decl) => {
                if let Some(binding) = decl.id.get_binding_identifier()
                    && let Some(symbol) = binding.symbol_id.get()
                    && let Some(init) = &decl.init
                {
                    self.initializers.insert(symbol, init);
                    let inner = init.get_inner_expression();
                    let form = match inner {
                        Expression::ArrowFunctionExpression(_) => "arrow",
                        Expression::FunctionExpression(f) if f.id.is_none() => "expression",
                        _ => return,
                    };
                    self.labels.insert(
                        self.span(inner.span()),
                        (binding.name.as_str().into(), form),
                    );
                }
            }
            AstKind::MethodDefinition(m) => self.method(&m.key, m.value.span),
            AstKind::ObjectMethodProperty(m) => self.method(&m.key, m.value.span),
            AstKind::Function(f) => {
                if let Some(symbol) = f.id.as_ref().and_then(|i| i.symbol_id.get()) {
                    self.declarations.insert(symbol, self.span(f.span));
                }
                let kind = if f.is_function_declaration() {
                    "declaration"
                } else {
                    "expression"
                };
                self.enter_function(
                    f.span,
                    f.id.as_ref().map(|i| i.name.as_str()),
                    kind,
                    &f.params,
                );
            }
            AstKind::ArrowFunctionExpression(f) => {
                self.enter_function(f.span, None, "arrow", &f.params)
            }
            AstKind::AssignmentExpression(assignment) if assignment.operator.is_assign() => {
                if let AssignmentTarget::StaticMemberExpression(m) = &assignment.left
                    && m.property.name.as_str().starts_with("on")
                {
                    self.properties.push(Property {
                        owner: self.owners.last().copied(),
                        assignment,
                        guards: self.active_guards(),
                    });
                }
            }
            AstKind::ObjectExpression(o)
                if o.properties.iter().any(|p| {
                    matches!(p,
                ObjectPropertyKind::ObjectProperty(p) if p.key.is_specific_static_name("path"))
                }) =>
            {
                self.routes.push(o)
            }
            AstKind::ImportExpression(expr) => self.dynamic.push((expr, self.active_guards())),
            AstKind::CallExpression(call) => {
                self.calls.push(Site {
                    owner: self.owners.last().copied(),
                    call,
                    guards: self.active_guards(),
                });
            }
            _ => {}
        }
    }

    fn leave_node(&mut self, node: AstKind<'a>) {
        if matches!(
            node,
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)
        ) {
            self.owners.pop();
        }
    }

    fn visit_if_statement(&mut self, stmt: &IfStatement<'a>) {
        self.visit_expression(&stmt.test);
        self.branch(stmt.test.span(), false);
        self.visit_statement(&stmt.consequent);
        self.guards.pop();
        if let Some(no) = &stmt.alternate {
            self.branch(stmt.test.span(), true);
            self.visit_statement(no);
            self.guards.pop();
        }
    }

    fn visit_conditional_expression(&mut self, expr: &ConditionalExpression<'a>) {
        self.visit_expression(&expr.test);
        for (negated, branch) in [(false, &expr.consequent), (true, &expr.alternate)] {
            self.branch(expr.test.span(), negated);
            self.visit_expression(branch);
            self.guards.pop();
        }
    }
}

impl<'a> Facts<'_, 'a> {
    fn receiver(&self, object: &'a Expression<'a>) -> Option<(String, bool, bool)> {
        let original = self.original(object)?;
        if let Expression::Identifier(name) = original
            && name.name.as_str() == "document"
            && self
                .scope
                .get_reference(name.reference_id.get()?)
                .symbol_id()
                .is_none()
        {
            return Some((String::new(), false, true));
        }
        let Expression::CallExpression(selection) = original else {
            return None;
        };
        let Expression::StaticMemberExpression(query) = &selection.callee else {
            return None;
        };
        let Expression::Identifier(document) = self.original(&query.object)? else {
            return None;
        };
        if document.name.as_str() != "document"
            || self
                .scope
                .get_reference(document.reference_id.get()?)
                .symbol_id()
                .is_some()
        {
            return None;
        }
        let by_id = match query.property.name.as_str() {
            "getElementById" => true,
            "querySelector" => false,
            _ => return None,
        };
        let [Argument::StringLiteral(target)] = selection.arguments.as_slice() else {
            return None;
        };
        Some((target.value.as_str()?.into(), by_id, false))
    }

    fn listener(
        &self,
        site: &Site<'a>,
        nodes: &HashMap<Range, String>,
        owner: &str,
    ) -> Option<Listener> {
        let call = site.call;
        let Expression::StaticMemberExpression(method) = &call.callee else {
            return None;
        };
        let (selector, by_id, document) = self.receiver(&method.object)?;
        let [Argument::StringLiteral(event), arg, ..] = call.arguments.as_slice() else {
            return None;
        };
        let (capture, once) = match call.arguments.get(2) {
            None => (Some(false), Some(false)),
            Some(Argument::BooleanLiteral(value)) => (Some(value.value), Some(false)),
            Some(Argument::ObjectExpression(options)) => {
                let mut result = (Some(false), Some(false));
                for prop in &options.properties {
                    let ObjectPropertyKind::ObjectProperty(prop) = prop else {
                        result = (None, None);
                        continue;
                    };
                    let value = if let Expression::BooleanLiteral(b) = &prop.value {
                        Some(b.value)
                    } else {
                        None
                    };
                    if prop.key.is_specific_static_name("capture") {
                        result.0 = value;
                    }
                    if prop.key.is_specific_static_name("once") {
                        result.1 = value;
                    }
                }
                result
            }
            _ => (None, None),
        };
        Some(Listener {
            selector,
            by_id,
            document,
            capture,
            once,
            property: false,
            owner: owner.into(),
            guards: site.guards.clone(),
            event: event.value.as_str()?.into(),
            handler: nodes.get(&self.target(arg.as_expression()?)?)?.clone(),
            span: self.span(call.span),
        })
    }
}

#[cfg(test)]
pub fn javascript(graph: &mut Graph, source: &str, file: &str, text: &str) -> Result<Unit> {
    javascript_at(graph, source, file, text, 0, &|| false)
}

pub fn javascript_at(
    graph: &mut Graph,
    source: &str,
    file: &str,
    text: &str,
    offset: u32,
    cancelled: &dyn Fn() -> bool,
) -> Result<Unit> {
    let arena = Allocator::default();
    let component = if file.ends_with(".vue") || file.ends_with(".svelte") {
        Some(crate::storage::html::component_script(text)?)
    } else {
        None
    };
    let mode = if let Some((_, ty)) = &component {
        *ty
    } else if file.ends_with(".jsx") {
        SourceType::jsx()
    } else if file.ends_with(".tsx") {
        SourceType::tsx()
    } else if file.ends_with(".ts") || file.ends_with(".mts") || file.ends_with(".cts") {
        SourceType::ts()
    } else if file.ends_with(".html") {
        SourceType::script()
    } else if file.ends_with(".mjs") {
        SourceType::mjs()
    } else if file.ends_with(".cjs") {
        SourceType::cjs()
    } else {
        SourceType::unambiguous()
    };
    let text = component.as_ref().map_or(text, |(code, _)| code.as_str());
    let parsed = Source::from_str(text, mode, &arena).parse();
    if !parsed.diagnostics.is_empty() {
        return Err("PARSE_FAILED");
    }
    if cancelled() {
        return Err("CANCELLED");
    }
    let built = SemanticBuilder::new_compiler().build(&parsed.program);
    if !built.diagnostics.is_empty() {
        return Err("PARSE_FAILED");
    }
    let mut facts = Facts {
        scope: built.semantic.scoping(),
        offset,
        functions: vec![],
        owners: vec![],
        calls: vec![],
        dynamic: vec![],
        routes: vec![],
        properties: vec![],
        guards: vec![],
        declarations: HashMap::new(),
        initializers: HashMap::new(),
        labels: HashMap::new(),
    };
    if cancelled() {
        return Err("CANCELLED");
    }
    facts.visit_program(&parsed.program);
    let evidence = |span: Range| Evidence {
        file,
        source,
        page: None,
        locator: span.into(),
    };
    graph.add(
        source,
        file,
        "unit",
        file,
        [offset, offset + text.len() as u32].into(),
        None,
    );
    let mut nodes = HashMap::<Range, String>::new();
    let mut parameters = HashMap::new();
    for function in &facts.functions {
        if cancelled() {
            return Err("CANCELLED");
        }
        let key = graph.add(
            source,
            file,
            "function",
            &function.name,
            function.span.into(),
            None,
        );
        let owner = function
            .parent
            .and_then(|span| nodes.get(&span))
            .map_or(source, String::as_str);
        let node = graph.nodes.get_mut(&key).ok_or("INVALID_GRAPH")?;
        node.scope_id = Some(id(&[source, "scope", owner]));
        node.function_kind = Some(function.kind.into());
        for (position, symbol) in function.params.iter().enumerate() {
            node.parameters.push(symbol.map(|sym| {
                parameters.insert(sym, (function.span, position));
                facts.scope.symbol_name(sym).to_string()
            }));
        }
        graph.connect(
            owner,
            &key,
            "DEFINES",
            "lexical_owner",
            evidence(function.span),
        );
        nodes.insert(function.span, key);
    }

    let (mut module, imports) = if crate::source::script(file) {
        graph.add(
            source,
            file,
            "chunk",
            file,
            [0, text.len() as u32].into(),
            None,
        );
        if component.is_some() {
            let label = file
                .rsplit('/')
                .next()
                .unwrap_or(file)
                .rsplit_once('.')
                .map_or(file, |(base, _)| base);
            graph.add(
                source,
                file,
                "component",
                label,
                [0, text.len() as u32].into(),
                None,
            );
        }
        let (mut module, imports) = facts.module(&parsed.program, &nodes);
        facts.lazy_components(&mut module, graph, source, file);
        (module, imports)
    } else {
        Default::default()
    };
    let mut listeners = vec![];
    let mut globals = vec![];
    for (symbol, span) in &facts.declarations {
        if facts.scope.symbol_scope_id(*symbol) == facts.scope.root_scope_id()
            && !facts.scope.symbol_is_mutated(*symbol)
            && facts.scope.symbol_redeclarations(*symbol).is_empty()
            && let Some(node) = nodes.get(span)
            && graph.nodes[node].function_kind.as_deref() == Some("declaration")
        {
            globals.push((facts.scope.symbol_name(*symbol).to_owned(), node.clone()));
        }
    }
    if parsed.program.source_type.is_module() {
        globals.clear();
    }
    globals.sort();
    let mut suppliers: HashMap<(Range, usize), Vec<usize>> = HashMap::new();
    let mut invocations = vec![];
    let baseline = graph.diagnostics.len();
    for site in &facts.calls {
        if cancelled() {
            return Err("CANCELLED");
        }
        let owner = site
            .owner
            .and_then(|span| nodes.get(&span))
            .map_or(source, String::as_str);
        let call = site.call;
        let span = facts.span(call.span);
        if !imports.is_empty()
            && let Some((path, name)) = facts.imported(&call.callee, &imports)
        {
            module.calls.push(modules::ImportedCall {
                owner: owner.into(),
                path,
                name,
                span,
                guards: site.guards.clone(),
            });
            continue;
        }
        if let Expression::StaticMemberExpression(m) = &call.callee {
            match m.property.name.as_str() {
                "addEventListener" => {
                    if let Some(listener) = facts.listener(site, &nodes, owner) {
                        listeners.push(listener);
                    } else {
                        graph.unresolved(file, source, span, "UNRESOLVED_LISTENER");
                    }
                }
                "querySelector" | "getElementById" => {}
                "removeEventListener" => graph.unresolved(file, source, span, "POSSIBLE_REMOVAL"),
                "stopPropagation" | "stopImmediatePropagation" => {
                    graph.unresolved(file, source, span, "PROPAGATION_MAY_STOP")
                }
                _ => graph.unresolved(file, source, span, "DYNAMIC_METHOD"),
            }
            continue;
        }
        if let Some(Expression::Identifier(name)) = facts.original(&call.callee)
            && let Some(param) = facts
                .binding(name)
                .and_then(|symbol| parameters.get(&symbol))
            && Some(param.0) == site.owner
        {
            invocations.push((*param, site));
            continue;
        }
        let target = facts.target(&call.callee);
        if let Some(to) = target.and_then(|span| nodes.get(&span)) {
            let edge = graph.connect(owner, to, "CALLS", "lexical_binding", evidence(span));
            edge.guards.clone_from(&site.guards);
        } else {
            graph.unresolved(file, source, span, "UNRESOLVED_CALL");
        }
        for (position, arg) in call.arguments.iter().enumerate() {
            let Some(expr) = arg.as_expression() else {
                graph.unresolved(file, source, span, "SPREAD_ARGUMENT");
                break;
            };
            let Some(callback) = facts.target(expr).and_then(|span| nodes.get(&span)) else {
                if let Expression::Identifier(name) = expr
                    && facts
                        .binding(name)
                        .is_some_and(|s| parameters.contains_key(&s))
                {
                    graph.unresolved(file, source, span, "FORWARDED_PARAMETER");
                }
                continue;
            };
            let edge = graph.connect(
                owner,
                callback,
                "PASSES_FUNCTION",
                "function_argument",
                evidence(span),
            );
            edge.guards.clone_from(&site.guards);
            edge.argument = Some(position);
            edge.evidence_id = id(&[&edge.evidence_id, &position.to_string()]);
            if let Some(target) = target {
                suppliers
                    .entry((target, position))
                    .or_default()
                    .push(graph.edges.len() - 1);
            }
        }
    }
    let mut assigned = HashSet::new();
    for property in &facts.properties {
        let assignment = property.assignment;
        let AssignmentTarget::StaticMemberExpression(member) = &assignment.left else {
            continue;
        };
        let event = &member.property.name.as_str()[2..];
        let span = facts.span(assignment.span);
        let Some((selector, by_id, document)) = facts.receiver(&member.object) else {
            graph.unresolved(file, source, span, "UNRESOLVED_RECEIVER");
            continue;
        };
        if !assigned.insert((selector.clone(), by_id, document, event)) {
            graph.unresolved(file, source, span, "POSSIBLE_OVERWRITE");
        }
        let Some(handler) = facts
            .target(&assignment.right)
            .and_then(|span| nodes.get(&span))
        else {
            graph.unresolved(file, source, span, "PROPERTY_CLEARED_OR_UNKNOWN");
            continue;
        };
        let owner = property
            .owner
            .and_then(|span| nodes.get(&span))
            .map_or(source, String::as_str);
        listeners.push(Listener {
            selector,
            by_id,
            document,
            event: event.into(),
            handler: handler.clone(),
            span,
            owner: owner.into(),
            guards: property.guards.clone(),
            property: true,
            capture: Some(false),
            once: Some(false),
        });
    }
    listeners.sort_by_key(|l| l.span);

    for (param, site) in invocations {
        let span = facts.span(site.call.span);
        let Some(candidates) = suppliers.get(&param) else {
            graph.unresolved(file, source, span, "UNKNOWN_ARGUMENT");
            continue;
        };
        for &supplier_index in candidates {
            let supplier = &graph.edges[supplier_index];
            let target = supplier.to.clone();
            let via = supplier.call_site.clone();
            let argument = supplier.evidence_id.clone();
            let edge = graph.connect(
                &nodes[&param.0],
                &target,
                "MAY_CALL",
                "parameter_invocation",
                evidence(span),
            );
            edge.resolution = "candidate".into();
            edge.guards.clone_from(&site.guards);
            edge.argument = Some(param.1);
            edge.via_call_site = via;
            edge.evidence_id = id(&[&edge.evidence_id, &argument]);
            edge.via_evidence_id = Some(argument);
        }
    }
    Ok(Unit {
        module,
        listeners,
        globals,
        incomplete: graph.diagnostics.len() != baseline,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn analyze(text: &str) -> Graph {
        let mut g = Graph::default();
        javascript(&mut g, "u", "bundle.js", text).unwrap();
        g.validate().unwrap();
        g
    }

    #[test]
    fn alias_iife_method_and_mutation() {
        let g = analyze(
            "function a(){}const b=a,c=b;let d=b;d=other;const h=()=>{c();d()}; (function(){h()})();const obj={m(){a()}};",
        );
        let labels: Vec<_> = g
            .edges
            .iter()
            .filter(|e| e.relation == "CALLS")
            .map(|e| {
                (
                    g.nodes[&e.from].label.as_str(),
                    g.nodes[&e.to].label.as_str(),
                )
            })
            .collect();
        assert!(labels.contains(&("h", "a")));
        assert!(labels.contains(&("m", "a")));
        assert!(labels.contains(&("<anonymous>", "h")));
        assert!(labels.contains(&("bundle.js", "<anonymous>")));
        assert_eq!(labels.len(), 4);
        assert_eq!(g.diagnostics.len(), 1);
        let circular = analyze("const a=b,b=a;a()");
        assert!(!circular.edges.iter().any(|e| e.relation == "CALLS"));
        assert_eq!(circular.diagnostics.len(), 1);
    }

    #[test]
    fn callbacks_need_two_distinct_pieces_of_evidence() {
        let g = analyze(
            "function run(fn){if(ready)fn()}function pass(f){}function a(){}function b(){}function x(){run(a)}function y(){run(b);pass(a)}",
        );
        let edges: Vec<_> = g
            .edges
            .iter()
            .filter(|e| e.relation == "MAY_CALL")
            .collect();
        assert_eq!(edges.len(), 2);
        assert_ne!(edges[0].via_call_site, edges[1].via_call_site);
        for edge in edges {
            let supplier = g
                .edges
                .iter()
                .find(|e| Some(&e.evidence_id) == edge.via_evidence_id.as_ref())
                .unwrap();
            assert_eq!(edge.via_call_site, supplier.call_site);
            assert_eq!(supplier.relation, "PASSES_FUNCTION");
            assert_eq!(supplier.to, edge.to);
            assert_eq!(edge.resolution, "candidate");
            assert_eq!(edge.guards.len(), 1);
            assert_eq!(g.nodes[&edge.from].label, "run");
        }
        assert!(
            !g.edges.iter().any(
                |e| e.relation == "CALLS" && matches!(g.nodes[&e.to].label.as_str(), "a" | "b")
            )
        );
    }

    #[test]
    fn guard_scope_and_unsupported_arguments() {
        let g = analyze(
            "function a(){}function h(){if(ok){const inner=()=>a()}else a();ok?a():a()}function pass(fn){h(fn)}pass(...args)",
        );
        let calls: Vec<_> = g
            .edges
            .iter()
            .filter(|e| e.relation == "CALLS" && g.nodes[&e.to].label == "a")
            .collect();
        assert_eq!(g.nodes[&calls[0].from].label, "inner");
        assert!(calls[0].guards.is_empty());
        assert!(calls[1].guards[0].negated);
        assert!(!calls[2].guards[0].negated);
        assert!(calls[3].guards[0].negated);
        for code in ["SPREAD_ARGUMENT", "FORWARDED_PARAMETER"] {
            assert!(g.diagnostics.iter().any(|d| d.reason == code));
        }
    }
    #[test]
    fn bindings_respect_scope_and_source_bytes() {
        let js = "/*💾*/\r\nfunction a(){} function h(){function a(){} a()}";
        let mut graph = Graph::default();
        javascript(&mut graph, "u", "app.js", js).unwrap();
        let edge = graph.edges.iter().find(|e| e.relation == "CALLS").unwrap();
        let crate::graph::Locator::ByteRange { start, end } = edge.locator else {
            panic!()
        };
        assert_eq!(&js[start as usize..end as usize], "a()");
        assert_eq!(graph.nodes[&edge.from].label, "h");
        let crate::graph::Locator::ByteRange { start, .. } = graph.nodes[&edge.to].locator else {
            panic!()
        };
        assert_eq!(start as usize, js.rfind("function a").unwrap());
    }
    #[test]
    fn shadowed_document_and_broken_syntax_are_not_evidence() {
        let mut graph = Graph::default();
        let js =
            r##"function f(document){document.querySelector("#x").addEventListener("click",f)}"##;
        assert!(
            javascript(&mut graph, "u", "a.js", js)
                .unwrap()
                .listeners
                .is_empty()
        );
        assert!(javascript(&mut graph, "u", "a.js", "function {").is_err());
    }
}
