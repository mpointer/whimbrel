//! A meeting summary (`summary_tldr`) is Markdown for new meetings: `##` and `###` headings, `-` bullets and
//! nested bullets. Older summaries are one plain paragraph. Anything that shows the summary where Markdown cannot
//! be drawn (a plain-text email, a Slack message, a title, a list row) reads it through this module. Text with no
//! Markdown in it comes out as it went in, apart from trimmed line ends.

/// One line of a summary, with its Markdown marks read.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Line {
    Blank,
    Heading { level: usize, text: String },
    Bullet { depth: usize, text: String },
    Text(String),
}

fn parse(md: &str) -> Vec<Line> {
    md.replace("\r\n", "\n")
        .split('\n')
        .map(|raw| {
            let expanded = raw.replace('\t', "  ");
            let trimmed = expanded.trim_end();
            let body = trimmed.trim_start();
            if body.is_empty() {
                return Line::Blank;
            }
            let indent = trimmed.len() - body.len();
            let hashes = body.chars().take_while(|c| *c == '#').count();
            if (1..=6).contains(&hashes) && body[hashes..].starts_with(' ') {
                let text = body[hashes..].trim().trim_end_matches('#').trim();
                if !text.is_empty() {
                    return Line::Heading { level: hashes, text: text.to_string() };
                }
            }
            let mut chars = body.chars();
            if let (Some(first), Some(second)) = (chars.next(), chars.next()) {
                if matches!(first, '-' | '*' | '\u{2022}') && second == ' ' {
                    let text = body[first.len_utf8() + 1..].trim();
                    if !text.is_empty() {
                        return Line::Bullet { depth: (indent / 2).min(4), text: text.to_string() };
                    }
                }
            }
            Line::Text(body.to_string())
        })
        .collect()
}

/// The text with its bold, code and link marks removed.
fn strip_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let two = |m: char| c == m && chars.get(i + 1) == Some(&m);
        if two('*') || two('_') {
            i += 2;
        } else if c == '`' {
            i += 1;
        } else if c == '[' {
            // [label](url) keeps the label.
            let close = chars[i..].iter().position(|x| *x == ']').map(|p| i + p);
            match close {
                Some(close) if chars.get(close + 1) == Some(&'(') => {
                    if let Some(end) = chars[close..].iter().position(|x| *x == ')').map(|p| close + p) {
                        out.extend(&chars[i + 1..close]);
                        i = end + 1;
                        continue;
                    }
                    out.push(c);
                    i += 1;
                }
                _ => {
                    out.push(c);
                    i += 1;
                }
            }
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

fn bullet_indent(depth: usize) -> String {
    "  ".repeat(depth)
}

fn join(out: Vec<String>) -> String {
    out.join("\n").trim().to_string()
}

/// Whether any line is a heading or a bullet (a summary that is structured, not one paragraph).
pub fn is_structured(md: &str) -> bool {
    parse(md).iter().any(|l| matches!(l, Line::Heading { .. } | Line::Bullet { .. }))
}

/// The summary as plain text: a heading is its own line with a blank line before it, a bullet is `• ` (nested ones
/// indented two spaces a level), and the bold, code and link marks are gone.
pub fn plain(md: &str) -> String {
    render(md, strip_inline, |t| t.to_string())
}

/// The summary as Slack text (`*bold*` headings, `•` bullets). `escape` is applied to every piece of text, so the
/// marks Slack reads as controls cannot come from the meeting.
pub fn slack(md: &str, escape: &dyn Fn(&str) -> String) -> String {
    render(md, |t| escape(&strip_inline(t)), |t| format!("*{t}*"))
}

fn render(md: &str, inline: impl Fn(&str) -> String, heading: impl Fn(&str) -> String) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut blank_pending = false;
    for line in parse(md) {
        match line {
            Line::Blank => blank_pending = !out.is_empty(),
            Line::Heading { text: h, .. } => {
                if !out.is_empty() {
                    out.push(String::new());
                }
                out.push(heading(&inline(&h)));
                blank_pending = false;
            }
            Line::Bullet { depth, text: b } => {
                out.push(format!("{}\u{2022} {}", bullet_indent(depth), inline(&b)));
                blank_pending = false;
            }
            Line::Text(t) => {
                if blank_pending {
                    out.push(String::new());
                }
                out.push(inline(&t));
                blank_pending = false;
            }
        }
    }
    join(out)
}

