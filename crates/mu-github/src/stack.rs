//! Pure derivations over PR lists: stacks, the badge state and the PR a session is "about".
use crate::types::{MergeMethod, PrState, PrSummary};

/// A PR in a stack: its index in the input slice and its distance from the stack's root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StackEntry {
    pub index: usize,
    pub depth: usize,
}

/// Chains of PRs where one's base branch is another's head branch (same repo). Each chain lists the
/// root first and children after their parent (depth-first), so `depth` gives the indent. PRs in no
/// chain come back as chains of one; callers show chains longer than one as stacks.
pub fn derive_stacks(prs: &[PrSummary]) -> Vec<Vec<StackEntry>> {
    let parent: Vec<Option<usize>> = (0..prs.len()).map(|i| parent_of(prs, i)).collect();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); prs.len()];
    for (i, p) in parent.iter().enumerate() {
        if let Some(p) = p {
            children[*p].push(i);
        }
    }
    let mut seen = vec![false; prs.len()];
    let mut out = Vec::new();
    let roots = (0..prs.len()).filter(|i| parent[*i].is_none());
    // Nodes in a parent cycle have no root; they start chains of their own after the real roots.
    for start in roots.chain(0..prs.len()) {
        if seen[start] {
            continue;
        }
        let mut chain = Vec::new();
        let mut todo = vec![(start, 0usize)];
        while let Some((i, depth)) = todo.pop() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            chain.push(StackEntry { index: i, depth });
            for c in children[i].iter().rev() {
                todo.push((*c, depth + 1));
            }
        }
        out.push(chain);
    }
    out
}

/// The commit title a merge gets unless the person writes one. A rebase takes none.
pub fn merge_title(s: &PrSummary, method: MergeMethod) -> Option<String> {
    match method {
        MergeMethod::Squash => Some(format!("{} (#{})", s.title, s.number)),
        MergeMethod::Merge => Some(format!("Merge pull request #{} from {}/{}", s.number, s.repo.owner, s.head_ref)),
        MergeMethod::Rebase => None,
    }
}

/// The ask for the agent that owns the stack's lowest open PR: `live` are the open PRs bottom first, `merged` those
/// of the chain already merged, `base` where the chain lands.
pub fn rebase_prompt(live: &[PrSummary], merged: &[u64], base: &str) -> String {
    let chain: Vec<String> = live.iter().map(|p| format!("#{}", p.number)).collect();
    let after = match merged {
        [] => String::new(),
        m => format!(" after {} merged", m.iter().map(|n| format!("#{n}")).collect::<Vec<_>>().join(", ")),
    };
    let branches: Vec<&str> = live.iter().map(|p| p.head_ref.as_str()).collect();
    format!(
        "Rebase the stack {} onto {base}{after}, force-push with lease each branch, and report. \
         Branches, bottom first: {}.",
        chain.join(" › "),
        branches.join(", ")
    )
}

/// The PR whose head branch is `prs[i]`'s base: live ones first, then the most recently updated.
fn parent_of(prs: &[PrSummary], i: usize) -> Option<usize> {
    let pr = &prs[i];
    (0..prs.len())
        .filter(|&j| {
            j != i
                && prs[j].repo.same_as(&pr.repo)
                && prs[j].head_ref == pr.base_ref
                && prs[j].head_ref != prs[j].base_ref
        })
        .max_by(|&a, &b| {
            (prs[a].state.is_live(), &prs[a].updated_at).cmp(&(prs[b].state.is_live(), &prs[b].updated_at))
        })
}

/// The one state a set of PRs shows: draft when all are drafts, open when any can still be merged,
/// merged when all are, else closed. `None` for an empty set.
pub fn badge_state(prs: &[PrSummary]) -> Option<PrState> {
    if prs.is_empty() {
        return None;
    }
    Some(if prs.iter().all(|p| p.state == PrState::Draft) {
        PrState::Draft
    } else if prs.iter().any(|p| p.state.is_live()) {
        PrState::Open
    } else if prs.iter().all(|p| p.state == PrState::Merged) {
        PrState::Merged
    } else {
        PrState::Closed
    })
}

/// Index of the PR to feature: the only live one; with several, the tip of the most recently updated
/// live chain (else the most recently updated live PR); with none, the most recently updated.
pub fn current_pr(prs: &[PrSummary]) -> Option<usize> {
    let newest = |idx: &mut dyn Iterator<Item = usize>| idx.max_by(|&a, &b| prs[a].updated_at.cmp(&prs[b].updated_at));
    let live: Vec<usize> = (0..prs.len()).filter(|&i| prs[i].state.is_live()).collect();
    match live.as_slice() {
        [] => newest(&mut (0..prs.len())),
        [one] => Some(*one),
        _ => {
            let subset: Vec<PrSummary> = live.iter().map(|&i| prs[i].clone()).collect();
            let chain = derive_stacks(&subset)
                .into_iter()
                .filter(|c| c.len() > 1)
                .max_by(|a, b| chain_updated(&subset, a).cmp(chain_updated(&subset, b)));
            match chain {
                Some(c) => c.iter().max_by_key(|e| e.depth).map(|e| live[e.index]),
                None => newest(&mut live.iter().copied()),
            }
        }
    }
}

