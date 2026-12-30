use super::{Index, Mappings};
use crate::{
    analysis::{self, Unit},
    graph::{Evidence, Locator, id},
    source::{self, Result},
};
use scraper::{ElementRef, Html, Selector};
use std::collections::{BTreeMap, HashMap};

// Accept an inline range only when it has one unambiguous original byte location.
// The HTML tokenizer normalizes newlines before yielding script text.
fn inline_range(html: &str, text: &str) -> Option<(usize, usize)> {
    if text.is_empty() {
        return None;
    }
    let normalized = html.replace("\r\n", "\n").replace('\r', "\n");
    let mut matches = normalized.match_indices(text);
    let (start, _) = matches.next()?;
    if matches.next().is_some()
        || !normalized[..start].ends_with('>')
        || !normalized[start + text.len()..]
            .get(..8)?
            .eq_ignore_ascii_case("</script")
    {
        return None;
    }
    if !html.contains('\r') {
        return Some((start, start + text.len()));
    }
    if !html.replace("\r\n", "").contains('\r') {
        let mut first = start;
        let mut last = start + text.len();
        for (i, (at, _)) in html.match_indices("\r\n").enumerate() {
            if at - i < start {
                first += 1;
            }
            if at - i < start + text.len() {
                last += 1;
            } else {
                break;
            }
        }
        return Some((first, last));
    }
    None
}

