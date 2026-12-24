//! The account recovery key while the Recovery screen is open (backups phase 3, task d2). The key lives here, in the
//! shell, and nowhere else: the screen gets the 24 words to draw and print, and sends back the three it typed. The
//! words are never logged, never kept in `kv` or settings, and never part of an error message. Cancel, closing the
//! screen and a finished save all end in [`RecoverySession::clear`], which drops the key (it wipes itself on drop).

use backup::recovery::{check_typed_words, pick_check_positions, RecoveryKey};
use zeroize::Zeroizing;

#[derive(Default)]
pub struct RecoverySession {
    key: Option<RecoveryKey>,
    /// The three words (1 to 24) the check asks for. Made by [`RecoverySession::ask`], so a check can only follow a
    /// look at the words.
    positions: Option<[usize; 3]>,
    /// Replacing: the key on file, already proved to the server, that signs for the new one.
    current: Option<RecoveryKey>,
    /// Confirming or replacing from a recovery file: its text, until its passphrase opens it.
    file: Option<Zeroizing<String>>,
    /// Goes up on every clear, so an answer that arrives after the screen closed is dropped.
    generation: u64,
}

impl RecoverySession {
    /// A new key to replace `current`, which the server has just accepted. Its words, to show.
    pub fn begin_replacing(&mut self, current: RecoveryKey) -> Vec<String> {
        self.clear();
        self.current = Some(current);
        self.begin()
    }

    pub fn current(&self) -> Option<&RecoveryKey> {
        self.current.as_ref()
    }

    pub fn set_file(&mut self, text: Zeroizing<String>) {
        self.file = Some(text);
    }

    pub fn file(&self) -> Option<Zeroizing<String>> {
        self.file.clone()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The words of this session's key: a new key the first time, the same one after (so "Show my words again" shows
    /// what was shown, not a different key).
    pub fn begin(&mut self) -> Vec<String> {
        if self.key.is_none() {
            self.key = Some(RecoveryKey::generate());
        }
        self.positions = None;
        self.words().unwrap_or_default()
    }

    pub fn words(&self) -> Option<Vec<String>> {
        self.key.as_ref().map(RecoveryKey::to_words)
    }

    pub fn is_open(&self) -> bool {
        self.key.is_some()
    }

    /// Three new positions to type back. `None` when there are no words yet.
    pub fn ask(&mut self) -> Option<[usize; 3]> {
        self.key.as_ref()?;
        let p = pick_check_positions();
        self.positions = Some(p);
        Some(p)
    }

    /// Whether `typed` is right for the positions last asked. False before any were asked.
    pub fn check(&self, typed: &[String; 3]) -> bool {
        match (&self.key, &self.positions) {
            (Some(key), Some(positions)) => {
                let words = Zeroizing::new(key.to_words());
                check_typed_words(&words, positions, typed)
            }
            _ => false,
        }
    }

    /// The key sealed under `passphrase` as file text. `None` when there are no words or the passphrase is too short.
    pub fn sealed_file(&self, passphrase: &str) -> Option<Zeroizing<String>> {
        self.key.as_ref()?.sealed_file(passphrase).ok().map(Zeroizing::new)
    }

    /// The key, for the one call that stores it. Only handed out after a right check (see `confirm_with`).
    pub fn key(&self) -> Option<&RecoveryKey> {
        self.key.as_ref()
    }

    pub fn clear(&mut self) {
        self.key = None;
        self.positions = None;
        self.current = None;
        self.file = None;
        self.generation += 1;
    }
}

/// How "Check" ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirm {
    /// The words typed are not the ones asked for. Nothing was sent anywhere.
    Wrong,
    /// There is no key or no check in progress (the screen was closed): nothing to confirm.
    NotOpen,
    /// Right words: the key is `session.key()` and may be stored now.
    Right,
}

