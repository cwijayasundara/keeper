//! Digest plan parsing + self-contained HTML/Markdown rendering.
use crate::settings::NewsSettings;
use crate::store::news_items::NewsItem;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DigestPick {
    pub id: i64,
    pub blurb: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DigestSection {
    pub title: String,
    pub items: Vec<DigestPick>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DigestPlan {
    pub headline: String,
    pub intro: String,
    #[serde(default)]
    pub sections: Vec<DigestSection>,
}

pub struct RenderInput<'a> {
    pub date: &'a str,
    pub window_start: i64,
    pub window_end: i64,
    pub items: &'a [NewsItem],
    /// Posts from social sources (`x` / `bluesky`), rendered in their own "Following" section.
    pub x_items: &'a [NewsItem],
    pub source_names: &'a HashMap<String, String>,
    pub settings: &'a NewsSettings,
    pub plan: Option<&'a DigestPlan>,
    pub generated_by: &'a str,
    pub fallback_reason: Option<&'a str>,
}

#[derive(Clone, Debug)]
pub struct Rendered {
    pub headline: String,
    pub markdown: String,
    pub html: String,
    /// Included item ids in display order: ranked picks first (Some(rank)), then the rest (None).
    pub ranked: Vec<(i64, Option<i64>)>,
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars()
            .take(max)
            .collect::<String>()
            .trim_end()
            .to_string()
    }
}

pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn safe_url(u: &str) -> Option<String> {
    crate::url::canonical(u, None)
}

/// Parse and validate a model reply into a plan. Strips code fences/prose around the first JSON
/// object, keeps only ids present in `items`, dedupes, caps at `top_n`, drops empty sections,
/// and returns `None` when nothing usable remains.
pub fn parse_model_plan(content: &str, items: &[NewsItem], top_n: usize) -> Option<DigestPlan> {
    let start = content.find('{')?;
    let end = content.rfind('}')?;
    if end <= start {
        return None;
    }
    let raw = &content[start..=end];
    let parsed: DigestPlan = serde_json::from_str(raw).ok()?;
    let headline = truncate(parsed.headline.trim(), 200);
    if headline.is_empty() {
        return None;
    }
    let intro = truncate(parsed.intro.trim(), 600);
    let valid: HashSet<i64> = items.iter().map(|i| i.id).collect();
    let mut seen: HashSet<i64> = HashSet::new();
    let mut sections = Vec::new();
    let mut total = 0usize;
    for sec in parsed.sections {
        if total >= top_n {
            break;
        }
        let title = truncate(sec.title.trim(), 80);
        let title = if title.is_empty() {
            "Highlights".to_string()
        } else {
            title
        };
        let mut kept = Vec::new();
        for pick in sec.items {
            if total >= top_n {
                break;
            }
            let blurb = truncate(pick.blurb.trim(), 400);
            if blurb.is_empty() || !valid.contains(&pick.id) || !seen.insert(pick.id) {
                continue;
            }
            kept.push(DigestPick { id: pick.id, blurb });
            total += 1;
        }
        if !kept.is_empty() {
            sections.push(DigestSection { title, items: kept });
        }
    }
    if sections.is_empty() {
        return None;
    }
    Some(DigestPlan {
        headline,
        intro,
        sections,
    })
}

struct Row<'a> {
    item: &'a NewsItem,
    blurb: Option<String>,
    rank: Option<i64>,
}

struct Group<'a> {
    title: String,
    rows: Vec<Row<'a>>,
}

fn source_name<'a>(names: &'a HashMap<String, String>, item: &NewsItem) -> &'a str {
    names
        .get(&item.source_id)
        .map(|s| s.as_str())
        .unwrap_or("Unknown source")
}

