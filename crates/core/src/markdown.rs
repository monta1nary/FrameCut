//! The little Markdown of release notes, for «Что нового»: `##` headings,
//! `-` and `*` lists, paragraphs, `code` in backticks, **bold**, and links
//! (`[text](https://…)` or a bare `https://…`). Everything else is text.

/// A piece of a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Span {
    Text(String),
    Bold(String),
    Code(String),
    Link { text: String, url: String },
}

/// A block of the notes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// `##` or `###` (`#` too): the heading's level and text.
    Heading(u8, String),
    /// One item of a list (lines that continue it joined to it).
    Bullet(Vec<Span>),
    /// Lines up to an empty one, joined with spaces.
    Paragraph(Vec<Span>),
}

/// The blocks of `text`.
pub fn parse(text: &str) -> Vec<Block> {
    enum Open {
        None,
        Bullet(String),
        Paragraph(String),
    }
    fn close(open: &mut Open, out: &mut Vec<Block>) {
        match std::mem::replace(open, Open::None) {
            Open::None => {}
            Open::Bullet(t) => out.push(Block::Bullet(spans(&t))),
            Open::Paragraph(t) => out.push(Block::Paragraph(spans(&t))),
        }
    }
    let mut out = Vec::new();
    let mut open = Open::None;
    for raw in text.lines() {
        let line = raw.trim_end();
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            close(&mut open, &mut out);
            continue;
        }
        let hashes = trimmed.chars().take_while(|&c| c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            close(&mut open, &mut out);
            out.push(Block::Heading(
                hashes as u8,
                trimmed[hashes..].trim().to_string(),
            ));
            continue;
        }
        if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        {
            close(&mut open, &mut out);
            open = Open::Bullet(item.trim().to_string());
            continue;
        }
        match &mut open {
            Open::Bullet(t) | Open::Paragraph(t) => {
                t.push(' ');
                t.push_str(trimmed);
            }
            Open::None => open = Open::Paragraph(trimmed.to_string()),
        }
    }
    close(&mut open, &mut out);
    out
}

/// Whether a link may be opened from the notes: web pages only.
pub fn safe_url(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://"))
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// The pieces of one line of text.
pub fn spans(text: &str) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    let mut plain = String::new();
    let push_plain = |plain: &mut String, out: &mut Vec<Span>| {
        if !plain.is_empty() {
            out.push(Span::Text(std::mem::take(plain)));
        }
    };
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        // `code`
        if c == '`'
            && let Some(end) = rest[1..].find('`')
        {
            push_plain(&mut plain, &mut out);
            out.push(Span::Code(rest[1..1 + end].to_string()));
            rest = &rest[end + 2..];
            continue;
        }
        // **bold**
        if rest.starts_with("**")
            && let Some(end) = rest[2..].find("**")
            && end > 0
        {
            push_plain(&mut plain, &mut out);
            out.push(Span::Bold(rest[2..2 + end].to_string()));
            rest = &rest[end + 4..];
            continue;
        }
        // [text](url)
        if c == '['
            && let Some(close) = rest.find("](")
            && let Some(end) = rest[close + 2..].find(')')
        {
            let label = &rest[1..close];
            let url = &rest[close + 2..close + 2 + end];
            if !label.contains('[') && safe_url(url) {
                push_plain(&mut plain, &mut out);
                out.push(Span::Link {
                    text: label.to_string(),
                    url: url.to_string(),
                });
                rest = &rest[close + 3 + end..];
                continue;
            }
        }
        // A bare address.
        if rest.starts_with("https://") || rest.starts_with("http://") {
            let end = rest
                .find(|c: char| c.is_whitespace() || c == ')' || c == '>')
                .unwrap_or(rest.len());
            let url = rest[..end].trim_end_matches(['.', ',', ';', ':']);
            push_plain(&mut plain, &mut out);
            out.push(Span::Link {
                text: url.to_string(),
                url: url.to_string(),
            });
            rest = &rest[url.len()..];
            continue;
        }
        plain.push(c);
        rest = &rest[c.len_utf8()..];
    }
    push_plain(&mut plain, &mut out);
    out
}