impl Index {
    pub(super) fn page(
        &mut self,
        file: &str,
        page: &str,
        html: &str,
        units: &BTreeMap<String, (String, Unit)>,
        mappings: &Mappings,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<()> {
        let doc = Html::parse_document(html);
        let all = Selector::parse("*").map_err(|_| "INVALID_SELECTOR")?;
        let mut nodes = HashMap::<_, String>::new();
        let mut scripts = vec![];
        let mut attributes = vec![];
        let mut globals = BTreeMap::<String, Vec<String>>::new();
        let mut has_base = false;
        self.graph.add(
            page,
            file,
            "page",
            file,
            [0, html.len() as u32].into(),
            Some(page),
        );
        let document = self.graph.add(
            page,
            file,
            "document",
            "document",
            Locator::Structural {
                order: usize::MAX,
                tag: "#document".into(),
                id: None,
                parent: None,
                attribute: None,
            },
            Some(page),
        );
        for (order, el) in doc.select(&all).enumerate() {
            if cancelled() {
                return Err("CANCELLED");
            }
            let tag = el.value().name();
            if tag == "base" && el.attr("href").is_some() {
                has_base = true;
            }
            let parent = el.parent().and_then(ElementRef::wrap);
            let parent_id = parent
                .and_then(|p| nodes.get(&p.id()))
                .cloned()
                .unwrap_or_else(|| page.to_owned());
            let locator = Locator::Structural {
                order,
                tag: tag.into(),
                id: el.attr("id").map(str::to_owned),
                attribute: None,
                parent: parent.map(|p| {
                    p.attr("id")
                        .map_or_else(|| p.value().name().to_owned(), |s| format!("#{s}"))
                }),
            };
            if tag == "script" {
                let mime = el.attr("type").unwrap_or("").trim().to_ascii_lowercase();
                if matches!(
                    mime.as_str(),
                    "" | "text/javascript" | "application/javascript"
                ) || (mime == "module" && el.attr("src").is_some())
                {
                    scripts.push((order, el, locator.clone()));
                } else if mime == "module" {
                    self.coverage.skipped += 1;
                    self.coverage.issue(file, "MODULE_UNSUPPORTED");
                }
            }
            let text = if matches!(
                tag,
                "script" | "style" | "template" | "noscript" | "head" | "html" | "body"
            ) {
                String::new()
            } else {
                el.descendants()
                    .filter_map(|node| {
                        if !matches!(tag, "button" | "label" | "a" | "option")
                            && node.parent().is_none_or(|parent| parent.id() != el.id())
                        {
                            return None;
                        }
                        let text = node.value().as_text()?;
                        (!node.ancestors().filter_map(ElementRef::wrap).any(|a| {
                            matches!(
                                a.value().name(),
                                "script" | "style" | "template" | "noscript"
                            )
                        }))
                        .then_some(&**text)
                    })
                    .flat_map(|t| t.chars())
                    .take(120)
                    .collect::<String>()
            };
            let label = if text.trim().is_empty() {
                el.attr("id").unwrap_or(tag)
            } else {
                text.trim()
            };
            let key = self
                .graph
                .add(page, file, "element", label, locator.clone(), Some(page));
            self.graph
                .nodes
                .get_mut(&key)
                .ok_or("INVALID_GRAPH")?
                .parent_id = Some(parent_id.clone());
            self.graph.connect(
                &parent_id,
                &key,
                "PARENT_OF",
                "dom_parent",
                Evidence {
                    file,
                    source: page,
                    page: Some(page),
                    locator,
                },
            );
            for (name, value) in el.value().attrs() {
                if let Some(event) = name.strip_prefix("on")
                    && !event.is_empty()
                {
                    let mut location = self.graph.nodes[&key].locator.clone();
                    if let Locator::Structural { attribute, .. } = &mut location {
                        *attribute = Some(name.to_owned());
                    }
                    attributes.push((key.clone(), event.to_owned(), value.to_owned(), location));
                }
            }
            nodes.insert(el.id(), key);
        }
        for (order, el, locator) in scripts {
            let inline;
            let external;
            let (path, source, unit, rule) = if let Some(src) = el.attr("src") {
                let mapped = mappings.get(&(file.into(), src.into()));
                external = mapped.cloned().or_else(|| {
                    if has_base {
                        None
                    } else {
                        source::script_path(file, src)
                    }
                });
                if let Some(target) = &external {
                    self.dependents
                        .entry(target.clone())
                        .or_default()
                        .insert(file.to_owned());
                }
                let Some((path, (source, unit))) =
                    external.as_ref().and_then(|p| units.get_key_value(p))
                else {
                    self.coverage.skipped += 1;
                    self.coverage.issue(file, "SCRIPT_UNAVAILABLE");
                    continue;
                };
                (
                    path.as_str(),
                    source.as_str(),
                    unit,
                    if mapped.is_some() {
                        "explicit_mapping"
                    } else {
                        "relative_src"
                    },
                )
            } else {
                let text = el.text().collect::<String>();
                if text.trim().is_empty() {
                    continue;
                }
                let Some((start, end)) = inline_range(html, &text) else {
                    self.coverage.skipped += 1;
                    self.coverage.issue(file, "INLINE_POSITION_AMBIGUOUS");
                    continue;
                };
                let script = html.get(start..end).ok_or("INVALID_GRAPH")?;
                let source = id(&[page, "inline", &order.to_string()]);
                match analysis::javascript_at(
                    &mut self.graph,
                    &source,
                    file,
                    script,
                    start as u32,
                    cancelled,
                ) {
                    Ok(unit) => inline = (source, unit),
                    Err("CANCELLED") => return Err("CANCELLED"),
                    Err(code) => {
                        self.coverage.skipped += 1;
                        self.coverage.issue(file, code);
                        continue;
                    }
                }
                (file, inline.0.as_str(), &inline.1, "classic_inline")
            };
            let is_module = el
                .attr("type")
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("module"));
            if !is_module {
                for (name, function) in &unit.globals {
                    globals
                        .entry(name.clone())
                        .or_default()
                        .push(function.clone());
                }
            }
            self.graph.connect(
                page,
                source,
                "LOADS",
                rule,
                Evidence {
                    file,
                    source: page,
                    page: Some(page),
                    locator,
                },
            );
            for listener in &unit.listeners {
                let element = if listener.document {
                    None
                } else if listener.by_id {
                    doc.select(&all)
                        .find(|el| el.attr("id") == Some(listener.selector.as_str()))
                } else {
                    match Selector::parse(&listener.selector) {
                        Ok(sel) => doc.select(&sel).next(),
                        Err(_) => {
                            self.graph
                                .unresolved(path, source, listener.span, "INVALID_SELECTOR");
                            self.coverage.issue(path, "INVALID_SELECTOR");
                            continue;
                        }
                    }
                };
                let target = if listener.document {
                    Some(&document)
                } else {
                    element.and_then(|el| nodes.get(&el.id()))
                };
                let Some(target) = target else {
                    self.graph
                        .unresolved(path, source, listener.span, "UNRESOLVED_SELECTOR");
                    self.coverage.issue(path, "UNRESOLVED_SELECTOR");
                    continue;
                };
                let evidence = Evidence {
                    file: path,
                    source,
                    page: Some(page),
                    locator: listener.span.into(),
                };
                let registration = self.graph.add(
                    source,
                    path,
                    "registration",
                    &listener.event,
                    listener.span.into(),
                    Some(page),
                );
                let node = self
                    .graph
                    .nodes
                    .get_mut(&registration)
                    .ok_or("INVALID_GRAPH")?;
                node.capture = listener.capture;
                node.once = listener.once;
                if !listener.document {
                    self.graph.connect(
                        &listener.owner,
                        target,
                        "SELECTS",
                        "literal_dom_selection",
                        evidence.clone(),
                    );
                }
                self.graph
                    .connect(
                        &listener.owner,
                        &registration,
                        "REGISTERS",
                        "listener_owner",
                        evidence.clone(),
                    )
                    .guards
                    .clone_from(&listener.guards);
                self.graph
                    .connect(
                        target,
                        &registration,
                        "HAS_LISTENER",
                        if listener.property {
                            "event_property"
                        } else {
                            "literal_dom_listener"
                        },
                        evidence.clone(),
                    )
                    .guards
                    .clone_from(&listener.guards);
                self.graph.connect(
                    &registration,
                    &listener.handler,
                    "HANDLED_BY",
                    "listener_binding",
                    evidence,
                );
            }
        }
        for (target, event, text, locator) in attributes {
            let source = id(&[page, &target, &event]);
            let registration = self.graph.add(
                &source,
                file,
                "registration",
                &event,
                locator.clone(),
                Some(page),
            );
            let handler = self.graph.add(
                &source,
                file,
                "function",
                "<inline handler>",
                locator.clone(),
                Some(page),
            );
            let evidence = Evidence {
                file,
                source: page,
                page: Some(page),
                locator,
            };
            self.graph.connect(
                &target,
                &registration,
                "HAS_LISTENER",
                "event_attribute",
                evidence.clone(),
            );
            self.graph.connect(
                &registration,
                &handler,
                "HANDLED_BY",
                "attribute_handler",
                evidence.clone(),
            );
            let name = text
                .trim()
                .trim_end_matches(';')
                .trim()
                .strip_suffix("()")
                .map(str::trim);
            let candidates = name.and_then(|s| globals.get(s)).map(Vec::as_slice);
            if let Some([function]) = candidates {
                self.graph.connect(
                    &handler,
                    function,
                    "CALLS",
                    "unique_classic_global",
                    evidence,
                );
            } else {
                self.coverage.issue(file, "UNRESOLVED_EVENT_ATTRIBUTE");
                self.graph.diagnostics.push(crate::graph::Diagnostic {
                    diagnostic_id: id(&[&source, "attribute"]),
                    file: file.to_owned(),
                    locator: evidence.locator,
                    reason: "UNRESOLVED_EVENT_ATTRIBUTE".into(),
                    resolution: "unresolved".into(),
                });
            }
        }
        Ok(())
    }
}

