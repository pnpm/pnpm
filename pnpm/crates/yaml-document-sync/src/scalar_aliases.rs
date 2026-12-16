//! YAML path queries follow aliases to their definitions. Expand scalar
//! aliases before editing so changing one entry cannot change another, then
//! restore references between surviving entries whose values still agree.

pub(crate) mod paths;

use self::paths::{
    ScalarPath,
    ScalarPathMap,
    changed_scalar_paths,
    scalar_paths,
};
use serde_saphyr::granit_parser::{
    Event,
    Parser,
    ScalarStyle,
    Scanner,
    Span,
    StrInput,
    TokenType,
};
use std::{
    collections::HashMap,
    ops::Range,
};
use yamlpath::{
    Document,
    Route,
};

/// Scalar alias identities retained while edits operate on independent values.
#[derive(Default)]
pub struct ScalarAliases {
    groups: Vec<Group>,
}

struct Group {
    name: String,
    paths: Vec<ScalarPath>,
    implicit_null: bool,
    tagged_scalar: Option<TaggedScalar>,
}

struct TaggedScalar {
    value: yaml_serde::Value,
    literal: String,
}

struct Definition {
    name: String,
    anchor: Range<usize>,
    value: Range<usize>,
    tag: Option<Range<usize>>,
    aliases: Vec<Range<usize>>,
    implicit_null: bool,
    block: bool,
    scalar_text: String,
}

impl ScalarAliases {
    pub fn expand(text: &str) -> Result<(String, Self), Box<yamlpatch::Error>> {
        Self::expand_inner(text, |_| Ok(None))
    }

    pub(crate) fn expand_changed(
        text: &str,
        original: &serde_json::Value,
        target: &serde_json::Value,
    ) -> Result<(String, Self), Box<yamlpatch::Error>> {
        Self::expand_inner(text, |definitions| {
            let result = changed_scalar_paths(text, original, target)?;
            definitions.retain(|id, _| result.changed.contains(id));
            Ok(Some(result.scalar_paths))
        })
    }

    fn expand_inner(
        text: &str,
        select: impl FnOnce(
            &mut HashMap<usize, Definition>,
        ) -> Result<Option<ScalarPathMap>, Box<yamlpatch::Error>>,
    ) -> Result<(String, Self), Box<yamlpatch::Error>> {
        if !text.contains('&') {
            return Ok((text.to_string(), Self::default()));
        }
        let anchors = anchor_tokens(text);
        if anchors.is_empty() {
            return Ok((text.to_string(), Self::default()));
        }
        let mut names = HashMap::<String, usize>::new();
        for (name, _) in &anchors {
            *names.entry(name.clone()).or_default() += 1;
        }
        let mut definitions = scalar_definitions(text, &anchors)?;
        if definitions.is_empty() {
            return Ok((text.to_string(), Self::default()));
        }
        let precomputed_paths = select(&mut definitions)?;
        if definitions.is_empty() {
            return Ok((text.to_string(), Self::default()));
        }
        let normalized = normalize_implicit_nulls(text, &mut definitions)?;
        let paths_by_id = match (&normalized, precomputed_paths) {
            (None, Some(paths)) => Some(paths),
            _ => None,
        };
        let text = normalized.as_deref().unwrap_or(text);
        expand_definitions(text, definitions, names, paths_by_id)
    }

    pub fn restore(self, text: &str) -> Result<String, Box<yamlpatch::Error>> {
        if self.groups.is_empty() {
            return Ok(text.to_string());
        }
        let document = Document::new(text.to_string()).map_err(yamlpatch::Error::from)?;
        let mut edits = Vec::new();
        for group in self.groups {
            restore_group(&document, group, &mut edits)?;
        }
        Ok(apply_edits(text, edits))
    }
}

pub(crate) fn byte_range(span: Span) -> Range<usize> {
    span.start.byte_offset().expect("string parser records byte offsets")
        ..span.end.byte_offset().expect("string parser records byte offsets")
}

fn apply_edits(text: &str, mut edits: Vec<(Range<usize>, String)>) -> String {
    edits.sort_by_key(|(range, _)| range.start);
    let mut output = String::with_capacity(text.len());
    let mut end = 0;
    for (range, replacement) in edits {
        output.push_str(&text[end..range.start]);
        output.push_str(&replacement);
        end = range.end;
    }
    output.push_str(&text[end..]);
    output
}

fn invalid(message: String) -> yamlpatch::Error {
    yamlpatch::Error::InvalidOperation(message)
}

fn anchor_tokens(text: &str) -> Vec<(String, Range<usize>)> {
    Scanner::new(StrInput::new(text))
        .map_while(Result::ok)
        .filter_map(|token| {
            let (span, token) = token.into_parts();
            match token {
                TokenType::Anchor(name) => Some((name.into_owned(), byte_range(span))),
                _ => None,
            }
        })
        .collect()
}