/// The section of a changelog for `version`: what is under `## [0.6.0]`
/// (or `## 0.6.0`, `## v0.6.0`, with a date after it or not) up to the next
/// `## ` heading or the link references at the end. `None` when there is no
/// such section or it is empty.
pub fn changelog_section(changelog: &str, version: &str) -> Option<String> {
    let version = version.trim().trim_start_matches(['v', 'V']);
    let heading_version = |line: &str| -> Option<String> {
        let rest = line.strip_prefix("## ")?.trim();
        let rest = rest.strip_prefix('[').unwrap_or(rest);
        let v: String = rest
            .trim_start_matches(['v', 'V'])
            .chars()
            .take_while(|c| !matches!(c, ']' | ' ' | '\t'))
            .collect();
        Some(v)
    };
    let mut lines = changelog.lines();
    lines.find(|l| heading_version(l).as_deref() == Some(version))?;
    let body: Vec<&str> = lines
        .take_while(|l| !l.starts_with("## ") && !is_link_reference(l))
        .collect();
    let text = body.join("\n").trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// `[0.5.0]: https://…` at the end of a Keep a Changelog file.
fn is_link_reference(line: &str) -> bool {
    line.starts_with('[') && line.contains("]: ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_read_as_blocks_and_spans() {
        let text = "\
### Добавлено

- **Скорость** от 0,1× до 4×: поле `1,5x` и ползунок.
  Продолжение пункта.
* Второй пункт, [страница](https://github.com/monta1nary/FrameCut/releases).

Абзац в
две строки: https://example.com/a.
## Исправлено
";
        let blocks = parse(text);
        assert_eq!(blocks[0], Block::Heading(3, "Добавлено".into()));
        assert_eq!(
            blocks[1],
            Block::Bullet(vec![
                Span::Bold("Скорость".into()),
                Span::Text(" от 0,1× до 4×: поле ".into()),
                Span::Code("1,5x".into()),
                Span::Text(" и ползунок. Продолжение пункта.".into()),
            ])
        );
        assert_eq!(
            blocks[2],
            Block::Bullet(vec![
                Span::Text("Второй пункт, ".into()),
                Span::Link {
                    text: "страница".into(),
                    url: "https://github.com/monta1nary/FrameCut/releases".into()
                },
                Span::Text(".".into()),
            ])
        );
        assert_eq!(
            blocks[3],
            Block::Paragraph(vec![
                Span::Text("Абзац в две строки: ".into()),
                Span::Link {
                    text: "https://example.com/a".into(),
                    url: "https://example.com/a".into()
                },
                Span::Text(".".into()),
            ])
        );
        assert_eq!(blocks[4], Block::Heading(2, "Исправлено".into()));
        assert_eq!(blocks.len(), 5);
        // Only web addresses become links.
        assert_eq!(
            spans("[x](file:///C:/a.exe)"),
            vec![Span::Text("[x](file:///C:/a.exe)".into())]
        );
        // An unclosed backtick stays text.
        assert_eq!(spans("a `b"), vec![Span::Text("a `b".into())]);
        assert!(parse("").is_empty());
    }

    #[test]
    fn the_section_of_one_version() {
        let log = "\
# Изменения

## [Unreleased]

## [0.6.0] - 2027-01-10

### Добавлено

- Новое.

## [0.5.0] - 2026-12-18

- Старое.

[Unreleased]: https://github.com/x/y/compare/v0.6.0...HEAD
[0.5.0]: https://github.com/x/y/releases/tag/v0.5.0
";
        assert_eq!(
            changelog_section(log, "0.6.0").as_deref(),
            Some("### Добавлено\n\n- Новое.")
        );
        assert_eq!(
            changelog_section(log, "v0.5.0").as_deref(),
            Some("- Старое.")
        );
        assert_eq!(changelog_section(log, "0.4.0"), None);
        assert_eq!(changelog_section(log, "Unreleased"), None, "empty");
        assert_eq!(
            changelog_section("## 1.0\n\ntext\n", "1.0").as_deref(),
            Some("text")
        );
        assert_eq!(changelog_section("", "1.0"), None);
    }
}
