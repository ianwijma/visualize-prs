//! Splitting a review into passes that fit the reviewer's context window, instead of cutting diffs at a fixed size.
//!
//! The planner works on sizes only (characters), so it is pure and testable: it decides which files go into which
//! pass, which files get their whole head version (the rest get windows around the hunks), and which diffs must be
//! cut because a single file is bigger than a whole prompt. Everything it shortens is reported, never silent.

use std::collections::HashSet;

/// A review pass never holds more than this many characters (about 280k tokens), whatever the window.
pub const PASS_MAX_CHARS: usize = 1_000_000;
/// Codex's window is not verifiable from here; keep its passes well below any plausible window (about 140k tokens).
pub const CODEX_PASS_CHARS: usize = 500_000;
/// Assumed window when the real one is unknown (tokens).
pub const DEFAULT_WINDOW_TOKENS: u64 = 200_000;
/// Reviews are split into at most this many passes; files beyond that are reported as omitted.
pub const MAX_PASSES: usize = 6;
/// Characters reserved in every pass for the pass note and the reply scaffold.
const PASS_OVERHEAD: usize = 2_500;

/// Characters one pass may hold for a model with `window_tokens` of context: about two characters per token (code is
/// 3 to 4, the rest is headroom for the reply and thinking), capped by [`PASS_MAX_CHARS`].
pub fn pass_budget(window_tokens: u64) -> usize {
    ((window_tokens.max(32_000) as usize).saturating_mul(2)).min(PASS_MAX_CHARS)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// Index into the PR's file list.
    pub idx: usize,
    /// Group rank (position of its group in the review order); items of one group stay together when possible.
    pub unit: usize,
    /// 0 = high risk, 1 = medium, 2 = low.
    pub risk: u8,
    /// Characters of the full diff (with line numbers).
    pub diff: usize,
    /// Characters of the whole head version (0 = none available).
    pub ctx_full: usize,
    /// Characters of the windowed head version (0 = none available).
    pub ctx_win: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Pass {
    /// File indices whose diffs are in this pass (review order).
    pub files: Vec<usize>,
    /// File indices whose head version is shown whole (the other files with content get windows).
    pub full_ctx: HashSet<usize>,
    /// Diffs that must be cut: (file index, characters allowed).
    pub cut: Vec<(usize, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Plan {
    pub passes: Vec<Pass>,
    /// Files dropped because the pass limit was reached.
    pub omitted: Vec<usize>,
    /// The review was split into several passes.
    pub split: bool,
    /// Files that would have liked their whole head version but only fit windowed.
    pub windowed: Vec<usize>,
}

fn upgrade_context(items: &[&Item], mut room: usize, pass: &mut Pass) {
    let mut by_risk: Vec<&&Item> = items.iter().collect();
    by_risk.sort_by_key(|i| (i.risk, i.idx));
    for it in by_risk {
        if it.ctx_full == 0 {
            continue;
        }
        let extra = it.ctx_full.saturating_sub(it.ctx_win);
        if extra <= room {
            room -= extra;
            pass.full_ctx.insert(it.idx);
        }
    }
}

/// Plan the passes for `items` (already restricted to files that have a diff to review). `header` is the size of the
/// part of the prompt every pass repeats (PR text, overview, groups, summaries), `budget` what one pass may hold.
pub fn plan(items: &[Item], header: usize, budget: usize) -> Plan {
    if items.is_empty() {
        return Plan { passes: vec![Pass::default()], ..Plan::default() };
    }
    let cap = budget.saturating_sub(header + PASS_OVERHEAD);
    let diffs: usize = items.iter().map(|i| i.diff).sum();
    let all_full: usize = items.iter().map(|i| i.ctx_full).sum();
    let all_win: usize = items.iter().map(|i| i.ctx_win).sum();
    let refs: Vec<&Item> = items.iter().collect();
    let mut order = refs.clone();
    order.sort_by_key(|i| (i.unit, i.risk, i.idx));

    // One pass: everything whole.
    if diffs + all_full <= cap {
        let pass = Pass { files: order.iter().map(|i| i.idx).collect(), full_ctx: items.iter().filter(|i| i.ctx_full > 0).map(|i| i.idx).collect(), cut: vec![] };
        return Plan { passes: vec![pass], ..Plan::default() };
    }
    // One pass: full diffs, windows where the whole file does not fit.
    if diffs + all_win <= cap {
        let mut pass = Pass { files: order.iter().map(|i| i.idx).collect(), ..Pass::default() };
        upgrade_context(&refs, cap - (diffs + all_win), &mut pass);
        let windowed = items.iter().filter(|i| i.ctx_full > 0 && !pass.full_ctx.contains(&i.idx)).map(|i| i.idx).collect();
        return Plan { passes: vec![pass], windowed, ..Plan::default() };
    }

    // Several passes: units (groups) in review order, split to single files when a group alone is too big.
    let cost = |i: &Item| i.diff + i.ctx_win;
    let mut units: Vec<Vec<&Item>> = Vec::new();
    for it in &order {
        match units.last_mut() {
            Some(u) if u[0].unit == it.unit => u.push(it),
            _ => units.push(vec![it]),
        }
    }
    let mut packed: Vec<Vec<&Item>> = Vec::new();
    let mut cur: Vec<&Item> = Vec::new();
    let mut cur_cost = 0usize;
    for u in units {
        let u_cost: usize = u.iter().map(|i| cost(i)).sum();
        let parts: Vec<Vec<&Item>> = if u_cost > cap { u.into_iter().map(|i| vec![i]).collect() } else { vec![u] };
        for part in parts {
            let c: usize = part.iter().map(|i| cost(i)).sum();
            if !cur.is_empty() && cur_cost + c > cap {
                packed.push(std::mem::take(&mut cur));
                cur_cost = 0;
            }
            cur_cost += c;
            cur.extend(part);
        }
    }
    if !cur.is_empty() {
        packed.push(cur);
    }
    let mut omitted: Vec<usize> = Vec::new();
    if packed.len() > MAX_PASSES {
        for dropped in packed.split_off(MAX_PASSES) {
            omitted.extend(dropped.iter().map(|i| i.idx));
        }
    }
    let mut passes = Vec::new();
    let mut windowed = Vec::new();
    for items_in_pass in &packed {
        let mut pass = Pass { files: items_in_pass.iter().map(|i| i.idx).collect(), ..Pass::default() };
        // A file bigger than a whole pass: its diff gets what is left after a quarter of the pass for context.
        if let [one] = items_in_pass.as_slice() {
            if cost(one) > cap {
                let ctx_room = one.ctx_win.min(cap / 4);
                let allowed = cap.saturating_sub(ctx_room);
                if one.diff > allowed {
                    pass.cut.push((one.idx, allowed));
                }
            }
        }
        let used: usize = items_in_pass.iter().map(|i| pass.cut.iter().find(|c| c.0 == i.idx).map(|c| c.1 + i.ctx_win.min(cap / 4)).unwrap_or(cost(i))).sum();
        upgrade_context(items_in_pass, cap.saturating_sub(used), &mut pass);
        windowed.extend(items_in_pass.iter().filter(|i| i.ctx_full > 0 && !pass.full_ctx.contains(&i.idx)).map(|i| i.idx));
        passes.push(pass);
    }
    Plan { passes, omitted, split: true, windowed }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn it(idx: usize, unit: usize, risk: u8, diff: usize, full: usize, win: usize) -> Item {
        Item { idx, unit, risk, diff, ctx_full: full, ctx_win: win }
    }

    #[test]
    fn budget_follows_the_window() {
        assert_eq!(pass_budget(200_000), 400_000);
        assert_eq!(pass_budget(1_000_000), PASS_MAX_CHARS);
        assert_eq!(pass_budget(0), 64_000);
    }

    #[test]
    fn everything_fits_in_one_pass_with_full_files() {
        let items = vec![it(0, 0, 0, 1000, 5000, 2000), it(1, 0, 2, 500, 0, 0)];
        let p = plan(&items, 1000, 100_000);
        assert_eq!(p.passes.len(), 1);
        assert!(!p.split && p.windowed.is_empty() && p.omitted.is_empty());
        assert_eq!(p.passes[0].full_ctx, [0].into_iter().collect());
        assert_eq!(p.passes[0].files, vec![0, 1]);
    }

    #[test]
    fn full_files_are_downgraded_by_risk_before_splitting() {
        // diffs 20k; full contexts 30k + 30k, windows 5k + 5k; cap = 60k - 3.5k = 56.5k -> only one whole file fits
        let items = vec![it(0, 0, 2, 10_000, 30_000, 5_000), it(1, 0, 0, 10_000, 30_000, 5_000)];
        let p = plan(&items, 1000, 60_000);
        assert_eq!(p.passes.len(), 1);
        assert_eq!(p.passes[0].full_ctx, [1].into_iter().collect(), "the high-risk file keeps its whole version");
        assert_eq!(p.windowed, vec![0]);
    }

    #[test]
    fn big_prs_are_split_by_group_not_truncated() {
        // three groups of 40k each, a pass holds ~50k
        let items: Vec<Item> = (0..6).map(|i| it(i, i / 2, 1, 20_000, 0, 0)).collect();
        let p = plan(&items, 1000, 50_000 + 1000 + PASS_OVERHEAD);
        assert!(p.split);
        assert_eq!(p.passes.len(), 3);
        assert_eq!(p.passes[0].files, vec![0, 1]);
        assert_eq!(p.passes[2].files, vec![4, 5]);
        assert!(p.passes.iter().all(|x| x.cut.is_empty()) && p.omitted.is_empty());
    }

    #[test]
    fn an_oversized_group_is_split_into_files_and_a_giant_file_is_cut_and_reported() {
        let items = vec![it(0, 0, 1, 30_000, 0, 0), it(1, 0, 1, 30_000, 0, 0), it(2, 0, 0, 500_000, 400_000, 20_000)];
        let p = plan(&items, 0, 100_000 + PASS_OVERHEAD);
        assert!(p.split);
        let giant = p.passes.iter().find(|x| x.files == vec![2]).expect("giant file alone");
        assert_eq!(giant.cut.len(), 1);
        assert!(giant.cut[0].1 <= 100_000 && giant.cut[0].1 >= 70_000, "{:?}", giant.cut);
        assert!(!giant.full_ctx.contains(&2));
        assert!(p.windowed.contains(&2));
    }

    #[test]
    fn pass_limit_reports_omitted_files() {
        let items: Vec<Item> = (0..20).map(|i| it(i, i, 1, 60_000, 0, 0)).collect();
        let p = plan(&items, 0, 70_000 + PASS_OVERHEAD);
        assert_eq!(p.passes.len(), MAX_PASSES);
        assert_eq!(p.omitted.len(), 20 - MAX_PASSES);
        assert_eq!(p.omitted[0], MAX_PASSES);
    }

    #[test]
    fn empty_plan_is_one_empty_pass() {
        let p = plan(&[], 10, 1000);
        assert_eq!(p.passes.len(), 1);
        assert!(p.passes[0].files.is_empty());
    }
}