fn build_groups<'a>(
    input: &'a RenderInput<'a>,
    ranked_out: &mut Vec<(i64, Option<i64>)>,
) -> (String, String, Vec<Group<'a>>, bool) {
    let n_items = input.items.len() + input.x_items.len();
    let by_id: HashMap<i64, &NewsItem> = input.items.iter().map(|i| (i.id, i)).collect();
    let mut used: HashSet<i64> = HashSet::new();

    if let Some(plan) = input.plan {
        let mut groups = Vec::new();
        let mut rank = 0i64;
        for sec in &plan.sections {
            let mut rows = Vec::new();
            for pick in &sec.items {
                let Some(item) = by_id.get(&pick.id) else {
                    continue;
                };
                if !used.insert(pick.id) {
                    continue;
                }
                rank += 1;
                ranked_out.push((pick.id, Some(rank)));
                rows.push(Row {
                    item,
                    blurb: Some(pick.blurb.clone()),
                    rank: Some(rank),
                });
            }
            if !rows.is_empty() {
                groups.push(Group {
                    title: sec.title.clone(),
                    rows,
                });
            }
        }
        let mut also = Vec::new();
        for item in input.items {
            if used.insert(item.id) {
                ranked_out.push((item.id, None));
                also.push(Row {
                    item,
                    blurb: None,
                    rank: None,
                });
            }
        }
        let headline = if plan.headline.trim().is_empty() {
            format!("Daily Brief — {}", input.date)
        } else {
            plan.headline.trim().to_string()
        };
        let intro = if plan.intro.trim().is_empty() {
            format!(
                "{} new item(s) from {} source(s) in the last 24 hours.",
                n_items,
                input.source_names.len()
            )
        } else {
            plan.intro.trim().to_string()
        };
        if !also.is_empty() {
            groups.push(Group {
                title: "Also new".to_string(),
                rows: also,
            });
        }
        return (headline, intro, groups, true);
    }

    // Deterministic fallback: group by source in order of first appearance.
    let headline = if n_items == 0 {
        "Quiet day".to_string()
    } else {
        format!("Daily Brief — {}", input.date)
    };
    let intro = if n_items == 0 {
        "No new items in the last 24 hours.".to_string()
    } else {
        format!(
            "{} new item(s) from {} source(s) in the last 24 hours.",
            n_items,
            input.source_names.len()
        )
    };
    let mut groups: Vec<Group> = Vec::new();
    for item in input.items {
        ranked_out.push((item.id, None));
        let name = source_name(input.source_names, item).to_string();
        let row = Row {
            item,
            blurb: item.summary.clone(),
            rank: None,
        };
        if let Some(g) = groups.iter_mut().find(|g| g.title == name) {
            g.rows.push(row);
        } else {
            groups.push(Group {
                title: name,
                rows: vec![row],
            });
        }
    }
    (headline, intro, groups, false)
}

fn md_link(item: &NewsItem) -> String {
    let title = item.title.replace('[', "\\[").replace(']', "\\]");
    match safe_url(&item.url) {
        Some(u) => format!("[{title}]({u})"),
        None => title,
    }
}

fn render_markdown(
    headline: &str,
    intro: &str,
    groups: &[Group],
    input: &RenderInput,
    n_items: usize,
) -> String {
    let mut out = String::new();
    out.push_str(&format!("# {headline}\n\n{intro}\n\n"));
    let mut counter = 0usize;
    for g in groups {
        out.push_str(&format!("## {}\n\n", g.title));
        for row in &g.rows {
            counter += 1;
            let source = source_name(input.source_names, row.item);
            match (&row.rank, &row.blurb) {
                (Some(_), Some(blurb)) => {
                    out.push_str(&format!(
                        "{counter}. {} — *{source}*\n\n   {blurb}\n\n",
                        md_link(row.item)
                    ));
                }
                _ => {
                    out.push_str(&format!("- {} — *{source}*\n", md_link(row.item)));
                }
            }
        }
        out.push('\n');
    }
    if !input.x_items.is_empty() {
        out.push_str("## Following\n\n");
        for item in input.x_items {
            let author = item
                .author
                .clone()
                .unwrap_or_else(|| format!("@{}", source_name(input.source_names, item)));
            let text = item
                .summary
                .as_deref()
                .filter(|b| !b.trim().is_empty())
                .unwrap_or(&item.title)
                .replace('\n', " ");
            let text = text.replace('[', "\\[").replace(']', "\\]");
            match safe_url(&item.url) {
                Some(u) => out.push_str(&format!("- **{author}**: [{text}]({u})\n")),
                None => out.push_str(&format!("- **{author}**: {text}\n")),
            }
        }
        out.push('\n');
    }
    out.push_str(&format!(
        "---\n\n_{n_items} new item(s) · {} source(s) · generated by {}_\n",
        input.source_names.len(),
        input.generated_by
    ));
    let _ = counter;
    out
}

