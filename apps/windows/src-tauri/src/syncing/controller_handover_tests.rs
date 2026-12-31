use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use api::sync_ops::enrollment::{AccountPlan, AiBalance, GoogleAuthResult};

use super::*;
use crate::secrets::{MemorySecrets, SecretStore, SYNC_SERVICE};
use crate::syncing::config;
use crate::syncing::enrollment::tests::device;

/// The sync server as far as a handover meets it. One call can be made to fail, before it changes anything.
#[derive(Default)]
struct Server {
    devices: Vec<DeviceRecord>,
    /// The new key and the entry it asked to replace.
    swaps: HashMap<String, String>,
    calls: usize,
    fail_at: Option<usize>,
    account_deleted: bool,
    /// Every key sent with a call that can enrol or change something (listing does neither).
    sent: Vec<String>,
}

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<Server>>);

fn refused(body: &str) -> WorkerError {
    WorkerError::Http { status: 403, body: body.into() }
}

impl Fake {
    fn call<R>(&self, key: Option<&str>, run: impl FnOnce(&mut Server) -> Result<R, WorkerError>) -> Result<R, WorkerError> {
        let mut server = self.0.lock().unwrap();
        server.calls += 1;
        if let Some(key) = key {
            server.sent.push(key.to_string());
        }
        if server.fail_at == Some(server.calls) {
            return Err(WorkerError::Network);
        }
        run(&mut server)
    }

    fn status(&self, key: &str) -> Option<String> {
        self.0.lock().unwrap().devices.iter().find(|d| d.public_key == key).map(|d| d.status.clone())
    }
}