/// Mask markup with ASCII spaces. Raw offsets still address the original UTF-8 file.
pub(crate) fn component_script(html: &str) -> Result<(String, oxc_span::SourceType)> {
    use oxc_span::SourceType;
    let doc = Html::parse_document(html);
    let selector = Selector::parse("script").map_err(|_| "INVALID_SELECTOR")?;
    let mut masked = vec![b' '; html.len()];
    let mut mode = None;
    for (i, el) in doc.select(&selector).enumerate() {
        if i >= 8 {
            return Err("LIMIT_EXCEEDED");
        }
        if el.attr("src").is_some()
            || el
                .ancestors()
                .filter_map(ElementRef::wrap)
                .any(|parent| !matches!(parent.value().name(), "html" | "head" | "body"))
        {
            return Err("UNSUPPORTED_COMPONENT_SCRIPT");
        }
        let ty = match el.attr("lang").unwrap_or("js") {
            "ts" | "typescript" => SourceType::ts(),
            "tsx" => SourceType::tsx(),
            "jsx" => SourceType::jsx(),
            "js" | "javascript" => SourceType::mjs(),
            _ => return Err("UNSUPPORTED_COMPONENT_SCRIPT"),
        };
        if mode.is_some_and(|m| m != ty) {
            return Err("MIXED_COMPONENT_LANGUAGES");
        }
        mode = Some(ty);
        let body = el.text().collect::<String>();
        if body.trim().is_empty() {
            continue;
        }
        let (start, end) = inline_range(html, &body).ok_or("AMBIGUOUS_COMPONENT_SCRIPT")?;
        if start >= 2 {
            masked[start - 2] = b'\n';
            masked[start - 1] = b';';
        }
        masked[start..end].copy_from_slice(&html.as_bytes()[start..end]);
        if end < masked.len() {
            masked[end] = b'\n';
        }
    }
    Ok((
        String::from_utf8(masked).map_err(|_| "INVALID_UTF8")?,
        mode.unwrap_or_else(SourceType::mjs),
    ))
}