fn chain_updated<'a>(prs: &'a [PrSummary], chain: &[StackEntry]) -> &'a str {
    chain.iter().map(|e| prs[e.index].updated_at.as_str()).max().unwrap_or("")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::repo::Repo;
    use crate::types::{ChecksRollup, Mergeable, ReviewDecision};

    pub(crate) fn pr(n: u64, head: &str, base: &str, state: PrState, updated: &str) -> PrSummary {
        PrSummary {
            repo: Repo::github("o", "r"),
            number: n,
            title: format!("pr {n}"),
            url: format!("https://github.com/o/r/pull/{n}"),
            state,
            head_ref: head.into(),
            base_ref: base.into(),
            head_sha: format!("{n:040x}"),
            checks: ChecksRollup::None,
            review: ReviewDecision::None,
            mergeable: Mergeable::Clean,
            updated_at: updated.into(),
        }
    }

    fn shape(stacks: &[Vec<StackEntry>]) -> Vec<Vec<(usize, usize)>> {
        stacks.iter().map(|c| c.iter().map(|e| (e.index, e.depth)).collect()).collect()
    }

    #[test]
    fn chains_by_base_equals_head() {
        use PrState::Open;
        let prs = [
            pr(3, "c", "b", Open, "3"),
            pr(1, "a", "main", Open, "1"),
            pr(2, "b", "a", Open, "2"),
            pr(9, "x", "main", Open, "9"),
        ];
        assert_eq!(shape(&derive_stacks(&prs)), [vec![(1, 0), (2, 1), (0, 2)], vec![(3, 0)]]);
    }

    #[test]
    fn siblings_share_a_parent_and_depth() {
        use PrState::Open;
        let prs = [
            pr(1, "a", "main", Open, "1"),
            pr(2, "b", "a", Open, "2"),
            pr(3, "c", "a", Open, "3"),
            pr(4, "d", "c", Open, "4"),
        ];
        assert_eq!(shape(&derive_stacks(&prs)), [vec![(0, 0), (1, 1), (2, 1), (3, 2)]]);
    }

    #[test]
    fn other_repos_do_not_link_and_cycles_terminate() {
        use PrState::Open;
        let mut other = pr(2, "b", "a", Open, "2");
        other.repo = Repo::github("o", "elsewhere");
        let prs = [pr(1, "a", "main", Open, "1"), other];
        assert_eq!(shape(&derive_stacks(&prs)), [vec![(0, 0)], vec![(1, 0)]]);
        let cyc = [pr(1, "a", "b", Open, "1"), pr(2, "b", "a", Open, "2")];
        let flat: usize = derive_stacks(&cyc).iter().map(Vec::len).sum();
        assert_eq!(flat, 2);
    }

    #[test]
    fn live_parent_beats_a_stale_closed_one() {
        use PrState::*;
        let prs = [pr(1, "a", "main", Closed, "9"), pr(2, "a", "main", Open, "1"), pr(3, "b", "a", Open, "3")];
        let stacks = derive_stacks(&prs);
        let with_child = stacks.iter().find(|c| c.len() > 1).unwrap();
        assert_eq!(shape(std::slice::from_ref(with_child)), [vec![(1, 0), (2, 1)]]);
    }

    #[test]
    fn badge() {
        use PrState::*;
        let b = |states: &[PrState]| {
            let prs: Vec<_> = states.iter().enumerate().map(|(i, s)| pr(i as u64, "h", "main", *s, "1")).collect();
            badge_state(&prs)
        };
        assert_eq!(b(&[]), None);
        assert_eq!(b(&[Draft, Draft]), Some(Draft));
        assert_eq!(b(&[Draft, Open]), Some(Open));
        assert_eq!(b(&[Merged, Open]), Some(Open));
        assert_eq!(b(&[Merged, Draft]), Some(Open));
        assert_eq!(b(&[Merged, Merged]), Some(Merged));
        assert_eq!(b(&[Merged, Closed]), Some(Closed));
        assert_eq!(b(&[Closed]), Some(Closed));
    }

    #[test]
    fn current_is_the_single_open_one() {
        use PrState::*;
        let prs = [pr(1, "a", "main", Merged, "9"), pr(2, "b", "main", Open, "1")];
        assert_eq!(current_pr(&prs), Some(1));
        assert_eq!(current_pr(&[]), None);
    }

    #[test]
    fn current_is_the_tip_of_the_open_chain() {
        use PrState::*;
        let prs = [
            pr(1, "a", "main", Open, "5"),
            pr(2, "b", "a", Open, "4"),
            pr(3, "c", "b", Draft, "3"),
            pr(4, "z", "main", Open, "9"),
            pr(5, "old", "main", Merged, "9"),
        ];
        assert_eq!(current_pr(&prs), Some(2));
    }

    #[test]
    fn current_without_a_chain_is_the_newest_live_else_newest() {
        use PrState::*;
        let live = [pr(1, "a", "main", Open, "1"), pr(2, "b", "main", Open, "2"), pr(3, "c", "main", Closed, "3")];
        assert_eq!(current_pr(&live), Some(1));
        let done = [pr(1, "a", "main", Closed, "1"), pr(2, "b", "main", Merged, "2")];
        assert_eq!(current_pr(&done), Some(1));
    }
}
