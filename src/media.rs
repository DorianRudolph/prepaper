//! Figure uploads: SVG is sanitised with svg-hush; PNG, JPEG and WebP are
//! checked structurally and stripped of metadata (EXIF, XMP, text chunks),
//! which may contain personal data such as GPS positions or author names.

pub struct Processed {
    pub mime: &'static str,
    pub ext: &'static str,
    pub data: Vec<u8>,
    pub width: Option<i64>,
    pub height: Option<i64>,
}

pub fn ext_for_mime(mime: &str) -> &'static str {
    match mime {
        "image/svg+xml" => "svg",
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        _ => "bin",
    }
}

pub fn process(input: &[u8], limit: usize) -> Result<Processed, String> {
    if input.is_empty() {
        return Err("The file is empty.".into());
    }
    // Allow some slack for metadata that will be removed, but not unbounded.
    if input.len() > limit.saturating_mul(4) {
        return Err(format!("The file exceeds the limit of {}.", crate::util::fmt_bytes(limit as i64)));
    }
    let out = if input.starts_with(b"\x89PNG\r\n\x1a\n") {
        png(input)?
    } else if input.starts_with(&[0xFF, 0xD8, 0xFF]) {
        jpeg(input)?
    } else if input.len() > 12 && &input[0..4] == b"RIFF" && &input[8..12] == b"WEBP" {
        webp(input)?
    } else if looks_like_svg(input) {
        svg(input)?
    } else {
        return Err("Unsupported file type. Use SVG, PNG, JPEG or WebP.".into());
    };
    if out.data.len() > limit {
        return Err(format!(
            "The figure is {} after processing; the limit is {}.",
            crate::util::fmt_bytes(out.data.len() as i64),
            crate::util::fmt_bytes(limit as i64)
        ));
    }
    Ok(out)
}

fn looks_like_svg(input: &[u8]) -> bool {
    let head = &input[..input.len().min(4096)];
    let Ok(text) = std::str::from_utf8(head).or_else(|e| std::str::from_utf8(&head[..e.valid_up_to()])) else {
        return false;
    };
    let t = text.trim_start_matches('\u{feff}').trim_start();
    (t.starts_with("<?xml") || t.starts_with("<svg") || t.starts_with("<!--") || t.starts_with("<!DOCTYPE svg")) && text.contains("<svg")
}

fn svg(input: &[u8]) -> Result<Processed, String> {
    let mut out = Vec::new();
    let mut filter = svg_hush::Filter::new();
    // Embedded raster images are dropped: they could carry metadata we cannot inspect.
    filter.set_data_url_filter(|_| svg_hush::data_url_filter::DataUrlFilterResult::Drop);
    filter.filter(input, &mut out).map_err(|e| format!("The SVG could not be processed: {e}"))?;
    let (width, height) = svg_dimensions(&out);
    Ok(Processed { mime: "image/svg+xml", ext: "svg", data: out, width, height })
}