fn scalar_definitions(
    text: &str,
    anchors: &[(String, Range<usize>)],
) -> Result<HashMap<usize, Definition>, Box<yamlpatch::Error>> {
    let mut tags: Option<HashMap<usize, Range<usize>>> = None;
    let mut definitions = HashMap::<usize, Definition>::new();
    let mut parser = Parser::new_from_str(text);
    while let Some(event) = parser.next_event() {
        let (event, span) = event.map_err(|error| error.to_string()).map_err(invalid)?;
        match event {
            Event::Scalar(value, style, id, _) if id != 0 => {
                let (name, anchor) = anchors
                    .get(id - 1)
                    .ok_or_else(|| invalid("Missing scalar anchor token".to_string()))?;
                definitions.insert(
                    id,
                    Definition {
                        name: name.clone(),
                        scalar_text: value.to_string(),
                        anchor: anchor.clone(),
                        value: byte_range(span),
                        tag: resolve_tag_span(text, span, &mut tags),
                        aliases: Vec::new(),
                        implicit_null: false,
                        block: matches!(style, ScalarStyle::Literal | ScalarStyle::Folded),
                    },
                );
            }
            Event::Alias(id) => {
                if let Some(definition) = definitions.get_mut(&id) {
                    definition.aliases.push(byte_range(span));
                }
            }
            _ => {}
        }
    }
    Ok(definitions)
}

fn resolve_tag_span(
    text: &str,
    span: Span,
    tags: &mut Option<HashMap<usize, Range<usize>>>,
) -> Option<Range<usize>> {
    let start = span.tag_start?.byte_offset()?;
    tags.get_or_insert_with(|| tag_tokens(text))
        .get(&start)
        .cloned()
}

fn expand_definition(
    text: &str,
    definition: &Definition,
    edits: &mut Vec<(Range<usize>, String)>,
) -> Result<(), Box<yamlpatch::Error>> {
    let replacement = scalar_replacement(text, definition)?;
    for alias in &definition.aliases {
        edits.push((alias.clone(), replacement.clone()));
    }
    if let Some(tag) = &definition.tag {
        let replacement = if definition.block {
            format_block_replacement(
                &text[definition.anchor.start.min(tag.start)..definition.value.end],
                &replacement,
            )
        } else {
            replacement
        };
        edits.push((definition.anchor.start.min(tag.start)..definition.value.end, replacement));
        return Ok(());
    }
    let mut anchor = definition.anchor.clone();
    while text.as_bytes().get(anchor.end) == Some(&b' ') {
        anchor.end += 1;
    }
    edits.push((anchor, String::new()));
    Ok(())
}

fn format_block_replacement(raw: &str, replacement: &str) -> String {
    let suffix = raw
        .rfind('\n')
        .map(|index| &raw[index..])
        .filter(|suffix| suffix.trim().is_empty())
        .unwrap_or("");
    let comment = raw
        .lines()
        .next()
        .and_then(|line| line.split_once('#'))
        .map_or_default(|(_, comment)| format!(" #{comment}"));
    format!("{replacement}{comment}{suffix}")
}

fn unique_name(
    mut name: String,
    names: &mut HashMap<String, usize>,
    next_suffix: &mut HashMap<String, usize>,
) -> String {
    if names
        .get(&name)
        .copied()
        .unwrap_or_default()
        > 1
    {
        let suffix = next_suffix.entry(name.clone()).or_insert(1);
        while names.contains_key(&format!("{name}_{suffix}")) {
            *suffix += 1;
        }
        name = format!("{name}_{suffix}");
        *suffix += 1;
        names.insert(name.clone(), 1);
    }
    name
}

type SurvivingValue<'a> = (Range<usize>, yaml_serde::Value, &'a str, bool);

fn surviving_values(
    document: &Document,
    paths: Vec<ScalarPath>,
) -> Result<Vec<SurvivingValue<'_>>, Box<yamlpatch::Error>> {
    let mut values = Vec::new();
    for path in paths {
        let route = Route::from(path.route);
        if !document.query_exists(&route) {
            continue;
        }
        let feature = if path.key {
            Some(document.query_key_only(&route).map_err(yamlpatch::Error::from)?)
        } else {
            document.query_exact(&route).map_err(yamlpatch::Error::from)?
        };
        let Some(feature) = feature else { continue };
        let literal = document.extract(&feature);
        let value = crate::decode::decode_scalar(literal).map_err(invalid)?;
        if value.is_mapping() || value.is_sequence() {
            continue;
        }
        let (start, end) = feature.location.byte_span;
        values.push((start..end, value, literal, path.key));
    }
    Ok(values)
}