/// The summary's first line of text, with its marks gone: what a list row shows as the gist.
pub fn first_line(md: &str) -> String {
    for line in parse(md) {
        match line {
            Line::Blank => {}
            Line::Heading { text, .. } | Line::Bullet { text, .. } | Line::Text(text) => return strip_inline(&text),
        }
    }
    String::new()
}

/// The summary with every heading moved `by` levels deeper (at most six), for a page that has headings of its own
/// above it. Bullets and text are untouched.
pub fn demote_headings(md: &str, by: usize) -> String {
    md.replace("\r\n", "\n")
        .split('\n')
        .map(|raw| {
            let body = raw.trim_start();
            let hashes = body.chars().take_while(|c| *c == '#').count();
            if (1..=6).contains(&hashes) && body[hashes..].starts_with(' ') {
                format!("{} {}", "#".repeat((hashes + by).min(6)), body[hashes..].trim())
            } else {
                raw.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The summary as Markdown that a page can hold with its own headings, for an export. Every piece of text goes through
/// `escape` (one line at a time), and the headings and bullets are written here, never copied, so text from a meeting
/// cannot make a mark of its own. A heading never comes out above level 2 + `demote`, so it cannot be a `## ` line the
/// page uses for its own sections.
pub fn rebuild(md: &str, demote: usize, escape: &dyn Fn(&str) -> String) -> String {
    let mut out: Vec<String> = Vec::new();
    for line in parse(md) {
        match line {
            Line::Blank => {
                if out.last().is_some_and(|l| !l.is_empty()) {
                    out.push(String::new());
                }
            }
            Line::Heading { level, text } => {
                if out.last().is_some_and(|l| !l.is_empty()) {
                    out.push(String::new());
                }
                out.push(format!("{} {}", "#".repeat((level.max(2) + demote).min(6)), escape(&strip_inline(&text))));
            }
            Line::Bullet { depth, text } => out.push(format!("{}- {}", bullet_indent(depth), escape(&strip_inline(&text)))),
            Line::Text(t) => out.push(escape(&strip_inline(&t))),
        }
    }
    join(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MD: &str = "## Pricing\n- Moving to **$12** a seat\n  - Starts in March\n- Keep the free tier\n\n### Hiring\n- Two engineers\n";

    #[test]
    fn plain_text_comes_out_unchanged() {
        let old = "We agreed to ship the pricing change on Friday.\n\nThen a second paragraph.";
        assert_eq!(plain(old), old);
        assert!(!is_structured(old));
        assert_eq!(first_line(old), "We agreed to ship the pricing change on Friday.");
    }

    #[test]
    fn headings_and_bullets_become_plain_lines() {
        assert_eq!(
            plain(MD),
            "Pricing\n\u{2022} Moving to $12 a seat\n  \u{2022} Starts in March\n\u{2022} Keep the free tier\n\nHiring\n\u{2022} Two engineers"
        );
        assert!(is_structured(MD));
    }

    #[test]
    fn slack_gets_bold_headings_and_escaped_text() {
        let s = slack("## R&D <team>\n- a & b", &|t| t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"));
        assert_eq!(s, "*R&amp;D &lt;team&gt;*\n\u{2022} a &amp; b");
    }

    #[test]
    fn the_first_line_skips_the_marks() {
        assert_eq!(first_line(MD), "Pricing");
        assert_eq!(first_line("\n\n- A **bold** start"), "A bold start");
        assert_eq!(first_line(""), "");
    }

    #[test]
    fn links_keep_their_label_and_a_lone_bracket_stays() {
        assert_eq!(plain("See [the plan](https://x.test/p) [draft]"), "See the plan [draft]");
    }

    #[test]
    fn demote_moves_headings_only() {
        assert_eq!(demote_headings("## A\n- b\n### C\n# D", 1), "### A\n- b\n#### C\n## D");
        assert_eq!(demote_headings("###### Z", 2), "###### Z");
        assert_eq!(demote_headings("a #not a heading", 1), "a #not a heading");
    }

    #[test]
    fn rebuild_writes_its_own_marks_and_escapes_the_text() {
        let esc = |t: &str| t.replace('[', "\\[");
        let out = rebuild("# My notes\n## Pricing [x]\n- a\n  - b\n", 1, &esc);
        assert_eq!(out, "### My notes\n\n### Pricing \\[x]\n- a\n  - b");
        assert!(!out.lines().any(|l| l == "## My notes"));
    }

    #[test]
    fn a_hash_without_a_space_or_a_bullet_without_text_is_plain_text() {
        assert_eq!(plain("#tag\n-\n- "), "#tag\n-\n-");
    }
}
