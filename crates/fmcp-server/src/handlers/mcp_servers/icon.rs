//! Server icon intake: decode, validate, hash.
//!
//! The stored form is a validated square SVG/PNG/ICO up to 64 KB (ADR-004).
//! Validation runs here, before any DB write: magic bytes must match the
//! declared mime, the image must be square, and an SVG must carry no active
//! content or external reference — a saved SVG that slips script becomes a
//! stored XSS in the console origin, so this is the one gate for it.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use fmcp_store::{MAX_ICON_BYTES, ServerIcon};
use serde::Deserialize;

use crate::api_error::ApiError;
use crate::handlers::mcp_servers::validation;

/// Wire shape: `{ "mime": "image/png", "data_base64": "iVBORw0KGgo…" }`.
#[derive(Debug, Clone, Deserialize)]
pub struct IconInput {
    pub mime: String,
    pub data_base64: String,
}

const MIME_SVG: &str = "image/svg+xml";
const MIME_PNG: &str = "image/png";
const MIME_ICO: &str = "image/x-icon";

const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

fn icon_error(reason: &str) -> ApiError {
    validation("icon", reason)
}

const ICON_RULE: &str = "must be a square SVG, PNG or ICO up to 64 KB";

/// Decode and validate one uploaded icon. Every failure is
/// `400 validation_error` naming the `icon` field.
pub fn parse(input: &IconInput) -> Result<ServerIcon, ApiError> {
    let bytes = STANDARD
        .decode(input.data_base64.trim())
        .or_else(|_| STANDARD_NO_PAD.decode(input.data_base64.trim()))
        .map_err(|_| icon_error(&format!("{ICON_RULE} (bad base64)")))?;
    if bytes.is_empty() || bytes.len() > MAX_ICON_BYTES {
        return Err(icon_error(ICON_RULE));
    }
    match input.mime.as_str() {
        MIME_PNG => validate_png(&bytes)?,
        MIME_ICO => validate_ico(&bytes)?,
        MIME_SVG => validate_svg(&bytes)?,
        _ => return Err(icon_error(ICON_RULE)),
    }
    let sha256 = hex_sha256(&bytes);
    Ok(ServerIcon {
        mime: input.mime.clone(),
        sha256,
        bytes,
    })
}

fn hex_sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn validate_png(bytes: &[u8]) -> Result<(), ApiError> {
    if !bytes.starts_with(&PNG_MAGIC) || bytes.len() < 24 {
        return Err(icon_error(&format!("{ICON_RULE} (not a PNG)")));
    }
    // IHDR is the first chunk: length(4) type(4) width(4) height(4).
    if &bytes[12..16] != b"IHDR" {
        return Err(icon_error(&format!("{ICON_RULE} (not a PNG)")));
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().expect("4 bytes"));
    let height = u32::from_be_bytes(bytes[20..24].try_into().expect("4 bytes"));
    if width == 0 || width != height {
        return Err(icon_error(&format!("{ICON_RULE} (not square)")));
    }
    Ok(())
}

fn validate_ico(bytes: &[u8]) -> Result<(), ApiError> {
    // ICONDIR: reserved(2)=0 type(2)=1 count(2)>=1, then count × 16-byte entry.
    if bytes.len() < 6 || bytes[0..2] != [0, 0] || bytes[2..4] != [1, 0] {
        return Err(icon_error(&format!("{ICON_RULE} (not an ICO)")));
    }
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    if count == 0 || bytes.len() < 6 + count * 16 {
        return Err(icon_error(&format!("{ICON_RULE} (not an ICO)")));
    }
    for i in 0..count {
        let entry = &bytes[6 + i * 16..6 + (i + 1) * 16];
        // A 0 dimension byte means 256.
        let width = if entry[0] == 0 { 256 } else { entry[0] as u16 };
        let height = if entry[1] == 0 { 256 } else { entry[1] as u16 };
        if width != height {
            return Err(icon_error(&format!("{ICON_RULE} (not square)")));
        }
    }
    Ok(())
}

/// Active-content and external-reference patterns refused in an SVG. Kept
/// as literal needles (lowercased haystack) so a stored icon can never carry
/// script, an inline handler, a foreign object or an off-origin fetch.
const SVG_FORBIDDEN: [&str; 6] = [
    "<!doctype",
    "<script",
    "foreignobject",
    "javascript:",
    "data:text/html",
    "xlink:href",
];

fn validate_svg(bytes: &[u8]) -> Result<(), ApiError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| icon_error(&format!("{ICON_RULE} (not UTF-8 SVG)")))?;
    let lower = text.to_lowercase();
    if !lower.contains("<svg") {
        return Err(icon_error(&format!("{ICON_RULE} (not an SVG)")));
    }
    if SVG_FORBIDDEN.iter().any(|needle| lower.contains(needle)) {
        return Err(icon_error(&format!(
            "{ICON_RULE} (SVG must not contain script, handlers or external references)"
        )));
    }
    // Inline event handler (`onclick=`) or an external `href="http…"`.
    if has_event_handler(&lower) || has_external_href(&lower) {
        return Err(icon_error(&format!(
            "{ICON_RULE} (SVG must not contain script, handlers or external references)"
        )));
    }
    if !svg_is_square(&lower) {
        return Err(icon_error(&format!("{ICON_RULE} (not square)")));
    }
    Ok(())
}

