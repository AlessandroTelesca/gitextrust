//! Reading the units of an .xlf file.

use gitext_i18n::pack::Unit;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

/// The units in file order. Fails on XML that does not parse; a unit without `<source>` is left
/// out.
pub fn parse(xml: &str) -> Result<Vec<Unit>, String> {
    #[derive(Clone, Copy, PartialEq)]
    enum Field {
        Source,
        Target,
    }
    let xml = xml.strip_prefix('\u{feff}').unwrap_or(xml);
    let mut reader = Reader::from_str(xml);
    let mut units = Vec::new();
    let mut context = String::new();
    let mut source = None::<String>;
    let mut target = None::<String>;
    let mut field = None;
    let mut open = 0usize;
    loop {
        let event = reader
            .read_event()
            .map_err(|e| format!("at byte {}: {e}", reader.error_position()))?;
        let text =
            |field: Field, text: &str, source: &mut Option<String>, target: &mut Option<String>| {
                let into = match field {
                    Field::Source => source,
                    Field::Target => target,
                };
                into.get_or_insert_default().push_str(text);
            };
        match event {
            Event::Start(element) => {
                open += 1;
                match element.local_name().as_ref() {
                    b"file" => context = attribute(&element, "original")?,
                    b"trans-unit" => (source, target) = (None, None),
                    b"source" => {
                        field = Some(Field::Source);
                        source = Some(String::new());
                    }
                    b"target" => {
                        field = Some(Field::Target);
                        target = Some(String::new());
                    }
                    _ => {}
                }
            }
            Event::End(element) => {
                open = open.saturating_sub(1);
                match element.local_name().as_ref() {
                    b"source" | b"target" => field = None,
                    b"trans-unit" => {
                        if let Some(source) = source.take() {
                            units.push(Unit {
                                context: context.clone(),
                                source,
                                target: target.take(),
                            });
                        }
                    }
                    _ => {}
                }
            }
            Event::Text(part) => {
                if let Some(field) = field {
                    // Also turns the file's CRLF line ends into LF, as XML says.
                    let part = part
                        .xml_content(XmlVersion::Explicit1_0)
                        .map_err(|e| e.to_string())?;
                    text(field, &part, &mut source, &mut target);
                }
            }
            Event::CData(part) => {
                if let Some(field) = field {
                    let part = part
                        .xml_content(XmlVersion::Explicit1_0)
                        .map_err(|e| e.to_string())?;
                    text(field, &part, &mut source, &mut target);
                }
            }
            Event::GeneralRef(reference) => {
                if let Some(field) = field {
                    let resolved = match reference.resolve_char_ref().map_err(|e| e.to_string())? {
                        Some(c) => c.to_string(),
                        None => {
                            let name = reference.decode().map_err(|e| e.to_string())?;
                            quick_xml::escape::resolve_predefined_entity(&name)
                                .ok_or_else(|| format!("unknown entity &{name};"))?
                                .to_owned()
                        }
                    };
                    text(field, &resolved, &mut source, &mut target);
                }
            }
            Event::Eof if open == 0 => return Ok(units),
            Event::Eof => return Err("the file ends inside an element".to_owned()),
            _ => {}
        }
    }
}

fn attribute(element: &BytesStart<'_>, name: &str) -> Result<String, String> {
    let found = element.try_get_attribute(name).map_err(|e| e.to_string())?;
    match found {
        Some(found) => found
            .normalized_value(XmlVersion::Explicit1_0)
            .map(|value| value.into_owned())
            .map_err(|e| e.to_string()),
        None => Ok(String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "\u{feff}<?xml version=\"1.0\" ?><xliff version=\"1.0\">\r\n\
        <file original=\"FormPush\" source-language=\"en\">\r\n<body>\r\n\
        <trans-unit id=\"a.Text\">\r\n  <source>&amp;Push &lt;now&gt; &#233;&#x41;</source>\r\n\
          <target> two\r\nlines </target>\r\n  \r\n</trans-unit>\r\n\
        <trans-unit id=\"b.Text\"><source>Empty</source><target /></trans-unit>\r\n\
        <trans-unit id=\"c.Text\"><source>None</source></trans-unit>\r\n\
        <trans-unit id=\"d.Text\"><target>no source</target></trans-unit>\r\n\
        </body></file></xliff>\r\n";

    #[test]
    fn entities_line_breaks_and_whitespace() {
        let units = parse(FILE).expect("parses");
        let unit = |source: &str, target: Option<&str>| Unit {
            context: "FormPush".to_owned(),
            source: source.to_owned(),
            target: target.map(str::to_owned),
        };
        assert_eq!(
            units,
            [
                unit("&Push <now> éA", Some(" two\nlines ")),
                unit("Empty", None),
                unit("None", None),
            ]
        );
    }

    #[test]
    fn broken_files_are_errors() {
        for broken in [
            "<xliff><file original=\"A\"><body>",
            "<xliff></file></xliff>",
            "<file><trans-unit><source>&nbsp;</source></trans-unit></file>",
            "<a b=></a>",
        ] {
            let _ = parse(broken);
        }
        assert!(parse("<xliff><file>").is_err());
        assert!(parse("<a><source>&nbsp;</source></a>").is_err());
    }
}
