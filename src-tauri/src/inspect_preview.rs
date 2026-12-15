//! The preview extras of `look.inspect`, for another app's preview pane (Arcade Find shows the selected row with
//! them). Pure shaping only: what the request asks for, the human-readable details and the text excerpt. Reading
//! and decoding happen in `link.rs` and `imaging.rs`.
//!
//! The request option is `thumbnail`: `true` or `{"maxSize": n}` (16 to 1024 pixels, default 256). Without it
//! `look.inspect` answers exactly as before, apart from the always-cheap `title` and `details`.

use serde_json::{json, Value};

pub const DEFAULT_MAX_SIZE: u32 = 256;
pub const MIN_MAX_SIZE: u32 = 16;
pub const MAX_MAX_SIZE: u32 = 1024;
/// Bytes read for a text excerpt.
pub const EXCERPT_READ_BYTES: u64 = 16 * 1024;
/// The excerpt keeps at most this many lines and characters.
pub const EXCERPT_LINES: usize = 20;
pub const EXCERPT_CHARS: usize = 1200;

/// The requested thumbnail size: `Ok(None)` when no preview was asked for, an error for a malformed option.
pub fn thumbnail_size(options: &Value) -> Result<Option<u32>, String> {
    let Some(option) = options.get("thumbnail") else {
        return Ok(None);
    };
    match option {
        Value::Null | Value::Bool(false) => Ok(None),
        Value::Bool(true) => Ok(Some(DEFAULT_MAX_SIZE)),
        Value::Object(fields) => match fields.get("maxSize") {
            None | Some(Value::Null) => Ok(Some(DEFAULT_MAX_SIZE)),
            Some(value) => match value.as_u64() {
                Some(n) if n > 0 => Ok(Some(
                    n.clamp(MIN_MAX_SIZE.into(), MAX_MAX_SIZE.into()) as u32
                )),
                _ => Err("thumbnail.maxSize must be a positive whole number of pixels".into()),
            },
        },
        _ => Err("thumbnail must be true or {\"maxSize\": pixels}".into()),
    }
}

/// Look's way of writing a size (1000-based, one decimal below 100: "1.2 MB"), as the preview's info panel does.
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["kB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut divisor = 1u128;
    let b = u128::from(bytes);
    for (i, unit) in UNITS.iter().enumerate() {
        divisor *= 1000;
        let tenths = (b * 10 + divisor / 2) / divisor;
        if tenths < 1000 {
            return format!("{}.{} {unit}", tenths / 10, tenths % 10);
        }
        let whole = (b + divisor / 2) / divisor;
        if whole < 1000 || i == UNITS.len() - 1 {
            return format!("{whole} {unit}");
        }
    }
    format!("{bytes} B")
}

