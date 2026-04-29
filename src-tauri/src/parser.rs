//! Heuristic filename parsing for common release naming patterns.

use regex::Regex;
use std::path::Path;

#[derive(Debug, Clone, Default)]
pub struct ParsedVideo {
    pub title: String,
    pub year: Option<u32>,
    pub resolution: Option<String>,
}

/// Strip extension and parse dots/spaces into title/year/resolution hints.
pub fn parse_video_filename(path: &Path) -> Option<ParsedVideo> {
    let stem = path.file_stem()?.to_string_lossy();
    if stem.is_empty() {
        return None;
    }

    let year_re = Regex::new(r"(?i)(19\d{2}|20\d{2})").ok()?;
    let res_re = Regex::new(r"(?i)(2160p|4320p|4k|uhd|1080p|720p|480p|576p|360p)").ok()?;

    let mut year: Option<u32> = None;
    if let Some(m) = year_re.find(&stem) {
        year = m.as_str().parse().ok();
    }

    let resolution = res_re
        .find(&stem)
        .map(|m| m.as_str().to_ascii_lowercase());

    // Remove common release tags for a cleaner search query.
    let mut cleaned = stem.to_string();
    cleaned = Regex::new(r"(?i)\b(19\d{2}|20\d{2})\b")
        .ok()?
        .replace_all(&cleaned, " ")
        .to_string();
    cleaned = Regex::new(r"(?i)\b(2160p|4320p|4k|uhd|1080p|720p|480p|576p|360p)\b")
        .ok()?
        .replace_all(&cleaned, " ")
        .to_string();
    cleaned = Regex::new(
        r"(?i)\b(bluray|bdrip|brrip|web-?dl|webrip|dvdrip|hdtv|hdr|x264|x265|hevc|h\.?264|h\.?265|aac|ac3|dts|atmos|repack|proper|extended|remastered|unrated|directors?\.?cut|imax)\b",
    )
    .ok()?
    .replace_all(&cleaned, " ")
    .to_string();
    cleaned = Regex::new(r"(?i)\b\d{3,4}p\b")
        .ok()?
        .replace_all(&cleaned, " ")
        .to_string();

    let title = cleaned
        .replace(['.', '_', '-'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_string();

    let title = if title.is_empty() {
        stem.replace(['.', '_'], " ")
    } else {
        title
    };

    Some(ParsedVideo {
        title,
        year,
        resolution,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn parses_common_pattern() {
        let p = PathBuf::from("The.Matrix.1999.1080p.BluRay.x264.YIFY.mp4");
        let v = parse_video_filename(&p).unwrap();
        assert!(v.title.to_lowercase().contains("matrix"));
        assert_eq!(v.year, Some(1999));
        assert_eq!(v.resolution.as_deref(), Some("1080p"));
    }
}
