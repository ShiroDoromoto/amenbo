//! The order that puts tasks joined by dependencies one after another, blockers first.
//!
//! It is worked out in memory: which task follows which depends on the ones already placed, and an
//! `ORDER BY` has no term for that. Nothing here reads the store — [`super::read::list_task_ids`] hands in
//! the ids and the dependencies, and cuts the page from what comes back.

use std::cmp::Reverse;
use std::collections::HashMap;

/// One dependency, by the ids of the two tasks it joins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DependencyEnds {
    /// The task that is waited on.
    pub blocker: i64,
    /// The task that waits on it.
    pub dependent: i64,
}

/// `ranked` with its chains gathered: every task joined by dependencies, directly or through others, stands
/// in one run with each task after the ones it waits on. `ranked` is the order the tasks would have without
/// them, each id once, and it settles everything a dependency does not:
///
/// - a chain stands where its first task ranked, and a task on its own is a chain of one;
/// - inside a chain, what the task just placed leaves free comes next, so a branch is followed to its end
///   before the next one is begun. Of several free at once, the higher-ranked goes first.
///
/// A dependency with an end outside `ranked` joins nothing. One that would close a cycle is refused when it
/// is written; were one here anyway, the highest-ranked task left is taken as the way in, so every task still
/// comes out exactly once. The work grows with the tasks and the dependencies, not with their product.
pub(super) fn chain_order(ranked: &[i64], dependencies: &[DependencyEnds]) -> Vec<i64> {
    let rank_of: HashMap<i64, usize> = ranked.iter().enumerate().map(|(rank, id)| (*id, rank)).collect();
    let mut blockers: Vec<Vec<usize>> = vec![Vec::new(); ranked.len()];
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); ranked.len()];
    for d in dependencies {
        let (Some(&blocker), Some(&dependent)) = (rank_of.get(&d.blocker), rank_of.get(&d.dependent)) else {
            continue;
        };
        if blocker != dependent {
            blockers[dependent].push(blocker);
            dependents[blocker].push(dependent);
        }
    }
    // A dependency written twice is counted twice here and taken off twice below.
    let mut waiting_on: Vec<usize> = blockers.iter().map(Vec::len).collect();
    // Lowest-ranked first, so that the highest-ranked ends up on top of the stack.
    for of_one in &mut dependents {
        of_one.sort_unstable_by_key(|&rank| Reverse(rank));
    }

    let mut order = Vec::with_capacity(ranked.len());
    let mut gathered = vec![false; ranked.len()];
    let mut placed = vec![false; ranked.len()];
    for first in 0..ranked.len() {
        if gathered[first] {
            continue;
        }
        let members = members_from(first, &blockers, &dependents, &mut gathered);
        let mut free: Vec<usize> = members.iter().rev().copied().filter(|&rank| waiting_on[rank] == 0).collect();
        let mut rest = members.iter().copied();
        // `rest` is reached only when nothing is free, which is the end of the chain or a cycle.
        while let Some(next) = free.pop().or_else(|| rest.find(|&rank| !placed[rank])) {
            placed[next] = true;
            order.push(ranked[next]);
            for &dependent in &dependents[next] {
                waiting_on[dependent] -= 1;
                if waiting_on[dependent] == 0 && !placed[dependent] {
                    free.push(dependent);
                }
            }
        }
    }
    order
}

/// The ranks joined to `first` by dependencies in either direction, `first` included, ascending. Each is
/// marked in `gathered`.
fn members_from(
    first: usize,
    blockers: &[Vec<usize>],
    dependents: &[Vec<usize>],
    gathered: &mut [bool],
) -> Vec<usize> {
    gathered[first] = true;
    let mut members = vec![first];
    let mut read = 0;
    while read < members.len() {
        let rank = members[read];
        read += 1;
        for &joined in blockers[rank].iter().chain(&dependents[rank]) {
            if !gathered[joined] {
                gathered[joined] = true;
                members.push(joined);
            }
        }
    }
    members.sort_unstable();
    members
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The order of `ranked` under dependencies written as `(blocker, dependent)`.
    fn chained(ranked: &[i64], pairs: &[(i64, i64)]) -> Vec<i64> {
        let dependencies: Vec<DependencyEnds> =
            pairs.iter().map(|&(blocker, dependent)| DependencyEnds { blocker, dependent }).collect();
        chain_order(ranked, &dependencies)
    }

    #[test]
    fn tasks_without_dependencies_keep_their_order() {
        assert_eq!(chained(&[3, 1, 2], &[]), vec![3, 1, 2]);
        assert!(chained(&[], &[(1, 2)]).is_empty());
    }

    #[test]
    fn a_chain_runs_blockers_first_from_where_its_first_task_ranked() {
        assert_eq!(chained(&[1, 2, 3, 4, 5], &[(2, 5)]), vec![1, 2, 5, 3, 4]);
        assert_eq!(chained(&[1, 2, 3, 4, 5], &[(5, 4), (4, 2)]), vec![1, 5, 4, 2, 3], "the last one blocks");
        assert_eq!(chained(&[1, 2, 3, 4], &[(1, 3), (2, 4)]), vec![1, 3, 2, 4], "two chains stay apart");
    }

    #[test]
    fn a_branch_is_followed_to_its_end_before_the_next() {
        assert_eq!(chained(&[1, 2, 3, 4, 5], &[(1, 2), (1, 3), (2, 4), (3, 5)]), vec![1, 2, 4, 3, 5]);
        assert_eq!(chained(&[1, 3, 2], &[(1, 2), (1, 3)]), vec![1, 3, 2], "the higher-ranked branch first");
    }

    #[test]
    fn a_task_waits_for_every_one_of_its_blockers() {
        assert_eq!(chained(&[1, 2, 3, 4], &[(1, 3), (4, 3)]), vec![1, 4, 3, 2]);
        assert_eq!(chained(&[1, 2, 3, 4], &[(1, 2), (1, 3), (2, 4), (3, 4)]), vec![1, 2, 3, 4]);
    }

    #[test]
    fn a_cycle_still_yields_every_task_once() {
        assert_eq!(chained(&[1, 2, 3], &[(1, 3), (3, 1)]), vec![1, 3, 2]);
        assert_eq!(chained(&[1, 2, 3, 4], &[(4, 2), (2, 3), (3, 2)]), vec![1, 4, 2, 3], "entered from outside");
        assert_eq!(chained(&[1, 2], &[(1, 1)]), vec![1, 2], "a task that waits on itself");
    }

    #[test]
    fn a_repeated_dependency_and_one_with_an_end_elsewhere_are_harmless() {
        assert_eq!(chained(&[1, 2, 3], &[(3, 1), (3, 1)]), vec![3, 1, 2]);
        assert_eq!(chained(&[1, 2, 3], &[(9, 1), (3, 9)]), vec![1, 2, 3]);
    }

    /// One chain as long as a large store, blockers last: neither the stack nor the clock gives out.
    #[test]
    fn a_very_long_chain_is_ordered() {
        let ranked: Vec<i64> = (0..100_000).collect();
        let pairs: Vec<(i64, i64)> = (1..100_000).map(|id| (id, id - 1)).collect();
        assert!(chained(&ranked, &pairs).into_iter().eq((0..100_000).rev()));
    }
}
