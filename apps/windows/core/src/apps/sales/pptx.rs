//! A presentation as a PowerPoint file, written here as the web does (its `pptx.ts`): a .pptx
//! is a zip of XML parts, and a deck of titles, bullets, tables and notes needs only a few of
//! them. The zip is stored, without compression, with its CRC-32.

use super::Slide;

/// Of the zip's dates: 1980-01-01 00:00, the first there is.
const LONG_AGO: u32 = 0x0021_0000;

const fn crc_table() -> [u32; 256] {
    let mut table = [0; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 == 1 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[n] = c;
        n += 1;
    }
    table
}

fn crc32(bytes: &[u8]) -> u32 {
    static TABLE: [u32; 256] = crc_table();
    let step = |crc: u32, byte: &u8| TABLE[((crc ^ u32::from(*byte)) & 0xff) as usize] ^ (crc >> 8);
    !bytes.iter().fold(!0, step)
}

struct Part {
    name: String,
    text: String,
}

fn part(name: impl Into<String>, text: String) -> Part {
    Part {
        name: name.into(),
        text,
    }
}

/// A zip with every part as it is.
fn zip(parts: &[Part]) -> Vec<u8> {
    let short = |out: &mut Vec<u8>, value: u16| out.extend(value.to_le_bytes());
    let long = |out: &mut Vec<u8>, value: u32| out.extend(value.to_le_bytes());
    let (mut out, mut index) = (Vec::new(), Vec::new());
    for part in parts {
        let (name, data) = (part.name.as_bytes(), part.text.as_bytes());
        let (offset, size) = (out.len() as u32, data.len() as u32);
        // What both headers say of it.
        let mut about = Vec::with_capacity(26);
        short(&mut about, 20); // The version it needs.
        short(&mut about, 0x0800); // Names in UTF-8.
        short(&mut about, 0); // Stored.
        long(&mut about, LONG_AGO);
        long(&mut about, crc32(data));
        long(&mut about, size);
        long(&mut about, size);
        short(&mut about, name.len() as u16);
        short(&mut about, 0); // Nothing extra.

        long(&mut out, 0x0403_4b50);
        out.extend(&about);
        out.extend(name);
        out.extend(data);

        long(&mut index, 0x0201_4b50);
        short(&mut index, 20); // The version that made it.
        index.extend(&about);
        // No comment, the first disk, and no attributes.
        index.extend([0_u8; 10]);
        long(&mut index, offset);
        index.extend(name);
    }
    let (at, count) = (out.len() as u32, parts.len() as u16);
    let size = index.len() as u32;
    out.append(&mut index);
    long(&mut out, 0x0605_4b50);
    long(&mut out, 0);
    short(&mut out, count);
    short(&mut out, count);
    long(&mut out, size);
    long(&mut out, at);
    short(&mut out, 0);
    out
}

// --- The parts ---------------------------------------------------------------------------

/// Text for an XML part: escaped, and without the characters XML 1.0 forbids.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if c < ' ' => {}
            c => out.push(c),
        }
    }
    out
}

const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const NS: &str = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main""#;
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const KIND: &str = "application/vnd.openxmlformats-officedocument";

