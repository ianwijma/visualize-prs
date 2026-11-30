//! Unified diff parser (git-style `diff --git` output) and renderer helpers.

use crate::model::{DiffLine, FileDiff, FileStatus, Hunk, LineKind};

fn unquote(s: &str) -> String {
    let s = s.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        // git C-style quoting: handle \" \\ \t \n and octal escapes (as raw bytes).
        let inner = &s[1..s.len() - 1];
        let b = inner.as_bytes();
        let mut out: Vec<u8> = Vec::new();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'\\' && i + 1 < b.len() {
                i += 1;
                match b[i] {
                    b'n' => out.push(b'\n'),
                    b't' => out.push(b'\t'),
                    b'"' => out.push(b'"'),
                    b'\\' => out.push(b'\\'),
                    d @ b'0'..=b'7' => {
                        let mut v = (d - b'0') as u32;
                        let mut n = 1;
                        while n < 3 && i + 1 < b.len() && (b'0'..=b'7').contains(&b[i + 1]) {
                            i += 1;
                            v = v * 8 + (b[i] - b'0') as u32;
                            n += 1;
                        }
                        out.push(v as u8);
                    }
                    o => out.push(o),
                }
            } else {
                out.push(b[i]);
            }
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    } else {
        s.to_string()
    }
}

fn strip_ab(p: &str) -> String {
    let p = unquote(p);
    p.strip_prefix("a/")
        .or_else(|| p.strip_prefix("b/"))
        .map(|s| s.to_string())
        .unwrap_or(p)
}

/// Best-effort split of the `a/X b/Y` part of a `diff --git` line.
fn split_git_header(rest: &str) -> Option<(String, String)> {
    let rest = rest.trim();
    if rest.starts_with('"') {
        // Quoted: find the closing quote of the first token.
        let b = rest.as_bytes();
        let mut i = 1;
        while i < b.len() {
            if b[i] == b'\\' {
                i += 2;
                continue;
            }
            if b[i] == b'"' {
                break;
            }
            i += 1;
        }
        if i + 1 < rest.len() {
            let (a, bb) = rest.split_at(i + 1);
            return Some((strip_ab(a), strip_ab(bb)));
        }
        return None;
    }
    let body = rest.strip_prefix("a/")?;
    // Candidate split positions at " b/" such that both halves are equal (no rename).
    let mut idx = 0;
    while let Some(pos) = body[idx..].find(" b/") {
        let at = idx + pos;
        let a = &body[..at];
        let b = &body[at + 3..];
        if a == b {
            return Some((a.to_string(), b.to_string()));
        }
        idx = at + 1;
    }
    // Rename or unusual: take the first " b/".
    let pos = body.find(" b/")?;
    Some((body[..pos].to_string(), body[pos + 3..].to_string()))
}

struct Cur {
    old_path: Option<String>,
    new_path: Option<String>,
    git_a: Option<String>,
    git_b: Option<String>,
    status: FileStatus,
    rename_from: Option<String>,
    rename_to: Option<String>,
    binary: bool,
    /// Bitbucket left the file out of its diff (`File excluded by pattern "..."`).
    excluded: bool,
    hunks: Vec<Hunk>,
}

impl Cur {
    fn new(rest: &str) -> Cur {
        let (a, b) = split_git_header(rest).unzip();
        Cur {
            old_path: None,
            new_path: None,
            git_a: a,
            git_b: b,
            status: FileStatus::Modified,
            rename_from: None,
            rename_to: None,
            binary: false,
            excluded: false,
            hunks: Vec::new(),
        }
    }

