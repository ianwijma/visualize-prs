//! Deterministic length limits for every piece of AI text. The prompts ask for short text; these functions make sure a
//! model that ignores the instruction still cannot produce a wall of text (cap sentences, bullets, words).

use crate::model::Analysis;

/// Files with fewer changed lines than this are "tiny" (1 sentence, no key changes).
pub const TINY_LINES: u32 = 15;
/// Files up to this many changed lines are "medium" (2 sentences, up to 3 key changes); bigger ones are "large".
pub const MEDIUM_LINES: u32 = 150;

pub const MAX_GROUP_SENTENCES: usize = 2;
pub const MAX_OVERVIEW_SENTENCES: usize = 3;
pub const MAX_REVIEW_SUMMARY_SENTENCES: usize = 3;
pub const MAX_FINDING_TITLE_WORDS: usize = 12;
pub const MAX_FINDING_BODY_WORDS: usize = 60;

/// How much text a file's analysis may carry, by the number of changed lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub summary_sentences: usize,
    pub summary_chars: usize,
    pub key_changes: usize,
}

pub fn limits_for(changed_lines: u32) -> Limits {
    if changed_lines < TINY_LINES {
        Limits { summary_sentences: 1, summary_chars: 180, key_changes: 0 }
    } else if changed_lines <= MEDIUM_LINES {
        Limits { summary_sentences: 2, summary_chars: 320, key_changes: 3 }
    } else {
        Limits { summary_sentences: 3, summary_chars: 480, key_changes: 5 }
    }
}

/// The sentence limits spelled out for the model, to put next to one file in the prompt.
pub fn limits_note(changed_lines: u32) -> String {
    let l = limits_for(changed_lines);
    format!(
        "[length limits for this file: summary at most {} sentence{}; risk_reason at most 1 sentence, empty when risk is low; key_changes {}]",
        l.summary_sentences,
        if l.summary_sentences == 1 { "" } else { "s" },
        if l.key_changes == 0 { "must be empty".to_string() } else { format!("at most {}", l.key_changes) }
    )
}

const ABBREVIATIONS: &[&str] = &["e.g.", "i.e.", "etc.", "vs.", "cf.", "approx.", "incl.", "esp."];

/// Split into sentences. A boundary is `.`, `!` or `?` followed by whitespace, except after a common abbreviation
/// (so `e.g. foo` and `foo.rs` stay in one sentence) or inside a number.
pub fn split_sentences(s: &str) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    let (mut out, mut cur) = (Vec::new(), String::new());
    for (i, c) in chars.iter().enumerate() {
        cur.push(*c);
        if matches!(c, '.' | '!' | '?') && chars.get(i + 1).is_none_or(|n| n.is_whitespace()) {
            let lower = cur.trim_end().to_ascii_lowercase();
            if *c == '.' && ABBREVIATIONS.iter().any(|a| lower.ends_with(a) && (lower.len() == a.len() || !lower[..lower.len() - a.len()].ends_with(|x: char| x.is_alphanumeric()))) {
                continue;
            }
            out.push(std::mem::take(&mut cur).trim().to_string());
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out.into_iter().filter(|x| !x.is_empty()).collect()
}

/// Cut `s` to at most `max` characters at a word boundary, adding an ellipsis.
pub fn cut_words_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let head: String = s.chars().take(max.saturating_sub(1)).collect();
    let head = match head.rfind(char::is_whitespace) {
        Some(i) if i > max / 2 => head[..i].to_string(),
        _ => head,
    };
    format!("{}\u{2026}", head.trim_end_matches([' ', ',', ';', ':', '-']))
}