impl Server {
    fn approved(&self, key: &str) -> Result<(), WorkerError> {
        match self.devices.iter().any(|d| d.public_key == key && d.status == "approved") {
            true => Ok(()),
            false => Err(refused(r#"{"error":"device not approved"}"#)),
        }
    }

    fn ask(&mut self, key: &str) {
        if !self.devices.iter().any(|d| d.public_key == key) {
            self.devices.push(device(key, "pending"));
        }
    }
}

impl WorkerApi for Fake {
    fn authenticate_google(&self, _: &str, key: &str) -> Result<GoogleAuthResult, WorkerError> {
        self.call(Some(key), |s| {
            if s.account_deleted {
                return Err(refused(r#"{"error":"account_deleted"}"#));
            }
            match s.devices.iter().find(|d| d.public_key == key).map(|d| d.status.clone()).as_deref() {
                Some("approved") => Ok(GoogleAuthResult::Approved { turso_token: "tok".into(), turso_database_url: "libsql://db".into(), wrapped_group_key: None }),
                Some("revoked") => Err(refused(r#"{"error":"device revoked"}"#)),
                _ => {
                    s.ask(key);
                    Ok(GoogleAuthResult::Pending)
                }
            }
        })
    }
    fn list_devices(&self, _: &str, key: &str) -> Result<Vec<DeviceRecord>, WorkerError> {
        self.call(None, |s| s.approved(key).map(|()| s.devices.clone()))
    }
    fn swap_device(&self, _: &str, key: &str, replace: &str) -> Result<(), WorkerError> {
        self.call(Some(key), |s| {
            s.ask(key);
            s.swaps.insert(format!("id-{key}"), replace.to_string());
            Ok(())
        })
    }
    fn approve_device(&self, _: &str, key: &str, target: &str, _: &str) -> Result<(), WorkerError> {
        self.call(Some(key), |s| {
            s.approved(key)?;
            let replaced = s.swaps.get(target).cloned();
            for d in &mut s.devices {
                if d.id == target {
                    d.status = "approved".into();
                } else if Some(&d.id) == replaced.as_ref() {
                    d.status = "revoked".into();
                }
            }
            Ok(())
        })
    }
    fn revoke_device(&self, _: &str, key: &str, target: &str) -> Result<(), WorkerError> {
        self.call(Some(key), |s| {
            s.approved(key)?;
            s.devices.iter_mut().filter(|d| d.id == target).for_each(|d| d.status = "revoked".into());
            Ok(())
        })
    }
    fn set_device_name(&self, _: &str, key: &str, _: &str) -> Result<(), WorkerError> {
        self.call(Some(key), |_| Ok(()))
    }
    fn account_plan(&self, _: &str, _: &str) -> Result<AccountPlan, WorkerError> {
        Err(WorkerError::Network)
    }
    fn billing_checkout(&self, _: &str, _: &str, _: &str, _: Option<&str>) -> Result<String, WorkerError> {
        Err(WorkerError::Network)
    }
    fn billing_portal(&self, _: &str, _: &str) -> Result<String, WorkerError> {
        Err(WorkerError::Network)
    }
    fn ai_balance(&self, _: &str, _: &str) -> Result<AiBalance, WorkerError> {
        Err(WorkerError::Network)
    }
    fn ai_checkout(&self, _: &str, _: &str, _: &str) -> Result<String, WorkerError> {
        Err(WorkerError::Network)
    }
    fn ai_models(&self, _: &str, _: &str) -> Result<Vec<String>, WorkerError> {
        Err(WorkerError::Network)
    }
    fn delete_account(&self, _: &str, key: &str) -> Result<(), WorkerError> {
        self.call(Some(key), |s| {
            s.approved(key)?;
            s.account_deleted = true;
            Ok(())
        })
    }
    fn register_runner(&self, _: &str, _: &[u8], _: &str, _: &sync::DeviceKeypair, _: &sync::GroupKey) -> Result<Vec<u8>, WorkerError> {
        Err(WorkerError::Network)
    }
}

/// A PC whose library was begun again: `old` approved on the server and kept aside, a new key current.
struct Owing {
    c: SyncController,
    secrets: Arc<MemorySecrets>,
    server: Fake,
    old: String,
    new: String,
    recorded: Arc<Mutex<Vec<String>>>,
}

fn owing(old_status: &str) -> Owing {
    let secrets = Arc::new(MemorySecrets::default());
    let old = DeviceIdentity::load_or_create(&*secrets).unwrap().0.device_id;
    let kept = secrets.get_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY).unwrap().unwrap();
    secrets.set_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY_REPLACED, &kept).unwrap();
    secrets.delete(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY).unwrap();
    let identity = DeviceIdentity::load_or_create(&*secrets).unwrap().0;
    let new = identity.device_id.clone();
    keys::save_group_key(&*secrets, &sync::GroupKey::generate()).unwrap();
    let tokens = StoredTokens {
        access_token: "a".into(),
        refresh_token: "r".into(),
        id_token: Some("id".into()),
        expires_at_unix_ms: i64::MAX / 2,
        granted_scope: None,
    };
    secrets.set_string(GOOGLE_OAUTH_SERVICE, accounts::GOOGLE_SYNC, &serde_json::to_string(&tokens).unwrap()).unwrap();
    let server = Fake::default();
    server.0.lock().unwrap().devices.push(device(&old, old_status));
    let c = SyncController::build(
        config::parse("sync_worker_base_url = \"https://w.test\"\ngoogle_oauth_client_id = \"i\"\ngoogle_oauth_client_secret = \"s\""),
        secrets.clone(),
        identity,
        Some(Box::new(server.clone())),
        Arc::new(RwLock::new(HashMap::new())),
        Duration::from_millis(10),
        Box::new(|_| Ok(())),
    );
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let r = recorded.clone();
    c.set_record_replaced(Box::new(move |id| {
        r.lock().unwrap().push(id.to_string());
        true
    }));
    Owing { c, secrets, server, old, new, recorded }
}

impl Owing {
    fn run(&self, asked: bool) -> bool {
        self.c.hand_over(&self.server, "id", asked).is_ok()
    }

    fn aside(&self) -> bool {
        crate::syncing::new_library::handover_owed(&*self.secrets)
    }
}

#[test]
fn a_handover_stopped_at_any_call_finishes_the_next_time() {
    for stop in 1.. {
        let pc = owing("approved");
        pc.server.0.lock().unwrap().fail_at = Some(stop);
        let first = pc.run(false);
        let calls = pc.server.0.lock().unwrap().calls;
        if calls < stop {
            assert!(first && stop > 5, "every call was stopped once");
            break;
        }
        // A failed name is not worth stopping for; any other failure leaves the old secret aside.
        assert_eq!(first, !pc.aside(), "stop at {stop}");
        pc.server.0.lock().unwrap().fail_at = None;
        assert!(pc.run(false), "stop at {stop}");
        assert!(!pc.aside());
        assert_eq!(pc.server.status(&pc.new).as_deref(), Some("approved"), "stop at {stop}");
        assert_eq!(pc.server.status(&pc.old).as_deref(), Some("revoked"), "stop at {stop}");
        assert_eq!(*pc.recorded.lock().unwrap(), vec![pc.old.clone()], "stop at {stop}");
    }
}

#[test]
fn the_old_id_is_recorded_before_its_secret_is_dropped() {
    let pc = owing("approved");
    pc.c.set_record_replaced(Box::new(|_| false));
    assert!(!pc.run(false));
    assert!(pc.aside());
}

#[test]
fn a_removed_computer_sends_nothing_with_the_new_key_until_it_asks() {
    let owed = owing("revoked");
    let pc = &owed;
    pc.c.auth_loop(pc.c.generation.load(Ordering::SeqCst));
    assert!(pc.c.flag(accounts::SYNC_REMOVED));
    // A renewal, a sign-in and a restart's silent resume: the same.
    pc.c.auth_loop(pc.c.generation.load(Ordering::SeqCst));
    pc.c.auth_loop_with(pc.c.generation.load(Ordering::SeqCst), true);
    assert!(!pc.server.0.lock().unwrap().sent.contains(&pc.new));
    assert!(pc.aside());
    assert!(pc.c.fresh_id_token().is_err(), "no other call takes a token either");

    std::thread::scope(|scope| {
        let generation = pc.c.generation.load(Ordering::SeqCst);
        let asking = scope.spawn(move || pc.c.auth_loop_join(generation));
        for _ in 0..500 {
            if pc.server.status(&pc.new).is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        pc.c.generation.fetch_add(1, Ordering::SeqCst);
        asking.join().unwrap();
    });
    assert!(!pc.aside(), "Ask to Join Again drops the old secret");
    assert_eq!(pc.server.status(&pc.new).as_deref(), Some("pending"), "and asks to join as a new computer");
}

#[test]
fn a_stop_after_the_approval_is_not_a_removal() {
    let pc = owing("revoked");
    pc.server.0.lock().unwrap().devices.push(device(&pc.new, "approved"));
    assert!(pc.run(false));
    assert!(!pc.aside());
    assert!(!pc.c.flag(accounts::SYNC_REMOVED));
}

#[test]
fn a_deleted_account_is_not_made_again() {
    let pc = owing("approved");
    pc.server.0.lock().unwrap().account_deleted = true;
    pc.c.auth_loop_with(pc.c.generation.load(Ordering::SeqCst), true);
    assert!(!pc.server.0.lock().unwrap().sent.contains(&pc.new));
    assert!(!pc.aside());
    assert!(keys::load_group_key(&*pc.secrets).unwrap().is_none());
}

#[test]
fn a_pending_old_entry_lets_the_new_key_ask() {
    let pc = owing("pending");
    assert!(pc.run(false));
    assert!(!pc.aside());
}

#[test]
fn a_new_key_that_was_never_saved_revokes_nothing() {
    let pc = owing("approved");
    let current = pc.secrets.get_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY_REPLACED).unwrap().unwrap();
    *pc.c.identity.write().unwrap() = Arc::new(DeviceIdentity::from_secret(
        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, current).unwrap().try_into().unwrap(),
    ));
    assert!(pc.run(false));
    assert!(!pc.aside());
    assert_eq!(pc.server.0.lock().unwrap().calls, 0);
}

#[test]
fn deleting_the_account_hands_over_first() {
    let pc = owing("approved");
    pc.c.delete_account().unwrap();
    assert!(pc.server.0.lock().unwrap().account_deleted);
    assert!(!pc.aside());
}

#[test]
fn a_delete_with_no_reply_is_settled_with_the_old_key() {
    let pc = owing("approved");
    let generation = pc.c.generation.load(Ordering::SeqCst);
    assert_eq!(pc.c.settle_pending_delete(false, generation), PendingDelete::Exists, "the new key would read as gone");
}

#[test]
fn a_restore_enrolment_drops_the_record_and_a_refused_one_writes_it_back() {
    let pc = owing("approved");
    let record = || pc.secrets.get_string(SYNC_SERVICE, accounts::LIBRARY_RECORD).unwrap();
    pc.c.set_library("library".into());
    crate::syncing::new_library::write_record(&*pc.secrets, &pc.new, "library").unwrap();
    pc.c.begin_recovery_enrol().unwrap();
    assert_eq!(record(), None);
    pc.c.end_recovery_enrol_without_key(false);
    assert!(record().unwrap().contains("library"));
    pc.c.begin_recovery_enrol().unwrap();
    pc.c.save_recovered_key(&sync::GroupKey::generate()).unwrap();
    assert_eq!((record(), pc.aside()), (None, false), "the enrolment signed out the replaced identity");
}
