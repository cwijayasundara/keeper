//! A web page as plain text. The input is untrusted; the output still is.
use reqwest::Url;

const SKIP: &[&str] = &[
    "script", "style", "nav", "noscript", "svg", "template", "iframe",
];
const BLOCK: &[&str] = &[
    "p",
    "div",
    "li",
    "br",
    "tr",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "section",
    "article",
    "pre",
    "table",
    "ul",
    "ol",
    "header",
    "footer",
    "blockquote",
    "dt",
    "dd",
    "title",
];

pub const PAGE_CHARS: usize = 6_000;
const OPENING: usize = 1_500;
const LINE_CHUNK: usize = 300;

/// Decode the common HTML entities (named and numeric).
pub fn decode_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let end = after[1..].find(';').map(|i| i + 1);
        let mut replaced = false;
        if let Some(end) = end
            && end <= 12
        {
            {
                let entity = &after[1..end];
                let decoded: Option<String> = match entity {
                    "amp" => Some("&".into()),
                    "lt" => Some("<".into()),
                    "gt" => Some(">".into()),
                    "quot" => Some("\"".into()),
                    "apos" | "#39" => Some("'".into()),
                    "nbsp" => Some(" ".into()),
                    _ => {
                        if let Some(hex) = entity
                            .strip_prefix("#x")
                            .or_else(|| entity.strip_prefix("#X"))
                        {
                            u32::from_str_radix(hex, 16)
                                .ok()
                                .and_then(char::from_u32)
                                .map(|c| c.to_string())
                        } else if let Some(dec) = entity.strip_prefix('#') {
                            dec.parse::<u32>()
                                .ok()
                                .and_then(char::from_u32)
                                .map(|c| c.to_string())
                        } else {
                            None
                        }
                    }
                };
                if let Some(d) = decoded {
                    out.push_str(&d);
                    rest = &after[end + 1..];
                    replaced = true;
                }
            }
        }
        if !replaced {
            out.push('&');
            rest = &after[1..];
        }
    }
    out.push_str(rest);
    out
}

fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !last_space {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    out
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_lowercase();
    let mut idx = 0;
    while let Some(pos) = lower[idx..].find(name) {
        let at = idx + pos;
        let before_ok = at == 0 || !lower.as_bytes()[at - 1].is_ascii_alphanumeric();
        if !before_ok {
            idx = at + name.len();
            continue;
        }
        let rest = &tag[at + name.len()..];
        let rest_trim = rest.trim_start();
        if let Some(after_eq) = rest_trim.strip_prefix('=') {
            let value = after_eq.trim_start();
            let quote = value.chars().next()?;
            if quote == '"' || quote == '\'' {
                let end = value[1..].find(quote)?;
                return Some(decode_entities(&value[1..1 + end]));
            }
            let end = value
                .find(|c: char| c.is_whitespace() || c == '>')
                .unwrap_or(value.len());
            return Some(decode_entities(&value[..end]));
        }
        idx = at + name.len();
    }
    None
}

fn resolve_href(base: &str, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') {
        return None;
    }
    let joined = Url::parse(base).ok()?.join(href).ok()?;
    let s = joined.to_string();
    if s.starts_with("http://") || s.starts_with("https://") {
        Some(s)
    } else {
        None
    }
}

