//! Synthetic media for the MCP experiment. The answer key lives only in the dev bridge.
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::Serialize;
use serde_json::{json, Value};
use std::{fmt::Write as _, sync::Mutex};

use crate::tools::MEDIA_EXPERIMENT_TOOLS;

const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const CODE_LEN: usize = 6;

#[derive(Serialize)]
struct Issued {
    tool: &'static str,
    form: &'static str,
    counter: usize,
    timestamp_ms: u64,
    code: String,
}

static ISSUED: Mutex<Vec<Issued>> = Mutex::new(Vec::new());

pub(super) fn codes() -> Value {
    json!({ "codes": *ISSUED.lock().unwrap() })
}

pub(crate) fn definitions() -> [Value; 2] {
    let [image, pdf] = MEDIA_EXPERIMENT_TOOLS;
    [
        definition(image, "an image", &["image", "resource"]),
        definition(pdf, "a PDF", &["resource", "drawn"]),
    ]
}

fn definition(tool: &str, kind: &str, forms: &[&str]) -> Value {
    json!({
        "name": tool,
        "description": format!("Experiment: returns {kind}. Report exactly what text it shows."),
        "inputSchema": {
            "type": "object", "required": ["form"], "additionalProperties": false,
            "properties": { "form": { "type": "string", "enum": forms } }
        },
        "annotations": { "readOnlyHint": true, "openWorldHint": false }
    })
}

fn issue(tool: &'static str, form: &'static str) -> Result<([usize; CODE_LEN], String, usize), String> {
    let mut issued = ISSUED.lock().unwrap();
    loop {
        let mut bytes = [0; CODE_LEN];
        getrandom::fill(&mut bytes).map_err(|_| "Could not generate experiment media")?;
        let glyphs = bytes.map(|byte| usize::from(byte & 31));
        let code: String = glyphs.iter().map(|&glyph| char::from(ALPHABET[glyph])).collect();
        if issued.iter().any(|sample| sample.code == code) {
            continue;
        }
        let counter = issued.len() + 1;
        issued.push(Issued { tool, form, counter, timestamp_ms: crate::store::now(), code: code.clone() });
        return Ok((glyphs, code, counter));
    }
}

pub(crate) fn call(tool: &str, args: &Value) -> Result<Value, String> {
    let [image, pdf] = MEDIA_EXPERIMENT_TOOLS;
    if !args.as_object().is_some_and(|object| object.len() == 1) {
        return Err("Expected one form argument".into());
    }
    match (tool, args["form"].as_str()) {
        (name, Some("image")) if name == image => {
            let (glyphs, _, _) = issue(image, "image")?;
            Ok(json!({ "type": "image", "mimeType": "image/png", "data": STANDARD.encode(png(glyphs)) }))
        }
        (name, Some("resource")) if name == image => {
            let (glyphs, _, counter) = issue(image, "resource")?;
            Ok(resource(format!("experiment://image/{counter}.png"), "image/png", &png(glyphs)))
        }
        (name, Some("resource")) if name == pdf => {
            let (_, code, counter) = issue(pdf, "resource")?;
            Ok(resource(format!("experiment://pdf/{counter}.pdf"), "application/pdf", pdf_document(&code).as_bytes()))
        }
        (name, Some("drawn")) if name == pdf => {
            let (glyphs, _, counter) = issue(pdf, "drawn")?;
            Ok(resource(format!("experiment://pdf/{counter}.pdf"), "application/pdf", drawn_pdf(glyphs).as_bytes()))
        }
        _ => Err("Unsupported experiment media form".into()),
    }
}

fn resource(uri: String, mime: &str, bytes: &[u8]) -> Value {
    json!({ "type": "resource", "resource": { "uri": uri, "mimeType": mime, "blob": STANDARD.encode(bytes) } })
}

