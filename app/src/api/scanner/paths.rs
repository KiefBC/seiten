//! Only translate explicitly scoped, component-aligned library prefixes.
pub(super) fn segments(path: &str, separator: char) -> Option<Vec<&str>> {
    let parts = path.split(separator).collect::<Vec<_>>();
    parts
        .iter()
        .all(|s| !matches!(*s, "" | "." | "..") && !s.contains(['\0', '/', '\\', ':']))
        .then_some(parts)
}

pub(super) fn absolute(path: &str) -> Option<Vec<&str>> {
    let (head, tail, sep) = if let Some(s) = path.strip_prefix('/') {
        ("/", s, '/')
    } else if let Some(s) = path.strip_prefix("\\\\") {
        if !s.contains('\\') {
            return None;
        }
        ("\\\\", s, '\\')
    } else if path.as_bytes().first()?.is_ascii_alphabetic() && path.get(1..3) == Some(":\\") {
        (&path[..2], &path[3..], '\\')
    } else {
        return None;
    };
    let mut parts = vec![head];
    parts.extend(segments(tail, sep)?);
    Some(parts)
}

pub(super) fn translate<'a>(
    path: &str,
    mappings: impl Iterator<Item = (&'a str, &'a str, &'a str)>,
) -> Result<(String, Vec<u8>), &'static str> {
    translate_parts(absolute(path).ok_or("unsupported")?, mappings)
}

pub(super) fn translate_parts<'a>(
    path: Vec<&str>,
    mappings: impl Iterator<Item = (&'a str, &'a str, &'a str)>,
) -> Result<(String, Vec<u8>), &'static str> {
    let mut best = 0;
    let mut result = Err("unmapped");
    for (root, prefix, relative) in mappings {
        let prefix = absolute(prefix).ok_or("unsupported")?;
        if !path.starts_with(&prefix) || prefix.len() < best {
            continue;
        }
        if prefix.len() == best {
            result = Err("ambiguous");
            continue;
        }
        best = prefix.len();
        if path.len() == best {
            result = Err("unsupported");
            continue;
        }
        let mut parts = vec![];
        if !relative.is_empty() {
            parts.push(relative);
        }
        parts.extend_from_slice(&path[best..]);
        result = Ok((root.to_owned(), parts.join("/").into_bytes()));
    }
    result
}
