//! Paginated PDF renderer with an embedded, Unicode-mapped Noto Sans font.
use std::collections::BTreeMap;
use std::fmt::Write;
const FONT: &[u8] = include_bytes!("../assets/NotoSans-Regular.ttf");
const LINES_PER_PAGE: usize = 45;
const MAX_LINE_UNITS: u32 = 49_500; // 495 points at 10pt, with font widths scaled to 1000.

fn normalized(ch: char) -> char {
    if ch.is_control() { ' ' } else { ch }
}
fn scaled_width(face: &ttf_parser::Face<'_>, ch: char) -> u32 {
    let glyph = face.glyph_index(ch).unwrap_or(ttf_parser::GlyphId(0));
    let width = face.glyph_hor_advance(glyph).unwrap_or(face.units_per_em());
    u32::from(width) * 1000 / u32::from(face.units_per_em())
}
fn wrapped_lines(face: &ttf_parser::Face<'_>, lines: &[String]) -> Vec<String> {
    let mut output = Vec::new();
    for line in lines {
        let mut part = String::new();
        let mut width = 0;
        for raw in line.chars() {
            let ch = normalized(raw);
            let char_width = scaled_width(face, ch);
            if !part.is_empty() && width + char_width > MAX_LINE_UNITS {
                output.push(std::mem::take(&mut part));
                width = 0;
            }
            part.push(ch);
            width += char_width;
        }
        output.push(part);
    }
    output
}
fn utf16_hex(ch: char) -> String {
    let mut bytes = [0u16; 2];
    let mut result = String::new();
    for unit in ch.encode_utf16(&mut bytes) {
        write!(result, "{unit:04X}").unwrap();
    }
    result
}
fn encode_text(text: &str, codes: &BTreeMap<char, u16>) -> String {
    let mut result = String::with_capacity(text.len() * 4);
    for raw in text.chars() {
        let ch = normalized(raw);
        let code = codes.get(&ch).copied().unwrap_or(0);
        write!(result, "{code:04X}").unwrap();
    }
    result
}
fn stream(data: &[u8], additional: &str) -> Vec<u8> {
    let mut out = format!("<< /Length {} {} >>\nstream\n", data.len(), additional).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// Render the supplied lines in order; unsupported glyphs remain extractable via ToUnicode.
pub fn render(title: &str, lines: &[String]) -> Vec<u8> {
    let face = ttf_parser::Face::parse(FONT, 0).expect("embedded PDF font is valid");
    let physical_lines = wrapped_lines(&face, lines);
    let mut codes = BTreeMap::<char, u16>::new();
    for text in std::iter::once(title).chain(physical_lines.iter().map(String::as_str)) {
        for raw in text.chars() {
            let ch = normalized(raw);
            if !codes.contains_key(&ch) && codes.len() < usize::from(u16::MAX) {
                let code = (codes.len() + 1) as u16;
                codes.insert(ch, code);
            }
        }
    }
    let mut ordered = vec!['\0'; codes.len() + 1];
    for (ch, code) in &codes {
        ordered[usize::from(*code)] = *ch;
    }
    let mut cid_map = vec![0u8; ordered.len() * 2];
    let mut widths = String::new();
    for (index, ch) in ordered.iter().enumerate().skip(1) {
        let glyph = face.glyph_index(*ch).unwrap_or(ttf_parser::GlyphId(0)).0;
        cid_map[index * 2..index * 2 + 2].copy_from_slice(&glyph.to_be_bytes());
        write!(widths, "{} ", scaled_width(&face, *ch)).unwrap();
    }
    let mut cmap = String::from(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /PasPapanUnicode def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
    );
    for chunk in ordered[1..].chunks(100).enumerate() {
        let (block, chars) = chunk;
        writeln!(cmap, "{} beginbfchar", chars.len()).unwrap();
        for (offset, ch) in chars.iter().enumerate() {
            let code = block * 100 + offset + 1;
            writeln!(cmap, "<{code:04X}> <{}>", utf16_hex(*ch)).unwrap();
        }
        cmap.push_str("endbfchar\n");
    }
    cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
    let page_count = physical_lines.len().max(1).div_ceil(LINES_PER_PAGE);
    let kids = (0..page_count)
        .map(|index| format!("{} 0 R", 9 + index * 2))
        .collect::<Vec<_>>()
        .join(" ");
    let font_bbox = face.global_bounding_box();
    let upem = i32::from(face.units_per_em());
    let scale = |n: i16| i32::from(n) * 1000 / upem;
    let mut objects:Vec<Vec<u8>>=vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {page_count} >>").into_bytes(),
        b"<< /Type /Font /Subtype /Type0 /BaseFont /NotoSans /Encoding /Identity-H /DescendantFonts [4 0 R] /ToUnicode 6 0 R >>".to_vec(),
        format!("<< /Type /Font /Subtype /CIDFontType2 /BaseFont /NotoSans /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 5 0 R /CIDToGIDMap 7 0 R /DW 1000 /W [1 [{widths}]] >>").into_bytes(),
        format!("<< /Type /FontDescriptor /FontName /NotoSans /Flags 32 /FontBBox [{} {} {} {}] /ItalicAngle 0 /Ascent {} /Descent {} /CapHeight {} /StemV 80 /FontFile2 8 0 R >>",scale(font_bbox.x_min),scale(font_bbox.y_min),scale(font_bbox.x_max),scale(font_bbox.y_max),scale(face.ascender()),scale(face.descender()),scale(face.capital_height().unwrap_or(face.ascender()))).into_bytes(),
        stream(cmap.as_bytes(),""),stream(&cid_map,""),stream(FONT,&format!("/Length1 {}",FONT.len())),
    ];
    for page in 0..page_count {
        let content_id = 10 + page * 2;
        objects.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 3 0 R >> >> /Contents {content_id} 0 R >>").into_bytes());
        let mut text = format!(
            "BT /F1 18 Tf 50 790 Td <{}> Tj /F1 10 Tf 0 -28 Td ",
            encode_text(title, &codes)
        );
        for line in physical_lines
            .iter()
            .skip(page * LINES_PER_PAGE)
            .take(LINES_PER_PAGE)
        {
            write!(text, "<{}> Tj 0 -15 Td ", encode_text(line, &codes)).unwrap();
        }
        text.push_str("ET");
        objects.push(stream(text.as_bytes(), ""));
    }
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
        out.extend_from_slice(object);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer << /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_lines_are_paginated_and_unicode_has_a_mapping() {
        let mut lines = (1..=200)
            .map(|n| format!("ITEM-{n:03}"))
            .collect::<Vec<_>>();
        lines.push("Éléonore — résumé".to_owned());
        let pdf = render("Receipt", &lines);
        let content = String::from_utf8_lossy(&pdf);
        assert!(content.contains("/Count 5"));
        assert!(content.contains("/ToUnicode"));
        assert!(content.contains("<00E9>"));
        assert!(pdf.ends_with(b"%%EOF"));
    }
    #[test]
    fn empty_report_still_has_a_page() {
        let pdf = render("a(b)\\c", &[]);
        assert!(String::from_utf8_lossy(&pdf).contains("/Count 1"));
    }
}
