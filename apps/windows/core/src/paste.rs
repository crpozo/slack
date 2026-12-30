//! Formatted text on the clipboard (a document, an email, an AI's answer) as the Markdown a
//! message shows: apps/web/src/lib/pasteMarkdown.ts. Its plain copy would lose the bold, the
//! numbers of the lists and the code.

use std::iter::Peekable;
use std::str::CharIndices;
use std::sync::LazyLock;

use regex::Regex;

const BLOCKS: &str = " p div section article header footer blockquote table thead tbody tfoot tr ul \
    ol li h1 h2 h3 h4 h5 h6 pre hr ";
/// What makes what is around it a container: a document wraps all of it in a `<b>`.
const HOLDS: &str = " p div ul ol li h1 h2 h3 h4 h5 h6 pre table blockquote section article ";
const SKIPPED: &str = " script style head meta title noscript template link ";
/// They have nothing inside, and no end.
const EMPTY: &str = " area base br col embed hr img input link meta source track wbr ";
const MAX_COLUMNS: usize = 12;
/// Of a page copied whole, only so much is worth converting.
const MAX_BYTES: usize = 2 * 1024 * 1024;

fn is_in(list: &str, tag: &str) -> bool {
    list.split_whitespace().any(|it| it == tag)
}

/// Whether there is formatting that a plain paste would lose.
pub fn is_formatted(html: &str) -> bool {
    static RICH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)<(?:strong|b|em|i|code|pre|li|h[1-6]|kbd|samp|table)[\s>]",
            r"|font-weight:\s*(?:bold|[6-9]00)|font-style:\s*italic",
        ))
        .expect("a constant")
    });
    // Code editors copy it so: their plain text is already right.
    static EDITOR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)white-space:\s*pre").expect("a constant"));
    html.len() <= MAX_BYTES && !EDITOR.is_match(html) && RICH.is_match(html)
}

// --- Reading it --------------------------------------------------------------------------

enum Node {
    Text(String),
    Element(Element),
}

#[derive(Default)]
struct Element {
    /// In lowercase.
    tag: String,
    href: String,
    start: String,
    style: String,
    children: Vec<Node>,
}

impl Element {
    fn is(&self, list: &str) -> bool {
        is_in(list, &self.tag)
    }

    fn style(&self, name: &str) -> String {
        let rules = self
            .style
            .split(';')
            .filter_map(|rule| rule.split_once(':'));
        let mut found = rules.filter(|(key, _)| key.trim().eq_ignore_ascii_case(name));
        found
            .next_back()
            .map(|(_, value)| value.trim().to_ascii_lowercase())
            .unwrap_or_default()
    }

    fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|child| match child {
            Node::Element(element) => Some(element),
            Node::Text(_) => None,
        })
    }

    fn has(&self, fits: &dyn Fn(&Element) -> bool) -> bool {
        self.elements().any(|it| fits(it) || it.has(fits))
    }

    fn text(&self, to: &mut String) {
        for child in &self.children {
            match child {
                Node::Text(text) => to.push_str(text),
                Node::Element(it) if it.tag == "br" => to.push('\n'),
                Node::Element(it) => it.text(to),
            }
        }
    }
}

/// What a new `tag` closes that nobody closed: as browsers do.
fn closes(open: &str, tag: &str) -> bool {
    match open {
        "p" => is_in(BLOCKS, tag),
        "li" => tag == "li",
        "td" | "th" => matches!(tag, "td" | "th" | "tr" | "tbody" | "tfoot"),
        "tr" => matches!(tag, "tr" | "tbody" | "tfoot"),
        _ => false,
    }
}

