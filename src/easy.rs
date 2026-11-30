//! Dyslexia mode (easy-read): one plain-language instruction block shared by every prompt that produces text a person reads.
//! Whether the mode is on comes from `config::easy_read()`; everything here takes the flag as an argument so it is testable.

use std::borrow::Cow;

/// The rules, written once. Appended to the system prompt of every call whose output a person reads.
pub const BLOCK: &str = "\n\nEASY-READ MODE. The reader is dyslexic and finds long text hard. Every piece of text you write for a person (summaries, titles, \
reasons, findings, answers) must follow these rules. They win over any length or style advice above.
- Lead with the one thing that matters. Say what changed and why it matters. Nothing else.
- Short sentences. One idea each. 12 words or fewer. Active voice. Present tense.
- Plain everyday words. No filler, no hedging, no idioms. No abbreviations, except names that appear in the code.
- Keep code names exact and in backticks, but use at most one or two per sentence.
- No long chains of nouns. No clauses inside clauses. No parentheses. No semicolons.
- To list things, use 2 or 3 bullets of a few words each, never more than 3. Do not write a paragraph where bullets work.
- Write numbers as digits.
- Overview: 2 short sentences at most. Group summary: 1 short sentence. A reason for a link between files: under 8 words.
- Never drop a real risk or bug to save words. Say it in fewer, plainer words.
- Keep the data fields (paths, line numbers, severity, risk, kind, JSON shape) exactly as asked above. Only the wording gets simpler.";

/// `base` with the easy-read block when the mode is on.
pub fn system(base: &str, easy: bool) -> Cow<'_, str> {
    if easy {
        Cow::Owned(format!("{base}{BLOCK}"))
    } else {
        Cow::Borrowed(base)
    }
}

/// Cache-key part: text made in the two modes must never be mixed.
pub fn tag(easy: bool) -> &'static str {
    if easy {
        "easy"
    } else {
        "normal"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_block_is_added_only_in_easy_mode() {
        assert_eq!(system("base", false), "base");
        let s = system("base", true);
        assert!(s.starts_with("base") && s.contains("EASY-READ MODE") && s.contains("12 words or fewer") && s.contains("never more than 3"));
        assert_eq!(tag(true), "easy");
        assert_eq!(tag(false), "normal");
    }
}