/// Reduce HTML to plain text (scripts/styles/nav removed, links kept as `text (url)`), cut at `limit` chars.
pub fn to_text(html: &str, limit: usize, base: &str) -> (String, bool) {
    let mut parts: Vec<String> = Vec::new();
    let mut skipping: usize = 0;
    let mut links: Vec<String> = Vec::new();
    let bytes = html.as_bytes();
    let mut i = 0usize;
    let mut text_start = 0usize;

    let flush_text = |from: usize, to: usize, skipping: usize, parts: &mut Vec<String>| {
        if skipping > 0 || from >= to {
            return;
        }
        let raw = &html[from..to];
        let decoded = decode_entities(raw);
        let collapsed = collapse_ws(&decoded);
        if !collapsed.is_empty() {
            parts.push(collapsed);
        }
    };

    while i < bytes.len() {
        if bytes[i] == b'<' {
            flush_text(text_start, i, skipping, &mut parts);
            let Some(rel_end) = html[i..].find('>') else {
                break;
            };
            let end = i + rel_end;
            let inner = &html[i + 1..end];
            i = end + 1;
            text_start = i;
            if inner.starts_with('!') || inner.starts_with('?') {
                continue;
            }
            let closing = inner.trim_start().starts_with('/');
            let inner = inner.trim_start_matches('/').trim_start();
            let name: String = inner
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect::<String>()
                .to_lowercase();
            if name.is_empty() {
                continue;
            }
            if SKIP.contains(&name.as_str()) {
                if closing {
                    skipping = skipping.saturating_sub(1);
                } else if !inner.ends_with('/') {
                    skipping += 1;
                }
                continue;
            }
            if BLOCK.contains(&name.as_str()) {
                parts.push("\n".into());
                continue;
            }
            if name == "a" {
                if closing {
                    if let Some(href) = links.pop()
                        && !href.is_empty()
                        && skipping == 0
                    {
                        parts.push(format!(" ({href})"));
                    }
                } else {
                    let href = attr(inner, "href")
                        .and_then(|h| resolve_href(base, &h))
                        .unwrap_or_default();
                    links.push(href);
                }
            }
        } else {
            i += 1;
        }
    }
    flush_text(text_start, html.len(), skipping, &mut parts);

    let joined = parts.concat();
    let mut lines: Vec<String> = Vec::new();
    for line in joined.split('\n') {
        let trimmed = collapse_ws(line).trim().to_string();
        if !trimmed.is_empty() {
            lines.push(trimmed);
        }
    }
    let text = lines.join("\n");
    let chars: Vec<char> = text.chars().collect();
    let cut = chars.len() > limit;
    let out: String = chars.into_iter().take(limit).collect();
    (out, cut)
}

fn keep(kept: &mut [bool], lines: &[String], size: &mut usize, n: isize, up_to: usize) {
    if n < 0 {
        return;
    }
    let n = n as usize;
    if n < lines.len() && !kept[n] {
        let len = lines[n].chars().count();
        if *size + len + 1 < up_to {
            kept[n] = true;
            *size += len + 1;
        }
    }
}

/// A long page cut to its opening and the passages around the words in `find`.
pub fn excerpt(text: &str, find: &str) -> String {
    if text.chars().count() <= PAGE_CHARS {
        return text.to_string();
    }
    let lines: Vec<String> = text
        .split('\n')
        .flat_map(|line| {
            let chars: Vec<char> = line.chars().collect();
            if chars.is_empty() {
                vec![String::new()]
            } else {
                chars
                    .chunks(LINE_CHUNK)
                    .map(|c| c.iter().collect::<String>())
                    .collect()
            }
        })
        .collect();
    let mut words: Vec<String> = Vec::new();
    for raw in find.to_lowercase().split(|c: char| !c.is_alphanumeric()) {
        if (raw.chars().count() > 2 || (!raw.is_empty() && raw.chars().all(|c| c.is_ascii_digit())))
            && !words.iter().any(|w| w == raw)
        {
            words.push(raw.to_string());
        }
    }
    let mut kept = vec![false; lines.len()];
    let mut size = 0usize;
    for n in 0..lines.len() {
        let len = lines[n].chars().count();
        if size + len >= OPENING {
            break;
        }
        keep(&mut kept, &lines, &mut size, n as isize, OPENING);
    }
    if words.is_empty() {
        for n in 0..lines.len() {
            keep(&mut kept, &lines, &mut size, n as isize, PAGE_CHARS);
        }
    } else {
        let mut scored: Vec<(usize, usize)> = lines
            .iter()
            .enumerate()
            .map(|(n, line)| {
                let lower = line.to_lowercase();
                let score = words.iter().filter(|w| lower.contains(w.as_str())).count();
                (score, n)
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        for (score, n) in scored {
            if score == 0 {
                break;
            }
            for near in [0isize, 1, -1, 2, -2] {
                keep(&mut kept, &lines, &mut size, n as isize + near, PAGE_CHARS);
            }
        }
    }
    lines
        .iter()
        .enumerate()
        .filter(|(n, _)| kept[*n])
        .map(|(_, line)| line.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