fn svg_dimensions(svg: &[u8]) -> (Option<i64>, Option<i64>) {
    let text = String::from_utf8_lossy(&svg[..svg.len().min(8192)]);
    let Some(start) = text.find("<svg") else { return (None, None) };
    let tag = &text[start..text[start..].find('>').map(|e| start + e).unwrap_or(text.len())];
    let attr = |name: &str| -> Option<String> {
        let re = regex::Regex::new(&format!(r#"\s{name}\s*=\s*["']([^"']*)["']"#)).ok()?;
        re.captures(tag).map(|c| c[1].to_string())
    };
    let num = |s: Option<String>| -> Option<i64> {
        let s = s?;
        let s = s.trim().trim_end_matches("px");
        s.parse::<f64>().ok().filter(|v| *v > 0.0).map(|v| v.round() as i64)
    };
    let (w, h) = (num(attr("width")), num(attr("height")));
    if w.is_some() && h.is_some() {
        return (w, h);
    }
    if let Some(vb) = attr("viewBox") {
        let p: Vec<f64> = vb.split([' ', ',']).filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect();
        if p.len() == 4 && p[2] > 0.0 && p[3] > 0.0 {
            return (Some(p[2].round() as i64), Some(p[3].round() as i64));
        }
    }
    (None, None)
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn png(input: &[u8]) -> Result<Processed, String> {
    const KEEP: &[&[u8; 4]] = &[
        b"IHDR", b"PLTE", b"IDAT", b"IEND", b"tRNS", b"gAMA", b"cHRM", b"sRGB", b"iCCP", b"sBIT", b"pHYs", b"bKGD",
        b"acTL", b"fcTL", b"fdAT",
    ];
    let bad = || "The PNG file is damaged.".to_string();
    let mut out = input[..8].to_vec();
    let mut pos = 8;
    let (mut w, mut h) = (None, None);
    let mut seen_end = false;
    while pos + 12 <= input.len() {
        let len = be32(&input[pos..]) as usize;
        let end = pos.checked_add(12).and_then(|x| x.checked_add(len)).ok_or_else(bad)?;
        if end > input.len() {
            return Err(bad());
        }
        let kind: [u8; 4] = input[pos + 4..pos + 8].try_into().unwrap();
        if &kind == b"IHDR" && len >= 8 {
            w = Some(be32(&input[pos + 8..]) as i64);
            h = Some(be32(&input[pos + 12..]) as i64);
        }
        let critical = kind[0].is_ascii_uppercase();
        if critical || KEEP.contains(&&kind) {
            out.extend_from_slice(&input[pos..end]);
        }
        pos = end;
        if &kind == b"IEND" {
            seen_end = true;
            break;
        }
    }
    if !seen_end || w.is_none() {
        return Err(bad());
    }
    Ok(Processed { mime: "image/png", ext: "png", data: out, width: w, height: h })
}

fn jpeg(input: &[u8]) -> Result<Processed, String> {
    let bad = || "The JPEG file is damaged.".to_string();
    let mut out = vec![0xFF, 0xD8];
    let mut pos = 2;
    let (mut w, mut h) = (None, None);
    loop {
        // Skip fill bytes.
        while pos < input.len() && input[pos] == 0xFF && input.get(pos + 1) == Some(&0xFF) {
            pos += 1;
        }
        if pos + 4 > input.len() || input[pos] != 0xFF {
            return Err(bad());
        }
        let marker = input[pos + 1];
        if marker == 0xD9 {
            out.extend_from_slice(&[0xFF, 0xD9]);
            break;
        }
        if (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            out.extend_from_slice(&input[pos..pos + 2]);
            pos += 2;
            continue;
        }
        let len = u16::from_be_bytes([input[pos + 2], input[pos + 3]]) as usize;
        let end = pos + 2 + len;
        if len < 2 || end > input.len() {
            return Err(bad());
        }
        let is_sof = matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
        if is_sof && len >= 7 {
            h = Some(u16::from_be_bytes([input[pos + 5], input[pos + 6]]) as i64);
            w = Some(u16::from_be_bytes([input[pos + 7], input[pos + 8]]) as i64);
        }
        // Drop APP1 (EXIF/XMP), APP13 (IPTC), other application segments and
        // comments; keep APP0 (JFIF), APP2 (ICC profile) and APP14 (Adobe colour transform).
        let drop = matches!(marker, 0xE1 | 0xE3..=0xED | 0xEF | 0xFE);
        if !drop {
            out.extend_from_slice(&input[pos..end]);
        }
        pos = end;
        if marker == 0xDA {
            // Entropy-coded data up to the end of the file is copied verbatim.
            let rest = &input[pos..];
            let eoi = rest.windows(2).rposition(|x| x == [0xFF, 0xD9]).ok_or_else(bad)?;
            out.extend_from_slice(&rest[..eoi + 2]);
            break;
        }
    }
    if w.is_none() {
        return Err(bad());
    }
    Ok(Processed { mime: "image/jpeg", ext: "jpg", data: out, width: w, height: h })
}

fn le24(b: &[u8]) -> u32 {
    b[0] as u32 | (b[1] as u32) << 8 | (b[2] as u32) << 16
}

fn webp(input: &[u8]) -> Result<Processed, String> {
    let bad = || "The WebP file is damaged.".to_string();
    let riff_len = u32::from_le_bytes(input[4..8].try_into().unwrap()) as usize;
    let total = (riff_len + 8).min(input.len());
    let mut chunks = Vec::new();
    let mut pos = 12;
    let (mut w, mut h) = (None, None);
    while pos + 8 <= total {
        let kind: [u8; 4] = input[pos..pos + 4].try_into().unwrap();
        let len = u32::from_le_bytes(input[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let padded = len + (len & 1);
        let end = pos + 8 + padded;
        if pos + 8 + len > input.len() {
            return Err(bad());
        }
        let data = &input[pos + 8..pos + 8 + len];
        match &kind {
            b"VP8X" if len >= 10 => {
                w = Some(le24(&data[4..7]) as i64 + 1);
                h = Some(le24(&data[7..10]) as i64 + 1);
            }
            b"VP8 " if len >= 10 && w.is_none() => {
                w = Some((u16::from_le_bytes([data[6], data[7]]) & 0x3FFF) as i64);
                h = Some((u16::from_le_bytes([data[8], data[9]]) & 0x3FFF) as i64);
            }
            b"VP8L" if len >= 5 && w.is_none() => {
                let bits = u32::from_le_bytes(data[1..5].try_into().unwrap());
                w = Some((bits & 0x3FFF) as i64 + 1);
                h = Some(((bits >> 14) & 0x3FFF) as i64 + 1);
            }
            _ => {}
        }
        if &kind != b"EXIF" && &kind != b"XMP " {
            let mut c = input[pos..(pos + 8 + len)].to_vec();
            if &kind == b"VP8X" && c.len() > 8 {
                // Clear the EXIF (bit 3) and XMP (bit 2) flags.
                c[8] &= !0b0000_1100;
            }
            if len & 1 == 1 {
                c.push(0);
            }
            chunks.push(c);
        }
        pos = end;
    }
    if w.is_none() {
        return Err(bad());
    }
    let body_len: usize = 4 + chunks.iter().map(|c| c.len()).sum::<usize>();
    let mut out = Vec::with_capacity(body_len + 8);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(body_len as u32).to_le_bytes());
    out.extend_from_slice(b"WEBP");
    for c in chunks {
        out.extend_from_slice(&c);
    }
    Ok(Processed { mime: "image/webp", ext: "webp", data: out, width: w, height: h })
}

/// Sanitise an uploaded file name into a figure name like `circuit.svg`.
pub fn figure_name(original: &str, ext: &str) -> String {
    let base = original.rsplit(['/', '\\']).next().unwrap_or("");
    let stem = base.rsplit_once('.').map(|(s, _)| s).unwrap_or(base);
    let mut s: String = stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '-' })
        .collect();
    while s.contains("--") {
        s = s.replace("--", "-");
    }
    let s = s.trim_matches('-');
    let s = if s.is_empty() { "figure" } else { s };
    let s: String = s.chars().take(48).collect();
    format!("{s}.{ext}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_scripts_are_removed() {
        let src = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="20" onload="alert(1)"><script>alert(2)</script><rect width="5" height="5"/></svg>"#;
        let p = process(src, 1 << 20).unwrap();
        let s = String::from_utf8(p.data).unwrap();
        assert!(!s.contains("script") && !s.contains("onload"), "{s}");
        assert_eq!((p.width, p.height), (Some(10), Some(20)));
    }

    #[test]
    fn png_text_chunks_are_dropped() {
        fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
            let mut c = (data.len() as u32).to_be_bytes().to_vec();
            c.extend_from_slice(kind);
            c.extend_from_slice(data);
            c.extend_from_slice(&[0, 0, 0, 0]);
            c
        }
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend(chunk(b"IHDR", &[0, 0, 0, 3, 0, 0, 0, 4, 8, 2, 0, 0, 0]));
        png.extend(chunk(b"tEXt", b"Author\0Someone"));
        png.extend(chunk(b"IDAT", &[1, 2, 3]));
        png.extend(chunk(b"IEND", &[]));
        let p = process(&png, 1 << 20).unwrap();
        assert!(!p.data.windows(4).any(|w| w == b"tEXt"));
        assert_eq!((p.width, p.height), (Some(3), Some(4)));
    }

    #[test]
    fn names() {
        assert_eq!(figure_name("My Circuit (v2).SVG", "svg"), "my-circuit-v2.svg");
        assert_eq!(figure_name("", "png"), "figure.png");
    }
}
