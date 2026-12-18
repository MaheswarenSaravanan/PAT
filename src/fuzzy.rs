// spec §3.B.2: fuzzy autocomplete for participant names.
// Matching = case-insensitive subsequence; ranking = (first-match position, name length).
/// True if every char of `query` appears in `candidate` in order (case-insensitive).
pub fn is_subsequence(query: &str, candidate: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let q: Vec<char> = query.to_lowercase().chars().collect();
    let c: Vec<char> = candidate.to_lowercase().chars().collect();
    let mut i = 0;
    for &ch in &c {
        if i < q.len() && ch == q[i] {
            i += 1;
            if i == q.len() {
                return true;
            }
        }
    }
    false
}

fn first_char_pos(query: &str, candidate: &str) -> Option<usize> {
    let qc = query.chars().next()?;
    candidate.chars().position(|c| c == qc)
}

/// Rank `names` against `query`: subsequence matches only; sort by
/// (index of first match, name length). Empty query: all names by length.
/// Capped at `limit`.
pub fn rank(names: &[String], query: &str, limit: usize) -> Vec<String> {
    let q = query.to_lowercase();
    let mut scored: Vec<(usize, usize, String)> = Vec::new();
    for n in names {
        let nl = n.to_lowercase();
        if q.is_empty() {
            scored.push((usize::MAX, nl.chars().count(), n.clone()));
        } else if is_subsequence(&q, &nl) {
            let pos = first_char_pos(&q, &nl).unwrap_or(usize::MAX);
            scored.push((pos, nl.chars().count(), n.clone()));
        }
    }
    scored.sort();
    scored.into_iter().map(|(_, _, n)| n).take(limit).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn subsequence_matching_case_insensitive() {
        assert!(is_subsequence("ali", "Alice"));
        assert!(is_subsequence("bm", "Bob Martin"));
        assert!(!is_subsequence("xyz", "Alice"));
    }

    #[test]
    fn ranks_prefix_first_then_subsequence_shorter_first() {
        let pool = names(&["alice", "al", "alicia", "bob"]);
        let r = rank(&pool, "al", 8);
        assert_eq!(r, vec!["al".to_string(), "alice".to_string(), "alicia".to_string()]);
        assert!(!r.contains(&"bob".to_string()));
    }

    #[test]
    fn empty_query_returns_top_by_length() {
        let pool = names(&["zoe", "al", "christina"]);
        assert_eq!(rank(&pool, "", 2), vec!["al".to_string(), "zoe".to_string()]);
    }

    #[test]
    fn respects_limit() {
        let pool = names(&["a", "ab", "abc", "abcd"]);
        assert_eq!(rank(&pool, "a", 2).len(), 2);
    }
}
