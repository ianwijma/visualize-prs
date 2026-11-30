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

/// Dyslexia mode (easy-read): about half of the normal limits.
pub const EASY_MAX_GROUP_SENTENCES: usize = 1;
pub const EASY_MAX_OVERVIEW_SENTENCES: usize = 2;
pub const EASY_MAX_REVIEW_SUMMARY_SENTENCES: usize = 2;
pub const EASY_MAX_FINDING_TITLE_WORDS: usize = 8;
pub const EASY_MAX_FINDING_BODY_WORDS: usize = 30;
pub const EASY_MAX_FINDING_BODY_SENTENCES: usize = 2;

/// How much text a file's analysis may carry, by the number of changed lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub summary_sentences: usize,
    pub summary_chars: usize,
    pub key_changes: usize,
    /// Longest `risk_reason` (characters).
    pub risk_chars: usize,
    /// Longest single key change (characters).
    pub key_change_chars: usize,
    /// Words one summary sentence should have (told to the model only).
    pub sentence_words: usize,
}

pub fn limits_for(changed_lines: u32) -> Limits {
    limits_for_mode(changed_lines, false)
}

/// The limits for the normal mode, or (`easy`) the tighter ones of dyslexia mode: a small file gets one short sentence and
/// no bullets, the others at most 2 short sentences or 3 short bullets.
pub fn limits_for_mode(changed_lines: u32, easy: bool) -> Limits {
    if easy {
        return if changed_lines < TINY_LINES {
            Limits { summary_sentences: 1, summary_chars: 100, key_changes: 0, risk_chars: 90, key_change_chars: 60, sentence_words: 14 }
        } else if changed_lines <= MEDIUM_LINES {
            Limits { summary_sentences: 2, summary_chars: 170, key_changes: 2, risk_chars: 90, key_change_chars: 60, sentence_words: 12 }
        } else {
            Limits { summary_sentences: 2, summary_chars: 200, key_changes: 3, risk_chars: 90, key_change_chars: 60, sentence_words: 12 }
        };
    }
    if changed_lines < TINY_LINES {
        Limits { summary_sentences: 1, summary_chars: 180, key_changes: 0, risk_chars: 200, key_change_chars: 110, sentence_words: 30 }
    } else if changed_lines <= MEDIUM_LINES {
        Limits { summary_sentences: 2, summary_chars: 320, key_changes: 3, risk_chars: 200, key_change_chars: 110, sentence_words: 30 }
    } else {
        Limits { summary_sentences: 3, summary_chars: 480, key_changes: 5, risk_chars: 200, key_change_chars: 110, sentence_words: 30 }
    }
}