/// The first `n` sentences, never more than `max_chars` characters (cut at a word boundary when one sentence is longer).
/// Newlines inside the text collapse into spaces: this is for one-paragraph texts.
pub fn first_sentences(text: &str, n: usize, max_chars: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let kept = split_sentences(&flat).into_iter().take(n.max(1)).collect::<Vec<_>>();
    let mut out = String::new();
    for s in kept {
        let add = if out.is_empty() { s.len() } else { out.len() + 1 + s.len() };
        if !out.is_empty() && add > max_chars {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&s);
    }
    cut_words_chars(&out, max_chars)
}

/// The first `n` words of `text`; with `at_sentence` the cut prefers the last sentence end that fits.
pub fn first_words(text: &str, n: usize, prefer_sentence: bool) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>();
    if flat.len() <= n {
        return flat.join(" ");
    }
    let head = flat[..n].join(" ");
    if prefer_sentence {
        let sents = split_sentences(&head);
        // all but a possibly cut-off last sentence
        if sents.len() > 1 {
            let complete = &sents[..sents.len() - 1];
            return complete.join(" ");
        }
    }
    format!("{}\u{2026}", head.trim_end_matches(['.', ',', ';', ':', '!', '?', '-']))
}

/// Overview: markdown, at most `MAX_OVERVIEW_SENTENCES` sentences. Paragraph breaks are kept for the sentences that stay.
pub fn cap_overview(text: &str) -> String {
    let t = text.trim();
    if t.is_empty() {
        return String::new();
    }
    // Bullet lists (the tiny-PR overview) are capped by item count instead.
    if t.lines().any(|l| l.trim_start().starts_with("- ") || l.trim_start().starts_with("* ")) {
        return t.lines().take(MAX_OVERVIEW_SENTENCES + 1).collect::<Vec<_>>().join("\n");
    }
    let mut left = MAX_OVERVIEW_SENTENCES;
    let mut paras: Vec<String> = Vec::new();
    for p in t.split("\n\n") {
        if left == 0 {
            break;
        }
        let sents = split_sentences(&p.split_whitespace().collect::<Vec<_>>().join(" "));
        let take = sents.len().min(left);
        left -= take;
        paras.push(sents[..take].join(" "));
    }
    cut_words_chars(&paras.join("\n\n"), 700)
}

pub fn cap_group_summary(text: &str) -> String {
    first_sentences(text, MAX_GROUP_SENTENCES, 260)
}

pub fn cap_review_summary(text: &str) -> String {
    let t = text.trim();
    let mut left = MAX_REVIEW_SUMMARY_SENTENCES;
    let mut paras: Vec<String> = Vec::new();
    for p in t.split("\n\n") {
        if left == 0 {
            break;
        }
        let sents = split_sentences(&p.split_whitespace().collect::<Vec<_>>().join(" "));
        let take = sents.len().min(left);
        left -= take;
        if take > 0 {
            paras.push(sents[..take].join(" "));
        }
    }
    cut_words_chars(&paras.join("\n\n"), 900)
}

pub fn cap_finding_title(text: &str) -> String {
    first_words(text.trim(), MAX_FINDING_TITLE_WORDS, false)
}

pub fn cap_finding_body(text: &str) -> String {
    // Keep code spans/blocks intact only as far as the word limit allows; the limit is the point.
    first_words(text.trim(), MAX_FINDING_BODY_WORDS, true)
}