fn read(html: &str) -> Element {
    let mut open = vec![Element::default()];
    let mut rest = html;
    let add = |open: &mut Vec<Element>, node: Node| {
        if let Some(parent) = open.last_mut() {
            parent.children.push(node);
        }
    };
    let close = |open: &mut Vec<Element>| {
        if open.len() > 1
            && let Some(done) = open.pop()
            && let Some(parent) = open.last_mut()
        {
            parent.children.push(Node::Element(done));
        }
    };
    while let Some(at) = rest.find('<') {
        if at > 0 {
            add(&mut open, Node::Text(decode(&rest[..at])));
        }
        rest = &rest[at..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |end| &comment[end + 3..]);
            continue;
        }
        let Some((tag, ends, after)) = tag_of(rest) else {
            // A "<" that starts nothing.
            add(&mut open, Node::Text("<".into()));
            rest = &rest[1..];
            continue;
        };
        rest = after;
        if ends {
            if let Some(at) = open
                .iter()
                .rposition(|it| it.tag == tag.tag)
                .filter(|at| *at > 0)
            {
                while open.len() > at {
                    close(&mut open);
                }
            }
            continue;
        }
        while open.last().is_some_and(|it| closes(&it.tag, &tag.tag)) {
            close(&mut open);
        }
        if tag.is(" script style title ") {
            // Whatever is inside isn't HTML.
            let end = format!("</{}", tag.tag);
            let lower = rest.to_ascii_lowercase();
            rest = lower.find(&end).map_or("", |at| &rest[at..]);
        }
        match tag.is(EMPTY) {
            true => add(&mut open, Node::Element(tag)),
            false => open.push(tag),
        }
    }
    if !rest.is_empty() {
        add(&mut open, Node::Text(decode(rest)));
    }
    while open.len() > 1 {
        close(&mut open);
    }
    open.pop().unwrap_or_default()
}

/// The tag at the start of `html`, whether it is an end, and what comes after.
fn tag_of(html: &str) -> Option<(Element, bool, &str)> {
    let mut chars = html.char_indices().peekable();
    chars.next();
    let ends = chars.next_if(|(_, c)| *c == '/').is_some();
    let declares = chars.next_if(|(_, c)| matches!(c, '!' | '?')).is_some();
    let tag = word(&mut chars, |c| {
        c.is_ascii_alphanumeric() || matches!(c, ':' | '-')
    });
    if tag.is_empty() && !declares {
        return None;
    }
    let mut element = Element {
        tag,
        ..Element::default()
    };
    loop {
        while chars
            .next_if(|(_, c)| c.is_whitespace() || *c == '/')
            .is_some()
        {}
        let (at, c) = chars.peek().copied()?;
        if c == '>' {
            return Some((element, ends, &html[at + 1..]));
        }
        let name = word(&mut chars, |c| {
            !c.is_whitespace() && !matches!(c, '=' | '>' | '/')
        });
        if name.is_empty() {
            chars.next();
            continue;
        }
        while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {}
        if chars.next_if(|(_, c)| *c == '=').is_none() {
            continue;
        }
        while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {}
        let quote = chars.next_if(|(_, c)| matches!(c, '"' | '\''));
        let value = match quote {
            Some((_, quote)) => {
                let value = raw(&mut chars, |c| c != quote);
                chars.next();
                value
            }
            None => raw(&mut chars, |c| !c.is_whitespace() && c != '>'),
        };
        let value = decode(&value);
        match name.as_str() {
            "href" => element.href = value,
            "start" => element.start = value,
            "style" => element.style = value,
            _ => {}
        }
    }
}

fn word(chars: &mut Peekable<CharIndices>, fits: impl Fn(char) -> bool) -> String {
    raw(chars, fits).to_ascii_lowercase()
}

fn raw(chars: &mut Peekable<CharIndices>, fits: impl Fn(char) -> bool) -> String {
    let mut found = String::new();
    while let Some((_, c)) = chars.next_if(|(_, c)| fits(*c)) {
        found.push(c);
    }
    found
}