impl RecoverySession {
    /// The only way to the key's storage: a right check. The caller stores the key (a network call, made without
    /// holding the session's lock held longer than it must) and then clears.
    pub fn confirm(&self, typed: &[String; 3]) -> Confirm {
        if self.key.is_none() || self.positions.is_none() {
            return Confirm::NotOpen;
        }
        if self.check(typed) {
            Confirm::Right
        } else {
            Confirm::Wrong
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed_for(s: &RecoverySession, positions: [usize; 3]) -> [String; 3] {
        let words = s.words().unwrap();
        [words[positions[0] - 1].clone(), words[positions[1] - 1].clone(), words[positions[2] - 1].clone()]
    }

    #[test]
    fn a_session_shows_the_same_words_until_it_is_cleared() {
        let mut s = RecoverySession::default();
        let first = s.begin();
        assert_eq!(first.len(), 24);
        assert_eq!(s.begin(), first, "Show my words again shows what was shown");
        s.clear();
        assert!(!s.is_open());
        assert_ne!(s.begin(), first, "a new session is a new key");
    }

    #[test]
    fn nothing_is_confirmed_before_the_words_were_asked_for() {
        let mut s = RecoverySession::default();
        let words = s.begin();
        let typed = [words[0].clone(), words[1].clone(), words[2].clone()];
        assert_eq!(s.confirm(&typed), Confirm::NotOpen, "no check was asked yet");
        assert_eq!(RecoverySession::default().confirm(&typed), Confirm::NotOpen, "no key at all");
    }

    #[test]
    fn right_words_confirm_and_wrong_ones_do_not() {
        let mut s = RecoverySession::default();
        s.begin();
        let positions = s.ask().unwrap();
        assert!(positions[0] < positions[1] && positions[1] < positions[2] && positions[2] <= 24 && positions[0] >= 1);
        let right = typed_for(&s, positions);
        assert_eq!(s.confirm(&right), Confirm::Right);
        // Case and surrounding space are ignored, as on the Mac.
        let loose = [format!(" {} ", right[0].to_uppercase()), right[1].clone(), right[2].clone()];
        assert_eq!(s.confirm(&loose), Confirm::Right);
        let mut wrong = right.clone();
        wrong[1] = "zebra-not-a-word".to_string();
        assert_eq!(s.confirm(&wrong), Confirm::Wrong);
        let empty = [String::new(), String::new(), String::new()];
        assert_eq!(s.confirm(&empty), Confirm::Wrong);
    }

    #[test]
    fn showing_the_words_again_asks_for_new_positions_next_time() {
        let mut s = RecoverySession::default();
        s.begin();
        let positions = s.ask().unwrap();
        let right = typed_for(&s, positions);
        s.begin();
        assert_eq!(s.confirm(&right), Confirm::NotOpen, "going back to the words drops the old question");
    }

    #[test]
    fn a_cleared_session_confirms_nothing_and_holds_no_key() {
        let mut s = RecoverySession::default();
        s.begin();
        let positions = s.ask().unwrap();
        let right = typed_for(&s, positions);
        s.clear();
        assert_eq!(s.confirm(&right), Confirm::NotOpen);
        assert!(s.key().is_none() && s.words().is_none() && s.sealed_file("a long enough passphrase").is_none());
    }

    #[test]
    fn the_file_needs_a_long_enough_passphrase_and_never_holds_the_words() {
        let mut s = RecoverySession::default();
        let words = s.begin();
        assert!(s.sealed_file("short").is_none());
        let file = s.sealed_file("a long enough passphrase").unwrap();
        assert!(!file.contains(&words.join(" ")));
    }

    #[test]
    fn the_session_never_prints_its_key() {
        let mut s = RecoverySession::default();
        s.begin();
        s.ask();
        // The exact text, not "no word of the key appears in it": the wordlist has "over" and "cover", which sit inside
        // the fixed text "RecoveryKey", so a substring check failed on about one random key in a few hundred.
        assert_eq!(format!("{:?}", s.key()), "Some(RecoveryKey(<redacted>))");
    }
}