fn format_duration(ms: u64) -> String {
    let seconds = ms / 1000;
    let (h, m, s) = (seconds / 3600, (seconds / 60) % 60, seconds % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// `[{label, value}]` from `look.inspect`'s data, in the order a person reads them. Absent facts are left out.
pub fn details(data: &Value) -> Value {
    let mut rows: Vec<(&str, String)> = Vec::new();
    let text = |key: &str| {
        data.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    if let Some(format) = text("format") {
        rows.push(("Type", format.to_uppercase()));
    } else if let Some(kind) = text("kind") {
        rows.push(("Type", kind));
    }
    if data.get("kind").and_then(Value::as_str) != Some("folder") {
        if let Some(size) = data.get("size").and_then(Value::as_u64) {
            rows.push(("Size", format_size(size)));
        }
    }
    if let (Some(w), Some(h)) = (
        data.get("width").and_then(Value::as_u64),
        data.get("height").and_then(Value::as_u64),
    ) {
        rows.push(("Dimensions", format!("{w} × {h}")));
    }
    if let Some(ms) = data.get("durationMs").and_then(Value::as_u64) {
        rows.push(("Duration", format_duration(ms)));
    }
    if let Some(tags) = data.get("tags") {
        for (key, label) in [("title", "Title"), ("artist", "Artist"), ("album", "Album")] {
            if let Some(value) = tags
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                rows.push((label, value.to_string()));
            }
        }
    }
    if let Some(family) = text("family") {
        rows.push(("Font", family));
    }
    Value::Array(
        rows.into_iter()
            .map(|(label, value)| json!({"label": label, "value": value}))
            .collect(),
    )
}

/// The first lines of a text, at most [`EXCERPT_LINES`] lines and [`EXCERPT_CHARS`] characters, with control
/// characters other than tab and newline dropped. `None` for a text with nothing to show.
pub fn excerpt(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = 0;
    for (n, line) in text.lines().enumerate() {
        if n == EXCERPT_LINES || chars >= EXCERPT_CHARS {
            break;
        }
        if n > 0 {
            out.push('\n');
        }
        for c in line.chars() {
            if chars >= EXCERPT_CHARS {
                break;
            }
            if c == '\t' || !c.is_control() {
                out.push(c);
                chars += 1;
            }
        }
    }
    let trimmed = out.trim_end();
    (!trimmed.trim().is_empty()).then(|| trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_option_is_validated_and_clamped() {
        assert_eq!(thumbnail_size(&Value::Null), Ok(None));
        assert_eq!(thumbnail_size(&json!({})), Ok(None));
        assert_eq!(thumbnail_size(&json!({"other": 1})), Ok(None));
        assert_eq!(thumbnail_size(&json!({"thumbnail": false})), Ok(None));
        assert_eq!(thumbnail_size(&json!({"thumbnail": null})), Ok(None));
        assert_eq!(thumbnail_size(&json!({"thumbnail": true})), Ok(Some(256)));
        assert_eq!(thumbnail_size(&json!({"thumbnail": {}})), Ok(Some(256)));
        assert_eq!(
            thumbnail_size(&json!({"thumbnail": {"maxSize": 128}})),
            Ok(Some(128))
        );
        assert_eq!(
            thumbnail_size(&json!({"thumbnail": {"maxSize": 4}})),
            Ok(Some(16))
        );
        assert_eq!(
            thumbnail_size(&json!({"thumbnail": {"maxSize": 99999999999u64}})),
            Ok(Some(1024))
        );
        for bad in [
            json!({"thumbnail": {"maxSize": 0}}),
            json!({"thumbnail": {"maxSize": -5}}),
            json!({"thumbnail": {"maxSize": 1.5}}),
            json!({"thumbnail": {"maxSize": "256"}}),
            json!({"thumbnail": 256}),
            json!({"thumbnail": "yes"}),
        ] {
            assert!(thumbnail_size(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn sizes_read_like_the_info_panel() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(999), "999 B");
        assert_eq!(format_size(1000), "1.0 kB");
        assert_eq!(format_size(1_234_567), "1.2 MB");
        assert_eq!(format_size(456_000_000), "456 MB");
        assert_eq!(format_size(u64::MAX), "18447 PB");
    }

    #[test]
    fn details_list_what_is_known_in_reading_order() {
        let data = json!({"kind": "audio", "format": "mp3", "size": 4_200_000, "durationMs": 3_725_000,
                          "tags": {"title": "Song", "artist": " ", "album": "LP"}});
        assert_eq!(
            details(&data),
            json!([{"label": "Type", "value": "MP3"}, {"label": "Size", "value": "4.2 MB"},
                   {"label": "Duration", "value": "1:02:05"}, {"label": "Title", "value": "Song"},
                   {"label": "Album", "value": "LP"}])
        );
        let image = json!({"kind": "image", "format": "png", "size": 10, "width": 3, "height": 2});
        assert_eq!(
            details(&image)[2],
            json!({"label": "Dimensions", "value": "3 × 2"})
        );
        let folder = json!({"kind": "folder", "format": "", "size": 0});
        assert_eq!(
            details(&folder),
            json!([{"label": "Type", "value": "folder"}])
        );
        assert_eq!(details(&json!({})), json!([]));
    }

    #[test]
    fn excerpts_are_bounded_and_clean() {
        assert_eq!(excerpt(""), None);
        assert_eq!(excerpt(" \n\n "), None);
        assert_eq!(
            excerpt("a\u{1b}[31mb\tc\r\nd\n"),
            Some("a[31mb\tc\nd".into())
        );
        let many: String = (0..100).map(|n| format!("line {n}\n")).collect();
        assert_eq!(excerpt(&many).unwrap().lines().count(), EXCERPT_LINES);
        let long = "x".repeat(5000);
        assert_eq!(excerpt(&long).unwrap().chars().count(), EXCERPT_CHARS);
    }
}