    fn finish(self) -> Option<FileDiff> {
        let mut status = self.status;
        let new_path = self.new_path.clone();
        let old_path = self.old_path.clone();
        let path = match status {
            FileStatus::Deleted => old_path
                .clone()
                .or(self.git_a.clone())
                .or(self.rename_from.clone()),
            _ => self
                .rename_to
                .clone()
                .or(new_path)
                .or(self.git_b.clone())
                .or(old_path.clone())
                .or(self.git_a.clone()),
        }?;
        let mut old: Option<String> = self.rename_from.clone().or(old_path).or(self.git_a.clone());
        if let Some(rf) = &self.rename_from {
            if rf != &path {
                status = FileStatus::Renamed;
            }
        }
        if status == FileStatus::Renamed {
            if old.as_deref() == Some(path.as_str()) {
                old = None;
            }
        } else {
            old = None;
        }
        let mut additions = 0;
        let mut deletions = 0;
        for h in &self.hunks {
            for l in &h.lines {
                match l.kind {
                    LineKind::Add => additions += 1,
                    LineKind::Del => deletions += 1,
                    LineKind::Context => {}
                }
            }
        }
        Some(FileDiff {
            path,
            old_path: old,
            status,
            additions,
            deletions,
            binary: self.binary,
            hunks: self.hunks,
            truncated: self.excluded,
            analysis: None,
            noise_ratio: 0.0,
            hint: String::new(),
            untested: false,
            viewed_remote: None,
            note: if self.excluded { EXCLUDED_NOTE.into() } else { String::new() },
        })
    }
}

/// Note on a file Bitbucket left out of its diff.
pub const EXCLUDED_NOTE: &str = "excluded from Bitbucket's diff";

fn parse_range(s: &str) -> Option<(u32, u32)> {
    let s = s.trim_start_matches(['-', '+']);
    match s.split_once(',') {
        Some((a, b)) => Some((a.parse().ok()?, b.parse().ok()?)),
        None => Some((s.parse().ok()?, 1)),
    }
}

/// Parse `@@ -a,b +c,d @@ rest` into (old_start, old_lines, new_start, new_lines).
fn parse_hunk_header(line: &str) -> Option<(u32, u32, u32, u32)> {
    let rest = line.strip_prefix("@@ ")?;
    let end = rest.find(" @@")?;
    let mut it = rest[..end].split(' ');
    let (os, ol) = parse_range(it.next()?)?;
    let (ns, nl) = parse_range(it.next()?)?;
    Some((os, ol, ns, nl))
}

pub fn parse_unified(text: &str) -> Vec<FileDiff> {
    let mut files = Vec::new();
    let mut cur: Option<Cur> = None;
    // Split on '\n' only: `str::lines` would also eat a trailing '\r', hiding LF<->CRLF changes.
    // A '\r' stays at the end of the line text (the frontend renders it as a visible mark).
    let mut raw: Vec<&str> = text.split('\n').collect();
    if raw.last() == Some(&"") {
        raw.pop();
    }
    let mut lines = raw.into_iter().peekable();

    while let Some(line) = lines.next() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(c) = cur.take() {
                files.extend(c.finish());
            }
            cur = Some(Cur::new(rest));
            continue;
        }
        let Some(c) = cur.as_mut() else { continue };

        if let Some((os, ol, ns, nl)) = parse_hunk_header(line) {
            let mut hunk = Hunk {
                header: line.to_string(),
                old_start: os,
                old_lines: ol,
                new_start: ns,
                new_lines: nl,
                lines: Vec::new(),
                noise: None,
            };
            let (mut ro, mut rn) = (ol, nl);
            let (mut o, mut n) = (os, ns);
            while ro > 0 || rn > 0 {
                let Some(&l) = lines.peek() else { break };
                if l.starts_with("diff --git ") {
                    break;
                }
                lines.next();
                if l.starts_with('\\') {
                    continue;
                }
                let (kind, text) = match l.chars().next() {
                    Some('+') => (LineKind::Add, &l[1..]),
                    Some('-') => (LineKind::Del, &l[1..]),
                    Some(' ') => (LineKind::Context, &l[1..]),
                    None => (LineKind::Context, ""),
                    // Unexpected prefix: treat as context to stay resilient.
                    Some(_) => (LineKind::Context, l),
                };
                match kind {
                    LineKind::Add => {
                        hunk.lines.push(DiffLine { kind, old: None, new: Some(n), text: text.into(), noise: false });
                        n += 1;
                        rn = rn.saturating_sub(1);
                    }
                    LineKind::Del => {
                        hunk.lines.push(DiffLine { kind, old: Some(o), new: None, text: text.into(), noise: false });
                        o += 1;
                        ro = ro.saturating_sub(1);
                    }
                    LineKind::Context => {
                        hunk.lines.push(DiffLine { kind, old: Some(o), new: Some(n), text: text.into(), noise: false });
                        o += 1;
                        n += 1;
                        ro = ro.saturating_sub(1);
                        rn = rn.saturating_sub(1);
                    }
                }
            }
            c.hunks.push(hunk);
            continue;
        }

        if c.hunks.is_empty() && line.starts_with("File excluded by pattern") {
            c.excluded = true;
        } else if line.starts_with("new file mode") {
            c.status = FileStatus::Added;
        } else if line.starts_with("deleted file mode") {
            c.status = FileStatus::Deleted;
        } else if let Some(p) = line.strip_prefix("rename from ") {
            c.rename_from = Some(unquote(p));
            c.status = FileStatus::Renamed;
        } else if let Some(p) = line.strip_prefix("rename to ") {
            c.rename_to = Some(unquote(p));
            c.status = FileStatus::Renamed;
        } else if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
            c.binary = true;
        } else if let Some(p) = line.strip_prefix("--- ") {
            if c.hunks.is_empty() {
                let p = p.trim_end_matches('\t');
                if p != "/dev/null" {
                    c.old_path = Some(strip_ab(p));
                } else {
                    c.status = FileStatus::Added;
                }
            }
        } else if let Some(p) = line.strip_prefix("+++ ") {
            if c.hunks.is_empty() {
                let p = p.trim_end_matches('\t');
                if p != "/dev/null" {
                    c.new_path = Some(strip_ab(p));
                } else {
                    c.status = FileStatus::Deleted;
                }
            }
        }
    }
    if let Some(c) = cur.take() {
        files.extend(c.finish());
    }
    files
}