const STYLE: &str = r#"
:root { color-scheme: light; }
* { box-sizing: border-box; }
body { margin: 0; background: #ffffff; color: #1d1d1f; font: 16px/1.5 -apple-system, BlinkMacSystemFont, "SF Pro Text", "SF Pro Display", "Helvetica Neue", Helvetica, Arial, sans-serif; -webkit-font-smoothing: antialiased; }
.wrap { max-width: 720px; margin: 0 auto; padding: 22px 24px 44px; }
.mast { display: flex; align-items: center; justify-content: space-between; gap: 12px; padding-bottom: 14px; margin-bottom: 20px; border-bottom: 1px solid #e5e5ea; }
.brandmark { display: flex; align-items: center; gap: 10px; }
.k { display: inline-flex; align-items: center; justify-content: center; width: 26px; height: 26px; border-radius: 7px; background: #e0362c; color: #fff; font-weight: 800; font-size: 13px; }
.brand { font-weight: 700; font-size: 12px; letter-spacing: .15em; color: #1d1d1f; text-transform: uppercase; }
.date { font-size: 11.5px; color: #86868b; font-family: ui-monospace, SFMono-Regular, Menlo, monospace; white-space: nowrap; }
h1 { font-family: "New York", "Iowan Old Style", "Palatino Linotype", Palatino, Georgia, serif; font-size: 36px; line-height: 1.12; margin: 0 0 12px; letter-spacing: -.015em; color: #1d1d1f; }
.intro { color: #424245; font-size: 17px; line-height: 1.55; margin: 0 0 24px; }
h2 { font-size: 11px; text-transform: uppercase; letter-spacing: .14em; color: #e0362c; margin: 28px 0 6px; padding-top: 18px; border-top: 1px solid #e5e5ea; font-weight: 700; }
h2:first-of-type { margin-top: 8px; }
.story { display: grid; grid-template-columns: 34px minmax(0, 1fr); gap: 4px; padding: 16px 0; border-bottom: 1px solid #e5e5ea; }
.story.norank { grid-template-columns: minmax(0, 1fr); }
.story .rank { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; color: #e0362c; font-size: 12px; font-weight: 700; padding-top: 4px; letter-spacing: .02em; }
.story a, .story .title { color: #1d1d1f; font-weight: 700; font-size: 20px; line-height: 1.28; letter-spacing: -.01em; text-decoration: none; }
.story a:hover { color: #0066cc; text-decoration: underline; text-underline-offset: 3px; }
.meta { font-size: 10.5px; font-weight: 600; color: #e0362c; text-transform: uppercase; letter-spacing: .1em; margin-top: 6px; }
.blurb { color: #424245; margin: 8px 0 0; font-size: 15px; line-height: 1.55; }
.also { list-style: none; padding: 0; margin: 0; }
.also li { padding: 11px 0; border-bottom: 1px solid #e5e5ea; font-size: 15px; line-height: 1.4; }
.also li:last-child { border-bottom: 0; }
.also a { color: #1d1d1f; font-weight: 600; text-decoration: none; }
.also a:hover { color: #0066cc; text-decoration: underline; text-underline-offset: 3px; }
.also .title { font-weight: 600; color: #1d1d1f; }
.also .src { color: #86868b; font-size: 11px; font-weight: 500; margin-left: 8px; text-transform: uppercase; letter-spacing: .06em; }
.xfeed { list-style: none; padding: 0; margin: 0; }
.xfeed li { padding: 12px 0; border-bottom: 1px solid #e5e5ea; }
.xfeed li:last-child { border-bottom: 0; }
.xauthor { display: inline-block; font-size: 10.5px; font-weight: 700; color: #1d1d1f; background: #f5f5f7; border-radius: 999px; padding: 2px 8px; margin-right: 8px; letter-spacing: .02em; }
.xfeed a, .xfeed .xtext { color: #1d1d1f; font-size: 15px; line-height: 1.5; text-decoration: none; }
.xfeed a:hover { color: #0066cc; text-decoration: underline; text-underline-offset: 3px; }
.quiet { padding: 30px 24px; background: #f5f5f7; border-radius: 16px; color: #6e6e73; font-size: 16px; text-align: center; }
footer { margin-top: 32px; padding-top: 14px; border-top: 1px solid #e5e5ea; color: #86868b; font-size: 11.5px; }
@media (max-width: 560px) { .wrap { padding: 16px 16px 32px; } .mast { gap: 8px; } .brand { font-size: 10.5px; letter-spacing: .1em; white-space: nowrap; } .date { font-size: 10px; } h1 { font-size: 26px; line-height: 1.16; } h2 { margin: 22px 0 4px; padding-top: 14px; } .story { grid-template-columns: 28px minmax(0, 1fr); padding: 14px 0; } .story.norank { grid-template-columns: minmax(0, 1fr); } .story a, .story .title { font-size: 17.5px; } .blurb { font-size: 14.5px; } }
@media print { body { background: #fff; color: #111; } .wrap { padding: 0; max-width: none; } a { color: #111 !important; } .story, .also li, h2 { break-inside: avoid; } }
"#;

fn render_html(
    headline: &str,
    intro: &str,
    groups: &[Group],
    input: &RenderInput,
    n_items: usize,
) -> String {
    let esc = escape_html;
    let mut body = String::new();
    if n_items == 0 {
        body.push_str(&format!("<div class=\"quiet\">{}</div>", esc(intro)));
    } else {
        body.push_str(&format!("<p class=\"intro\">{}</p>", esc(intro)));
        for g in groups {
            body.push_str(&format!("<h2>{}</h2>", esc(&g.title)));
            if g.title == "Also new" {
                body.push_str("<ul class=\"also\">");
                for row in &g.rows {
                    let src = source_name(input.source_names, row.item);
                    let title = esc(&row.item.title);
                    let link = match safe_url(&row.item.url) {
                        Some(u) => format!(
                            "<a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">{title}</a>",
                            esc(&u)
                        ),
                        None => format!("<span class=\"title\">{title}</span>"),
                    };
                    body.push_str(&format!(
                        "<li>{link}<span class=\"src\">{}</span></li>",
                        esc(src)
                    ));
                }
                body.push_str("</ul>");
                continue;
            }
            for row in &g.rows {
                let src = source_name(input.source_names, row.item);
                let title = esc(&row.item.title);
                let link = match safe_url(&row.item.url) {
                    Some(u) => format!(
                        "<a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">{title}</a>",
                        esc(&u)
                    ),
                    None => format!("<span class=\"title\">{title}</span>"),
                };
                let rank_html = match row.rank {
                    Some(r) => format!("<div class=\"rank\">{r:02}</div>"),
                    None => String::new(),
                };
                let story_class = if row.rank.is_some() {
                    "story"
                } else {
                    "story norank"
                };
                // In the deterministic fallback the section heading is already the source name.
                let meta_html = if src == g.title {
                    String::new()
                } else {
                    format!("<div class=\"meta\">{}</div>", esc(src))
                };
                let blurb = row
                    .blurb
                    .as_deref()
                    .filter(|b| !b.trim().is_empty())
                    .map(|b| format!("<p class=\"blurb\">{}</p>", esc(b)))
                    .unwrap_or_default();
                body.push_str(&format!(
                    "<article class=\"{story_class}\">{rank_html}<div class=\"storybody\"><div>{link}</div>{meta_html}{blurb}</div></article>"
                ));
            }
        }
    }
    if !input.x_items.is_empty() {
        body.push_str("<h2>Following</h2><ul class=\"xfeed\">");
        for item in input.x_items {
            let author = esc(&item
                .author
                .clone()
                .unwrap_or_else(|| format!("@{}", source_name(input.source_names, item))));
            let text_raw = item
                .summary
                .as_deref()
                .filter(|b| !b.trim().is_empty())
                .unwrap_or(&item.title);
            let text = esc(text_raw);
            let link = match safe_url(&item.url) {
                Some(u) => format!(
                    "<a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">{text}</a>",
                    esc(&u)
                ),
                None => format!("<span class=\"xtext\">{text}</span>"),
            };
            body.push_str(&format!(
                "<li><span class=\"xauthor\">{author}</span>{link}</li>"
            ));
        }
        body.push_str("</ul>");
    }
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>Keeper Daily — {date}</title>\n<style>{STYLE}</style>\n</head>\n<body>\n<div class=\"wrap\">\n<div class=\"mast\"><div class=\"brandmark\"><span class=\"k\">K</span><span class=\"brand\">Keeper Daily</span></div><span class=\"date\">{date}</span></div>\n<h1>{headline}</h1>\n{body}\n<footer>{n_items} new item(s) · {sources} source(s) · generated by {by}</footer>\n</div>\n</body>\n</html>\n",
        date = esc(input.date),
        headline = esc(headline),
        sources = input.source_names.len(),
        by = esc(input.generated_by),
    )
}

/// Render the brief from either a validated model plan or the deterministic fallback.
pub fn render_digest(input: &RenderInput) -> Rendered {
    let mut ranked = Vec::new();
    let (headline, intro, groups, _model) = build_groups(input, &mut ranked);
    for item in input.x_items {
        ranked.push((item.id, None));
    }
    let n_items = input.items.len() + input.x_items.len();
    let markdown = render_markdown(&headline, &intro, &groups, input, n_items);
    let html = render_html(&headline, &intro, &groups, input, n_items);
    let _ = input.fallback_reason;
    Rendered {
        headline,
        markdown,
        html,
        ranked,
    }
}
