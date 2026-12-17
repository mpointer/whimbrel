use std::cell::RefCell;

use super::*;

struct Fake {
    server: Result<&'static str, ServerError>,
    prepared: bool,
    adopted: bool,
    kept: bool,
    log: RefCell<Vec<String>>,
}

impl Fake {
    fn new(server: Result<&'static str, ServerError>) -> Fake {
        Fake { server, prepared: true, adopted: true, kept: true, log: RefCell::new(Vec::new()) }
    }

    fn note(&self, s: &str) {
        self.log.borrow_mut().push(s.to_string());
    }

    fn log(&self) -> Vec<String> {
        self.log.borrow().clone()
    }
}

impl Steps for Fake {
    fn request_id(&self) -> Option<String> {
        self.note("id");
        Some("req-1".into())
    }
    fn forget_request_id(&self) {
        self.note("forget");
    }
    fn server(&self, id: &str) -> Result<StartedFresh, ServerError> {
        self.note(&format!("server:{id}"));
        self.server.clone().map(|url| StartedFresh { turso_token: "secret".into(), turso_database_url: url.into() })
    }
    fn prepare_library(&self) -> bool {
        self.note("prepare");
        self.prepared
    }
    fn adopt(&self, database: &StartedFresh) -> bool {
        self.note(&format!("adopt:{}", database.turso_database_url));
        self.adopted
    }
    fn keep(&self) -> bool {
        self.note("keep");
        self.kept
    }
}

fn ok() -> Result<&'static str, ServerError> {
    Ok("libsql://new")
}

fn code(status: u16, code: &str) -> Result<&'static str, ServerError> {
    Err(ServerError::Other { status, code: code.into() })
}

#[test]
fn runs_the_steps_in_order_and_forgets_the_request_id() {
    let f = Fake::new(ok());
    assert_eq!(run(&f), Ok(()));
    assert_eq!(f.log(), ["id", "server:req-1", "prepare", "adopt:libsql://new", "keep", "forget"]);
}

#[test]
fn a_server_refusal_changes_nothing_here() {
    let f = Fake::new(Err(ServerError::Forbidden("start_fresh_not_available".into())));
    assert_eq!(run(&f), Err(Problem::NotAvailable));
    assert_eq!(f.log(), ["id", "server:req-1"]);
}

#[test]
fn a_lost_reply_or_a_busy_server_keeps_the_request_id_for_the_retry() {
    for (answer, problem) in [(Err(ServerError::Network), Problem::NothingChanged), (code(409, "reset_in_progress"), Problem::Busy)] {
        let f = Fake::new(answer);
        assert_eq!(run(&f), Err(problem));
        assert!(!f.log().contains(&"forget".to_string()));
    }
}

#[test]
fn a_superseded_request_id_is_dropped() {
    let f = Fake::new(code(409, "start_fresh_superseded"));
    assert_eq!(run(&f), Err(Problem::NothingChanged));
    assert_eq!(f.log(), ["id", "server:req-1", "forget"]);
}

#[test]
fn a_request_id_the_server_will_not_take_is_dropped() {
    let f = Fake::new(code(400, "invalid_request_id"));
    assert_eq!(run(&f), Err(Problem::NothingChanged));
    assert!(f.log().contains(&"forget".to_string()));
}

#[test]
fn a_library_that_cannot_be_prepared_is_not_adopted_or_kept() {
    let mut f = Fake::new(ok());
    f.prepared = false;
    assert_eq!(run(&f), Err(Problem::Unfinished));
    assert_eq!(f.log(), ["id", "server:req-1", "prepare"]);
}

#[test]
fn a_keep_that_fails_keeps_the_request_id_so_a_retry_gets_the_same_copy() {
    let mut f = Fake::new(ok());
    f.kept = false;
    assert_eq!(run(&f), Err(Problem::Unfinished));
    assert!(!f.log().contains(&"forget".to_string()));
}