/// Render a file's hunks back to unified-diff text. When `line_numbers` is set,
/// every non-deleted line is prefixed with its new-side line number.
/// Returns (text, truncated) where text is cut at `max_chars`.
pub fn render(file: &FileDiff, max_chars: usize, line_numbers: bool) -> (String, bool) {
    render_with(file, max_chars, line_numbers, None, false)
}

/// Like [`render`], with `context` = number of unchanged lines kept around changes (None = all that the
/// hunk has; Some(0) = changed lines only, hunk headers kept) and `skip_noise` replacing hunks that are
/// noise (moved / whitespace / rename) by a one-line note.
pub fn render_with(file: &FileDiff, max_chars: usize, line_numbers: bool, context: Option<usize>, skip_noise: bool) -> (String, bool) {
    let mut out = String::new();
    let mut truncated = false;
    'outer: for h in &file.hunks {
        out.push_str(&h.header);
        out.push('\n');
        if let (true, Some(n)) = (skip_noise, &h.noise) {
            out.push_str(&format!("[{} hunk omitted: {}]\n", n.kind, n.detail));
            continue;
        }
        // keep[i]: line i is printed
        let keep: Vec<bool> = match context {
            None => vec![true; h.lines.len()],
            Some(c) => {
                let mut k = vec![false; h.lines.len()];
                for (i, l) in h.lines.iter().enumerate() {
                    if l.kind != LineKind::Context {
                        let hi = (i + c).min(h.lines.len() - 1);
                        k[i.saturating_sub(c)..=hi].fill(true);
                    }
                }
                k
            }
        };
        for (l, _) in h.lines.iter().zip(&keep).filter(|(_, k)| **k) {
            let sign = match l.kind {
                LineKind::Add => '+',
                LineKind::Del => '-',
                LineKind::Context => ' ',
            };
            if line_numbers {
                match l.new {
                    Some(n) => out.push_str(&format!("{n:>5} {sign}{}\n", l.text)),
                    None => out.push_str(&format!("      {sign}{}\n", l.text)),
                }
            } else {
                out.push(sign);
                out.push_str(&l.text);
                out.push('\n');
            }
            if out.len() >= max_chars {
                truncated = true;
                break 'outer;
            }
        }
    }
    if truncated {
        let mut cut = max_chars.min(out.len());
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
        out.push_str("\n[... diff truncated ...]\n");
    }
    (out, truncated)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