/// The sentence limits spelled out for the model, to put next to one file in the prompt.
pub fn limits_note(changed_lines: u32, easy: bool) -> String {
    let l = limits_for_mode(changed_lines, easy);
    let words = if easy { format!(", each at most {} words", l.sentence_words) } else { String::new() };
    format!(
        "[length limits for this file: summary at most {} sentence{}{words}; risk_reason at most 1 sentence, empty when risk is low; key_changes {}]",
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
pub fn cap_overview(text: &str, easy: bool) -> String {
    let max_sentences = if easy { EASY_MAX_OVERVIEW_SENTENCES } else { MAX_OVERVIEW_SENTENCES };
    let t = text.trim();
    if t.is_empty() {
        return String::new();
    }
    // Bullet lists (the tiny-PR overview) are capped by item count instead.
    if t.lines().any(|l| l.trim_start().starts_with("- ") || l.trim_start().starts_with("* ")) {
        return t.lines().take(if easy { 3 } else { max_sentences + 1 }).collect::<Vec<_>>().join("\n");
    }
    let mut left = max_sentences;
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
    cut_words_chars(&paras.join("\n\n"), if easy { 360 } else { 700 })
}

pub fn cap_group_summary(text: &str, easy: bool) -> String {
    if easy {
        first_sentences(text, EASY_MAX_GROUP_SENTENCES, 140)
    } else {
        first_sentences(text, MAX_GROUP_SENTENCES, 260)
    }
}

/// A relationship's reason: one sentence; in easy mode a short one.
pub fn cap_reason(text: &str, easy: bool) -> String {
    if easy {
        first_sentences(text, 1, 90)
    } else {
        text.trim().to_string()
    }
}

pub fn cap_review_summary(text: &str, easy: bool) -> String {
    let t = text.trim();
    let mut left = if easy { EASY_MAX_REVIEW_SUMMARY_SENTENCES } else { MAX_REVIEW_SUMMARY_SENTENCES };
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
    cut_words_chars(&paras.join("\n\n"), if easy { 450 } else { 900 })
}

pub fn cap_finding_title(text: &str, easy: bool) -> String {
    first_words(text.trim(), if easy { EASY_MAX_FINDING_TITLE_WORDS } else { MAX_FINDING_TITLE_WORDS }, false)
}

pub fn cap_finding_body(text: &str, easy: bool) -> String {
    // Keep code spans/blocks intact only as far as the word limit allows; the limit is the point.
    if !easy {
        return first_words(text.trim(), MAX_FINDING_BODY_WORDS, true);
    }
    // Easy-read: at most 2 sentences and 30 words, cut at a sentence end when there is one.
    let short = first_words(text.trim(), EASY_MAX_FINDING_BODY_WORDS, true);
    if short.contains('\n') {
        return short;
    }
    let sents = split_sentences(&short);
    if sents.len() > EASY_MAX_FINDING_BODY_SENTENCES {
        sents[..EASY_MAX_FINDING_BODY_SENTENCES].join(" ")
    } else {
        short
    }
}

/// Apply the per-file limits to an analysis (summary sentences, risk note, key-change bullets).
pub fn apply_limits(a: &mut Analysis, changed_lines: u32, easy: bool) {
    let l = limits_for_mode(changed_lines, easy);
    a.summary = first_sentences(&a.summary, l.summary_sentences, l.summary_chars);
    if a.risk == "low" {
        a.risk_reason.clear();
    } else {
        a.risk_reason = first_sentences(&a.risk_reason, 1, l.risk_chars);
    }
    a.key_changes.retain(|k| !k.trim().is_empty());
    a.key_changes.truncate(l.key_changes);
    for k in a.key_changes.iter_mut() {
        *k = cut_words_chars(k.trim(), l.key_change_chars);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_by_size() {
        assert_eq!((limits_for(7).summary_sentences, limits_for(7).summary_chars, limits_for(7).key_changes), (1, 180, 0));
        assert_eq!(limits_for(14).key_changes, 0);
        assert_eq!(limits_for(15).summary_sentences, 2);
        assert_eq!(limits_for(150).key_changes, 3);
        assert_eq!(limits_for(151).summary_sentences, 3);
        assert_eq!(limits_for(5000).key_changes, 5);
        assert!(limits_note(3, false).contains("at most 1 sentence;") && limits_note(3, false).contains("must be empty"));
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
        apply_limits(&mut a, 7, false);
        assert_eq!((a.summary.as_str(), a.risk_reason.as_str(), a.key_changes.len()), ("First.", "", 0));
        let mut b = Analysis { summary: "First. Second. Third. Fourth.".into(), risk: "high".into(), risk_reason: "A. B.".into(), key_changes: (0..9).map(|i| format!("c{i}")).collect(), ..Default::default() };
        apply_limits(&mut b, 100, false);
        assert_eq!((b.summary.as_str(), b.risk_reason.as_str(), b.key_changes.len()), ("First. Second.", "A.", 3));
        apply_limits(&mut b, 1000, false);
        let mut c = Analysis { summary: "A. B. C. D.".into(), key_changes: (0..9).map(|i| format!("c{i}")).collect(), ..Default::default() };
        apply_limits(&mut c, 1000, false);
        assert_eq!((c.summary.as_str(), c.key_changes.len()), ("A. B. C.", 5));
    }

    #[test]
    fn overview_and_group_caps() {
        let o = cap_overview("One. Two.\n\nThree. Four. Five.", false);
        assert_eq!(o, "One. Two.\n\nThree.");
        assert_eq!(cap_group_summary("A. B. C.", false), "A. B.");
        assert!(cap_overview("- a\n- b\n- c\n- d\n- e\n- f", false).lines().count() <= 4);
        assert_eq!(cap_overview("  ", false), "");
    }

    #[test]
    fn finding_caps() {
        let t = cap_finding_title("one two three four five six seven eight nine ten eleven twelve thirteen fourteen", false);
        assert_eq!(t.split_whitespace().count(), 12);
        let body = format!("{} {}", "Short sentence here.", "word ".repeat(80));
        let b = cap_finding_body(&body, false);
        assert_eq!(b, "Short sentence here.", "cut at the last complete sentence that fits");
        let b2 = cap_finding_body(&"word ".repeat(80), false);
        assert_eq!(b2.split_whitespace().count(), 60);
        assert!(b2.ends_with('\u{2026}'));
        assert_eq!(cap_finding_body("small body", false), "small body");
        let s = cap_review_summary("A. B. C. D.\n\nE.", false);
        assert_eq!(s, "A. B. C.");
    }

    #[test]
    fn easy_limits_are_about_half() {
        for lines in [3, 14, 15, 150, 151, 9000] {
            let (n, e) = (limits_for_mode(lines, false), limits_for_mode(lines, true));
            assert!(e.summary_chars * 3 <= n.summary_chars * 2 + 1, "{lines}: {e:?} vs {n:?}");
            assert!(e.summary_sentences <= n.summary_sentences && e.key_changes <= n.key_changes);
        }
        assert_eq!((limits_for_mode(7, true).summary_sentences, limits_for_mode(7, true).key_changes, limits_for_mode(7, true).sentence_words), (1, 0, 14));
        assert_eq!(limits_for_mode(500, true).summary_sentences, 2);
        assert!(limits_for_mode(500, true).key_changes <= 3);
        assert!(limits_note(7, true).contains("at most 14 words") && !limits_note(7, false).contains("words"));
    }

    #[test]
    fn easy_caps_cut_at_sentences_and_words() {
        let mut a = Analysis {
            summary: "The cache now expires old entries after one hour. It also logs each removal. Third sentence is extra.".into(),
            risk: "high".into(),
            risk_reason: "Old data may be served for a short time after a deploy because the cache is not cleared. More.".into(),
            key_changes: (0..9).map(|i| format!("change number {i}")).collect(),
            ..Default::default()
        };
        apply_limits(&mut a, 100, true);
        assert_eq!(a.summary, "The cache now expires old entries after one hour. It also logs each removal.");
        assert_eq!(a.key_changes.len(), 2);
        assert!(a.risk_reason.chars().count() <= 90 && !a.risk_reason.contains("More"), "{}", a.risk_reason);
        let mut t = Analysis { summary: "Adds a flag. Adds another flag.".into(), ..Default::default() };
        apply_limits(&mut t, 5, true);
        assert_eq!(t.summary, "Adds a flag.");
        assert_eq!(cap_group_summary("A. B.", true), "A.");
        assert_eq!(cap_overview("One. Two. Three.", true), "One. Two.");
        assert!(cap_overview("- a\n- b\n- c\n- d\n- e", true).lines().count() <= 3);
        assert_eq!(cap_review_summary("A. B. C.", true), "A. B.");
        assert_eq!(cap_finding_title("one two three four five six seven eight nine ten", true).split_whitespace().count(), 8);
        let body = cap_finding_body("First short one. Second short one. Third short one. Fourth one is here.", true);
        assert_eq!(body, "First short one. Second short one.");
        let long = cap_finding_body(&"word ".repeat(80), true);
        assert!(long.split_whitespace().count() <= 30 && !long.contains("wor\u{2026}"));
        assert_eq!(cap_reason("It calls the helper. And more.", true), "It calls the helper.");
        assert_eq!(cap_reason("It calls the helper. And more.", false), "It calls the helper. And more.");
    }
}