/// Without its `&amp;` and the like.
fn decode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.char_indices().take(12).find(|(_, c)| *c == ';');
        let found = end.and_then(|(end, _)| Some((entity(&rest[1..end])?, end)));
        match found {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => number.parse().ok()?,
        };
        return char::from_u32(code);
    }
    let known = [
        ("amp", '&'),
        ("lt", '<'),
        ("gt", '>'),
        ("quot", '"'),
        ("apos", '\''),
        ("nbsp", '\u{a0}'),
        ("ndash", '–'),
        ("mdash", '—'),
        ("hellip", '…'),
        ("laquo", '«'),
        ("raquo", '»'),
        ("ldquo", '“'),
        ("rdquo", '”'),
        ("lsquo", '‘'),
        ("rsquo", '’'),
        ("bull", '•'),
        ("middot", '·'),
        ("aacute", 'á'),
        ("eacute", 'é'),
        ("iacute", 'í'),
        ("oacute", 'ó'),
        ("uacute", 'ú'),
        ("ntilde", 'ñ'),
        ("Aacute", 'Á'),
        ("Eacute", 'É'),
        ("Iacute", 'Í'),
        ("Oacute", 'Ó'),
        ("Uacute", 'Ú'),
        ("Ntilde", 'Ñ'),
        ("uuml", 'ü'),
        ("iquest", '¿'),
        ("iexcl", '¡'),
        ("deg", '°'),
        ("euro", '€'),
        ("copy", '©'),
        ("reg", '®'),
        ("trade", '™'),
        ("times", '×'),
        ("rarr", '→'),
        ("larr", '←'),
    ];
    known.iter().find(|(it, _)| *it == name).map(|(_, c)| *c)
}

// --- Writing it --------------------------------------------------------------------------

#[derive(Clone, Copy, Default)]
struct Marks {
    bold: bool,
    italic: bool,
    code: bool,
}

impl Marks {
    /// An element's own on top of the ones around it.
    fn of(self, it: &Element) -> Self {
        let weight = it.style("font-weight");
        let bold = match weight.as_str() {
            // Google Docs wraps the whole paste in <b style="font-weight:normal">.
            "normal" | "400" | "lighter" => false,
            "bold" | "bolder" => true,
            _ => {
                it.is(" b strong ") || weight.parse::<u32>().is_ok_and(|it| it >= 600) || self.bold
            }
        };
        let italic = match it.style("font-style").as_str() {
            "normal" => false,
            "italic" => true,
            _ => it.is(" em i ") || self.italic,
        };
        let font = it.style("font-family");
        let mono = ["monospace", "courier", "menlo", "consolas", "monaco"];
        let code =
            self.code || it.is(" code kbd samp tt ") || mono.iter().any(|name| font.contains(name));
        Self { bold, italic, code }
    }
}

/// Between marks, with the spaces at its ends outside: `** x**` isn't bold.
fn wrap(text: &str, mark: &str) -> String {
    let core = text.trim();
    if core.is_empty() {
        return text.to_owned();
    }
    let before = &text[..text.len() - text.trim_start().len()];
    let after = &text[text.trim_end().len()..];
    format!("{before}{mark}{core}{mark}{after}")
}

fn one_space(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if !c.is_whitespace() {
            out.push(c);
        } else if !space {
            out.push(' ');
        }
        space = c.is_whitespace();
    }
    out
}

fn inline(node: &Node, marks: Marks) -> String {
    let it = match node {
        Node::Text(text) => return one_space(text),
        Node::Element(it) => it,
    };
    if it.tag == "br" {
        return "\n".into();
    }
    if it.is(SKIPPED) || it.tag == "img" {
        return String::new();
    }
    let next = marks.of(it);
    let mut text: String = it
        .children
        .iter()
        .map(|child| inline(child, next))
        .collect();
    if it.is(" td th ") {
        text.push(' ');
    }
    if it.tag == "a" {
        text = link(&it.href, text);
    }
    // They open where they start, and not again in what is inside.
    if next.code {
        return match marks.code || text.contains('\n') {
            true => text,
            false => wrap(&text, "`"),
        };
    }
    if next.bold && !marks.bold {
        text = wrap(&text, "**");
    }
    if next.italic && !marks.italic {
        text = wrap(&text, "_");
    }
    text
}