fn has_event_handler(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    for (i, _) in lower.match_indices('o') {
        // `on` + 1..=24 letters/digits + `=`
        if !bytes[i..].starts_with(b"on") {
            continue;
        }
        let mut j = i + 2;
        let start = j;
        while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'-') {
            j += 1;
        }
        if j > start && bytes.get(j) == Some(&b'=') {
            return true;
        }
    }
    false
}

fn has_external_href(lower: &str) -> bool {
    for (i, _) in lower.match_indices("href") {
        let rest = &lower[i + 4..];
        let rest = rest.trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim_start();
        let quote = rest.chars().next();
        let value = match quote {
            Some(q @ ('"' | '\'')) => rest[1..].split(q).next().unwrap_or(""),
            _ => rest.split_whitespace().next().unwrap_or(""),
        };
        let value = value.trim();
        let external = value.starts_with("http:")
            || value.starts_with("https:")
            || value.starts_with("//")
            || value.contains("://");
        if external {
            return true;
        }
    }
    false
}

/// Square when the root `width` and `height` agree (unit suffix allowed) or
/// the `viewBox` third and fourth numbers agree.
fn svg_is_square(lower: &str) -> bool {
    let width = attr_number(lower, "width");
    let height = attr_number(lower, "height");
    if let (Some(w), Some(h)) = (width, height)
        && (w - h).abs() < f64::EPSILON
    {
        return true;
    }
    let Some(view_box) = attr_raw(lower, "viewbox") else {
        return false;
    };
    let nums: Vec<f64> = view_box
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<f64>().ok())
        .collect();
    match nums.as_slice() {
        [_, _, w, h] => (w - h).abs() < f64::EPSILON && *w > 0.0,
        _ => false,
    }
}

fn attr_raw<'a>(lower: &'a str, name: &str) -> Option<&'a str> {
    let mut from = 0usize;
    while let Some(i) = lower[from..].find(name) {
        let abs = from + i;
        from = abs + name.len();
        let before = lower.as_bytes().get(abs.wrapping_sub(1));
        let boundary = match before {
            Some(b) if b.is_ascii_alphanumeric() || *b == b'-' || *b == b':' => continue,
            _ => true,
        };
        if !boundary {
            continue;
        }
        let rest = lower[from..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim_start();
        let quote = rest.chars().next()?;
        if quote != '"' && quote != '\'' {
            continue;
        }
        return rest[1..].split(quote).next();
    }
    None
}

fn attr_number(lower: &str, name: &str) -> Option<f64> {
    let raw = attr_raw(lower, name)?;
    let digits: String = raw
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    digits.parse::<f64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(body: &str) -> IconInput {
        IconInput {
            mime: MIME_SVG.into(),
            data_base64: STANDARD.encode(body.as_bytes()),
        }
    }

    #[test]
    fn square_svg_with_viewbox_is_accepted() {
        let input = svg(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M0 0h24v24H0z"/></svg>"#,
        );
        let icon = parse(&input).expect("square svg accepted");
        assert_eq!(icon.mime, MIME_SVG);
        assert_eq!(icon.sha256.len(), 64);
    }

    #[test]
    fn square_svg_with_width_height_is_accepted() {
        let input = svg(r#"<svg width="40px" height="40px"></svg>"#);
        assert!(parse(&input).is_ok());
    }

    #[test]
    fn script_doctype_handler_and_external_href_are_rejected() {
        for body in [
            r#"<svg viewBox="0 0 4 4"><script>alert(1)</script></svg>"#,
            r#"<!DOCTYPE svg><svg viewBox="0 0 4 4"></svg>"#,
            r#"<svg viewBox="0 0 4 4" onload="alert(1)"></svg>"#,
            r#"<svg viewBox="0 0 4 4"><image href="https://evil.example/x.png"/></svg>"#,
            r#"<svg viewBox="0 0 4 4"><foreignObject/></svg>"#,
        ] {
            assert!(parse(&svg(body)).is_err(), "must reject: {body}");
        }
    }

    #[test]
    fn non_square_and_unknown_mime_are_rejected() {
        assert!(parse(&svg(r#"<svg viewBox="0 0 24 12"></svg>"#)).is_err());
        assert!(parse(&svg(r#"<svg viewBox="0 0 24 24"></svg>"#)).is_ok());
        let webp = IconInput {
            mime: "image/webp".into(),
            data_base64: STANDARD.encode(b"RIFF....WEBP"),
        };
        assert!(parse(&webp).is_err());
    }

    #[test]
    fn png_dimensions_gate_square_and_size() {
        let mut png = Vec::new();
        png.extend_from_slice(&PNG_MAGIC);
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&32u32.to_be_bytes());
        png.extend_from_slice(&32u32.to_be_bytes());
        let ok = IconInput {
            mime: MIME_PNG.into(),
            data_base64: STANDARD.encode(&png),
        };
        assert!(parse(&ok).is_ok());

        let mut wide = png.clone();
        wide[20..24].copy_from_slice(&16u32.to_be_bytes());
        let bad = IconInput {
            mime: MIME_PNG.into(),
            data_base64: STANDARD.encode(&wide),
        };
        assert!(parse(&bad).is_err());

        let oversize = IconInput {
            mime: MIME_PNG.into(),
            data_base64: STANDARD.encode(vec![0u8; MAX_ICON_BYTES + 1]),
        };
        assert!(parse(&oversize).is_err());
    }
}
