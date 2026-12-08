//! Checks on the text a conversation list shows: a generated title must read as a title, and an
//! answer that only reports a failed search must not stand in for the question as a preview.

/// The most characters a usable title may have. A title made for the list is five to eight words;
/// the question placeholder is cut to 60.
const TITLE_MAX_CHARS: usize = 100;

/// Phrases a refusal, an apology or a retrieval failure is written in, lower case. A real title
/// does not contain them. Deliberately no bare "error" or "unable": people name conversations
/// "Error handling in Rust".
const FAILURE_PHRASES: &[&str] = &[
    "context missing",
    "missing context",
    "no context",
    "no relevant",
    "provided context",
    "not enough information",
    "insufficient information",
    "couldn't find",
    "could not find",
    "can't find",
    "cannot find",
    "unable to find",
    "didn't find",
    "did not find",
    "i don't have",
    "i do not have",
    "i'm sorry",
    "i am sorry",
    "i apologize",
    "i apologise",
    "sorry,",
    "as an ai",
    "i cannot",
    "i can't",
    "i'm unable",
    "i am unable",
    "nothing was found",
    "no saved item",
    "no matching",
];

fn names_a_failure(lower: &str) -> bool {
    FAILURE_PHRASES.iter().any(|p| lower.contains(p))
}

/// Whether `title` may be saved as a conversation's title: not empty, one line, short, not JSON,
/// and not a refusal, an apology or an error message.
pub fn is_usable_title(title: &str) -> bool {
    let t = title.trim();
    if t.is_empty() || t.chars().count() > TITLE_MAX_CHARS || t.contains(['\n', '\r']) {
        return false;
    }
    if t.starts_with(['{', '[']) || t.starts_with("```") {
        return false;
    }
    let lower = t.to_lowercase();
    if lower.starts_with("error:") || lower.starts_with("error -") {
        return false;
    }
    !names_a_failure(&lower)
}

/// Whether `answer` only reports that nothing was found or that the ask failed. Its first line
/// is read, since that is the line a list row shows. Used only for an answer that cites nothing:
/// an answer with sources found something.
pub fn is_retrieval_failure_answer(answer: &str) -> bool {
    let Some(first) = answer.lines().map(str::trim).find(|l| !l.is_empty()) else {
        return false;
    };
    let lower = first.to_lowercase();
    lower.starts_with("error:") || lower.starts_with("error -") || names_a_failure(&lower)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_titles_are_usable() {
        for t in ["Acme renewal date", "Error handling in Rust", "O'Brien question", "Plan de lanzamiento", "What did Sam say?"] {
            assert!(is_usable_title(t), "{t}");
        }
    }

    #[test]
    fn empty_long_multiline_and_json_titles_are_not_usable() {
        assert!(!is_usable_title("   "));
        assert!(!is_usable_title(&"word ".repeat(30)));
        assert!(!is_usable_title("Line one\nLine two"));
        assert!(!is_usable_title("{\"title\": \"x\"}"));
        assert!(!is_usable_title("[\"x\"]"));
        assert!(!is_usable_title("```Acme```"));
    }

    #[test]
    fn refusals_and_failures_are_not_usable_titles() {
        for t in [
            "Context missing for Acme query",
            "I couldn't find anything about Acme",
            "I don't have enough to title this",
            "Sorry, I can't help with that",
            "I apologize for the confusion",
            "No relevant context found",
            "Error: provider returned 500",
            "As an AI model I cannot title this",
        ] {
            assert!(!is_usable_title(t), "{t}");
        }
    }

    #[test]
    fn failure_answers_are_told_from_real_ones() {
        assert!(is_retrieval_failure_answer("I couldn't find anything about Acme in your saved items."));
        assert!(is_retrieval_failure_answer("\n\n## The provided context does not mention Acme."));
        assert!(is_retrieval_failure_answer("Error: the model did not respond"));
        assert!(!is_retrieval_failure_answer("The renewal is due Friday."));
        assert!(!is_retrieval_failure_answer(""));
    }
}
