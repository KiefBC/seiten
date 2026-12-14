use crate::MediaTrack;
use serde_json::Value;
use std::collections::HashSet;

pub(super) struct Report {
    pub version: String,
    pub container: String,
    pub duration: Option<i64>,
    pub tracks: Vec<MediaTrack>,
}

// Only technical tokens from the selected fields. Never persist raw titles,
// arbitrary tags, attachments, error text, filenames or ffprobe's JSON.
fn token(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 64
                && !matches!(*s, "unknown" | "N/A")
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" .,_()+-".contains(&b))
        })
        .map(str::to_owned)
}
fn flag(value: &Value) -> Option<bool> {
    match value.as_i64() {
        Some(1) => Some(true),
        Some(0) => Some(false),
        _ => None,
    }
}
fn language(tag: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let primary = lower.split('-').next()?;
    Some(
        match primary {
            "jpn" => "ja",
            "eng" => "en",
            "chi" | "zho" => "zh",
            "kor" => "ko",
            "fre" | "fra" => "fr",
            "ger" | "deu" => "de",
            "spa" => "es",
            "ita" => "it",
            "por" => "pt",
            "rus" => "ru",
            "ara" => "ar",
            "hin" => "hi",
            "tha" => "th",
            "und" | "zxx" | "mul" => return None,
            other if other.len() == 2 && other.bytes().all(|b| b.is_ascii_alphabetic()) => other,
            _ => return None,
        }
        .to_owned(),
    )
}

fn depth(format: &str) -> Option<i64> {
    if matches!(
        format,
        "yuv420p" | "yuv422p" | "yuv444p" | "nv12" | "rgb24" | "gray"
    ) {
        return Some(8);
    }
    let base = format
        .strip_suffix("le")
        .or_else(|| format.strip_suffix("be"))?;
    let (_, bits) = base.rsplit_once('p')?;
    bits.parse()
        .ok()
        .filter(|b| matches!(b, 9 | 10 | 12 | 14 | 16))
}

fn track(s: &Value) -> Option<MediaTrack> {
    let disposition = &s["disposition"];
    let tags = &s["tags"];
    let language_tag = token(&tags["language"])
        .filter(|t| t.len() <= 20 && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    let title = tags["title"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let title_hint = if title.contains("commentary") {
        Some("commentary")
    } else if title.contains("signs") || title.contains("songs") {
        Some("signs/songs")
    } else {
        None
    }
    .map(str::to_owned);
    let pixel_format = token(&s["pix_fmt"]);
    let explicit = s["bits_per_raw_sample"]
        .as_str()
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|v| (1..=64).contains(v));
    let bit_depth = explicit.or_else(|| depth(pixel_format.as_deref()?));
    let hdr = s["side_data_list"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| match d["side_data_type"].as_str()? {
            "Mastering display metadata" => Some("mastering"),
            "Content light level metadata" => Some("light levels"),
            "DOVI configuration record" => Some("Dolby Vision"),
            "HDR Dynamic Metadata SMPTE2094-40 (HDR10+)" => Some("HDR10+"),
            _ => None,
        })
        .take(4)
        .collect::<Vec<_>>()
        .join(", ");
    let kind = match s["codec_type"].as_str()? {
        "video" if flag(&disposition["attached_pic"]) != Some(true) => "video",
        "audio" => "audio",
        "subtitle" => "subtitle",
        _ => return None,
    };
    Some(MediaTrack {
        stream_index: s["index"].as_i64()?,
        kind: kind.into(),
        codec: token(&s["codec_name"]),
        codec_profile: token(&s["profile"]),
        width: s["width"].as_i64(),
        height: s["height"].as_i64(),
        pixel_format,
        bit_depth,
        depth_inferred: bit_depth.map(|_| explicit.is_none()),
        primaries: token(&s["color_primaries"]),
        transfer: token(&s["color_transfer"]),
        matrix: token(&s["color_space"]),
        hdr_metadata: (!hdr.is_empty()).then_some(hdr),
        channels: s["channels"].as_i64(),
        layout: token(&s["channel_layout"]),
        language: language_tag.as_deref().and_then(language),
        language_tag,
        is_default: flag(&disposition["default"]),
        forced: flag(&disposition["forced"]),
        commentary: flag(&disposition["comment"]),
        title_hint,
    })
}

pub(super) fn parse(bytes: &[u8]) -> Option<Report> {
    let json: Value = serde_json::from_slice(bytes).ok()?;
    let streams = json["streams"].as_array()?;
    if streams.len() > 128 {
        return None;
    }
    let mut indices = HashSet::new();
    let tracks: Vec<_> = streams.iter().filter_map(track).collect();
    if !tracks.iter().any(|s| s.kind == "video")
        || tracks
            .iter()
            .any(|s| s.stream_index < 0 || !indices.insert(s.stream_index))
    {
        return None;
    }
    let format = &json["format"];
    let duration = format["duration"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0 && *v < i64::MAX as f64 / 1000.)
        .map(|v| (v * 1000.).round() as i64);
    Some(Report {
        version: token(&json["program_version"]["version"])?,
        container: token(&format["format_name"])?,
        duration,
        tracks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn ten_bit_is_not_hdr_and_titles_are_private() {
        let mut stream = json!({"index":0,"codec_type":"video","pix_fmt":"yuv420p10le","tags":{"title":"private/path","language":"und"}});
        let s = track(&stream).unwrap();
        assert_eq!((s.bit_depth, s.depth_inferred), (Some(10), Some(true)));
        assert_eq!(
            (s.hdr_metadata, s.title_hint, s.language, s.forced),
            (None, None, None, None)
        );
        stream["color_transfer"] = json!("smpte2084");
        stream["side_data_list"] = json!([{"side_data_type":"Mastering display metadata"}]);
        let s = track(&stream).unwrap();
        assert_eq!(s.transfer.as_deref(), Some("smpte2084"));
        assert_eq!(s.hdr_metadata.as_deref(), Some("mastering"));
        assert!(parse(b"{}").is_none());
    }
}