/// A link's text and its address, once if they say the same.
fn link(href: &str, text: String) -> String {
    let lower = href.to_ascii_lowercase();
    if !lower.starts_with("https://") && !lower.starts_with("http://") {
        return text;
    }
    let shown = text.trim();
    if shown.is_empty() || shown == href {
        return href.to_owned();
    }
    let bare = |url: &str| {
        let lower = url.to_ascii_lowercase();
        let start = ["https://", "http://"]
            .iter()
            .find(|it| lower.starts_with(**it));
        let start = start.map_or(0, |it| it.len());
        let start = start
            + if lower[start..].starts_with("www.") {
                4
            } else {
                0
            };
        url.get(start..)
            .unwrap_or(url)
            .trim_end_matches('/')
            .to_owned()
    };
    match bare(href) == bare(shown) {
        true => href.to_owned(),
        false => format!("{shown} ({href})"),
    }
}

#[derive(Default)]
struct Writer {
    out: String,
    /// The lists it is in: the next number, for the ones that have them.
    lists: Vec<Option<u64>>,
}

impl Writer {
    fn newline(&mut self) {
        if !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
    }

    fn blank_line(&mut self) {
        self.newline();
        if !self.out.is_empty() && !self.out.ends_with("\n\n") {
            self.out.push('\n');
        }
    }

    /// What isn't blocks, on lines of its own. `marks` are the block's.
    fn flush(&mut self, nodes: &[&Node], marks: Marks, prefix: &str) {
        let text: String = nodes.iter().map(|node| inline(node, marks)).collect();
        let lines = text.split('\n').map(|line| {
            let mut line = line.trim().to_owned();
            if marks.bold {
                line = wrap(&line, "**");
            }
            if marks.italic {
                line = wrap(&line, "_");
            }
            line
        });
        let text = lines.collect::<Vec<_>>().join("\n");
        let text = text.trim();
        if text.is_empty() && prefix.is_empty() {
            return;
        }
        self.newline();
        self.out.push_str(prefix);
        self.out.push_str(text);
        self.newline();
    }

    fn walk(&mut self, parent: &Element, marks: Marks) {
        let mut run: Vec<&Node> = Vec::new();
        for child in &parent.children {
            let container = match child {
                Node::Element(it) if it.is(BLOCKS) => Some((it, true)),
                Node::Element(it) if !it.is(SKIPPED) && it.has(&|it| it.is(HOLDS)) => {
                    Some((it, false))
                }
                _ => None,
            };
            let Some((it, is_block)) = container else {
                run.push(child);
                continue;
            };
            self.flush(&std::mem::take(&mut run), marks, "");
            match is_block {
                true => self.block(it, marks),
                false => self.walk(
                    it,
                    Marks {
                        code: false,
                        ..marks.of(it)
                    },
                ),
            }
        }
        self.flush(&run, marks, "");
    }

