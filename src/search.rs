use unicode_normalization::UnicodeNormalization;

/// FTS5 stopwords: high-frequency tokens that match nearly the whole corpus.
const FTS_STOPWORDS: &[&str] = &[
    "a", "an", "the", "to", "of", "in", "on", "for", "and", "or", "is", "are", "was", "were", "be",
    "been", "with", "as", "at", "by", "it", "its", "this", "that", "these", "those", "from", "we",
    "you", "i", "can", "will", "do", "does", "how", "what", "why", "when", "our", "your", "my",
    "so", "if", "but", "not", "no", "all", "any", "into", "out", "up", "down", "about", "over",
];

/// Deduplicated query terms that preserve Unicode letters and numbers for FTS5.
/// Drop stopwords and one-character ASCII terms while keeping letters in languages
/// where one character can stand alone. Keep underscores in identifiers such as
/// `node_modules` so the quoted FTS query matches the entire identifier.
pub(crate) fn tokenize(question: &str) -> Vec<String> {
    let lowered = question.to_lowercase();
    let question = if lowered.is_ascii() {
        lowered
    } else {
        lowered.nfc().collect()
    };
    let mut seen: Vec<String> = Vec::new();
    for term in question.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
        let meaningful_length = term.chars().count() > 1 || !term.is_ascii();
        if meaningful_length && !FTS_STOPWORDS.contains(&term) && !seen.iter().any(|s| s == term) {
            seen.push(term.to_string());
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_stopwords_but_keeps_non_stopword_short_words() {
        // "why", "do", "we", "for", "the" are stopwords; "use" is not.
        assert_eq!(
            tokenize("why do we use sqlite for the store"),
            vec!["use", "sqlite", "store"]
        );
    }

    #[test]
    fn underscore_keeps_a_token_together() {
        assert_eq!(
            tokenize("worktree node_modules symlink"),
            vec!["worktree", "node_modules", "symlink"]
        );
    }

    #[test]
    fn single_char_tokens_are_dropped() {
        assert_eq!(tokenize("a b sqlite"), vec!["sqlite"]);
    }

    #[test]
    fn dedupes_repeated_terms() {
        assert_eq!(
            tokenize("sqlite sqlite database"),
            vec!["sqlite", "database"]
        );
    }
    #[test]
    fn unicode_words_stay_searchable_alongside_ascii() {
        assert_eq!(
            tokenize("visit Đà Nẵng, Göteborg, 東京駅, and فارسی — 会"),
            vec!["visit", "đà", "nẵng", "göteborg", "東京駅", "فارسی", "会"],
        );
    }
}
