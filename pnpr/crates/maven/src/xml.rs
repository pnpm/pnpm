use crate::MavenError;

const MAX_XML_BYTES: usize = 2 * 1024 * 1024;
const MAX_XML_DEPTH: usize = 64;
const MAX_XML_ELEMENTS: usize = 10_000;

/// Minimal parsed XML element for Maven POM and `maven-metadata.xml` documents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct XmlElement {
    pub(crate) name: String,
    pub(crate) text: String,
    pub(crate) children: Vec<Self>,
}

impl XmlElement {
    pub(crate) fn local_name(&self) -> &str {
        self.name
            .rsplit_once(':')
            .map(|(_, local)| local)
            .unwrap_or(self.name.as_str())
    }

    pub(crate) fn child(&self, name: &str) -> Option<&Self> {
        self.children
            .iter()
            .find(|child| child.local_name() == name)
    }

    pub(crate) fn child_text(&self, name: &str) -> Option<&str> {
        self.child(name).map(|child| child.text.trim())
    }

    pub(crate) fn children<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Self> {
        self.children
            .iter()
            .filter(move |child| child.local_name() == name)
    }
}

pub(crate) fn parse_xml(bytes: &[u8]) -> Result<XmlElement, MavenError> {
    if bytes.len() > MAX_XML_BYTES {
        return Err(MavenError::InvalidXml("document exceeds size limit".to_owned()));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| MavenError::InvalidXml("document is not valid UTF-8".to_owned()))?;
    let body = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut parser = Parser { src: body, pos: 0, element_count: 0 };
    parser.parse_document()
}

/// Escapes XML character data so rendered metadata cannot break structure.
pub fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    element_count: usize,
}