    fn block(&mut self, it: &Element, marks: Marks) {
        let own = Marks {
            code: false,
            ..marks.of(it)
        };
        match it.tag.as_str() {
            "pre" => {
                let mut code = String::new();
                it.text(&mut code);
                self.blank_line();
                let code = code.trim_end_matches('\n');
                self.out.push_str(&format!("```\n{code}\n```"));
                self.blank_line();
            }
            "hr" => self.blank_line(),
            "ul" | "ol" => {
                let number = (it.tag == "ol").then(|| it.start.trim().parse().unwrap_or(1));
                self.lists.push(number);
                self.walk(it, marks);
                self.lists.pop();
                if self.lists.is_empty() {
                    self.blank_line();
                }
            }
            "li" => self.item(it, own),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.blank_line();
                let marks = Marks {
                    bold: true,
                    ..marks
                };
                let text: String = it
                    .children
                    .iter()
                    .map(|child| inline(child, marks))
                    .collect();
                if !text.trim().is_empty() {
                    self.out.push_str(&wrap(text.trim(), "**"));
                }
                self.blank_line();
            }
            "table" if self.table(it) => {}
            tag => {
                self.walk(it, own);
                if matches!(tag, "p" | "blockquote" | "table") {
                    self.newline();
                }
            }
        }
    }

    /// Its own text, and under it the lists it has inside.
    fn item(&mut self, it: &Element, marks: Marks) {
        let indent = "  ".repeat(self.lists.len().saturating_sub(1));
        let bullet = match self.lists.last_mut() {
            Some(Some(number)) => {
                *number += 1;
                format!("{indent}{}. ", *number - 1)
            }
            _ => format!("{indent}- "),
        };
        let (mut own, mut nested): (Vec<&Node>, Vec<&Element>) = Default::default();
        for child in &it.children {
            match child {
                Node::Element(it) if it.tag == "p" => own.extend(&it.children),
                Node::Element(it) if it.is(BLOCKS) => nested.push(it),
                _ => own.push(child),
            }
        }
        self.flush(&own, marks, &bullet);
        for it in nested {
            self.block(it, marks);
        }
    }

    /// As a table of Markdown. False: it only places things on a page, and is read through.
    fn table(&mut self, table: &Element) -> bool {
        fn rows_of<'a>(it: &'a Element, to: &mut Vec<&'a Element>) {
            for child in it.elements() {
                match child.tag.as_str() {
                    "tr" => to.push(child),
                    "thead" | "tbody" | "tfoot" => rows_of(child, to),
                    _ => {}
                }
            }
        }
        let mut found = Vec::new();
        rows_of(table, &mut found);
        let is_cell = |it: &&Element| it.is(" td th ");
        let holds = |cell: &Element| {
            let paragraphs = cell.elements().filter(|it| it.tag == "p").count();
            paragraphs > 1 || cell.has(&|it| it.is(" ul ol table h1 h2 h3 "))
        };
        if found
            .iter()
            .any(|row| row.elements().filter(is_cell).any(holds))
        {
            return false;
        }
        let rows: Vec<Vec<String>> = found
            .iter()
            .map(|row| {
                let cells = row.elements().filter(is_cell);
                cells
                    .map(|cell| {
                        let inside = cell.children.iter();
                        let text: String = inside.map(|it| inline(it, Marks::default())).collect();
                        one_space(&text).trim().replace('|', "\\|")
                    })
                    .collect::<Vec<_>>()
            })
            .filter(|cells| cells.iter().any(|cell| !cell.is_empty()))
            .collect();
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        if rows.len() < 2 || !(2..=MAX_COLUMNS).contains(&columns) {
            return false;
        }
        let line = |cells: &[String]| {
            let cells: Vec<&str> = (0..columns)
                .map(|ix| cells.get(ix).map_or("", String::as_str))
                .collect();
            format!("| {} |", cells.join(" | "))
        };
        let mut lines: Vec<String> = rows.iter().map(|cells| line(cells)).collect();
        lines.insert(1, format!("|{}", " --- |".repeat(columns)));
        self.blank_line();
        self.out.push_str(&lines.join("\n"));
        self.blank_line();
        true
    }
}