fn restore_group(
    document: &Document,
    group: Group,
    edits: &mut Vec<(Range<usize>, String)>,
) -> Result<(), Box<yamlpatch::Error>> {
    let mut values = surviving_values(document, group.paths)?;
    values.sort_by_key(|(span, ..)| span.start);
    values.dedup_by_key(|(span, ..)| span.start);
    let Some((_, first, ..)) = values.first() else { return Ok(()) };
    let first = first.clone();
    for (index, (span, value, literal, key)) in values.into_iter().enumerate() {
        let tagged = group.tagged_scalar
            .as_ref()
            .filter(|tagged| tagged.value == value);
        if index == 0 {
            let literal = tagged.map_or(literal, |tagged| tagged.literal.as_str());
            let replacement =
                format_anchor(&group.name, literal, group.implicit_null && value.is_null());
            edits.push((span, replacement));
        } else if value == first {
            let replacement = format_alias(&group.name, key, &document.source()[span.end..]);
            edits.push((span, replacement));
        } else if let Some(tagged) = tagged {
            edits.push((span, tagged.literal.clone()));
        }
    }
    Ok(())
}

fn normalize_implicit_nulls(
    text: &str,
    definitions: &mut HashMap<usize, Definition>,
) -> Result<Option<String>, Box<yamlpatch::Error>> {
    let implicit_ids: Vec<_> = definitions
        .iter()
        .filter(|(_, definition)| definition.value.is_empty() && definition.tag.is_none())
        .map(|(id, _)| *id)
        .collect();
    if implicit_ids.is_empty() {
        return Ok(None);
    }
    let edits = implicit_ids
        .iter()
        .map(|id| {
            let end = definitions[id].anchor.end;
            (end..end, " null".to_string())
        })
        .collect();
    let normalized = apply_edits(text, edits);
    *definitions = scalar_definitions(&normalized, &anchor_tokens(&normalized))?;
    for id in implicit_ids {
        definitions
            .get_mut(&id)
            .ok_or_else(|| invalid(format!("Missing scalar anchor {id} after null normalization")))?
            .implicit_null = true;
    }
    Ok(Some(normalized))
}

fn expand_definitions(
    text: &str,
    definitions: HashMap<usize, Definition>,
    mut names: HashMap<String, usize>,
    paths_by_id: Option<ScalarPathMap>,
) -> Result<(String, ScalarAliases), Box<yamlpatch::Error>> {
    let mut paths_by_id = match paths_by_id {
        Some(paths) => paths,
        None => scalar_paths(text)?,
    };
    let mut edits = Vec::new();
    let mut groups = Vec::new();
    let mut definitions: Vec<_> = definitions.into_iter().collect();
    definitions.sort_by_key(|(_, definition)| definition.anchor.start);
    let mut next_suffix = HashMap::new();
    for (id, definition) in definitions {
        let Some(paths) = paths_by_id.remove(&id) else {
            continue;
        };
        expand_definition(text, &definition, &mut edits)?;
        let tagged_scalar = tagged_scalar(text, &definition)?;
        let name = unique_name(definition.name, &mut names, &mut next_suffix);
        groups.push(Group { name, paths, implicit_null: definition.implicit_null, tagged_scalar });
    }
    Ok((apply_edits(text, edits), ScalarAliases { groups }))
}

fn tagged_scalar(
    text: &str,
    definition: &Definition,
) -> Result<Option<TaggedScalar>, Box<yamlpatch::Error>> {
    let Some(tag) = &definition.tag else { return Ok(None) };
    let raw = &text[definition.value.clone()];
    let value_text = if definition.block || raw.contains(['\n', '\r']) {
        serde_json::to_string(&definition.scalar_text).expect("serializing a string cannot fail")
    } else {
        raw.to_string()
    };
    let literal = format!("{} {value_text}", &text[tag.clone()]);
    let value = crate::decode::decode_scalar(&literal).map_err(invalid)?;
    Ok(Some(TaggedScalar { value, literal }))
}

fn scalar_replacement(
    text: &str,
    definition: &Definition,
) -> Result<String, Box<yamlpatch::Error>> {
    let literal = &text[definition.value.clone()];
    let start = definition.tag
        .as_ref()
        .map(|tag| tag.start.min(definition.anchor.start))
        .unwrap_or(definition.anchor.start);
    let value = crate::decode::decode_scalar(&text[start..definition.value.end]).map_err(invalid)?;
    Ok(match &value {
        yaml_serde::Value::String(_)
            if definition.tag.is_none() && !definition.block && !literal.contains(['\n', '\r']) =>
        {
            literal.to_string()
        }
        yaml_serde::Value::String(value) => {
            serde_json::to_string(value).expect("serializing a string cannot fail")
        }
        _ => yaml_serde::to_string(&value)
            .map_err(yamlpatch::Error::from)?
            .trim_end()
            .to_string(),
    })
}

fn tag_tokens(text: &str) -> HashMap<usize, Range<usize>> {
    Scanner::new(StrInput::new(text))
        .map_while(Result::ok)
        .filter_map(|token| {
            let (span, token) = token.into_parts();
            matches!(token, TokenType::Tag(..)).then(|| (byte_range(span).start, byte_range(span)))
        })
        .collect()
}

fn format_anchor(name: &str, literal: &str, implicit_null: bool) -> String {
    if implicit_null { format!("&{name}") } else { format!("&{name} {literal}") }
}

fn format_alias(name: &str, key: bool, following: &str) -> String {
    let separator = if key && following.starts_with(':') { " " } else { "" };
    format!("*{name}{separator}")
}
