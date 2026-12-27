//! A small element tree. The formats read here are attribute soups that vary between versions, so
//! looking fields up by name is sturdier than deriving strict types.

use quick_xml::{Reader, events::Event};

use crate::error::{Error, Result};

const MAX_DEPTH: usize = 200;

#[derive(Clone, Debug, Default)]
pub struct Element {
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub children: Vec<Element>,
    pub text: String,
}

impl Element {
    pub fn attr(&self, name: &str) -> &str {
        self.attributes.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map_or("", |(_, v)| v)
    }

    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name.eq_ignore_ascii_case(name))
    }

    /// Text of a child element, or an empty string.
    pub fn get(&self, name: &str) -> &str {
        self.child(name).map_or("", |c| c.text.trim())
    }
}

pub fn parse(text: &str) -> Result<Element> {
    let bad = |e: String| Error::Import(format!("The file is not valid XML: {e}"));
    let mut reader = Reader::from_str(text);
    let mut stack = vec![Element::default()];
    let open = |start: &quick_xml::events::BytesStart<'_>| -> Result<Element> {
        let mut element = Element {
            name: start.local_name().as_ref().to_owned(),
            ..Element::default()
        };
        for attribute in start.attributes() {
            let attribute = attribute.map_err(|e| bad(e.to_string()))?;
            let value = quick_xml::escape::unescape(&attribute.value).map_err(|e| bad(e.to_string()))?.into_owned();
            element.attributes.push((attribute.key.local_name().as_ref().to_owned(), value));
        }
        Ok(element)
    };
    loop {
        match reader.read_event().map_err(|e| bad(e.to_string()))? {
            Event::Start(start) => {
                if stack.len() > MAX_DEPTH {
                    return Err(Error::Import("The file is nested too deeply.".into()));
                }
                stack.push(open(&start)?);
            }
            Event::Empty(start) => {
                let element = open(&start)?;
                stack.last_mut().unwrap().children.push(element);
            }
            Event::End(_) => {
                let done = stack.pop().unwrap();
                let parent = stack.last_mut().ok_or_else(|| bad("unbalanced tags".into()))?;
                parent.children.push(done);
            }
            Event::Text(t) => stack.last_mut().unwrap().text.push_str(&t),
            Event::CData(t) => stack.last_mut().unwrap().text.push_str(&t),
            Event::GeneralRef(r) => {
                let entity = format!("&{};", &*r);
                let value = quick_xml::escape::unescape(&entity).map_err(|e| bad(e.to_string()))?.into_owned();
                stack.last_mut().unwrap().text.push_str(&value);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let mut root = stack.pop().filter(|_| stack.is_empty()).ok_or_else(|| bad("unexpected end".into()))?;
    if root.children.is_empty() { Err(bad("no content".into())) } else { Ok(root.children.remove(0)) }
}