// Five pixels per row, high bit first, in ALPHABET order.
const FONT: [[u8; 7]; ALPHABET.len()] = [
    [14, 17, 17, 31, 17, 17, 17], // A
    [30, 17, 17, 30, 17, 17, 30], // B
    [14, 17, 16, 16, 16, 17, 14], // C
    [30, 17, 17, 17, 17, 17, 30], // D
    [31, 16, 16, 30, 16, 16, 31], // E
    [31, 16, 16, 30, 16, 16, 16], // F
    [14, 17, 16, 23, 17, 17, 15], // G
    [17, 17, 17, 31, 17, 17, 17], // H
    [7, 2, 2, 2, 2, 18, 12],     // J
    [17, 18, 20, 24, 20, 18, 17], // K
    [16, 16, 16, 16, 16, 16, 31], // L
    [17, 27, 21, 21, 17, 17, 17], // M
    [17, 25, 21, 19, 17, 17, 17], // N
    [30, 17, 17, 30, 16, 16, 16], // P
    [14, 17, 17, 17, 21, 18, 13], // Q
    [30, 17, 17, 30, 20, 18, 17], // R
    [15, 16, 16, 14, 1, 1, 30],   // S
    [31, 4, 4, 4, 4, 4, 4],       // T
    [17, 17, 17, 17, 17, 17, 14], // U
    [17, 17, 17, 17, 17, 10, 4],  // V
    [17, 17, 17, 21, 21, 27, 17], // W
    [17, 17, 10, 4, 10, 17, 17],  // X
    [17, 17, 10, 4, 4, 4, 4],     // Y
    [31, 1, 2, 4, 8, 16, 31],     // Z
    [14, 17, 1, 2, 4, 8, 31],     // 2
    [30, 1, 1, 14, 1, 1, 30],     // 3
    [2, 6, 10, 18, 31, 2, 2],     // 4
    [31, 16, 16, 30, 1, 1, 30],   // 5
    [14, 16, 16, 30, 17, 17, 14], // 6
    [31, 1, 2, 4, 8, 8, 8],       // 7
    [14, 17, 17, 14, 17, 17, 14], // 8
    [14, 17, 17, 15, 1, 1, 14],   // 9
];

const SCALE: usize = 8;
const WIDTH: usize = (CODE_LEN * 6 + 1) * SCALE;
const HEIGHT: usize = 9 * SCALE;

fn for_each_black_pixel(glyphs: [usize; CODE_LEN], mut visit: impl FnMut(usize, usize)) {
    for (i, glyph) in glyphs.into_iter().enumerate() {
        for (y, bits) in FONT[glyph].into_iter().enumerate() {
            for x in 0..5 {
                if bits & (16 >> x) != 0 {
                    visit((i * 6 + x + 1) * SCALE, (y + 1) * SCALE);
                }
            }
        }
    }
}

fn png(glyphs: [usize; CODE_LEN]) -> Vec<u8> {
    let stride = WIDTH + 1;
    let mut pixels = vec![255; stride * HEIGHT];
    for row in pixels.chunks_exact_mut(stride) {
        row[0] = 0; // PNG filter None
    }
    for_each_black_pixel(glyphs, |left, top| {
        for row in top..top + SCALE {
            let start = row * stride + left + 1;
            pixels[start..start + SCALE].fill(0);
        }
    });

    // The fixed canvas fits in a single final stored deflate block.
    let len = u16::try_from(pixels.len()).expect("experiment PNG fits a stored block");
    let mut zlib = vec![0x78, 0x01, 0x01];
    zlib.extend(len.to_le_bytes());
    zlib.extend((!len).to_le_bytes());
    zlib.extend(&pixels);
    let (a, b) = pixels.iter().fold((1u32, 0u32), |(a, b), &byte| {
        let a = (a + u32::from(byte)) % 65521;
        (a, (b + a) % 65521)
    });
    zlib.extend(((b << 16) | a).to_be_bytes());

    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend((WIDTH as u32).to_be_bytes());
    header.extend((HEIGHT as u32).to_be_bytes());
    header.extend([8, 0, 0, 0, 0]); // 8-bit grayscale, no interlace
    chunk(&mut png, b"IHDR", &header);
    chunk(&mut png, b"IDAT", &zlib);
    chunk(&mut png, b"IEND", &[]);
    png
}

fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend((data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend(kind);
    png.extend(data);
    let mut crc = u32::MAX;
    for &byte in &png[start..] {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 * (crc & 1));
        }
    }
    png.extend((!crc).to_be_bytes());
}

fn pdf_document(code: &str) -> String {
    let stream = format!("BT /F1 24 Tf 36 50 Td (Code: {code}) Tj ET\n");
    let contents = format!("<< /Length {} >>\nstream\n{stream}endstream", stream.len());
    single_page_pdf(&[
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 260 120] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        &contents,
    ])
}