pub fn to_markdown(html: &str) -> String {
    let mut writer = Writer::default();
    writer.walk(&read(html), Marks::default());
    let mut out = String::with_capacity(writer.out.len());
    let mut empty = 0;
    for line in writer.out.lines() {
        let line = line.trim_end_matches([' ', '\t']);
        empty = if line.is_empty() { empty + 1 } else { 0 };
        if empty < 2 {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_keeps_its_bold_its_numbers_and_its_code() {
        let html = r#"
          <p><strong>Para el equipo: todo el lunes</strong><br>Sitio: example.com. Orden sugerido.</p>
          <p>Mañana (8:00 a 12:00)</p>
          <ol>
            <li><p><strong>Inventario</strong>: tabla con nombre.</p></li>
            <li><p><strong>Probar</strong>: enviar prueba.</p></li>
          </ol>
          <p>Tarde</p>
          <ol start="3"><li><p><strong>Script</strong>: leer <code>utm_source</code>, <code>gclid</code>.</p></li></ol>"#;
        let expected = "**Para el equipo: todo el lunes**\nSitio: example.com. Orden sugerido.\n\
            Mañana (8:00 a 12:00)\n1. **Inventario**: tabla con nombre.\n\
            2. **Probar**: enviar prueba.\n\nTarde\n3. **Script**: leer `utm_source`, `gclid`.";
        assert_eq!(to_markdown(html), expected);
    }

    #[test]
    fn google_docs_wraps_everything_in_a_bold_that_isnt() {
        let html = "<meta charset=\"utf-8\"><b style=\"font-weight:normal;\" id=\"guid\">\
            <p dir=\"ltr\"><span style=\"font-weight:700;\">Título</span>\
            <span style=\"font-weight:400;\"> y texto</span></p>\
            <p><span style=\"font-style:italic;\">cursiva</span></p>\
            <ul><li><p><span>uno</span></p></li><li><p><span>dos</span></p></li></ul></b>";
        assert_eq!(
            to_markdown(html),
            "**Título** y texto\n_cursiva_\n- uno\n- dos"
        );
    }

    #[test]
    fn lists_inside_lists_links_and_blocks_of_code() {
        let html = "<h2>Plan</h2><ul><li>Uno<ul><li>Uno-a</li></ul></li>\
            <li>Ver <a href=\"https://example.com/doc\">el doc</a></li></ul>\
            <pre><code>const a = 1;\nconst b = 2;</code></pre>\
            <style>p{color:red}</style><script>if (a < b) alert(1)</script>";
        assert_eq!(
            to_markdown(html),
            "**Plan**\n\n- Uno\n  - Uno-a\n- Ver el doc (https://example.com/doc)\n\n\
             ```\nconst a = 1;\nconst b = 2;\n```"
        );
        assert_eq!(
            to_markdown("<p>a<strong> negrita </strong>b"),
            "a **negrita** b"
        );
        assert_eq!(
            to_markdown("3 < 4 &amp; 5 &gt; 4&nbsp;&#8594; s&iacute;"),
            "3 < 4 & 5 > 4 → sí"
        );
    }

    #[test]
    fn a_table_of_data_is_one_and_a_pages_layout_isnt() {
        let html = "<p><b>Quito</b></p><table><thead><tr><th>Institución<th>Sitio</tr></thead>\
            <tbody><tr><td>Clínica A | B</td><td><a href=\"https://example.com/\">example.com</a>\
            </td></tr></tbody></table><p>Fin</p>";
        assert_eq!(
            to_markdown(html),
            "**Quito**\n\n| Institución | Sitio |\n| --- | --- |\n\
             | Clínica A \\| B | https://example.com/ |\n\nFin"
        );
        let layout = "<table><tr><td>Solo</td></tr><tr><td>una columna</td></tr></table>";
        assert_eq!(to_markdown(layout), "Solo\nuna columna");
    }

    #[test]
    fn plain_text_and_code_editors_are_pasted_as_they_are() {
        assert!(is_formatted("<ol><li>x</li></ol>"));
        assert!(is_formatted("<span style=\"font-weight:700\">x</span>"));
        assert!(!is_formatted("<p>nada</p>"));
        assert!(!is_formatted(
            "<div style=\"white-space: pre;\"><b>a</b></div>"
        ));
    }
}