impl<'a> Parser<'a> {
    fn remaining(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn skip_prolog_and_ws(&mut self) -> Result<(), MavenError> {
        loop {
            let trimmed = self.remaining().trim_start();
            self.pos = self.src.len() - trimmed.len();
            if self.remaining().starts_with("<?") {
                self.skip_until("?>", "unterminated processing instruction".to_owned())?;
            } else if self.remaining().starts_with("<!--") {
                self.skip_until("-->", "unterminated XML comment".to_owned())?;
            } else if starts_with_ignore_ascii_case(self.remaining(), "<!DOCTYPE")
                || starts_with_ignore_ascii_case(self.remaining(), "<!ENTITY")
            {
                return Err(MavenError::InvalidXml(
                    "DOCTYPE and ENTITY declarations are forbidden".to_owned(),
                ));
            } else {
                return Ok(());
            }
        }
    }

    fn skip_until(&mut self, marker: &str, err_msg: String) -> Result<(), MavenError> {
        let Some(offset) = self.remaining().find(marker) else {
            return Err(MavenError::InvalidXml(err_msg));
        };
        self.pos += offset + marker.len();
        Ok(())
    }

    fn parse_document(&mut self) -> Result<XmlElement, MavenError> {
        self.skip_prolog_and_ws()?;
        let root = self.parse_element(0)?;
        self.skip_prolog_and_ws()?;
        if !self.remaining().is_empty() {
            return Err(MavenError::InvalidXml("trailing content after root element".to_owned()));
        }
        Ok(root)
    }

    fn parse_element(&mut self, depth: usize) -> Result<XmlElement, MavenError> {
        if depth >= MAX_XML_DEPTH {
            return Err(MavenError::InvalidXml("XML nesting exceeds depth limit".to_owned()));
        }
        self.element_count += 1;
        if self.element_count > MAX_XML_ELEMENTS {
            return Err(MavenError::InvalidXml("XML element count exceeds limit".to_owned()));
        }
        let (name, self_closing) = self.parse_open_tag()?;
        let mut element = XmlElement { name, text: String::new(), children: Vec::new() };
        if self_closing {
            return Ok(element);
        }
        self.parse_children_into(&mut element, depth)?;
        Ok(element)
    }

    fn parse_open_tag(&mut self) -> Result<(String, bool), MavenError> {
        if !self.remaining().starts_with('<') || self.remaining().starts_with("</") {
            return Err(MavenError::InvalidXml("expected start tag".to_owned()));
        }
        self.pos += 1;
        let name_end = self
            .remaining()
            .find(|ch: char| ch.is_ascii_whitespace() || ch == '>' || ch == '/')
            .ok_or_else(|| MavenError::InvalidXml("unterminated start tag".to_owned()))?;
        let name = self.remaining()[..name_end].to_owned();
        if name.is_empty() || name.starts_with('!') || name.starts_with('?') {
            return Err(MavenError::InvalidXml("invalid XML element name".to_owned()));
        }
        self.pos += name_end;
        let close_offset = self.find_tag_end()?;
        let tag_tail = &self.remaining()[..close_offset];
        let trimmed_tail = tag_tail.trim_end();
        let (attr_section, self_closing) = match trimmed_tail.strip_suffix('/') {
            Some(before_slash) => (before_slash, true),
            None => (trimmed_tail, false),
        };
        validate_start_tag_attributes(attr_section)?;
        self.pos += close_offset + 1;
        Ok((name, self_closing))
    }

    fn find_tag_end(&self) -> Result<usize, MavenError> {
        let mut quote: Option<char> = None;
        for (idx, ch) in self.remaining().char_indices() {
            match quote {
                Some(q) if ch == q => quote = None,
                Some(_) => {}
                None if ch == '"' || ch == '\'' => quote = Some(ch),
                None if ch == '>' => return Ok(idx),
                None => {}
            }
        }
        Err(MavenError::InvalidXml("unterminated start tag".to_owned()))
    }

    fn parse_children_into(
        &mut self,
        element: &mut XmlElement,
        depth: usize,
    ) -> Result<(), MavenError> {
        loop {
            if self.remaining().is_empty() {
                return Err(MavenError::InvalidXml(format!("unclosed element <{}>", element.name)));
            }
            if self.remaining().starts_with("</") {
                return self.consume_close_tag(&element.name);
            }
            self.consume_child_token(element, depth)?;
        }
    }

    fn consume_child_token(
        &mut self,
        element: &mut XmlElement,
        depth: usize,
    ) -> Result<(), MavenError> {
        if self.remaining().starts_with("<!--") {
            self.skip_until("-->", "unterminated XML comment".to_owned())
        } else if self.remaining().starts_with("<?") {
            self.skip_until("?>", "unterminated processing instruction".to_owned())
        } else if self.remaining().starts_with("<![CDATA[") {
            self.consume_cdata(&mut element.text)
        } else if starts_with_ignore_ascii_case(self.remaining(), "<!DOCTYPE")
            || starts_with_ignore_ascii_case(self.remaining(), "<!ENTITY")
        {
            Err(MavenError::InvalidXml("DOCTYPE and ENTITY declarations are forbidden".to_owned()))
        } else if self.remaining().starts_with('<') {
            let child = self.parse_element(depth + 1)?;
            element.children.push(child);
            Ok(())
        } else {
            self.consume_text(&mut element.text)
        }
    }

    fn consume_cdata(&mut self, out: &mut String) -> Result<(), MavenError> {
        self.pos += "<![CDATA[".len();
        let Some(end) = self.remaining().find("]]>") else {
            return Err(MavenError::InvalidXml("unterminated CDATA section".to_owned()));
        };
        out.push_str(&self.remaining()[..end]);
        self.pos += end + "]]>".len();
        Ok(())
    }

    fn consume_text(&mut self, out: &mut String) -> Result<(), MavenError> {
        let next_tag = self
            .remaining()
            .find('<')
            .unwrap_or_else(|| self.remaining().len());
        let raw = &self.remaining()[..next_tag];
        self.pos += next_tag;
        decode_entities_into(raw, out)
    }

    fn consume_close_tag(&mut self, expected: &str) -> Result<(), MavenError> {
        self.pos += 2;
        let Some(end) = self.remaining().find('>') else {
            return Err(MavenError::InvalidXml("unterminated close tag".to_owned()));
        };
        let actual = self.remaining()[..end].trim();
        if actual != expected {
            return Err(MavenError::InvalidXml(format!(
                "mismatched close tag </{actual}> for <{expected}>",
            )));
        }
        self.pos += end + 1;
        Ok(())
    }
}

fn decode_entities_into(raw: &str, out: &mut String) -> Result<(), MavenError> {
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(semi) = after.find(';') else {
            return Err(MavenError::InvalidXml("unterminated XML entity reference".to_owned()));
        };
        out.push(decode_entity(&after[..semi])?);
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    Ok(())
}

fn decode_entity(entity: &str) -> Result<char, MavenError> {
    match entity {
        "lt" => Ok('<'),
        "gt" => Ok('>'),
        "amp" => Ok('&'),
        "apos" => Ok('\''),
        "quot" => Ok('"'),
        other => decode_numeric_entity(other),
    }
}

fn decode_numeric_entity(entity: &str) -> Result<char, MavenError> {
    let digits = entity
        .strip_prefix('#')
        .ok_or_else(|| MavenError::InvalidXml(format!("unsupported XML entity &{entity};")))?;
    let code = if let Some(hex) = digits
        .strip_prefix('x')
        .or_else(|| digits.strip_prefix('X'))
    {
        u32::from_str_radix(hex, 16)
    } else {
        digits.parse::<u32>()
    }
    .map_err(|_| MavenError::InvalidXml(format!("invalid character reference &#{digits};")))?;
    char::from_u32(code)
        .ok_or_else(|| MavenError::InvalidXml(format!("invalid Unicode scalar {code}")))
}

fn validate_start_tag_attributes(attrs: &str) -> Result<(), MavenError> {
    let mut rest = attrs;
    loop {
        let trimmed = rest.trim_start();
        if trimmed.is_empty() {
            return Ok(());
        }
        if trimmed.len() == rest.len() {
            return Err(MavenError::InvalidXml(
                "missing whitespace before XML attribute".to_owned(),
            ));
        }
        let Some((name, after_name)) = split_attr_name(trimmed) else {
            return Err(MavenError::InvalidXml("invalid XML attribute name".to_owned()));
        };
        if name.starts_with(|ch: char| ch.is_ascii_digit() || matches!(ch, '.' | '-')) {
            return Err(MavenError::InvalidXml("invalid XML attribute name".to_owned()));
        }
        let after_eq = after_name
            .trim_start()
            .strip_prefix('=')
            .ok_or_else(|| MavenError::InvalidXml("missing '=' in XML attribute".to_owned()))?
            .trim_start();
        rest = skip_quoted_attr_value(after_eq)?;
    }
}

fn split_attr_name(input: &str) -> Option<(&str, &str)> {
    let len = input
        .find(|ch: char| ch.is_ascii_whitespace() || ch == '=')
        .unwrap_or(input.len());
    let name = &input[..len];
    (!name.is_empty() && !name.contains('<')).then_some((name, &input[len..]))
}

fn skip_quoted_attr_value(input: &str) -> Result<&str, MavenError> {
    let mut chars = input.char_indices();
    let Some((_, quote @ ('"' | '\''))) = chars.next() else {
        return Err(MavenError::InvalidXml("XML attribute value must be quoted".to_owned()));
    };
    for (idx, ch) in chars {
        if ch == '<' {
            return Err(MavenError::InvalidXml("'<' is forbidden inside XML attribute".to_owned()));
        }
        if ch == quote {
            return Ok(&input[idx + ch.len_utf8()..]);
        }
    }
    Err(MavenError::InvalidXml("unterminated XML attribute value".to_owned()))
}

fn starts_with_ignore_ascii_case(haystack: &str, prefix: &str) -> bool {
    haystack
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}