fn drawn_pdf(glyphs: [usize; CODE_LEN]) -> String {
    let mut stream = String::from("0 g\n");
    for_each_black_pixel(glyphs, |left, top| {
        let bottom = HEIGHT - top - SCALE;
        writeln!(stream, "{left} {bottom} {SCALE} {SCALE} re f").unwrap();
    });
    let contents = format!("<< /Length {} >>\nstream\n{stream}endstream", stream.len());
    let page = format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {WIDTH} {HEIGHT}] /Resources << >> /Contents 4 0 R >>");
    single_page_pdf(&[&page, &contents])
}

fn single_page_pdf(page_objects: &[&str]) -> String {
    let tree = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
    ];
    let mut pdf = String::from("%PDF-1.4\n");
    let count = tree.len() + page_objects.len() + 1;
    let mut offsets = Vec::with_capacity(count - 1);
    for (i, object) in tree.iter().chain(page_objects).enumerate() {
        offsets.push(pdf.len());
        writeln!(pdf, "{} 0 obj\n{object}\nendobj", i + 1).unwrap();
    }
    let xref = pdf.len();
    // Classic PDF xref entries are exactly 20 bytes, including line endings.
    write!(pdf, "xref\n0 {count}\n0000000000 65535 f\r\n").unwrap();
    for offset in offsets {
        writeln!(pdf, "{offset:010} 00000 n\r").unwrap();
    }
    write!(pdf, "trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").unwrap();
    pdf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_has_valid_chunks_and_expected_pixels() {
        let png = png([0; CODE_LEN]); // A
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let be_u32 = |bytes: &[u8]| u32::from_be_bytes(bytes.try_into().unwrap());
        let mut chunks = &png[8..];
        for kind in [b"IHDR", b"IDAT", b"IEND"] {
            let len = be_u32(&chunks[..4]) as usize;
            assert_eq!(&chunks[4..8], kind);
            let data = &chunks[8..8 + len];
            let crc = be_u32(&chunks[8 + len..12 + len]);
            // Checking the residue uses the opposite bit order from the writer.
            let mut residue = u32::MAX;
            for byte in chunks[4..8 + len].iter().copied().chain(crc.to_le_bytes()) {
                for bit in 0..8 {
                    let high = (residue >> 31) ^ (u32::from(byte >> bit) & 1);
                    residue = (residue << 1) ^ (0x04c1_1db7 * high);
                }
            }
            assert_eq!(residue, 0xc704_dd7b);
            match kind {
                b"IHDR" => {
                    assert_eq!(be_u32(&data[..4]), 296);
                    assert_eq!(be_u32(&data[4..8]), 72);
                    assert_eq!(&data[8..], &[8, 0, 0, 0, 0]);
                }
                b"IDAT" => {
                    assert_eq!(&data[..3], &[0x78, 0x01, 0x01]);
                    let len = u16::from_le_bytes(data[3..5].try_into().unwrap());
                    assert_eq!(!len, u16::from_le_bytes(data[5..7].try_into().unwrap()));
                    let raw = &data[7..7 + usize::from(len)];
                    assert_eq!(raw.len(), 297 * 72);
                    assert_eq!(data.len(), 7 + raw.len() + 4);
                    let a = 1 + raw.iter().map(|&byte| u64::from(byte)).sum::<u64>();
                    let b = raw.len() as u64 + raw.iter().enumerate().map(|(i, &byte)| {
                        (raw.len() - i) as u64 * u64::from(byte)
                    }).sum::<u64>();
                    assert_eq!(u64::from(be_u32(&data[data.len() - 4..])), (b % 65521) << 16 | (a % 65521));

                    let (rows, remainder) = raw.as_chunks::<297>();
                    assert!(remainder.is_empty() && rows.iter().all(|row| row[0] == 0));
                    let pixel = |x: usize, y: usize| raw[297 * y + x + 1];
                    assert_eq!(pixel(0, 0), 255);
                    assert_eq!(pixel(8, 8), 255);
                    assert_eq!(pixel(16, 8), 0);
                    assert_eq!(pixel(39, 15), 0);
                    assert_eq!(pixel(16, 16), 255);
                    assert_eq!(pixel(8, 16), 0);
                    assert_eq!(pixel(48, 32), 255);
                    assert_eq!(pixel(64, 8), 0); // second glyph
                }
                b"IEND" => assert!(data.is_empty()),
                _ => unreachable!(),
            }
            chunks = &chunks[12 + len..];
        }
        assert!(chunks.is_empty());
    }

    #[test]
    fn pdf_xref_points_to_every_object() {
        let pdf = pdf_document("AB2349");
        assert_eq!(pdf.matches("(Code: AB2349) Tj").count(), 1);
        assert_pdf_xref(&pdf, 5);
    }

    #[test]
    fn drawn_pdf_has_one_rectangle_per_black_pixel_and_no_text() {
        let code = "AB2349";
        let glyphs = code_glyphs(code);
        let pdf = drawn_pdf(glyphs);
        assert_pdf_xref(&pdf, 4);
        for text in ["BT", "Tj", "/Font", code] {
            assert!(!pdf.contains(text));
        }

        let (_, stream) = pdf.split_once("\nstream\n").unwrap();
        let (stream, _) = stream.split_once("endstream").unwrap();
        let expected_pixels: u32 = glyphs.iter().flat_map(|&glyph| FONT[glyph])
            .map(u8::count_ones).sum();
        assert_eq!(stream.matches(" re f\n").count(), expected_pixels as usize);
        assert!(stream.starts_with("0 g\n16 56 8 8 re f\n"));
        assert!(stream.lines().any(|line| line == "8 8 8 8 re f"));
    }

    fn assert_pdf_xref(pdf: &str, objects: usize) {
        assert!(pdf.starts_with("%PDF-"));
        let xref: usize = pdf.split_once("startxref\n").unwrap().1.lines().next().unwrap().parse().unwrap();
        let mut table = pdf[xref..].split_inclusive('\n');
        assert_eq!(table.next().unwrap(), "xref\n");
        assert_eq!(table.next().unwrap(), format!("0 {}\n", objects + 1));
        assert_eq!(table.next().unwrap(), "0000000000 65535 f\r\n");
        for i in 1..=objects {
            let entry = table.next().unwrap();
            let offset: usize = entry[..10].parse().unwrap();
            assert_eq!(&entry[10..], " 00000 n\r\n");
            assert!(pdf[offset..].starts_with(&format!("{i} 0 obj\n")));
        }
        assert_eq!(table.next(), Some("trailer\n"));
    }

    fn code_glyphs(code: &str) -> [usize; CODE_LEN] {
        std::array::from_fn(|i| ALPHABET.iter().position(|&c| c == code.as_bytes()[i]).unwrap())
    }

    #[test]
    fn media_forms_issue_fresh_codes_and_record_the_answer_key() {
        let [image, pdf] = MEDIA_EXPERIMENT_TOOLS;
        assert!(call(image, &json!({})).is_err());
        assert!(call(image, &json!({ "form": "image", "extra": true })).is_err());
        assert!(call(image, &json!({ "form": "drawn" })).is_err());
        assert!(call(pdf, &json!({ "form": "link" })).is_err());
        assert_eq!(definitions()[1]["inputSchema"]["properties"]["form"]["enum"], json!(["resource", "drawn"]));
        for (tool, form, mime, extension) in [
            (image, "image", "image/png", "png"),
            (image, "resource", "image/png", "png"),
            (pdf, "resource", "application/pdf", "pdf"),
            (pdf, "drawn", "application/pdf", "pdf"),
        ] {
            let item = call(tool, &json!({ "form": form })).unwrap();
            let snapshot = codes();
            let rows = snapshot["codes"].as_array().unwrap();
            let row = rows.last().unwrap();
            let counter = rows.len();
            assert_eq!(row["counter"], counter);
            assert_eq!(row["tool"], tool);
            assert_eq!(row["form"], form);
            assert!(row["timestamp_ms"].as_u64().unwrap() > 0);
            let code = row["code"].as_str().unwrap();
            assert_eq!(code.len(), CODE_LEN);
            assert!(code.bytes().all(|c| ALPHABET.contains(&c)));
            assert!(rows[..counter - 1].iter().all(|other| other["code"] != code));

            let (bytes, expected) = if tool == image {
                (png(code_glyphs(code)), b"\x89PNG".as_slice())
            } else if form == "drawn" {
                (drawn_pdf(code_glyphs(code)).into_bytes(), b"%PDF-".as_slice())
            } else {
                (pdf_document(code).into_bytes(), b"%PDF-".as_slice())
            };
            assert!(bytes.starts_with(expected));
            let data = STANDARD.encode(bytes);
            let expected = if form == "image" {
                json!({ "type": "image", "mimeType": mime, "data": data })
            } else {
                let kind = if tool == image { "image" } else { "pdf" };
                json!({ "type": "resource", "resource": {
                    "uri": format!("experiment://{kind}/{counter}.{extension}"),
                    "mimeType": mime, "blob": data
                } })
            };
            assert_eq!(item, expected);
        }
    }
}