/// `(id, type, target)`
fn relations(items: &[(String, &str, String)]) -> String {
    let items = items.iter().map(|(id, kind, target)| {
        format!(r#"<Relationship Id="{id}" Type="{REL}/{kind}" Target="{target}"/>"#)
    });
    let items: String = items.collect();
    format!(
        r#"{XML}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{items}</Relationships>"#
    )
}

fn relation(
    id: usize,
    kind: &'static str,
    target: impl Into<String>,
) -> (String, &'static str, String) {
    (format!("rId{id}"), kind, target.into())
}

// 16:9, in the unit of these files.
const WIDTH: usize = 12_192_000;
const HEIGHT: usize = 6_858_000;
const MARGIN: usize = 609_600;
const INSIDE: usize = WIDTH - 2 * MARGIN;
const ROW: usize = 420_000;

const GROUP: &str = r#"<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>"#;
const OWN_COLORS: &str = "<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>";

fn run(text: &str, size: usize, bold: bool, color: &str) -> String {
    let bold = if bold { r#" b="1""# } else { "" };
    let text = escaped(text);
    format!(
        r#"<a:r><a:rPr lang="es-EC" sz="{size}"{bold} dirty="0"><a:solidFill><a:srgbClr val="{color}"/></a:solidFill></a:rPr><a:t>{text}</a:t></a:r>"#
    )
}

fn text_box(id: usize, name: &str, top: usize, height: usize, body: &str) -> String {
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{name}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{MARGIN}" y="{top}"/><a:ext cx="{INSIDE}" cy="{height}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></p:spPr><p:txBody><a:bodyPr wrap="square" rtlCol="0"><a:normAutofit/></a:bodyPr><a:lstStyle/>{body}</p:txBody></p:sp>"#
    )
}

fn table(id: usize, rows: &[Vec<String>], top: usize) -> String {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0).max(1);
    let width = INSIDE / columns;
    let cell = |text: &str, head: bool| {
        let (ink, fill) = if head {
            ("FFFFFF", "1F6E47")
        } else {
            ("1F2937", "F3F4F6")
        };
        let text = run(text, 1200, head, ink);
        format!(
            r#"<a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p>{text}</a:p></a:txBody><a:tcPr><a:solidFill><a:srgbClr val="{fill}"/></a:solidFill></a:tcPr></a:tc>"#
        )
    };
    let lines = rows.iter().enumerate().map(|(ix, row)| {
        let cells = (0..columns).map(|at| cell(row.get(at).map_or("", String::as_str), ix == 0));
        let cells: String = cells.collect();
        format!(r#"<a:tr h="{ROW}">{cells}</a:tr>"#)
    });
    let lines: String = lines.collect();
    let grid = format!(r#"<a:gridCol w="{width}"/>"#).repeat(columns);
    let (all, tall) = (width * columns, rows.len() * ROW);
    format!(
        r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="{id}" name="Tabla"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp="1"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="{MARGIN}" y="{top}"/><a:ext cx="{all}" cy="{tall}"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblPr firstRow="1"/><a:tblGrid>{grid}</a:tblGrid>{lines}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#
    )
}

/// The first one is the cover: its texts are bigger and further down, and without bullets.
fn slide_xml(slide: &Slide, first: bool) -> String {
    let title = run(
        &slide.title,
        if first { 4000 } else { 2800 },
        true,
        "0E3B26",
    );
    let (top, height) = if first {
        (2_200_000, 1_500_000)
    } else {
        (420_000, 1_000_000)
    };
    let title = text_box(2, "Título", top, height, &format!("<a:p>{title}</a:p>"));
    let bullets = slide.bullets.iter().map(|bullet| {
        let (mark, size) = if first {
            ("", 2000)
        } else {
            let mark = r#"<a:pPr marL="285750" indent="-285750"><a:buFont typeface="Arial"/><a:buChar char="•"/></a:pPr>"#;
            (mark, 1800)
        };
        let text = run(bullet, size, false, "1F2937");
        format!("<a:p>{mark}{text}</a:p>")
    });
    let bullets: String = bullets.collect();
    let has_table = !slide.table.is_empty();
    let bullets = match bullets.is_empty() {
        true => bullets,
        false => {
            let top = if first { 3_800_000 } else { 1_500_000 };
            let height = if has_table { 1_400_000 } else { 4_600_000 };
            text_box(3, "Contenido", top, height, &bullets)
        }
    };
    let table = match has_table {
        true if bullets.is_empty() => table(4, &slide.table, 1_600_000),
        true => table(4, &slide.table, 3_100_000),
        false => String::new(),
    };
    format!(
        "{XML}<p:sld {NS}><p:cSld><p:spTree>{GROUP}{title}{bullets}{table}</p:spTree></p:cSld>{OWN_COLORS}</p:sld>"
    )
}

fn notes_xml(text: &str) -> String {
    let lines = text.split('\n').map(|line| {
        let line = escaped(line);
        format!(r#"<a:p><a:r><a:rPr lang="es-EC" dirty="0"/><a:t>{line}</a:t></a:r></a:p>"#)
    });
    let lines: String = lines.collect();
    format!(
        r#"{XML}<p:notes {NS}><p:cSld><p:spTree>{GROUP}<p:sp><p:nvSpPr><p:cNvPr id="2" name="Notas"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/>{lines}</p:txBody></p:sp></p:spTree></p:cSld>{OWN_COLORS}</p:notes>"#
    )
}

const CLR_MAP: &str = r#"<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>"#;
const BG: &str = r#"<p:bg><p:bgPr><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>"#;

fn theme() -> String {
    let fill = r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#.repeat(3);
    let line =
        r#"<a:ln w="9525"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>"#.repeat(3);
    let effect = "<a:effectStyle><a:effectLst/></a:effectStyle>".repeat(3);
    let colors = [
        ("dk1", "1F2937"),
        ("lt1", "FFFFFF"),
        ("dk2", "0E3B26"),
        ("lt2", "F3F4F6"),
        ("accent1", "40B375"),
        ("accent2", "1F6E47"),
        ("accent3", "ECB22E"),
        ("accent4", "E01E5A"),
        ("accent5", "36C5F0"),
        ("accent6", "6B7280"),
        ("hlink", "1F6E47"),
        ("folHlink", "6B7280"),
    ];
    let colors =
        colors.map(|(name, color)| format!(r#"<a:{name}><a:srgbClr val="{color}"/></a:{name}>"#));
    let colors = colors.concat();
    let font = r#"<a:latin typeface="Arial"/><a:ea typeface=""/><a:cs typeface=""/>"#;
    format!(
        r#"{XML}<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="MindfulTech"><a:themeElements><a:clrScheme name="MindfulTech">{colors}</a:clrScheme><a:fontScheme name="MindfulTech"><a:majorFont>{font}</a:majorFont><a:minorFont>{font}</a:minorFont></a:fontScheme><a:fmtScheme name="MindfulTech"><a:fillStyleLst>{fill}</a:fillStyleLst><a:lnStyleLst>{line}</a:lnStyleLst><a:effectStyleLst>{effect}</a:effectStyleLst><a:bgFillStyleLst>{fill}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"#
    )
}

/// All the parts of a file with these slides.
fn parts(slides: &[Slide]) -> Vec<Part> {
    let count = slides.len();
    let noted = |slide: &Slide| !slide.notes.trim().is_empty();
    let notes = slides.iter().any(noted);
    let of_kind = |name: &str, kind: &str| {
        format!(r#"<Override PartName="/ppt/{name}.xml" ContentType="{KIND}.{kind}+xml"/>"#)
    };

    let mut types = String::new();
    types += r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#;
    types += r#"<Default Extension="xml" ContentType="application/xml"/>"#;
    types += &of_kind("presentation", "presentationml.presentation.main");
    types += &of_kind("slideMasters/slideMaster1", "presentationml.slideMaster");
    types += &of_kind("slideLayouts/slideLayout1", "presentationml.slideLayout");
    types += &of_kind("theme/theme1", "theme");
    if notes {
        types += &of_kind("notesMasters/notesMaster1", "presentationml.notesMaster");
        types += &of_kind("theme/theme2", "theme");
    }
    for (slide, n) in slides.iter().zip(1..) {
        types += &of_kind(&format!("slides/slide{n}"), "presentationml.slide");
        if noted(slide) {
            let name = format!("notesSlides/notesSlide{n}");
            types += &of_kind(&name, "presentationml.notesSlide");
        }
    }

    // After the master and the slides come the theme and, if there are any, the notes.
    let (theme_id, notes_id) = (count + 2, count + 3);
    let ids = (0..count).map(|ix| {
        let (id, relation) = (256 + ix, ix + 2);
        format!(r#"<p:sldId id="{id}" r:id="rId{relation}"/>"#)
    });
    let ids: String = ids.collect();
    let notes_list = match notes {
        true => format!(
            r#"<p:notesMasterIdLst><p:notesMasterId r:id="rId{notes_id}"/></p:notesMasterIdLst>"#
        ),
        false => String::new(),
    };
    let mut links = vec![relation(1, "slideMaster", "slideMasters/slideMaster1.xml")];
    links.extend((0..count).map(|ix| {
        let target = format!("slides/slide{}.xml", ix + 1);
        relation(ix + 2, "slide", target)
    }));
    links.push(relation(theme_id, "theme", "theme/theme1.xml"));
    if notes {
        let target = "notesMasters/notesMaster1.xml";
        links.push(relation(notes_id, "notesMaster", target));
    }

    let mut parts = vec![
        part(
            "[Content_Types].xml",
            format!(
                r#"{XML}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">{types}</Types>"#
            ),
        ),
        part(
            "_rels/.rels",
            relations(&[relation(1, "officeDocument", "ppt/presentation.xml")]),
        ),
        part(
            "ppt/presentation.xml",
            format!(
                r#"{XML}<p:presentation {NS}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst>{notes_list}<p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx="{WIDTH}" cy="{HEIGHT}"/><p:notesSz cx="{HEIGHT}" cy="9144000"/></p:presentation>"#
            ),
        ),
        part("ppt/_rels/presentation.xml.rels", relations(&links)),
        part(
            "ppt/slideMasters/slideMaster1.xml",
            format!(
                r#"{XML}<p:sldMaster {NS}><p:cSld>{BG}<p:spTree>{GROUP}</p:spTree></p:cSld>{CLR_MAP}<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst></p:sldMaster>"#
            ),
        ),
        part(
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            relations(&[
                relation(1, "slideLayout", "../slideLayouts/slideLayout1.xml"),
                relation(2, "theme", "../theme/theme1.xml"),
            ]),
        ),
        part(
            "ppt/slideLayouts/slideLayout1.xml",
            format!(
                r#"{XML}<p:sldLayout {NS} type="blank" preserve="1"><p:cSld name="En blanco"><p:spTree>{GROUP}</p:spTree></p:cSld>{OWN_COLORS}</p:sldLayout>"#
            ),
        ),
        part(
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
            relations(&[relation(
                1,
                "slideMaster",
                "../slideMasters/slideMaster1.xml",
            )]),
        ),
        part("ppt/theme/theme1.xml", theme()),
    ];
    if notes {
        parts.push(part(
            "ppt/notesMasters/notesMaster1.xml",
            format!(
                "{XML}<p:notesMaster {NS}><p:cSld>{BG}<p:spTree>{GROUP}</p:spTree></p:cSld>{CLR_MAP}</p:notesMaster>"
            ),
        ));
        parts.push(part(
            "ppt/notesMasters/_rels/notesMaster1.xml.rels",
            relations(&[relation(1, "theme", "../theme/theme2.xml")]),
        ));
        parts.push(part("ppt/theme/theme2.xml", theme()));
    }
    for (slide, n) in slides.iter().zip(1..) {
        let mut links = vec![relation(
            1,
            "slideLayout",
            "../slideLayouts/slideLayout1.xml",
        )];
        if noted(slide) {
            let target = format!("../notesSlides/notesSlide{n}.xml");
            links.push(relation(2, "notesSlide", target));
        }
        parts.push(part(
            format!("ppt/slides/slide{n}.xml"),
            slide_xml(slide, n == 1),
        ));
        parts.push(part(
            format!("ppt/slides/_rels/slide{n}.xml.rels"),
            relations(&links),
        ));
        if noted(slide) {
            parts.push(part(
                format!("ppt/notesSlides/notesSlide{n}.xml"),
                notes_xml(&slide.notes),
            ));
            parts.push(part(
                format!("ppt/notesSlides/_rels/notesSlide{n}.xml.rels"),
                relations(&[
                    relation(1, "notesMaster", "../notesMasters/notesMaster1.xml"),
                    relation(2, "slide", format!("../slides/slide{n}.xml")),
                ]),
            ));
        }
    }
    parts
}

/// The file with these slides: 16:9, with their titles, bullets, tables and notes.
pub fn write(slides: &[Slide]) -> Vec<u8> {
    zip(&parts(slides))
}

/// What the file of a presentation is called: `Caso-de-negocio-Andina.pptx`
pub fn file_name(title: &str) -> String {
    let words = title.split(|c: char| !c.is_alphabetic() && !c.is_ascii_digit());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    let name = match words.is_empty() {
        true => "presentacion".to_owned(),
        false => words.join("-"),
    };
    format!("{name}.pptx")
}

#[cfg(test)]
mod tests {
    use super::super::roi::{Model, tests::demo};
    use super::*;

    fn deck() -> (Model, Vec<Slide>) {
        let model = Model::new(demo()).unwrap();
        let deck = model.deck("Farmacias & Cía <Andina>", "Plataforma B2B", "", "");
        (model, deck)
    }

    #[test]
    fn a_part_for_each_slide_with_its_figures() {
        let (model, deck) = deck();
        let parts = parts(&deck);
        let slides: Vec<&Part> = parts
            .iter()
            .filter(|part| part.name.starts_with("ppt/slides/slide"))
            .collect();
        assert_eq!(slides.len(), deck.len());
        let all: String = slides.iter().map(|part| part.text.as_str()).collect();
        assert!(all.contains(&model.money(model.base.net)));
        assert!(all.contains(&model.base.roi_label()));
        assert!(all.contains("Farmacias &amp; Cía &lt;Andina&gt;"));
        assert!(all.contains("<a:tbl>"));
        // Everything a slide or its notes point to is there.
        let is_there = |name: &str| parts.iter().any(|part| part.name == name);
        assert!(is_there("[Content_Types].xml"));
        for part in parts.iter().filter(|part| part.name.ends_with(".rels")) {
            for target in part.text.split("Target=\"").skip(1) {
                let target = target.split('"').next().unwrap();
                let target = match target.strip_prefix("../") {
                    Some(target) => format!("ppt/{target}"),
                    None if part.name == "_rels/.rels" => target.to_owned(),
                    None => format!("ppt/{target}"),
                };
                assert!(is_there(&target), "{target}");
            }
        }
        assert_eq!(escaped("a\u{1}\t\"b\""), "a\t&quot;b&quot;");
    }

    #[test]
    fn a_zip_that_can_be_opened() {
        // The value every description of CRC-32 gives.
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        let (_, deck) = deck();
        let (parts, bytes) = (parts(&deck), write(&deck));
        let long = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
        let short = |at: usize| u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap()) as usize;
        let end = bytes.len() - 22;
        assert_eq!(long(end), 0x0605_4b50);
        assert_eq!(short(end + 10), parts.len());
        // Each entry of the index leads to its part.
        let mut at = long(end + 16);
        assert_eq!(at + long(end + 12), end);
        for part in &parts {
            assert_eq!(long(at), 0x0201_4b50);
            let (size, name) = (long(at + 24), short(at + 28));
            let from = long(at + 42);
            assert_eq!(&bytes[at + 46..at + 46 + name], part.name.as_bytes());
            assert_eq!(long(from), 0x0403_4b50);
            assert_eq!(long(from + 14), crc32(part.text.as_bytes()) as usize);
            let data = from + 30 + name;
            assert_eq!(&bytes[data..data + size], part.text.as_bytes());
            at += 46 + name;
        }
        assert_eq!(at, end);
    }

    #[test]
    fn a_file_is_called_as_its_deck() {
        assert_eq!(file_name("Caso: Andina (2026)"), "Caso-Andina-2026.pptx");
        assert_eq!(file_name("Presentación 1"), "Presentación-1.pptx");
        assert_eq!(file_name("¿?"), "presentacion.pptx");
    }
}