/// Apply the per-file limits to an analysis (summary sentences, risk note, key-change bullets).
pub fn apply_limits(a: &mut Analysis, changed_lines: u32) {
    let l = limits_for(changed_lines);
    a.summary = first_sentences(&a.summary, l.summary_sentences, l.summary_chars);
    if a.risk == "low" {
        a.risk_reason.clear();
    } else {
        a.risk_reason = first_sentences(&a.risk_reason, 1, 200);
    }
    a.key_changes.retain(|k| !k.trim().is_empty());
    a.key_changes.truncate(l.key_changes);
    for k in a.key_changes.iter_mut() {
        *k = cut_words_chars(k.trim(), 110);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_by_size() {
        assert_eq!(limits_for(7), Limits { summary_sentences: 1, summary_chars: 180, key_changes: 0 });
        assert_eq!(limits_for(14).key_changes, 0);
        assert_eq!(limits_for(15).summary_sentences, 2);
        assert_eq!(limits_for(150).key_changes, 3);
        assert_eq!(limits_for(151).summary_sentences, 3);
        assert_eq!(limits_for(5000).key_changes, 5);
        assert!(limits_note(3).contains("at most 1 sentence;") && limits_note(3).contains("must be empty"));
    }

    #[test]
    fn sentences_respect_abbreviations_and_file_names() {
        let s = split_sentences("Adds a cache, e.g. for foo.rs and bar. Then removes the old one! Done?");
        assert_eq!(s, vec!["Adds a cache, e.g. for foo.rs and bar.", "Then removes the old one!", "Done?"]);
        assert_eq!(split_sentences("Version 1.5 is out. Next."), vec!["Version 1.5 is out.", "Next."]);
        assert_eq!(first_sentences("One. Two. Three.", 2, 500), "One. Two.");
    }

    #[test]
    fn long_single_sentence_is_cut_at_a_word() {
        let long = "word ".repeat(100);
        let out = first_sentences(&long, 1, 60);
        assert!(out.chars().count() <= 60 && out.ends_with('\u{2026}'), "{out}");
        assert!(!out.contains("wor\u{2026}"));
    }

    #[test]
    fn analysis_limits_are_enforced() {
        let mut a = Analysis {
            summary: "First. Second. Third. Fourth.".into(),
            risk: "low".into(),
            risk_reason: "Because.".into(),
            key_changes: (0..9).map(|i| format!("change {i}")).collect(),
            ..Default::default()
        };
        apply_limits(&mut a, 7);
        assert_eq!((a.summary.as_str(), a.risk_reason.as_str(), a.key_changes.len()), ("First.", "", 0));
        let mut b = Analysis { summary: "First. Second. Third. Fourth.".into(), risk: "high".into(), risk_reason: "A. B.".into(), key_changes: (0..9).map(|i| format!("c{i}")).collect(), ..Default::default() };
        apply_limits(&mut b, 100);
        assert_eq!((b.summary.as_str(), b.risk_reason.as_str(), b.key_changes.len()), ("First. Second.", "A.", 3));
        apply_limits(&mut b, 1000);
        let mut c = Analysis { summary: "A. B. C. D.".into(), key_changes: (0..9).map(|i| format!("c{i}")).collect(), ..Default::default() };
        apply_limits(&mut c, 1000);
        assert_eq!((c.summary.as_str(), c.key_changes.len()), ("A. B. C.", 5));
    }

    #[test]
    fn overview_and_group_caps() {
        let o = cap_overview("One. Two.\n\nThree. Four. Five.");
        assert_eq!(o, "One. Two.\n\nThree.");
        assert_eq!(cap_group_summary("A. B. C."), "A. B.");
        assert!(cap_overview("- a\n- b\n- c\n- d\n- e\n- f").lines().count() <= 4);
        assert_eq!(cap_overview("  "), "");
    }

    #[test]
    fn finding_caps() {
        let t = cap_finding_title("one two three four five six seven eight nine ten eleven twelve thirteen fourteen");
        assert_eq!(t.split_whitespace().count(), 12);
        let body = format!("{} {}", "Short sentence here.", "word ".repeat(80));
        let b = cap_finding_body(&body);
        assert_eq!(b, "Short sentence here.", "cut at the last complete sentence that fits");
        let b2 = cap_finding_body(&"word ".repeat(80));
        assert_eq!(b2.split_whitespace().count(), 60);
        assert!(b2.ends_with('\u{2026}'));
        assert_eq!(cap_finding_body("small body"), "small body");
        let s = cap_review_summary("A. B. C. D.\n\nE.");
        assert_eq!(s, "A. B. C.");
    }
}