diff --git a/src/a.rs b/src/a.rs
index 111..222 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -1,4 +1,5 @@ fn main
 line1
-line2
+line2 changed
+line2b
 line3
 line4
@@ -20,2 +21,2 @@
 x
-y
\\ No newline at end of file
+z
\\ No newline at end of file
diff --git a/new.txt b/new.txt
new file mode 100644
index 0000000..333
--- /dev/null
+++ b/new.txt
@@ -0,0 +1,2 @@
+hello
+world
diff --git a/gone.txt b/gone.txt
deleted file mode 100644
index 444..0000000
--- a/gone.txt
+++ /dev/null
@@ -1,1 +0,0 @@
-bye
diff --git a/old name.md b/new name.md
similarity index 90%
rename from old name.md
rename to new name.md
index 555..666 100644
--- a/old name.md
+++ b/new name.md
@@ -1 +1 @@
-a
+b
diff --git a/pure.rs b/moved.rs
similarity index 100%
rename from pure.rs
rename to moved.rs
diff --git a/img.png b/img.png
new file mode 100644
index 0000..777
Binary files /dev/null and b/img.png differ
";

    #[test]
    fn parses_all_shapes() {
        let f = parse_unified(SAMPLE);
        assert_eq!(f.len(), 6);

        let a = &f[0];
        assert_eq!(a.path, "src/a.rs");
        assert_eq!(a.status, FileStatus::Modified);
        assert_eq!(a.old_path, None);
        assert_eq!((a.additions, a.deletions), (3, 2));
        assert_eq!(a.hunks.len(), 2);
        assert_eq!(a.hunks[0].header, "@@ -1,4 +1,5 @@ fn main");
        assert_eq!(a.hunks[0].lines.len(), 6);
        assert_eq!(a.hunks[0].lines[1].kind, LineKind::Del);
        assert_eq!(a.hunks[0].lines[1].old, Some(2));
        assert_eq!(a.hunks[0].lines[1].new, None);
        assert_eq!(a.hunks[0].lines[2].new, Some(2));
        // "\ No newline" markers are not lines
        assert_eq!(a.hunks[1].lines.len(), 3);
        assert_eq!(a.hunks[1].lines[2].text, "z");
        assert_eq!(a.hunks[1].lines[2].new, Some(22));

        let n = &f[1];
        assert_eq!((n.path.as_str(), n.status), ("new.txt", FileStatus::Added));
        assert_eq!((n.additions, n.deletions), (2, 0));

        let d = &f[2];
        assert_eq!((d.path.as_str(), d.status), ("gone.txt", FileStatus::Deleted));
        assert_eq!((d.additions, d.deletions), (0, 1));

        let r = &f[3];
        assert_eq!(r.status, FileStatus::Renamed);
        assert_eq!(r.path, "new name.md");
        assert_eq!(r.old_path.as_deref(), Some("old name.md"));
        assert_eq!((r.additions, r.deletions), (1, 1));

        let p = &f[4];
        assert_eq!(p.status, FileStatus::Renamed);
        assert_eq!(p.path, "moved.rs");
        assert_eq!(p.old_path.as_deref(), Some("pure.rs"));
        assert!(p.hunks.is_empty());

        let b = &f[5];
        assert!(b.binary);
        assert_eq!(b.path, "img.png");
        assert_eq!(b.status, FileStatus::Added);
        assert!(b.hunks.is_empty());
    }

    #[test]
    fn deleted_line_that_looks_like_header() {
        let d = "\
diff --git a/f b/f
--- a/f
+++ b/f
@@ -1,2 +1,1 @@
--- not a header
 keep
";
        let f = parse_unified(d);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].deletions, 1);
        assert_eq!(f[0].hunks[0].lines[0].text, "-- not a header");
    }

    #[test]
    fn binary_with_spaces_in_name() {
        let d = "diff --git a/my pic.png b/my pic.png\nindex 1..2 100644\nBinary files a/my pic.png and b/my pic.png differ\n";
        let f = parse_unified(d);
        assert_eq!(f[0].path, "my pic.png");
        assert!(f[0].binary);
        assert_eq!(f[0].status, FileStatus::Modified);
    }

    #[test]
    fn quoted_paths() {
        let d = "diff --git \"a/caf\\303\\251.txt\" \"b/caf\\303\\251.txt\"\nnew file mode 100644\n--- /dev/null\n+++ \"b/caf\\303\\251.txt\"\n@@ -0,0 +1 @@\n+x\n";
        let f = parse_unified(d);
        assert_eq!(f[0].path, "café.txt");
        assert_eq!(f[0].status, FileStatus::Added);
    }

    #[test]
    fn empty_and_garbage() {
        assert!(parse_unified("").is_empty());
        assert!(parse_unified("hello\nworld").is_empty());
    }

    #[test]
    fn render_truncates_and_numbers() {
        let f = &parse_unified(SAMPLE)[0];
        let (t, tr) = render(f, 1_000_000, true);
        assert!(!tr);
        assert!(t.contains("    2 +line2 changed"));
        assert!(t.contains("      -line2"));
        let (t2, tr2) = render(f, 20, false);
        assert!(tr2);
        assert!(t2.contains("truncated"));
    }

    #[test]
    fn render_without_context_keeps_headers() {
        let f = &parse_unified(SAMPLE)[0];
        let (t, tr) = render_with(f, 1_000_000, false, Some(0), false);
        assert!(!tr);
        assert!(t.contains("@@ -1,4 +1,5 @@"));
        assert!(t.contains("-line2\n+line2 changed\n+line2b\n"));
        assert!(!t.contains(" line1") && !t.contains(" line3"));
        let (t1, _) = render_with(f, 1_000_000, false, Some(1), false);
        assert!(t1.contains(" line1") && t1.contains(" line3") && !t1.contains(" line4"));
    }

    #[test]
    fn crlf_changes_stay_visible() {
        let t = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n-one\n-two\n+one\r\n+two\r\n";
        let f = &parse_unified(t)[0];
        let l = &f.hunks[0].lines;
        assert_eq!(l.len(), 4);
        assert_eq!((f.additions, f.deletions), (2, 2));
        assert_eq!(l[0].text, "one");
        assert_eq!(l[2].text, "one\r");
        assert_eq!(l[3].text, "two\r");
        // a CRLF context line keeps its '\r' too, and a trailing newline adds no phantom line
        let t = "diff --git a/b b/b\n--- a/b\n+++ b/b\n@@ -1,2 +1,2 @@\n ctx\r\n-x\n+y\n";
        let l = &parse_unified(t)[0].hunks[0].lines;
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].text, "ctx\r");
    }

    #[test]
    fn bitbucket_excluded_files_are_truncated_with_a_note_not_modified_plus_zero() {
        // real Bitbucket output: `File excluded by pattern "*.lock"` right after the diff --git line
        let files = parse_unified(include_str!("provider/fixtures/bb_diff_excluded.txt"));
        assert_eq!(files.len(), 3);
        let lock = files.iter().find(|f| f.path == "yarn.lock").unwrap();
        assert!(lock.truncated && lock.hunks.is_empty() && lock.note == "excluded from Bitbucket's diff", "{lock:?}");
        assert_eq!((lock.additions, lock.deletions), (0, 0));
        for f in files.iter().filter(|f| f.path != "yarn.lock") {
            assert!(!f.truncated && f.note.is_empty() && !f.hunks.is_empty(), "{}", f.path);
        }
        // a line that merely looks like it, inside a hunk, is content
        let d = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,1 +1,1 @@\n-File excluded by pattern \"a\"\n+ok\n";
        let f = &parse_unified(d)[0];
        assert!(!f.truncated && f.deletions == 1);
    }
}
