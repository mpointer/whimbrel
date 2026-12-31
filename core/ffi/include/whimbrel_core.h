#ifndef WHIMBREL_CORE_H
#define WHIMBREL_CORE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* C-ABI boundary between the Swift shell and the Rust core (NFR-PRT-1).
 * Kept intentionally small and message-based: JSON in/out for structured
 * data, plain opaque handles otherwise. See core/ffi/src/lib.rs for the
 * Rust side and docs/06-risks-open-questions.md (R9) for the rationale.
 *
 * Every non-null `char*` returned by a function here must be released with
 * whimbrel_core_free_string — do not call free() directly.
 */

typedef struct StoreHandle StoreHandle;

const char *whimbrel_core_version(void);
void whimbrel_core_free_string(char *s);

/* Sets the search model's worker thread settings in the process environment, keeping any
 * value already set. Call first thing at launch, before any other thread starts. */
void whimbrel_configure_model_threads(void);

/* Opens (creating if needed) a memory store at `path`. `models_dir` may be NULL —
 * this means "no embedding model available," handled the same way as a non-NULL
 * directory that turns out to be missing the model files: gracefully. Returns NULL
 * on invalid `path` input or failure to open. */
StoreHandle *whimbrel_memory_open(const char *path, const char *models_dir);

/* text with credentials replaced by "[REDACTED <kind>]". NULL only on NULL/invalid
 * UTF-8 input. Free with whimbrel_core_free_string. */
char *whimbrel_redact_secrets(const char *text);

/* X4 encryption at rest. Outcome codes of whimbrel_memory_open_keyed, one per
 * api::store_key::OpenOutcome. Pinned: never renumber (core/ffi/tests/store_key_ffi.rs). */
#define WHIMBREL_OPEN_OPENED (0)
#define WHIMBREL_OPEN_NEW_INSTALL (1)
#define WHIMBREL_OPEN_NEEDS_KEY (2)
#define WHIMBREL_OPEN_KEY_UNAVAILABLE (3)
#define WHIMBREL_OPEN_KEY_REJECTED (4)
#define WHIMBREL_OPEN_NEEDS_MIGRATION (5)
#define WHIMBREL_OPEN_DAMAGED (6)
#define WHIMBREL_OPEN_STARTUP_FAILED (7)
#define WHIMBREL_OPEN_UNSUPPORTED (8)
#define WHIMBREL_OPEN_MIGRATION_INTERRUPTED (9)
/* Not an outcome: the call was malformed (NULL path or out_store, unknown key_state, a
 * found key that is not 32 bytes). Nothing was looked at or created. */
#define WHIMBREL_OPEN_INVALID_ARGUMENT (-1)

/* The shell's keychain lookup result, passed as key_state. */
#define WHIMBREL_KEY_FOUND (0)
#define WHIMBREL_KEY_ABSENT (1)
#define WHIMBREL_KEY_UNAVAILABLE (2)

/* Opens the main store when it may be encrypted (api::store_key::open_store) and returns
 * a WHIMBREL_OPEN_* code. key_state: WHIMBREL_KEY_FOUND (key/key_len = the 32-byte key),
 * WHIMBREL_KEY_ABSENT, or WHIMBREL_KEY_UNAVAILABLE (unavailable_message, may be NULL,
 * says why and comes back as the message). models_dir may be NULL as whimbrel_memory_open.
 * out_store (required) is set to the store on WHIMBREL_OPEN_OPENED, else NULL; release it
 * with whimbrel_memory_close. out_message (may be NULL) is set to a message for
 * KEY_UNAVAILABLE, KEY_REJECTED, DAMAGED, STARTUP_FAILED, UNSUPPORTED and
 * MIGRATION_INTERRUPTED, else NULL; free with whimbrel_core_free_string. On OPENED the
 * startup sweep and model defaults have run. Every other outcome leaves an existing file
 * untouched. Never logs or returns key bytes. */
int32_t whimbrel_memory_open_keyed(
    const char *path, const char *models_dir,
    int32_t key_state, const uint8_t *key, size_t key_len, const char *unavailable_message,
    StoreHandle **out_store, char **out_message);

/* whimbrel_memory_open_keyed for the MAIN store with the launch plan's cache (OpenKeyed
 * {"cache_kib"}, the Faster search setting): cache_kib > 0 sets that cache in KiB, 0 keeps
 * SQLite's default, negative is WHIMBREL_OPEN_INVALID_ARGUMENT (nothing opened). The MCP
 * server and per-call opens never get the cache. */
int32_t whimbrel_memory_open_keyed_with_cache(
    const char *path, const char *models_dir,
    int32_t key_state, const uint8_t *key, size_t key_len, const char *unavailable_message,
    int64_t cache_kib, StoreHandle **out_store, char **out_message);

/* The keyed open that NEVER creates: the proof that a recovered key belongs to the existing
 * database. key/key_len (32 bytes) are required. A missing database (also one removed during
 * the open) is WHIMBREL_OPEN_DAMAGED and nothing is created. cache_kib as above; other
 * outcomes as whimbrel_memory_open_keyed. */
int32_t whimbrel_memory_open_keyed_existing(
    const char *path, const char *models_dir, const uint8_t *key, size_t key_len,
    int64_t cache_kib, StoreHandle **out_store, char **out_message);

/* Opens a second connection to path sharing primary's embedder, for a slow lane of
 * calls that hold a store across an LLM request. No startup sweep. key/key_len: the
 * 32-byte database key when the primary was opened keyed, else NULL/0; with a key only an
 * existing encrypted file opens. primary must not be in use on another thread during this
 * call. Returns NULL on failure (including a key that is not 32 bytes). Release with
 * whimbrel_memory_close. */
StoreHandle *whimbrel_memory_open_secondary(
    StoreHandle *primary, const char *path, const uint8_t *key, size_t key_len);

/* The shell's keychain write for the encryption migration: store key (key_len = 32) under
 * account ("db-key-pending", then "db-key"). Return 0 on success, any other value (an
 * OSStatus) on failure. Called on the migration's thread. */
typedef int32_t (*whimbrel_key_store_fn)(void *ctx, const char *account, const uint8_t *key, size_t key_len);

/* Migration progress: step (0 checkpoint, 1 copy, 2 verify, 3 swap), fraction within the
 * step, overall fraction (0..1, never going backwards). note is NULL or valid only during
 * the call. Calls never overlap but may come from a helper thread. */
typedef void (*whimbrel_migration_progress_fn)(void *ctx, int32_t step, double step_fraction, double overall, const char *note);

/* Encrypts the plain database at db_path in place (api::encrypt_migration::run_with_progress).
 * Blocking: call off the main thread. recording: a meeting is being recorded (refused).
 * key/key_len: the 32-byte key. store_key (required) stores the key through the keychain;
 * progress may be NULL. Returns JSON {"ok":true,"phase":"done"} or {"ok":false,"error":
 * {"kind","message","skip"?}}; kind is skipped (skip.reason: recording, low_disk
 * (+need_bytes, free_bytes), free_space_unknown, open_elsewhere, not_plain, interrupted_run
 * (+phase), plain_backup_exists, failed_before (+attempts, last), unreadable,
 * open_in_this_process (a store of THIS process has the file open; open_elsewhere means
 * another process)), key_store, copy, verify, swap, state, recovery, refused or
 * partly_done. NULL on malformed arguments (nothing done). Free with
 * whimbrel_core_free_string. */
char *whimbrel_encrypt_migration_run(
    const char *db_path, bool recording, const uint8_t *key, size_t key_len,
    whimbrel_key_store_fn store_key, void *store_ctx,
    whimbrel_migration_progress_fn progress, void *progress_ctx);

/* api::encrypt_migration::resume: call at launch before opening the store. JSON
 * {"ok":true,"phase":null|"key_pending"|"copy_written"|"verified"|"swapped"|"done"} (done =
 * recorded finished; any other phase = undone, the plain file is back) or the error shape
 * above. NULL on a NULL path. */
char *whimbrel_encrypt_migration_resume(const char *db_path);

/* api::encrypt_migration::precheck: {"ok":true,"phase":null} when a run may start, else
 * the skipped error shape. Changes nothing. NULL on a NULL path. */
char *whimbrel_encrypt_migration_precheck(const char *db_path, bool recording);

/* api::encrypt_migration::reset_failures (Retry after failed_before): {"ok":true,
 * "phase":null} or the error shape. NULL on a NULL path. */
char *whimbrel_encrypt_migration_reset_failures(const char *db_path);

/* Whether <db>.plain.bak exists. */
bool whimbrel_encrypt_migration_plain_backup_exists(const char *db_path);

/* Deletes <db>.plain.bak after good_launches >= 3 good launches on the encrypted file
 * (api::encrypt_migration::cleanup_plain_backup). Returns whether it was removed. */
bool whimbrel_encrypt_migration_cleanup_plain_backup(const char *db_path, uint32_t good_launches);

/* The good-launch counter (StartCleanupCounter, RecordGoodLaunch, ResetCleanupCounter, and
 * the reset after a successful CleanupPlainBackup) lives in the SHELL's settings, not in
 * core: core has no settings store before the database opens. The shell writes it only once
 * the first window has rendered (or the app has been up a few seconds), and passes it back
 * as the decision input's "good_launches". */

/* User-confirmed file actions behind the launch screens (api::encrypt_migration). Codes and
 * counts only, never paths or messages. Result codes (pinned, never renumbered,
 * core/ffi/tests/launch_actions_ffi.rs): */
#define WHIMBREL_ENC_ACTION_DONE (0)
/* Its conditions do not hold; nothing was changed. */
#define WHIMBREL_ENC_ACTION_REFUSED (1)
/* Restore only: stray sidecars at the database path were moved aside (count in
 * out_moved_aside; kept as <db>.foreign-<ms>-*, never deleted), then a later step failed. The
 * copy did not move; pressing the button again continues. */
#define WHIMBREL_ENC_ACTION_PARTLY_DONE (2)
/* A move or delete failed; some files may have changed. Ask the launch decision again. */
#define WHIMBREL_ENC_ACTION_FAILED (3)
/* A NULL path; nothing was looked at. */
#define WHIMBREL_ENC_ACTION_INVALID_ARGUMENT (-1)

/* The warning of a restore that returned WHIMBREL_ENC_ACTION_DONE (the copy is back either
 * way; never repeat the restore). */
#define WHIMBREL_RESTORE_WARNING_NONE (0)
/* The unreadable state file could not be moved aside: offer "Reset encryption status"
 * (whimbrel_encrypt_reset_encryption_status) later. */
#define WHIMBREL_RESTORE_WARNING_STATE_NOT_MOVED_ASIDE (1)
/* The state file could not be rewritten to "no run"; the next launch decides from it. */
#define WHIMBREL_RESTORE_WARNING_STATE_NOT_CLEARED (2)

/* "Put back the unencrypted copy" (restore_rollback_copy): the button of
 * WHIMBREL_LAUNCH_SHOW_ENCRYPTED_FILE_MISSING with backup_present. out_moved_aside (may be
 * NULL): stray sidecars moved aside, for DONE and PARTLY_DONE, else 0. out_warning (may be
 * NULL): a WHIMBREL_RESTORE_WARNING_* for DONE, else NONE. Then ask the decision again. */
int32_t whimbrel_encrypt_restore_rollback_copy(const char *db_path, uint32_t *out_moved_aside, int32_t *out_warning);

/* "Reset encryption status" (reset_encryption_status): moves an unreadable state file (or
 * an unfinished run's state with the database and both copies gone) aside, never deleting
 * it. The button of WHIMBREL_LAUNCH_SHOW_ENCRYPTED_FILE_MISSING with neither copy present
 * and of the Settings note WHIMBREL_LAUNCH_SHOW_MIGRATION_SKIPPED reason "state_unreadable".
 * Returns DONE, REFUSED, FAILED or INVALID_ARGUMENT. */
int32_t whimbrel_encrypt_reset_encryption_status(const char *db_path);

/* "Delete the unencrypted copy" (delete_plain_backup): the button of the Settings note
 * WHIMBREL_LAUNCH_SHOW_PLAIN_BACKUP_KEPT. opened_with_key_this_launch: the shell opened the
 * encrypted main store with its key during this launch. out_removed (may be NULL): files
 * removed on DONE, else 0. Deleting a file does not guarantee its bytes are gone. */
int32_t whimbrel_encrypt_delete_plain_backup(const char *db_path, bool opened_with_key_this_launch, uint32_t *out_removed);

/* Delete everything, step 1 (api::delete_everything::remove_database_files): removes the
 * memory database's files beside db_path (the database and its sidecars, .plain.bak,
 * .enc.tmp, .foreign-*, .creating*, the encryption state file), then looks again. JSON
 * {"removed":[path],"remaining":[path],"keys_may_be_deleted":bool}. Delete the database keys
 * (db-key, db-key-pending, every db-key-previous*) and clear the launch flags ONLY when
 * keys_may_be_deleted; otherwise keep them and tell the user which files remain. Blocking.
 * NULL on a NULL path. Free with whimbrel_core_free_string. */
char *whimbrel_delete_everything_remove_database_files_json(const char *db_path);

/* Delete everything's note rule (api::delete_everything::confine_to_root): candidate resolved
 * under root when it is an absolute direct child of root with every symlink on the way
 * resolved (delete that path; a symlink there is removed itself, never followed); NULL when
 * it must not be deleted, or on a NULL argument. Free with whimbrel_core_free_string. */
char *whimbrel_delete_everything_confine(const char *root, const char *candidate);

/* Files the encryption work set aside beside db_path (api::foreign_files, Task 13c): exactly
 * <db>.foreign-<digits>, its -wal/-shm, and its -journal while the main file exists; never
 * .plain-journal-*, a look-alike, a link or a folder. db_path must be ABSOLUTE (entries are
 * confined to its folder; a relative path lists nothing). Show the Settings row only when count > 0.
 * JSON {"files":[{"name":str,"size":u64}],"count":n,"total_bytes":u64}; an unreadable folder
 * lists nothing. Read-only. NULL on a NULL path. Free with whimbrel_core_free_string. */
char *whimbrel_foreign_files_list_json(const char *db_path);

/* "Delete these files", after the user confirmed: lists afresh NOW and removes only the
 * matches (never from an earlier list; links and folders are never removed or followed).
 * JSON {"ok":true,"removed":[{"name","size"}],"removed_count":n,"removed_bytes":u64,
 * "failed":[name]}, or {"ok":false} when the folder cannot be read (nothing removed).
 * Blocking. NULL on a NULL path. Free with whimbrel_core_free_string. */
char *whimbrel_foreign_files_delete_all_json(const char *db_path);

/* The shared launch decision (api::launch_decision). Step codes, one per LaunchAction.
 * Pinned: never renumber (core/ffi/tests/launch_ffi.rs). */
#define WHIMBREL_LAUNCH_OPEN_PLAIN (0)
#define WHIMBREL_LAUNCH_OPEN_PLAIN_RECORD_KEY_UNAVAILABLE (1)
#define WHIMBREL_LAUNCH_HARD_STOP_NO_KEY_STORAGE (2)
#define WHIMBREL_LAUNCH_SHOW_KEY_UNAVAILABLE_SCREEN (3)
#define WHIMBREL_LAUNCH_SHOW_RECOVERY_SCREEN (4)
#define WHIMBREL_LAUNCH_SHOW_MIGRATION_INTERRUPTED (5)
/* {"action":"show_damaged","reason":"damaged"|"no_access"|"open_elsewhere"} (no_access: a
 * permissions problem, not damage; open_elsewhere: another program holds the file, Windows,
 * not damage; both offer Retry). */
#define WHIMBREL_LAUNCH_SHOW_DAMAGED (6)
#define WHIMBREL_LAUNCH_SHOW_FAILED_BEFORE (7)
/* {"action":"show_migration_skipped","reason":"precheck"|"state_unreadable"}. */
#define WHIMBREL_LAUNCH_SHOW_MIGRATION_SKIPPED (8)
#define WHIMBREL_LAUNCH_SHOW_MIGRATION_FAILED (9)
#define WHIMBREL_LAUNCH_NEW_INSTALL_ONBOARDING (10)
#define WHIMBREL_LAUNCH_FINISH_UNDO_VIA_RESUME (11)
#define WHIMBREL_LAUNCH_PRECHECK_MIGRATION (12)
#define WHIMBREL_LAUNCH_RUN_MIGRATION (13)
#define WHIMBREL_LAUNCH_OPEN_KEYED (14)
#define WHIMBREL_LAUNCH_PROMOTE_PENDING_KEY (15)
#define WHIMBREL_LAUNCH_DELETE_PENDING_KEY (16)
#define WHIMBREL_LAUNCH_CLEAR_MIGRATE_FLAG (17)
#define WHIMBREL_LAUNCH_START_CLEANUP_COUNTER (18)
#define WHIMBREL_LAUNCH_RECORD_GOOD_LAUNCH (19)
#define WHIMBREL_LAUNCH_CLEANUP_PLAIN_BACKUP (20)
#define WHIMBREL_LAUNCH_RESET_CLEANUP_COUNTER (21)
#define WHIMBREL_LAUNCH_START_MCP_SERVER (22)
#define WHIMBREL_LAUNCH_SHOW_ENCRYPTION_AVAILABLE (23)
/* {"action":"show_encrypted_file_missing","backup_present":bool,"encrypted_copy_present":bool}:
 * backup_present offers "Put back the unencrypted copy" (whimbrel_encrypt_restore_rollback_copy:
 * out_moved_aside counts stray sidecars set aside and kept, out_warning says the copy is back
 * but the state file was not put in order; never repeat a DONE restore; PARTLY_DONE may be
 * pressed again); neither offers "Reset encryption status"
 * (whimbrel_encrypt_reset_encryption_status); only encrypted_copy_present means support is
 * needed (.enc.tmp is kept untouched, no button changes files). Ask again after a button. */
#define WHIMBREL_LAUNCH_SHOW_ENCRYPTED_FILE_MISSING (24)
/* Settings note after a keyed open: "Delete the unencrypted copy"
 * (whimbrel_encrypt_delete_plain_backup). */
#define WHIMBREL_LAUNCH_SHOW_PLAIN_BACKUP_KEPT (25)
/* After the open, before the MCP server: no database and no recoverable copy, but a launch
 * here had opened a store before (files.store_existed). The new empty store opened: show ONE
 * non-blocking notice. Clear the marker at this step (whimbrel_launch_clear_store_existed);
 * it is written again after the open. Never on a new install or after Delete everything. */
#define WHIMBREL_LAUNCH_NOTICE_LIBRARY_MISSING (26)

/* The "a store was opened here" marker (store_existed, beside db_path; no user data). Mark
 * after every successful open of the main store; never written through a link. Clear at
 * WHIMBREL_LAUNCH_NOTICE_LIBRARY_MISSING and in Delete everything's flag cleanup (a missing
 * marker counts as cleared). Both false on a NULL path or a failure. */
bool whimbrel_launch_mark_store_existed(const char *db_path);
bool whimbrel_launch_clear_store_existed(const char *db_path);

/* What is on disk beside db_path, as JSON for the decision input's "files": {"db_file":
 * "missing"|"empty"|"damaged"|"plain"|"not_plain"|"unreadable"|"no_access"|"open_elsewhere", "plain_backup_exists",
 * "encrypted_tmp_exists", "migration": {"kind":"none"|"unreadable"|"idle"|"in_progress"|
 * "done", ...}, "store_existed": bool (optional in input; absent reads as false)}. Read-only.
 * NULL on a NULL path. Free with whimbrel_core_free_string. */
char *whimbrel_launch_observe_files(const char *db_path);

/* Decides this launch's steps (pure; nothing is opened or changed). input_json is a
 * LaunchInput: {"files": <observe_files>, "db_key"/"pending_key": "found"|"absent"|
 * "unavailable" (presence only, never key bytes), "migrate_at_next_launch", "recording",
 * "settings": {"fast_search": bool, required}, "physical_ram_bytes", "good_launches", "this_launch":
 * {"resume", "migration", "db_key_rejected", "pending_key_rejected", "key_store_failed"}}.
 * Every field is required (this_launch too); unknown names (camelCase typos) are rejected.
 * Returns {"steps":[{"code":WHIMBREL_LAUNCH_*,"action":...,<fields>}]}: run them in order
 * as api/src/launch_decision.rs describes, and cap how often one launch asks again. NULL on
 * NULL or unparseable input: do nothing and show an error. Free with
 * whimbrel_core_free_string. */
char *whimbrel_launch_decision(const char *input_json);

/* Whether to offer "Faster search (uses more memory)": a 16 GB computer (14 GiB or more
 * reported; prefer the installed amount). The cache only applies to an encrypted database. */
bool whimbrel_fast_search_available(uint64_t physical_ram_bytes);

/* Speed check progress, 0 to 1, on the calling thread. */
typedef void (*whimbrel_speed_progress_fn)(void *ctx, float fraction);

/* "Check encryption speed" (api::speed_check::run_with) on an open store, locally. open_ms:
 * the main store's open time at launch, negative when not measured. physical_ram_bytes: 0
 * when not known. progress may be NULL. Blocking (seconds): call it on the store's queue,
 * off the main thread. Returns {"ok":true,"report":{...}} (timings and hardware class only:
 * no search words, content, paths or names) or {"ok":false,"error":"<fixed text>"}. NULL on
 * a NULL handle. Free with whimbrel_core_free_string. */
char *whimbrel_speed_check_run(StoreHandle *handle, int64_t open_ms, uint64_t physical_ram_bytes,
    whimbrel_speed_progress_fn progress, void *progress_ctx);

/* The local text file's contents (api::speed_check::to_text) for the "report" object above.
 * NULL on NULL or JSON that is not a report. Free with whimbrel_core_free_string. */
char *whimbrel_speed_check_text(const char *report_json);

/* Recovery-key setup and restore (api::encrypt_setup, X4 design 3.4). All in memory: no file
 * is read or written and no key store is touched. Calls that take a passphrase run Argon2id
 * (about a second): call them off the main thread. Result codes (pinned, never renumbered): */
#define WHIMBREL_RECOVERY_OK (0)
#define WHIMBREL_RECOVERY_PASSPHRASE_TOO_SHORT (1)
#define WHIMBREL_RECOVERY_WRONG_PASSPHRASE_OR_DAMAGED (2)
#define WHIMBREL_RECOVERY_MALFORMED (3)
#define WHIMBREL_RECOVERY_BAD_WORDS (4)
/* Not an outcome: a NULL pointer, an out buffer that is not 32 bytes, or an existing key that
 * is not 32 bytes. Nothing was done. */
#define WHIMBREL_RECOVERY_INVALID_ARGUMENT (-1)

/* Starts setup: a fresh random key (existing_key NULL) or the given 32-byte existing_key (the
 * pending key, never replaced). passphrase needs 12+ characters after NFC. out_key (32 bytes)
 * receives the key, zeroed on failure; the caller wipes it after use. On WHIMBREL_RECOVERY_OK,
 * *out_recovery_file is the text of "Whimbrel recovery key.txt" and *out_words the 24 words
 * separated by single spaces (the raw key: never log); else both are NULL. Free both with
 * whimbrel_core_free_secret_string. */
int32_t whimbrel_encrypt_setup_begin(
    const char *passphrase,
    const uint8_t *existing_key,
    size_t existing_key_len,
    uint8_t *out_key,
    size_t out_key_len,
    char **out_recovery_file,
    char **out_words);

/* The type-it-back test: true when passphrase opens recovery_file (text held in memory). False
 * for any failure or NULL argument. */
bool whimbrel_encrypt_setup_verify_passphrase(const char *recovery_file, const char *passphrase);

/* The key from a recovery file's text and passphrase into out_key (32 bytes; zeroed on
 * failure). Returns a WHIMBREL_RECOVERY_* code. */
int32_t whimbrel_encrypt_restore_from_file(
    const char *recovery_file, const char *passphrase, uint8_t *out_key, size_t out_key_len);

/* The key from the 24 words as pasted (any spacing, capitals, commas, numbering) into out_key
 * (32 bytes; zeroed on failure). Returns WHIMBREL_RECOVERY_OK or WHIMBREL_RECOVERY_BAD_WORDS. */
int32_t whimbrel_encrypt_restore_from_words(const char *words, uint8_t *out_key, size_t out_key_len);

/* Characters of the NFC form (what the minimum counts); 0 for NULL. */
size_t whimbrel_encrypt_passphrase_length(const char *passphrase);

/* The minimum passphrase length (12). */
size_t whimbrel_encrypt_min_passphrase_chars(void);

/* Frees a string holding secret text (the words, the recovery file), wiping it first. NULL is
 * a no-op. */
void whimbrel_core_free_secret_string(char *s);

/* Releases a store opened with whimbrel_memory_open. Safe to call with NULL. */
void whimbrel_memory_close(StoreHandle *handle);

/* Re-embeds up to max_rows pre-existing rows that are missing/stale embeddings.
 * Returns the count actually processed (0 means fully caught up), or -1 if handle
 * is NULL or the embedding model couldn't be loaded this call. */
int64_t whimbrel_memory_reindex_batch(StoreHandle *handle, uint64_t max_rows);

/* Runs up to max_jobs pending jobs (see Store::run_jobs_batch) -- currently only the
 * reindex_sweep job type exists. Returns the count actually processed (0 means
 * nothing was eligible to run), or -1 if handle is NULL. */
int64_t whimbrel_memory_run_jobs_batch(StoreHandle *handle, uint64_t max_jobs);

/* Runs up to max_jobs pending episode_segment jobs only, separate from
 * whimbrel_memory_run_jobs_batch's shared reindex_sweep/thread_state_sync queue --
 * lets episode segmentation run on its own cadence, ungated from AC+idle. Returns the
 * count actually processed (0 means nothing was eligible to run), or -1 if handle is
 * NULL. */
int64_t whimbrel_memory_run_episode_segment_batch(StoreHandle *handle, uint64_t max_jobs);

/* Runs up to max_jobs pending episode_summarize jobs (see
 * Store::claim_episode_summarize_jobs) against a local Ollama model.
 * custom_instructions may be NULL or malformed UTF-8, treated as empty; a
 * whitespace-only value trims to empty too, so it's "no instructions" rather
 * than injected verbatim. output_language is the BCP 47 tag summaries are
 * written in; NULL or "" adds no language line. Returns the count actually
 * processed (0 means nothing was eligible), or -1 if handle or model is NULL. */
int64_t whimbrel_episodes_run_summarize_batch(StoreHandle *handle, const char *model, uint64_t max_jobs, const char *custom_instructions, const char *output_language);

/* Runs up to max_jobs pending thread_summarize jobs (see
 * Store::claim_thread_summarize_jobs) against a local Ollama model.
 * custom_instructions may be NULL or malformed UTF-8, treated as empty; a
 * whitespace-only value trims to empty too, so it's "no instructions" rather
 * than injected verbatim. output_language is the BCP 47 tag summaries are
 * written in; NULL or "" adds no language line. Returns the count actually
 * processed (0 means nothing was eligible), or -1 if handle or model is NULL. */
int64_t whimbrel_threads_run_summarize_batch(StoreHandle *handle, const char *model, uint64_t max_jobs, const char *custom_instructions, const char *output_language);

/* Runs up to max_jobs pending thread_priority jobs (Reply Priorities) against TypeSafe
 * using api_key. Returns the count actually processed (0 = nothing was eligible), -1 if
 * handle or api_key is NULL, or -2 if TypeSafe rejected the key. */
int64_t whimbrel_threads_run_priority_batch(StoreHandle *handle, const char *api_key, uint64_t max_jobs);

/* Topics engine. Counts and statuses are -1 on a NULL handle, unreadable argument or
 * database error; JSON results are NULL on failure. */

/* Indexes and clusters one batch of sources. 1 = more work, 0 = idle. */
int64_t whimbrel_topics_run_batch(StoreHandle *handle);

/* Judges up to max queued sources with TypeSafe. Returns the count processed, -2 if the
 * key was rejected, -3 if the first pass's token budget (whimbrel_topics_judge_start) is
 * spent, -4 if today's allowance after the first pass (250,000 tokens a UTC day) is spent
 * (judging resumes on its own tomorrow; not an error), -5 if judging was never started on
 * this database (e.g. it was replaced): show the estimate and Start again. */
int64_t whimbrel_topics_run_judge_batch(StoreHandle *handle, const char *api_key, uint64_t max, double usd_per_million);

/* {"sources","tokens","usd","indexing"} for judging the current queue. "indexing" is true
 * while sorting isn't done (no live seed, or whimbrel_topics_run_batch has more work): show
 * no estimate or Start yet. */
char *whimbrel_topics_judge_estimate_json(StoreHandle *handle, double usd_per_million);

/* Starts a first pass: judging up to budget_tokens until the queue drains, then the daily
 * allowance. Resets the tokens used. 0 ok, -1 failure. */
int32_t whimbrel_topics_judge_start(StoreHandle *handle, int64_t budget_tokens);

/* JSON array of seed topics: topic_id, key, name, aliases, kind, item_count, updated_at_unix_ms. */
char *whimbrel_topics_seeds_json(StoreHandle *handle);

/* Creates (key null) or updates a seed from {"key":null|"..","name":"..","aliases":[..],"kind":null|".."};
 * returns the saved seed, NULL on bad input. */
char *whimbrel_topics_seed_save_json(StoreHandle *handle, const char *json);

/* 0 ok, -1 failure (unknown key included). */
int32_t whimbrel_topics_seed_delete(StoreHandle *handle, const char *key);
int32_t whimbrel_topics_seed_merge(StoreHandle *handle, const char *keep_key, const char *absorb_key);

/* [{"topic_id","name","item_count","kinds"}]: auto topics with 5+ items from 2+ source
 * kinds, not dismissed. Unnamed ones are named first from their top entities (no model call). */
char *whimbrel_topics_suggestions_json(StoreHandle *handle, uint32_t limit);

/* Turns a suggestion into a seed named name / hides it on this device. 0 ok, -1 failure. */
int32_t whimbrel_topics_suggestion_accept(StoreHandle *handle, int64_t topic_id, const char *name);
int32_t whimbrel_topics_suggestion_dismiss(StoreHandle *handle, int64_t topic_id);

/* Topic page. JSON results are freed with whimbrel_core_free_string; NULL / -1 on failure. */
/* JSON array of {topic, kind, next_meeting_unix_ms, open_mine}. */
char *whimbrel_topics_page_list_json(StoreHandle *handle);
/* One topic's page as JSON; NULL when the topic is absent. */
char *whimbrel_topics_page_json(StoreHandle *handle, int64_t topic_id);
/* action_json is a StepAction: {"action":"done"|"reopen"}, {"action":"dismiss","reason":"not_mine"|"not_task"},
 * {"action":"confirm","confirmed":true}, {"action":"note","text":..},
 * {"action":"edit","text":..,"due_date":..}. 0 ok, 1 unknown key, -1 failure
 * (bad JSON or another dismiss reason). */
int32_t whimbrel_topics_step_action(StoreHandle *handle, const char *key, const char *action_json);
/* Home's client threads (issue 1403). 1 when switched on, else 0. */
int32_t whimbrel_client_threads_enabled(void);
/* {"named_topics","rows":[..]} from start (local midnight seven days ago) to end (local end of
 * the day seven days ahead), snake_case; NULL on failure. */
char *whimbrel_client_threads_json(StoreHandle *handle, int64_t start_unix_ms, int64_t end_unix_ms);
/* {"row","you_owe","owed_to_you"} for one client; the JSON text "null" when topic_id is not a
 * named topic; NULL on failure. */
char *whimbrel_client_thread_detail_json(StoreHandle *handle, int64_t topic_id);
/* Sets the role text of seed topic topic_key. 0 ok, -1 failure. */
int32_t whimbrel_topics_role_set(StoreHandle *handle, const char *topic_key, const char *text);
/* {"names":[..],"suggested":[..]}: "Names I go by". */
char *whimbrel_topics_names_json(StoreHandle *handle);
/* Replaces "Names I go by" from a JSON array of strings. 0 ok, -1 failure. */
int32_t whimbrel_topics_names_set_json(StoreHandle *handle, const char *names_json);
/* {topic_id,key,name} of the meeting's topic; the JSON text "null" when none. */
char *whimbrel_topics_for_meeting_json(StoreHandle *handle, int64_t meeting_id);
/* Same for a calendar event (series topic, else a seed its title names). */
char *whimbrel_topics_for_event_json(StoreHandle *handle, const char *event_id, const char *title);
/* JSON array of live seed topics whose aliases appear in text. */
char *whimbrel_topics_named_in_json(StoreHandle *handle, const char *text);
/* Builds and stores a snapshot of every topic page, stamped built_by. Returns the count, -1 on failure. */
int64_t whimbrel_topics_publish_snapshots(StoreHandle *handle, const char *built_by);
/* JSON array of the stored, not-deleted topic page snapshots; NULL on failure. */
char *whimbrel_topic_snapshots_json(StoreHandle *handle);
/* Notes (issue 1402). JSON results are freed with whimbrel_core_free_string and use snake_case keys. The outcomes a
 * person can cause come back as {"status":..}; NULL means only a null handle, an unreadable argument, an empty device
 * id or a database error.
 * Note: {"id","body","created_ms","edited_ms","author_device_id","conflict_of"}.
 * NoteSummary: {"id","title","preview","created_ms","edited_ms","conflict_of","topic_keys":[..]}. */
/* Whether the apps show notes. False in every release until notes are finished everywhere. */
bool whimbrel_notes_enabled(void);
/* {"status":"ok","note":Note}, {"status":"empty"} or {"status":"full","limit":100000}. */
char *whimbrel_note_create_json(StoreHandle *handle, const char *body, const char *device_id);
/* Saves what an editor holds; loaded is the text it loaded or last saved. ok, unchanged (both with note), newer (note:
 * nothing typed since loaded and the stored text changed, show it), conflict (note holds what was typed, copy the other
 * text), empty, full, missing (deleted while open: keep the text as a new note) or purged (deleted for good with its
 * client: do not keep the text). */
char *whimbrel_note_save_json(StoreHandle *handle, const char *id, const char *loaded, const char *body, const char *device_id);
/* {"status":"ok","note":Note} or {"status":"missing"}. */
char *whimbrel_note_get_json(StoreHandle *handle, const char *id);
/* [NoteSummary], newest edit first. query NULL or empty: every note. */
char *whimbrel_note_list_json(StoreHandle *handle, const char *query);
/* Deletes a note whose text is still seen: {"status":"deleted"}, {"status":"changed","note":Note} (nothing was
 * deleted) or {"status":"missing"}. */
char *whimbrel_note_delete_json(StoreHandle *handle, const char *id, const char *seen, const char *device_id);
/* The editor closed: the waiting save is sent now instead of after ten seconds. 0 ok, -1 failure. */
int32_t whimbrel_note_editor_closed(StoreHandle *handle, const char *id);
/* {"note_id":"..."|null}: the note behind items row item_id (what a citation holds). */
char *whimbrel_note_for_item_json(StoreHandle *handle, int64_t item_id);
/* ["device id",..]: the devices holding notes sync back until they update. Empty: notes sync. */
char *whimbrel_notes_waiting_devices_json(StoreHandle *handle);
/* ["note id",..]: notes that rows from other computers changed or removed since the last call. Call after each sync
 * round, from one place: a call empties the list for the whole process. */
char *whimbrel_notes_take_changed_json(void);
/* [{"topic_id","key","name"}]: the note's live topics, following merges. */
char *whimbrel_note_topics_json(StoreHandle *handle, const char *id);
/* ok (with note), missing or unknown_topic. */
char *whimbrel_note_file_json(StoreHandle *handle, const char *id, const char *topic_key);
char *whimbrel_note_unfile_json(StoreHandle *handle, const char *id, const char *topic_key);
/* {"topic":{"topic_id","key","name"}|null}. null: under 20 words, already filed, "Leave unfiled" chosen, or nothing
 * close enough. No hosted model call. */
char *whimbrel_note_suggest_topic_json(StoreHandle *handle, const char *id);
/* Remembers "Leave unfiled". ok (with note) or missing. */
char *whimbrel_note_leave_unfiled_json(StoreHandle *handle, const char *id);
/* One transaction: {"status":"filed","note":Note,"topic":{..},"existed":bool} (existed: a topic of that name was
 * already there and the note is filed under it), missing or empty_name. */
char *whimbrel_note_create_topic_and_file_json(StoreHandle *handle, const char *id, const char *name);
/* {"notes":[NoteSummary],"total":N}: a topic's notes, newest edit first. */
char *whimbrel_topic_notes_json(StoreHandle *handle, int64_t topic_id, uint32_t limit);
/* The phones' Clients list, worked out now from the stored snapshots; NULL on failure. In order:
 * {"rows":[{topic_key,name,kind,status,overdue,due_date,quiet_days,quiet_here_only,you_owe,owed_to_you,excluded,
 * next_meeting:{title,start_unix_ms}}]}. status null: that computer sends no summary yet, show only the name;
 * those rows are last. Show the list only when some row has a status. */
char *whimbrel_client_threads_phone_json(StoreHandle *handle);
/* One snapshot as JSON; the JSON text "null" when absent or deleted; NULL on failure. */
char *whimbrel_topic_snapshot_json(StoreHandle *handle, const char *topic_key);
/* Refreshes the vault at root: {"ok":true,"report":{written,unchanged,archived,deleted,skipped}} or {"ok":false,"error":".."}. */
char *whimbrel_vault_update(StoreHandle *handle, const char *root);
/* Local meeting id for a snapshot's MeetingRef (device_id, source_meeting_id), or -1 if unknown. */
int64_t whimbrel_meeting_id_for_source(StoreHandle *handle, const char *device_id, int64_t source_meeting_id);
/* Reads up to max queued sources for steps. api_key NULL: the local model (never a hosted one);
 * non-NULL: TypeSafe (pass a key only when "Find steps with TypeSafe" is on). Returns the count
 * processed, -1 failure, -2 key rejected, -3 over budget, -4 paused for today, -5 not started,
 * -6 no local model (or an unreachable one). */
int64_t whimbrel_topics_run_steps_batch(StoreHandle *handle, const char *routing_json, const char *ollama_model, const char *api_key, uint64_t max, double usd_per_million);
/* Names up to limit topics with the user's AI model (routing, spend cap and budgets as other
 * background model tasks; ollama_model NULL or empty = none). Unnamed topics first, then placeholder
 * names not tried in the last day; the first model failure ends the batch. {"named","fallback","model_named"} (model_named: names a model wrote); NULL on failure. */
char *whimbrel_topics_run_naming_batch(StoreHandle *handle, const char *routing_json, const char *ollama_model, uint32_t limit);
/* {"provisional_count","last_naming_failure_unix_ms"|null}: topics with a placeholder name. NULL on failure. */
char *whimbrel_topics_naming_status_json(StoreHandle *handle);
/* {"sources","tokens","usd","indexing"} for the steps pass. */
char *whimbrel_topics_steps_estimate_json(StoreHandle *handle, double usd_per_million);
/* Allows the paid steps pass up to budget_tokens. 0 ok, -1 failure. */
int32_t whimbrel_topics_steps_start(StoreHandle *handle, int64_t budget_tokens);

/* Queues a thread_priority job for every thread currently waiting_on_me. Returns the
 * number of threads queued, or -1 on a NULL handle or database error. */
int64_t whimbrel_threads_seed_priority_jobs(StoreHandle *handle);

/* Backfills transcript_segment rows for pre-feature meetings (LB0-6) -- meetings that
 * already have a transcript file on disk but no segments ingested yet. Returns the
 * count actually processed (0 means fully caught up), or -1 if handle is NULL. */
int64_t whimbrel_memory_backfill_transcript_segments_batch(StoreHandle *handle, uint64_t max_meetings);

/* Whether the embedding model is currently loaded and usable — attempts the lazy
 * load if it hasn't happened yet. Returns false for a NULL handle. */
bool whimbrel_memory_embedding_loaded(StoreHandle *handle);

/* Ingests a screen-text.jsonl file into the store. Returns a JSON-encoded
 * IngestStats string, or NULL on a null/invalid handle or arguments. */
char *whimbrel_memory_ingest_jsonl(StoreHandle *handle, const char *jsonl_path, const char *device_id);

/* FTS5 keyword search. Returns a JSON array of CaptureItem, or NULL on a
 * null/invalid handle or arguments. */
char *whimbrel_memory_search_keyword(StoreHandle *handle, const char *query, size_t limit);

/* sqlite-vec nearest-neighbor search (a real local embedding model — see
 * core/memory's module docs). Returns a JSON array of CaptureItem, or NULL
 * on a null/invalid handle or arguments. */
char *whimbrel_memory_search_semantic(StoreHandle *handle, const char *query, size_t limit);

/* Keyword/semantic search over transcript segments (mirrors the capture_item search
 * functions above). Returns a JSON array of MeetingTranscriptSegment, or NULL on a
 * null/invalid handle. */
char *whimbrel_memory_search_transcript_keyword(StoreHandle *handle, const char *query, size_t limit);
char *whimbrel_memory_search_transcript_semantic(StoreHandle *handle, const char *query, size_t limit);
char *whimbrel_memory_search_snapshot_keyword(StoreHandle *handle, const char *query, size_t limit);
char *whimbrel_memory_search_snapshot_semantic(StoreHandle *handle, const char *query, size_t limit);

/* Most recent items, newest first (no search query) — the default "browse the
 * timeline" view. Returns a JSON array of CaptureItem, or NULL on a null handle. */
char *whimbrel_memory_recent(StoreHandle *handle, size_t limit);

/* FR-CHAT-1: retrieval-grounded chat with citations. Retrieves context via keyword
 * search (falling back to semantic search) using query alone, then asks model (a local
 * Ollama model name, e.g. "gemma4:12b") to answer using only that context.
 * history_json is a JSON array of {"role": "User"|"Assistant", "text": "..."}, oldest
 * first, fed to the model for conversational continuity (does not affect retrieval);
 * pass NULL (or "[]") for a fresh conversation. routing_config_json is a JSON object
 * {"anthropic_key", "openai_key" (either nullable string, absent means no key
 * configured), "user_daily_cap_cents", "global_daily_cap_cents" (nullable int cents;
 * null means use the conservative built-in default, 0 means explicit opt-out),
 * "sensitive" (bool, forces Ollama-only when true), "preferred_provider"
 * ("ollama"|"anthropic"|"openai"), "preferred_model" (string, used for whichever
 * provider is preferred)} — pass NULL for Ollama-only defaults with no caps beyond the
 * built-in conservative default.
 *
 * Google "Limited Use" (every call that takes routing_config_json): Gmail and Google
 * Calendar text goes only to a model on this device or to a provider whose terms say it
 * does not train on API data. It is left out of what a link receives (the call still
 * runs; the answer just doesn't use those items) unless the user turns on one of two
 * optional bool fields, both false when absent, null or not a bool:
 *   "google_ai_billing_confirmed" — the Google AI Studio key is on a paid,
 *       billing-enabled project, so the Google (Gemini) link may receive it.
 *   "remote_ollama_google_data" — an Ollama or custom server at a public address, or an
 *       Ollama cloud model (name ending ":cloud" or "-cloud"), may receive it. One on
 *       loopback, a private network address or a Tailscale address (100.64.0.0/10)
 *       receives it without this.
 * Two more optional keys are read per call by whimbrel_llm_prepare_ask and
 * whimbrel_llm_prepare_window_ask: "streamed_ollama_model" (string), the Ollama model the
 * shell will stream THIS prompt against, and "streamed_ollama_base_url" (string, default
 * http://localhost:11434), its host. Without a model, a streamed Ollama prompt holds no
 * Gmail or Calendar text unless "remote_ollama_google_data" is true. They are never kept
 * between calls. The two bool switches are kept process-wide from every routing JSON
 * (core/api routing::LimitedUseSettings): a JSON without them turns them off.
 * Anthropic (own key and Whimbrel AI), OpenAI, the bundled local model and a local
 * Ollama always receive it. OpenRouter never does, and every OpenRouter request carries
 * "provider": {"data_collection": "deny"}. TypeSafe receives none until it confirms its
 * terms (Reply Priorities scoring, the calendar title check, topic judging and paid
 * topic steps hold Gmail and Google Calendar items, which stay queued).
 *
 * Returns a discriminated JSON envelope (LB0-5): {"ok":true,"data":{"text": ...,
 * "citations": [...]}} on success, {"ok":false,"error":{"kind":"spend_cap",
 * "scope":"user"|"global","spent_cents":N,"cap_cents":N}} if the spend cap rejected the
 * call, {"ok":false,"error":{"kind":"budget_spent","provider":"openai","spent_cents":N,
 * "budget_cents":N}} if every provider left is over its monthly budget (every governed
 * call can return this kind), or {"ok":false,"error":{"kind":"provider_failure"}} if every link in the
 * provider chain failed for any other reason (e.g. no local Ollama server running and
 * no hosted fallback configured). Returns a bare NULL only on a null/invalid handle,
 * invalid arguments, or a malformed history_json. */
char *whimbrel_llm_answer(
    StoreHandle *handle, const char *query, const char *model, size_t context_limit, const char *history_json,
    const char *routing_config_json);

/* whimbrel_llm_answer, with the envelope data also carrying "exclusion" (what client
 * exclusion did: {"kind":"allowed"|"filtered_hosted"|"local_only"|"refused", ...}) and
 * "answered_by" ({"provider","model","local"}: the link that really answered). Same
 * arguments and behaviour otherwise. */
char *whimbrel_llm_answer_detailed(
    StoreHandle *handle, const char *query, const char *model, size_t context_limit, const char *history_json,
    const char *routing_config_json);

/* Whether an Ask bar question (with history_json, as whimbrel_llm_answer) names a client
 * excluded from hosted models, so core answers it on this computer or refuses it. Envelope
 * data is a bool. Cheap, no model call, never the client's name. Bare NULL on a NULL handle,
 * a non-UTF-8 query or a malformed history. Free with whimbrel_core_free_string. */
char *whimbrel_ask_names_excluded_client(StoreHandle *handle, const char *query, const char *history_json);

/* ---- Screen 5: memory search and Ask (additive; no existing call changes) ----------------------
 *
 * FILTER (filter_json, here and below). NULL, "" or "{}" is no filter.
 *   {"start_unix_ms"?: int (inclusive), "end_unix_ms"?: int (exclusive), "app_bundle_id"?: string,
 *    "person"?: {"name": string, "person_key"?: string}}
 * A filter is never silently widened (fail closed). These are refused, by every call below that takes a
 * filter: malformed JSON; a JSON value that is not an object (an array is never read as the fields in
 * order); ANY key not listed (a misspelt or camelCase "startUnixMs" would otherwise parse to an empty
 * filter and search everything), in the filter or in "person"; an "app_bundle_id" that is present but
 * blank; a "person" whose "name" is blank; and a range whose start is not before its end. The refusal is a
 * bare NULL from whimbrel_memory_find (plain JSON, no envelope). whimbrel_llm_answer_sourced and
 * whimbrel_llm_prepare_ask_sourced return {"ok":false,"error":{"kind":"invalid_filter"}} instead, and
 * whimbrel_ask_route_preview returns the preview {"destination":"refused","reason":"invalid_filter"}.
 * Leave a key out to leave a bound off. A blank "person_key" counts as absent.
 * What each kind does with each part (one table, in core):
 *   dates   captures: capture time; meetings: overlapping the range when the meeting has an end time,
 *           else its start; slides: meeting start; transcript lines: the line's own time (meeting start
 *           plus offset), whenever the meeting began; email threads: last activity; episodes: when they
 *           ended; automation runs: when they ran.
 *   app     captures only. Every other kind is hidden (so are mentions of a person from other apps).
 *   person  meetings: attended by (an attendee, trimmed, equals the name ignoring case, Unicode aware: the
 *           whole string, over every meeting); lines: spoken by the person (the meeting names that
 *           speaker) or in a meeting they attended; slides: in a meeting they attended; email threads:
 *           a message whose sender or ANY recipient has the address on record for the person
 *           (person.email, or a person_key that is an address; equal, ignoring case, never a part of a
 *           longer address), else one whose sender or any recipient has a display name that holds the
 *           person's name as a run of whole words ("Ed" matches "Ed Smith", never "Edward"), else no
 *           results; episodes and runs: hidden; captures: listed apart as "mentions", those holding the
 *           name as a phrase. Under an app filter a person adds no kind: only captures show.
 * A transcript line's card carries "via": "speaker" or "attendee" under a person filter.
 *
 * SOURCE CARD (every "card" below): read from the live row each time, never stored. Keys that do not
 * apply are absent.
 *   {"kind": "capture"|"transcript"|"snapshot"|"thread"|"episode"|"routine_run"|"meeting",
 *    "id": int, "found": bool, "ts_unix_ms"?: int, "title": string, "text"?: string (stored text, cut to
 *    600 characters with an ellipsis; absent when found is false), "app_bundle_id"?, "device_id"?,
 *    "meeting_id"?, "meeting_title"?, "meeting_start_unix_ms"?, "speaker_label"? (the name the meeting
 *    gives the speaker, else the stored label), "speaker_is_guess"?, "start_cs"? (line offset into its
 *    meeting), "sender"? (a thread's last sender), "via"?}
 * "snapshot" is a slide, "thread" an email thread. ts_unix_ms: a line's absolute time; a slide's and a
 * meeting's: the meeting start; a thread's: last activity; an episode's: its end. A card whose row is
 * gone is {"kind","id","found":false,"title":""} with no text and no other key.
 */

/* Memory search, one page. order is "time" (newest first) or "rank" (best first); NULL means time.
 * offset and limit page the results (limit 1..200; a larger limit is 200 and an offset beyond one million
 * is one million; neither can wrap: a negative count, which arrives as a huge unsigned one, is a bare NULL).
 * Returns JSON
 *   {"results": [card], "mentions": [card], "total": int, "mentions_total": int,
 *    "counts": {kind: int, ..., "mentions"?: int}, "semantic_used": bool, "semantic_available": bool,
 *    "more": bool, "capped": bool, "meaning_catching_up": bool}
 * "meaning_catching_up": meaning search ran while the embedding sweep still has rows to embed, so the same
 * words can find more once it is done; search again then and replace the page.
 * Keyword search and, when the search model is installed, meaning search run and are merged and
 * de-duplicated by (kind, id), the filter applied inside each query before its limit. A query's
 * candidates are the best 400 rows of each kind and method; "capped" says a list reached that (counted
 * from the rows the query read, before de-duplication), so more may exist; "total" and "counts" are of the candidates. Order "rank" fuses each list's ranks
 * (reciprocal rank fusion); ties break by time, kind, id, so offset is a stable cursor for a store that
 * has not changed. "mentions" are paged with the same offset and limit, newest first.
 * An EMPTY query with a filter lists by time, exactly and without the 400 cap: the captures in the
 * range (and app), or with a person the meetings they attended (as "meeting" cards) and the mentions.
 * This is what Home's memory block "Open" calls. An empty query with no filter returns an empty page.
 * Person filter, email: by the address on record for the person, ignoring case, against the sender and every
 * recipient. With none on record, a name of two or more words matches a sender or recipient whose display name
 * holds those words in a row ("Ed Smith" matches "Ed Smith" and, because a display name with exactly one comma
 * also reads First Last, "Smith, Ed"; never "Edward Smith"). A name of ONE word ("Ed", "Will", "May") matches
 * email by address only: with no address on record it matches no email. No address and no name match is no
 * email results, not a guess.
 * Bare NULL on a NULL handle, a non-UTF-8 argument, a bad filter, an order that is neither, or a DB error. */
char *whimbrel_memory_find(
    StoreHandle *handle, const char *query, const char *filter_json, const char *order, size_t offset,
    size_t limit);

/* whimbrel_llm_answer_detailed, bounded by filter_json and able to refuse to leave this computer.
 * Same arguments, routing, spend cap, budgets and exclusion behaviour as the original, plus:
 *   filter_json   bounds every retrieval source. The date filter wins over the question's own
 *                 "today"/"yesterday": with a start or an end set, retrieval is the normal search over
 *                 the filter's range (the question's words still search) and, when the question names a
 *                 day, the prompt's date line describes that range, not the day. With no date filter
 *                 the question's day window is read as before, narrowed by app and person. With no
 *                 filter the retrieval, the
 *                 prompt and the answer are exactly whimbrel_llm_answer_detailed's. Client exclusion runs
 *                 first and a filter never loosens it. A person filter that names an excluded client
 *                 counts as naming the client.
 *   require_local true: answer on this computer or fail. Only on-device links are used; with none, the
 *                 envelope is {"ok":false,"error":{"kind":"provider_failure"}} and nothing is sent.
 * Envelope data is the detailed answer's ("text","citations","token_usage","exclusion","answered_by")
 * plus
 *   "sources":       [{"n": 1.., "card": card}]  every item in the prompt of the link that answered, by
 *                    the number the model saw ([n] in the answer);
 *   "cited":         [n]  the numbers the answer cites, first-cited order, no repeats, out of range dropped;
 *   "cited_sources": [{"n","kind","id"}]  the cited ones as whimbrel_conversations_append_exchange_sourced
 *                    saves them;
 *   "answered_locally": bool  made on this computer (an on-device link, or a question rerouted for an
 *                    excluded client; false for an Ollama cloud model, which answered_by.local counts as
 *                    local). Save this one;
 *   "date_range":    {"start_unix_ms": int|null, "end_unix_ms": int|null} | null  the range the retrieval
 *                    actually used: the filter's own, or the window of a "today"/"yesterday" question;
 *                    null for no date bound. A side is null when the filter left it open. The page's
 *                    "From your work memory, Nov 9 to Nov 15" line is this.
 * Every "sources" entry also carries "unreadable": bool. True when the database could not be read just
 * now (then "card".found is false too): that is not a deleted row, and a page must not say "no longer on
 * this device". A card with "found": false and "unreadable": false is a row that is gone.
 * Errors, all in the envelope: a filter that does not validate (malformed JSON, a JSON value that is not an
 * object, a key the filter does not have, a blank app or person name, a range whose start is not before its end)
 * is {"ok":false,"error":{"kind":"invalid_filter"}} and nothing is read or sent. A scoped read that FAILS part
 * way (a database error such as a busy file) fails the call rather than answering from what could still be
 * read: through this C call that is a bare NULL, like any internal failure, and a UI says the question could not
 * be answered, not that the AI provider was unreachable. The kinds spend_cap, budget_spent and provider_failure
 * are unchanged. "invalid_filter" is new and additive: no existing call returns it.
 *
 * MARKS: a UI draws a mark for "[n]" in the answer ONLY when n is in "cited". The core's reading of the answer
 * is the one place that says which bracketed numbers are citations (see below); a UI never draws a mark of its
 * own for a number "cited" does not hold, so the two cannot disagree. "cited" is present in this call's data,
 * in whimbrel_llm_finalize_ask_sourced's, and (per exchange) in whimbrel_conversations_get_sourced's.
 *
 * CITED NUMBERS ("cited", here and from whimbrel_llm_finalize_ask_sourced): a citation is "[", one or more
 * ASCII digits, "]" anywhere in the answer EXCEPT (1) inside a fenced code block (a line of up to three
 * spaces then three or more backticks whose info string holds no backtick, or three or more tildes,
 * opens it; a later line of the same character, at least as long, with only whitespace after, closes it;
 * unclosed it runs to the end), (2) inside inline code (a run of N backticks opens a span that the next
 * run of exactly N backticks closes within the same paragraph; with no closer the backticks are text),
 * (3) when the "]" is immediately followed by "(" (a Markdown link, "[1](https://...)"). "[1][2]" and
 * "[1] (x)" are citations. A number outside 1..list length is dropped; repeats collapse. The older
 * "citations" array keeps its simpler reading (every [n]). */
char *whimbrel_llm_answer_sourced(
    StoreHandle *handle, const char *query, const char *model, size_t context_limit, const char *history_json,
    const char *routing_config_json, const char *filter_json, bool require_local);

/* whimbrel_llm_prepare_ask, bounded as whimbrel_llm_answer_sourced. Envelope data is the original's
 * ("prepare_id","prompt","exclusion") plus
 *   "sources":          [{"n","card"}]  the numbered list the prompt holds, in prompt order;
 *   "provider":         the provider the shell streams against ("ollama", "anthropic", ...);
 *   "answered_locally": bool  that stream stays on this computer (save it with the answer);
 *   "date_range":       as whimbrel_llm_answer_sourced; every "sources" entry has "unreadable" too.
 * require_local true makes the routing local-only for this call: a hosted provider, an Ollama cloud
 * model, or an Ollama model the routing does not name ("ollama_model" in routing_config_json) is refused
 * with the existing local-only refusal ({"kind":"provider_failure","reason":"excluded_client"}), and
 * the stream goes to Ollama. Core cannot stop a shell from streaming the prompt somewhere else: a shell
 * that said "on this Mac" must stream it to its on-device model only, and pass require_local on any
 * blocking fallback too. Pass the prepare_id to whimbrel_llm_finalize_ask_sourced or
 * whimbrel_llm_discard_ask exactly once. */
char *whimbrel_llm_prepare_ask_sourced(
    StoreHandle *handle, const char *query, size_t context_limit, const char *history_json,
    const char *routing_config_json, const char *filter_json, bool require_local);

/* whimbrel_llm_finalize_ask, plus the cited numbers, taken against the list the same prepare returned
 * (kept with the prepared state). Plain JSON, not an envelope:
 *   {"citations": [{"kind","id"}], "exclusion": {...}, "cited": [n], "cited_sources": [{"n","kind","id"}],
 *    "left_out": int}
 * left_out is how many retrieved items exclusion left out of a hosted prompt. An unknown or already
 * finalized prepare_id cites nothing. Arguments as whimbrel_llm_finalize_ask. */
char *whimbrel_llm_finalize_ask_sourced(
    StoreHandle *handle, const char *prepare_id, const char *final_text, const char *model, int64_t input_tokens,
    int64_t output_tokens);

/* Where an Ask would be answered, without sending anything. mode is "stream" (what
 * whimbrel_llm_prepare_ask_sourced plus a shell stream does: pinned to the routing's provider) or
 * "blocking" (whimbrel_llm_answer_sourced: the provider chain, which falls through on failure). Other
 * arguments as the sourced Ask (model is the Ollama model for blocking; NULL means none). Envelope data:
 *   {"destination": "local"|"hosted"|"refused"|"unknown", "local": bool, "provider"?: string,
 *    "model"?: string, "reason": string, "require_local": bool, "may_fall_back": bool}
 *   local      this computer; "local" is true only here. Pass require_local to the Ask call (and to any
 *              blocking fallback of a stream): then it never falls through to a hosted model.
 *   hosted     leaves this computer, naming the first link or streamed provider; may_fall_back: a failure
 *              can move the answer to another provider in the chain (a stream's shell falls back to
 *              the blocking chain). The button may name the provider; the "Asking..." line names the one
 *              that answered.
 *   refused    the call would fail: spend_cap, budget_spent, no_provider, local_only_no_local_model,
 *              excluded_client_no_local_model, local_only_cloud_or_unknown_model, invalid_filter. A call
 *              that would answer on this computer only without require_local is refused too: a "local"
 *              answer is always asked for with require_local, so the preview judges the call as it will
 *              be made (a stream whose routing does not name its Ollama model, for one).
 *   unknown    not knowable before sending: budget_spent_falls_back_to_blocking (a stream's provider is
 *              over its monthly budget; the shell answers on the blocking chain, which picks the next
 *              provider and does not say which), or excluded_client_check_pending (a shell that previews
 *              on a lane that may be busy gave up waiting for the check of excluded clients). The
 *              button says only "Ask", and the call is made without require_local.
 * Reasons for local: names_excluded_client (the question or the person filter names an excluded client:
 * rerouted to this computer), required_local, local_only_mode, preferred_is_local / first_link_is_local.
 * Whether Ollama is running is the shell's to know: a local answer then falls to the bundled model, still
 * local. Planning leaves no refusal reason behind. A filter that does not validate is NOT a bare NULL here: it is
 * the preview {"destination":"refused","reason":"invalid_filter"}. Bare NULL on a bad mode or history. */
char *whimbrel_ask_route_preview(
    StoreHandle *handle, const char *query, const char *model, const char *history_json,
    const char *routing_config_json, const char *filter_json, bool require_local, const char *mode);

/* Appends one answered exchange with the sources it cited. sources_json is [{"n","kind","id"}] (the
 * answer's "cited_sources"; entries with an unknown kind or n below 1 are dropped); NULL is none.
 * Nothing but ids is saved about a source: no text, no title. model and provider (nullable) are the model
 * and provider ids that answered, answered_locally says it was made on this computer, left_out is the
 * exclusion count. The conversation's exclusion handling is the original's (an answer made from an
 * excluded client's material is stored local-only; an exchange for a deleted conversation is dropped).
 * Local to this device, never synced. Returns true on success, false on a NULL handle, a malformed
 * sources_json or a DB error. whimbrel_conversations_append_exchange is unchanged. */
bool whimbrel_conversations_append_exchange_sourced(
    StoreHandle *handle, int64_t conversation_id, const char *query, const char *answer, const char *sources_json,
    const char *model, const char *provider, bool answered_locally, int64_t left_out);

/* A conversation, oldest exchange first, with each exchange's cited sources re-read from the live
 * rows (found:false and no text once the row is gone). NULL if it does not exist. JSON
 *   {"id","title","starred","created_at_unix_ms","updated_at_unix_ms","exchanges": [
 *     {"id","query","answer","created_at_unix_ms","model": string|null,
 *      "legacy": bool, "citations_json"?: string, "provider": string|null,
 *      "answered_locally": bool|null, "left_out": int|null,
 *      "cited": [n], "sources": [{"n", "card": card, "unreadable": bool}]}]}
 * "cited" is the numbers the saved answer cited, first-cited order: the "n" of each of "sources" (the saved list
 * IS the cited ones; empty for a legacy exchange). A UI draws a mark for "[n]" in "answer" only when n is in
 * "cited". It can hold fewer numbers than the live answer cited: saving drops an entry with an unknown kind or
 * an n below 1. "unreadable" is as in whimbrel_llm_answer_sourced: true when the cards could not be read just
 * now (the exchange still comes back, its text intact); not the same as a row that is gone.
 * legacy true: saved before numbered sources (by the Mac's SavedCitation or Windows' ContextEntry):
 * "citations_json" is its saved JSON, untouched, to draw today's chips from; "sources" is empty;
 * provider, answered_locally and left_out are null. legacy false: "sources" holds the saved cited
 * numbers with live cards. whimbrel_conversations_get returns the same conversation as before (a new
 * exchange has citations_json "[]"). */
char *whimbrel_conversations_get_sourced(StoreHandle *handle, int64_t conversation_id);

/* Live question: decides whether lines[index] is a question for the user. lines_json is
 * [{"id","channel","start_cs","text"}]; names_json is ["Mike", ...]. Envelope data is
 * {"is_for_user","confidence","quote","asker","restatement"} or null when the model says no
 * or is not highly confident. Route "live_question"; spend cap applies. routing_config_json
 * as whimbrel_llm_answer. meeting_id: the live meeting (0 or less: none, and core fails closed
 * while an excluded client's meeting records). Bare NULL on a NULL handle, bad JSON, or an
 * out-of-range index. */
char *whimbrel_live_question_detect(
    StoreHandle *handle, const char *lines_json, size_t index, const char *names_json, const char *model,
    const char *routing_config_json, int64_t meeting_id);

/* Live question: drafts the user's reply to a verdict (verdict_json, as returned above),
 * grounded in memory; recent_json is the same line shape. Envelope data is a ChatAnswer.
 * meeting_id as for whimbrel_live_question_detect. Bare NULL on a NULL handle or bad JSON. */
char *whimbrel_live_question_draft(
    StoreHandle *handle, const char *verdict_json, const char *recent_json, const char *model,
    const char *routing_config_json, int64_t meeting_id);

/* Live question rule: a JSON array of indices into lines_json worth judging, or NULL on
 * bad input. room_audio: the recording is known to be room audio. Free with
 * whimbrel_core_free_string. */
char *whimbrel_live_question_candidates(const char *lines_json, const char *names_json, bool room_audio);

/* Live question rule: true when restatement nearly matches one in earlier_json
 * ([[restatement, ms], ...]) within five minutes of now_ms. False on bad input. */
bool whimbrel_live_question_is_duplicate(const char *restatement, const char *earlier_json, int64_t now_ms);

/* Skins Release 2: one skin-maker turn. provider is "ollama", "anthropic", "openai" or
 * "google"; api_key may be NULL for Ollama. input_json is a SkinTurnInput
 * ({"request","history":[{"role","text"}],"currentManifest","catalogue"}).
 * routing_config_json — see whimbrel_llm_answer's doc comment, identical shape and
 * NULL-handling; only its spend caps apply here. Opens its own connection to db_path as
 * device_id (this device's sync id, as whimbrel_memory_set_device_id; NULL before one is
 * known), so the spend counts and syncs as this device's own; spend-cap check (route
 * "skin") before the call, usage logged after. Returns the
 * LB0-5 envelope with the SkinTurnReply
 * ({"intent","reply","notes","skin","palettes","imageQueries","imagePrompts"}) as data;
 * an unreadable reply after one retry is provider_failure. db_key/db_key_len: the 32-byte
 * database key when the store is encrypted, else NULL/0. Bare NULL on malformed
 * arguments or a store that won't open. Free with whimbrel_core_free_string. */
char *whimbrel_skin_turn(
    const char *db_path, const uint8_t *db_key, size_t db_key_len,
    const char *device_id, const char *provider, const char *model, const char *api_key,
    const char *input_json,
    const char *routing_config_json);

/* Skins Release 2: Brave image search (strict safesearch, 6 results; query cut to 200
 * chars). Opens its own connection to db_path; checks the spend cap from
 * routing_config_json (as whimbrel_skin_turn) then charges 1 cent on route
 * "skin-image-search" before any network. Envelope data is
 * [{"url","thumbnailUrl","title","source":"web"}] (url is the image itself). Any search
 * failure is provider_failure (still charged). db_key/db_key_len as whimbrel_skin_turn.
 * Bare NULL on malformed arguments or a store that won't open. Free with
 * whimbrel_core_free_string. */
char *whimbrel_skin_image_search(
    const char *db_path, const uint8_t *db_key, size_t db_key_len,
    const char *api_key, const char *query, const char *routing_config_json);

/* Skins Release 2: generates one image. provider is "openai" (gpt-image-1, 1536x1024) or
 * "google" (imagen-4.0-generate-001); anything else is a bare NULL. prompt cut to 200
 * chars. device_id, db_key/db_key_len as whimbrel_skin_turn. Spend handling as whimbrel_skin_image_search, 5 cents on route
 * "skin-image-generate". Envelope data is the image bytes as a base64 string; any
 * failure is provider_failure (still charged). Free with whimbrel_core_free_string. */
char *whimbrel_skin_image_generate(
    const char *db_path, const uint8_t *db_key, size_t db_key_len,
    const char *device_id, const char *provider, const char *api_key, const char *prompt,
    const char *routing_config_json);

/* Skins Release 2: downloads a user-approved image: https only, port 443, public addresses only
 * (loopback/private/link-local/CGNAT/multicast refused; every hop), at most 3
 * redirects, Content-Type image/<anything>, at most 10 MB, PNG/JPEG/GIF/WebP bytes. No charge, no
 * store. Envelope data is the bytes as a base64 string; any rejection is
 * provider_failure. Bare NULL on a NULL/non-UTF-8 url. Free with whimbrel_core_free_string. */
char *whimbrel_skin_image_fetch(const char *url);

/* #74: the assembly half of whimbrel_llm_answer, for a caller that wants to stream the
 * actual model call via whimbrel_inference_start instead of blocking on it. Runs
 * retrieval + the spend-cap check, builds the exact same prompt whimbrel_llm_answer would
 * have sent, and stashes the assembled context for whimbrel_llm_finalize_ask to extract
 * citations from later. history_json/routing_config_json — see whimbrel_llm_answer's doc
 * comment, identical shapes.
 *
 * Returns a discriminated JSON envelope (LB0-5): {"ok":true,"data":{"prepare_id": "...",
 * "prompt": "..."}} on success, or the same spend_cap error shape whimbrel_llm_answer
 * returns. Returns a bare NULL only on a null/invalid handle or malformed arguments. The
 * caller must eventually pass prepare_id to whimbrel_llm_finalize_ask exactly once. */
char *whimbrel_llm_prepare_ask(
    StoreHandle *handle, const char *query, size_t context_limit, const char *history_json,
    const char *routing_config_json);

/* Topic-scoped counterpart of whimbrel_llm_prepare_ask: retrieval keeps only items in topic
 * topic_id. Same arguments, envelope and prepare_id contract; the success data adds
 * scope_empty, true when nothing in the topic matched (then nothing was stashed or sent and
 * prepare_id and prompt are empty). NULL on a null handle or malformed arguments. */
char *whimbrel_llm_prepare_ask_in_topic(
    StoreHandle *handle, int64_t topic_id, const char *query, size_t context_limit, const char *history_json,
    const char *routing_config_json);

/* Meeting-scoped counterpart of whimbrel_llm_prepare_ask: builds the prompt from ONE
 * meeting's transcript (redacted, narrowed to fit the model's context), with its summary
 * and notes as uncitable background. prepare_id goes to whimbrel_llm_finalize_ask /
 * whimbrel_llm_discard_ask exactly as for prepare_ask. Success data:
 * {"prepare_id","prompt","narrowed"}. A missing meeting or one with no transcript is
 * {"ok":false,"error":{"kind":"no_transcript"}}. NULL on a null handle or malformed
 * arguments. */
char *whimbrel_llm_prepare_meeting_ask(
    StoreHandle *handle, int64_t meeting_id, const char *query, const char *history_json,
    const char *routing_config_json);

/* The hotkey panel's "Ask about this window": builds the prompt from the focused window's
 * text (window_json: {"app_name","title","text","is_selection"}), redacted and capped, plus
 * memory background. prepare_id goes to whimbrel_llm_finalize_ask / whimbrel_llm_discard_ask
 * exactly as for prepare_ask. Success data: {"prepare_id","prompt","truncated",
 * "destination"}; destination is "local_only", "local" or {"hosted":{"provider":"..."}}.
 * Blank window text is {"ok":false,"error":{"kind":"no_text"}}; local-only mode with no local
 * model is {"ok":false,"error":{"kind":"local_model_missing"}}. NULL on a null handle or
 * malformed arguments. */
char *whimbrel_llm_prepare_window_ask(
    StoreHandle *handle, const char *window_json, const char *query, const char *history_json,
    const char *routing_config_json);

/* The hotkey panel's destination line for one request, before Return: "local_only" when the
 * window (app, title, text) or the question carries a client excluded from hosted models,
 * else where the routing sends it; an Ollama cloud model is {"hosted":{"provider":"ollama"}}.
 * window_json as above. Returns the bare destination JSON ("local_only", "local" or
 * {"hosted":{"provider":"..."}}), not an envelope. NULL on a null handle or malformed
 * arguments. */
char *whimbrel_window_ask_destination(
    StoreHandle *handle, const char *window_json, const char *query, const char *routing_config_json);

/* Blocking meeting Ask through the governed chain (not pinned: a provider over its monthly
 * budget is skipped for the next). Used when the streamed provider's budget is spent.
 * Success data: {"text","citations","narrowed"}. Errors as whimbrel_llm_prepare_meeting_ask,
 * plus budget_spent only when every provider is spent. NULL on a null handle or malformed
 * arguments. */
char *whimbrel_llm_answer_meeting(
    StoreHandle *handle, int64_t meeting_id, const char *query, const char *model,
    const char *history_json, const char *routing_config_json);

/* ---- Live transcription (docs/superpowers/specs/2026-10-06-live-transcription-design.md) ---- */

/* Opaque whisper model kept loaded for the length of a meeting. */
typedef struct LiveTranscriberHandle LiveTranscriberHandle;

/* Loads the whisper model; NULL on a null path or a missing/bad model. */
LiveTranscriberHandle *whimbrel_live_transcriber_new(const char *model_path);

/* Frees a handle from whimbrel_live_transcriber_new. A null handle is a no-op. */
void whimbrel_live_transcriber_free(LiveTranscriberHandle *handle);

/* Transcribes n_samples 16 kHz mono f32 samples; start_offset_cs is added to every
 * timestamp. threads <= 0 means whisper's default. Returns a JSON array of
 * {"start_cs","end_cs","text"}, or NULL on null arguments or a transcription error. */
char *whimbrel_live_transcribe_chunk(
    LiveTranscriberHandle *handle, const float *samples, size_t n_samples, int64_t start_offset_cs,
    int32_t threads);

/* Where to cut a growing 16 kHz mono buffer: {"at":N,"overlap":M}, or the JSON "null" when
 * it is too early to cut. NULL only on a null pointer. */
/* Sets the live handle's language: a whisper code ("es") forces it, NULL detects it from the
 * next chunk with speech and then keeps it. New handles start forced to "en". */
void whimbrel_live_transcriber_set_language(LiveTranscriberHandle *handle, const char *language);
/* The live handle's locked language, or NULL while still detecting. */
char *whimbrel_live_transcriber_language(LiveTranscriberHandle *handle);
char *whimbrel_live_next_cut(const float *samples, size_t n_samples, uint32_t sample_rate);

/* Stores one transcribed chunk as provisional live rows (local only, never synced).
 * segments_json is the array whimbrel_live_transcribe_chunk returned. */
bool whimbrel_live_insert_segments(
    StoreHandle *handle, int64_t meeting_id, const char *channel, int64_t chunk_index,
    const char *segments_json, const char *speaker_label);

/* A meeting's live rows, time-ordered, as a JSON array; NULL on a null handle or error. */
char *whimbrel_live_list_segments(StoreHandle *handle, int64_t meeting_id);

/* Once-a-day profile suggestions. gate: 0 off, 1 full, 2 failover (another device is the primary:
 * runs only 3 hours after today's first meeting); anything else is off. Returns {"added":N}. */
char *whimbrel_profile_suggest_run(StoreHandle *handle,
                                  int64_t now_unix_ms,
                                  const char *ollama_model,
                                  const char *routing_config_json,
                                  const char *facts_json,
                                  uint8_t gate);

char *whimbrel_profile_list_suggestions(StoreHandle *handle);

bool whimbrel_profile_dismiss_suggestion(StoreHandle *handle, int64_t id);

bool whimbrel_profile_delete_suggestion(StoreHandle *handle, int64_t id);

/* Live question alerts. insert takes a NewLiveAlert JSON object, stores this device's alert and
 * enqueues its sync; returns the id or -1. set_draft re-syncs the alert; set_email_status
 * ("sent", "failed:<reason>", "off") is local only. list returns a meeting's alerts as a JSON
 * array. take_unnotified_peer returns other devices' alerts no older than max_age_ms not yet
 * notified here, and marks every unnotified peer alert notified. NULL/false/-1 on error. */
int64_t whimbrel_live_alert_insert(StoreHandle *handle, const char *alert_json);
bool whimbrel_live_alert_set_draft(StoreHandle *handle, int64_t id, const char *draft_json);
bool whimbrel_live_alert_set_email_status(StoreHandle *handle, int64_t id, const char *status);
char *whimbrel_live_alert_list(StoreHandle *handle, int64_t meeting_id);
char *whimbrel_live_alert_take_unnotified_peer(StoreHandle *handle, int64_t now_unix_ms, int64_t max_age_ms);

/* This device's id for a peer's meeting (sync_meeting_map), or -1 when it isn't synced here
 * yet, on a null handle or bad input. Resolves whimbrel://meeting links made on another device. */
int64_t whimbrel_resolve_sync_meeting(StoreHandle *handle, const char *peer_device_id, int64_t source_meeting_id);

/* Deletes a meeting's live rows; returns the count, or -1 on a null handle or error. */
int64_t whimbrel_live_clear_segments(StoreHandle *handle, int64_t meeting_id);

/* Deletes live rows that can no longer be useful; returns the count, or -1 on error. */
int64_t whimbrel_live_purge_stale(StoreHandle *handle, int64_t now_unix_ms);

/* #74: the citation-extraction half, run once a streaming answer started via
 * whimbrel_llm_prepare_ask + whimbrel_inference_start reaches a Completed terminal event.
 * Looks up (and removes — one-shot) the context stashed by prepare_id, and matches
 * [n]-style citation markers in final_text against it. Also logs usage/cost, attributed
 * to the provider the prepare call's routing config named (Ollama or, per #83, Google).
 * input_tokens/output_tokens: pass -1 for either to omit it (a provider that didn't
 * report it).
 *
 * Returns {"citations": [...]} as a plain JSON object (not the {"ok":...} envelope).
 * Returns {"citations": []} for an unknown/already-finalized prepare_id rather than
 * NULL. Returns a bare NULL only on a null/invalid handle or malformed arguments. */
char *whimbrel_llm_finalize_ask(
    StoreHandle *handle, const char *prepare_id, const char *final_text, const char *model, int64_t input_tokens,
    int64_t output_tokens);

/* #74: discards a prepared ask's stashed context without extracting citations. Call
 * this on a cancelled or failed-with-no-output streaming run -- whimbrel_llm_finalize_ask
 * is the only other remover, and it never runs on those paths, so skipping this leaks
 * one stashed context per cancelled/failed run for the rest of the process's lifetime.
 * A no-op for an unknown/already-removed prepare_id. */
void whimbrel_llm_discard_ask(const char *prepare_id);

/* End-of-day digest over a time range (FR-MEM-3). start_unix_ms/end_unix_ms are the
 * caller's job to compute (e.g. local-time day boundaries). routing_config_json — see
 * whimbrel_llm_answer's doc comment; identical shape and NULL-handling. Skips the
 * model call (and routing_config_json parsing) entirely if there were no items in
 * range.
 *
 * Returns a discriminated JSON envelope (LB0-5) — see whimbrel_llm_answer's doc
 * comment for the exact shape ({"ok":true,"data":{"summary": ..., "open_loops": [...]}}
 * here). Returns a bare NULL only on a null/invalid handle, invalid arguments, or a DB
 * error. */
char *whimbrel_llm_daily_digest(
    StoreHandle *handle, const char *model, int64_t start_unix_ms, int64_t end_unix_ms,
    const char *routing_config_json);

/* FR-RTN-1..4: the routine scheduler's tick entry point, called by Swift's
 * RoutineScheduler every 60 seconds.
 *
 * On the very first call ever (no routine rows exist), seeds all three built-in
 * routines: Daily Brief at 08:30 (enabled), Focus Time at 09:00 (disabled -- write-
 * capable, never silently on), and EOD Recap at 17:30 (disabled -- write-capable via
 * email delivery, never silently on). Then checks every enabled routine against
 * due-ness, using now_unix_ms converted to this machine's local timezone. FocusTime/
 * EodRecap's write steps (calendar event / email draft) are never executed directly --
 * they're persisted PendingApproval, gated behind the approval-gate functions below.
 * Returns the list of routines that actually ran and completed this tick (usually
 * empty) as the envelope's data.
 *
 * today_events_json -- a JSON array of {"title": ..., "start_unix_ms": ...} (Swift's
 * EventKit read); pass NULL or "[]" for no events. routing_config_json -- see
 * whimbrel_llm_answer's doc comment; identical shape, only consulted if a routine is
 * actually due this tick. gmail_connected/recipient_email -- only consulted by the
 * EodRecap arm, to decide whether to additionally draft an email delivery of the recap;
 * recipient_email may be NULL. gate: 0 seeds the built-in routines and runs nothing,
 * 1 runs everything due, 2 (another device is chosen but has not produced them) runs only the
 * read-only routines (Daily Brief, Reply Priorities) that are 3 hours overdue. Any other value is 0.
 *
 * Returns {"ok":true,"data":[runs],"skipped":[...]}. A due routine that cannot run does
 * NOT fail the whole tick: it is skipped, becomes due again next tick, and is listed in
 * "skipped" as {"routine_id":N,"reason":code,...}: "spend_cap" with "reset_at_unix_ms" (the
 * next UTC midnight), "budget_spent" with "provider", "no_model_answered" with "failures"
 * (provider failure kinds in chain order), "last_run_unreadable" or "not_saved" with "detail".
 * The design's own waits (not due, a draft waiting, the cloud runner's turn, recording) are
 * not listed. When the check cannot run, {"ok":false,"error":{"kind","detail"}}: "bad_input"
 * for an argument that does not parse, "db" for a database error, "internal" if the result
 * cannot be written; detail is one line of at most 300 characters. A bare NULL only on a
 * null handle. */
char *whimbrel_routines_tick(
    StoreHandle *handle, int64_t now_unix_ms, const char *ollama_model, const char *routing_config_json,
    const char *today_events_json, bool gmail_connected, const char *recipient_email, uint8_t gate);

/* whimbrel_routines_tick on a device of an account with the cloud runner (tick_cloud, device role).
 * cloud_templates_json is a JSON array of the template names flagged "Run in the cloud" (NULL or
 * "[]" for none: then it behaves as whimbrel_routines_tick), or an object
 * {"templates": [...], "ready_by": {"daily_brief": "HH:MM", ...}}. A flagged routine is left to the
 * runner until the failover grace (3 hours) past its ready-by time (its scheduled time when it has
 * none), then runs here if no run is dated today.
 * runner_fresh is whimbrel_cloud_runner_fresh's answer; core does not change the device's rule on it
 * today. Same envelope as whimbrel_routines_tick, with its "skipped" list and its error envelope
 * (bad_input for a malformed cloud_templates_json too); NULL only on a NULL handle. */
char *whimbrel_routines_tick_cloud(
    StoreHandle *handle, int64_t now_unix_ms, const char *ollama_model, const char *routing_config_json,
    const char *today_events_json, bool gmail_connected, const char *recipient_email, uint8_t gate,
    const char *cloud_templates_json, bool runner_fresh);

/* whimbrel_meeting_prep_run on a device of an account with the cloud runner. The first seven
 * parameters are whimbrel_meeting_prep_run's. cloud_templates_json takes the same JSON as
 * whimbrel_routines_tick_cloud: with "meeting_prep" flagged, a meeting from a calendar that is not
 * Google's (source "calendar", the only kind the runner pulls) is left to the runner until five minutes
 * before it starts, then prepared here only if no brief synced in for it; a Google Calendar or detected
 * meeting is prepared at lead time as before. NULL, or a policy that
 * does not flag meeting_prep, behaves as whimbrel_meeting_prep_run. Same envelope; NULL on a NULL
 * handle, bad arguments (including a malformed policy) or a database error. */
char *whimbrel_meeting_prep_run_cloud(
    StoreHandle *handle, int64_t now_unix_ms, double lead_minutes, const char *ollama_model,
    const char *routing_config_json, const char *upcoming_meetings_json, uint8_t gate,
    const char *cloud_templates_json);

/* What the "Run in the cloud" toggle needs for a template name: {"eligible": bool, "grant": [row
 * types], "grant_list": "meetings, ... and client settings", "grant_sentence": "Reads your ...",
 * "google_calendar_limit": sentence or ""}. Unknown templates are not eligible. NULL on NULL input. */
char *whimbrel_routines_cloud_info(const char *template_name);

/* Whether the runner's heartbeat text (cloud.runner.lastRun, unix ms) is under the failover grace
 * old at now_unix_ms. False for NULL or unreadable text. */
bool whimbrel_cloud_runner_fresh(const char *heartbeat_value, int64_t now_unix_ms);

/* Prepares a cited brief for each upcoming meeting whose lead window has opened (Meeting
 * Prep). upcoming_meetings_json is a JSON array of QualifyingMeeting. Returns the
 * whimbrel_routines_tick envelope with the routine runs created (empty when the routine is
 * disabled or nothing is due), or NULL on a NULL handle, bad arguments or a database error.
 * gate: 0 off, 1 full, 2 failover (another device is the primary: waits 3 minutes after the lead
 * window opens); anything else is off. */
char *whimbrel_meeting_prep_run(StoreHandle *handle, int64_t now_unix_ms, double lead_minutes, const char *ollama_model, const char *routing_config_json, const char *upcoming_meetings_json, uint8_t gate);

/* The stored brief for "<event id>@<start unix ms>" (a bare event id finds its newest
 * occurrence) as JSON, or NULL when there is none. */
char *whimbrel_meeting_prep_get(StoreHandle *handle, const char *event_id);

/* The newest completed recording before before_unix_ms with the same title and, when both name
 * people, a shared attendee: {"meeting_id":..,"start_unix_ms":..}, or NULL when there is none.
 * attendees_json is a JSON array of strings ("[]" for none). */
char *whimbrel_meeting_last_like(StoreHandle *handle, const char *title, int64_t before_unix_ms, const char *attendees_json);

/* The brief prepared for a recorded meeting (by its calendar event, else by title and start)
 * as JSON, or NULL when there is none. */
char *whimbrel_meeting_prep_for_meeting(StoreHandle *handle, int64_t meeting_id);

/* Away Mode could not attend a meeting: records the to-do and, when the organizer's address is
 * known and is not the user, files the organizer email as a pending approval. request_json is
 * an AwayFollowupRequest, plus an optional "output_language" tag the to-do and email are
 * written in (absent or "" is English); returns {"ok":true,"data":{followup_id,routine_run_id}} or NULL. */
char *whimbrel_away_record_followup(StoreHandle *handle, const char *request_json);

/* Follow-ups not yet done, as a bare JSON array, or NULL on error. */
char *whimbrel_memory_open_followups(StoreHandle *handle);

/* Marks a follow-up done. */
bool whimbrel_memory_complete_followup(StoreHandle *handle, int64_t id, int64_t now_unix_ms);

/* Lists every built-in routine (bare JSON array, not the LB0-5 envelope -- plain convention,
 * see e.g. whimbrel_mcp_list_client_tokens). Custom routines are left out until the screens that
 * show them ship. Returns NULL on a null/invalid handle or a DB error. */
char *whimbrel_routines_list(StoreHandle *handle);

/* FR-RTN-8 final-review fix: the most recent routine runs across every routine, newest
 * first, each with its routine's name joined in (memory::RoutineRunWithName). Bare JSON
 * array, not the LB0-5 envelope -- same convention as whimbrel_routines_list. This is the
 * real persisted-history source for RoutinesInboxView (the scheduler's in-memory
 * recentRuns resets on every app relaunch; this does not). Returns NULL on a
 * null/invalid handle or a DB error. */
char *whimbrel_routines_recent_runs(StoreHandle *handle, uint64_t limit);

char *whimbrel_memory_recent_episodes(StoreHandle *handle, uint64_t limit);

/* Memory blocks for Home. Captures in [start_unix_ms, end_unix_ms) as time, app and window title only
 * (never body text), grouped after a 10 minute gap, at most 4 apps per block and 3 titles per app with
 * the counts of the rest. meetings_json is a JSON array of [start_unix_ms, end_unix_ms] pairs the blocks
 * are cut around, or NULL for none. Returns a JSON array of
 * {"start_unix_ms","end_unix_ms","apps":[{"app_bundle_id","items":[title],"more_items"}],"more_apps"},
 * or NULL on a null/invalid handle, unparseable meetings_json or a DB error. Read-only. */
char *whimbrel_memory_day_blocks(StoreHandle *handle, int64_t start_unix_ms, int64_t end_unix_ms, const char *meetings_json);

/* Capture search with filters. semantic selects nearest-neighbor over FTS5 keyword. app is a bundle id
 * or NULL for any. start_unix_ms and end_unix_ms bound capture time as [start, end); 0 or less means no
 * bound. An app with no bounds searches the last 30 days. With no filter the result equals
 * whimbrel_memory_search_keyword / _semantic. Semantic results may be fewer than limit. Returns a JSON
 * array of CaptureItem, or NULL on a null/invalid handle, a null query or a DB error. */
char *whimbrel_memory_search_captures_filtered(StoreHandle *handle, const char *query, bool semantic, const char *app, int64_t start_unix_ms, int64_t end_unix_ms, size_t limit);

/* Apps with captures in [start_unix_ms, end_unix_ms), most captures first: the search app filter's
 * choices. Returns a JSON array of {"app_bundle_id","captures"}, or NULL on a null/invalid handle or a
 * DB error. */
char *whimbrel_memory_capture_apps(StoreHandle *handle, int64_t start_unix_ms, int64_t end_unix_ms, size_t limit);
char *whimbrel_memory_get_episode(StoreHandle *handle, int64_t id);

/* Shows/hides one episode from the default episode list without deleting anything.
 * Returns false on a null/invalid handle, unknown episode id, or DB error. */
bool whimbrel_memory_set_episode_hidden(StoreHandle *handle, int64_t episode_id, bool hidden, int64_t now_unix_ms);

/* Cross-device hidden-episode marks in the settings-sync field shape
 * ({"episode.hidden.<id>": {"value":"1"|"0","updated_at_unix_ms":N,"is_deleted":false}}),
 * for merging into the settings-sync push map. NULL on a null/invalid handle or DB error.
 * Caller frees with whimbrel_core_free_string. */
char *whimbrel_memory_hidden_episode_sync_fields(StoreHandle *handle);

/* Applies pulled episode.hidden.* settings-sync fields (same shape). Other keys,
 * malformed entries and tombstones are ignored. Returns the number of marks applied,
 * or -1 on a null/invalid handle, malformed JSON, or a DB error. */
int64_t whimbrel_memory_apply_hidden_episode_sync_fields(StoreHandle *handle, const char *fields_json);

/* Permanently deletes the episode's underlying source items and the episode itself.
 * Returns false on a null/invalid handle, unknown episode id, or DB error. */
bool whimbrel_memory_forget_episode_activity(StoreHandle *handle, int64_t episode_id);

/* Resets the episode's existing episode_summarize job back to pending so it's picked
 * up again. Returns true if a matching job row existed and was reset, false on a
 * null/invalid handle, an unknown episode id, or a DB error. */
bool whimbrel_memory_regenerate_episode_summary(StoreHandle *handle, int64_t episode_id, int64_t now_unix_ms);

/* Lists the ids of every hidden episode, regardless of which device captured it --
 * hidden is a local UI preference, not device-scoped state. device_id is accepted for
 * ABI stability but ignored by the core. Returns a JSON array of i64
 * ids, or NULL on a null/invalid handle, malformed device_id, or a DB error. */
char *whimbrel_memory_list_hidden_episodes(StoreHandle *handle, const char *device_id);

char *whimbrel_threads_needing_attention(StoreHandle *handle, uint64_t limit);
char *whimbrel_memory_search_email_threads(StoreHandle *handle, const char *query, size_t limit);
char *whimbrel_memory_get_thread(StoreHandle *handle, int64_t id);

/* Enables/disables a routine by id (a no-op UPDATE if id doesn't match any row --
 * still returns true). Returns false only on a null/invalid handle or DB error. */
bool whimbrel_routines_set_enabled(StoreHandle *handle, int64_t id, bool enabled);

/* Updates a routine's HH:MM schedule by id (a no-op UPDATE if id doesn't match any
 * row -- still returns true; schedule_hhmm is stored as-is, not format-validated --
 * routines::is_due simply treats an unparseable schedule as never due). Returns
 * false only on a null/invalid handle or DB error. */
bool whimbrel_routines_set_schedule(StoreHandle *handle, int64_t id, const char *schedule_hhmm);

/* Sets which model chain a routine's runs use: "default" (the preferred provider and
 * its fallbacks), "cheapest" (the light chain), or "<provider>/<model>" pinned first.
 * Returns false on a null/invalid handle, a value outside those shapes, or a DB error. */
bool whimbrel_routines_set_model_pref(StoreHandle *handle, int64_t id, const char *model_pref);

/* Custom routines (docs/superpowers/specs/2026-11-29-custom-routines-design.md). Creates (id 0) or
 * edits (id of a live custom routine) one from input_json, a CustomRoutineInput:
 * {"name","instructions","cadence":{"kind":"daily"|"weekdays","days":[1..7]|"weekly","day":1..7|
 * "after_meeting"},"schedule_hhmm","sources":[...]?,"window"?,"notify"?,"propose_gmail_draft"?,
 * "enabled"?}. Returns {"ok":true,"data":{"id":N}} or {"ok":false,"error":{"kind":code}}, code one of
 * limit_reached, name_empty, name_too_long, instructions_empty, instructions_too_long, bad_time,
 * bad_days, no_sources, not_found, db, bad_input. NULL on a null handle or null input_json. Free the
 * result with whimbrel_core_free_string. */
char *whimbrel_routine_custom_save(StoreHandle *handle, int64_t id, const char *input_json);

/* Deletes a custom routine; its past results stay. Same envelope as whimbrel_routine_custom_save
 * ("not_found" for a built-in or unknown id). NULL on a null handle. */
char *whimbrel_routine_custom_delete(StoreHandle *handle, int64_t id);

/* Runs one routine (built-in or custom) once, now, on this device: no schedule, once-a-day,
 * switch or primary-device check; the spend cap, budgets, client exclusions and Limited Use apply.
 * Arguments as whimbrel_routines_tick without gate. Returns
 * {"ok":true,"data":{"outcome":"ran"|"recording"|"not_runnable"|"not_found","runs":[...],
 * "skipped":[...]}}: when "ran" made no runs, "skipped" holds the reason, as in
 * whimbrel_routines_tick. {"ok":false,"error":{"kind","detail"}} for bad arguments or a DB error;
 * NULL only on a null handle. */
char *whimbrel_routine_run_now(StoreHandle *handle, int64_t id, int64_t now_unix_ms,
                               const char *ollama_model, const char *routing_config_json,
                               const char *today_events_json, bool gmail_connected,
                               const char *recipient_email);

/* FR-RTN-5..7 (Phase B approval gate): every routine run currently sitting in
 * PendingApproval, newest first, each with its routine's name joined in. Bare JSON
 * array, not the LB0-5 envelope -- same convention as whimbrel_routines_list/
 * whimbrel_routines_recent_runs. Returns NULL on a null/invalid handle or a DB error. */
char *whimbrel_routines_pending_approvals(StoreHandle *handle);

/* Called by Swift after it has actually executed a pending write action (or the
 * execution genuinely failed) -- success distinguishes which, output_summary/
 * output_json are the real outcome text this write action produced (e.g. "Added to
 * your calendar." / {"event_id":"..."}). Returns false on a null/invalid handle,
 * null output_summary/output_json, or DB error. */
bool whimbrel_routines_finalize_run(StoreHandle *handle, int64_t run_id, bool success, const char *output_summary, const char *output_json);

/* A user's deliberate "no" on a pending write action -- discards the draft, no
 * execution ever attempted. Returns false on a null/invalid handle or DB error. */
bool whimbrel_routines_reject_run(StoreHandle *handle, int64_t run_id);

/* Atomically claims one pending run's draft write-action payload for execution -- the
 * call to use before actually performing the write, NOT
 * whimbrel_routines_pending_action_json (a non-claiming read). Returns the payload JSON
 * to the single caller that wins the claim and NULL to every other concurrent caller
 * for the same run, so the same write action can never be executed twice (for
 * send_email, a real duplicate email). Also NULL on a null/invalid handle, an unknown
 * run, or a run no longer pending. Hand a claimed run back with
 * whimbrel_routines_release_claimed_run on a retryable failure. */
char *whimbrel_routines_claim_pending_action(StoreHandle *handle, int64_t run_id);

/* Returns a claimed run to pending_approval after a retryable failure (no valid token,
 * insufficient OAuth scope, Node.js missing, connector spawn failure) -- nothing
 * reached Google, so the draft stays intact and approvable again. Returns false on a
 * null/invalid handle or DB error. */
bool whimbrel_routines_release_claimed_run(StoreHandle *handle, int64_t run_id);

/* Reads back one pending run's draft write-action payload (the JSON Swift actually
 * executes against Calendar/Gmail) so the approvals UI can show it, WITHOUT claiming
 * it -- anything about to really execute the action must use
 * whimbrel_routines_claim_pending_action instead. Returns NULL if the handle is
 * null/invalid, the run doesn't exist, or it has no pending action (already
 * finalized/rejected). */
char *whimbrel_routines_pending_action_json(StoreHandle *handle, int64_t run_id);

/* Toggles whether a routine's write-step drafts are auto-approved (skipping the
 * approvals inbox) rather than always requiring an explicit user approval. Returns
 * false on a null/invalid handle or DB error. */
bool whimbrel_routines_set_auto_approve(StoreHandle *handle, int64_t id, bool auto_approve);

/* FR-MTG-5: generates a meeting summary (TL;DR, decisions, action items, open
 * questions) by blending notes with a transcript, through the same governance pipeline
 * as whimbrel_llm_answer/whimbrel_llm_daily_digest (routing_config_json, spend-cap
 * check, provider chain, usage logging — see whimbrel_llm_answer's doc comment for
 * the routing_config_json shape). On success, also writes the summary onto the
 * meeting row identified by meeting_id.
 *
 * Returns a discriminated JSON envelope (LB0-5) — see whimbrel_llm_answer's doc
 * comment for the exact shape ({"ok":true,"data":{"tldr": ..., "decisions": [...],
 * "action_items": [...], "open_questions": [...]}} here). A spend_cap rejection can
 * happen either before the first provider is tried or mid-operation on a later chunk
 * of a multi-chunk summary — both surface identically. On any failure the meeting
 * row's summary fields are left untouched, but any transcript/notes already recorded
 * are unaffected. Returns a bare NULL only on a null/invalid handle or notes/transcript/
 * model arguments; slides (OCR text of slides shown in the meeting, capped and passed to
 * the model after the notes) and custom_instructions may be NULL or malformed UTF-8, which
 * is treated as an empty string rather than a failure. */
char *whimbrel_llm_summarize_meeting(
    StoreHandle *handle, int64_t meeting_id, const char *notes, const char *transcript,
    const char *slides, const char *model, const char *routing_config_json,
    const char *custom_instructions);

/* "Re-summarize with Whimbrel": whimbrel_llm_summarize_meeting with the chain cut to the one
 * provider routing_config_json prefers, so no local or other model answers instead. On
 * success data has no "fallback" and the meeting's stored notice is cleared. A failure is
 * {"ok":false,"error":{"kind":"provider_failure"|"budget_spent",...,"fallback_reason":R}}
 * with R one of not_signed_in, no_device_key, local_only, budget, timeout, network,
 * unauthorized, credit_exhausted, rate_limited, model_unavailable, unavailable,
 * not_configured (plus "http_status" when the call had one); the meeting row is untouched. */
char *whimbrel_llm_summarize_meeting_preferred(
    StoreHandle *handle, int64_t meeting_id, const char *notes, const char *transcript,
    const char *slides, const char *model, const char *routing_config_json,
    const char *custom_instructions);

/* The two summary calls above with a "want sources" choice (the finished note's source marks).
 * want_sources false: the same call as the one without the suffix, request for request. true: the
 * model is also asked, for each decision, open question and action item, which line of
 * `transcript` supports it, and once the summary is stored this device's line sources for the
 * meeting are replaced as a set (see whimbrel_meeting_note_sources). A reference is kept only if
 * it points at a real line of `transcript`, which must be the "[HH:mm:ss] Speaker: text" text
 * the shell already passes; the model's own quote is never stored. An action item's owner and
 * due are stored with it. The returned envelope is the same either way, and the summary's own
 * string lists are unchanged. Sources are local: never synced. Same arguments and NULL cases as
 * the call each extends. */
char *whimbrel_llm_summarize_meeting_sourced(
    StoreHandle *handle, int64_t meeting_id, const char *notes, const char *transcript,
    const char *slides, const char *model, const char *routing_config_json,
    const char *custom_instructions, bool want_sources);
char *whimbrel_llm_summarize_meeting_preferred_sourced(
    StoreHandle *handle, int64_t meeting_id, const char *notes, const char *transcript,
    const char *slides, const char *model, const char *routing_config_json,
    const char *custom_instructions, bool want_sources);

/* 1 when a summary of the meeting would be refused right now: it names a client excluded from
 * hosted models and no on-device model is available, so whimbrel_llm_summarize_meeting sends
 * nothing. Takes that call's model and routing_config_json. 0 otherwise, and on a null handle
 * or unreadable arguments. Reads only. */
int32_t whimbrel_meeting_summary_refused_for_exclusion(StoreHandle *handle, int64_t meeting_id,
                                                       const char *model, const char *routing_config_json);

/* The notice for a meeting whose summary was meant for Whimbrel AI but written by another
 * provider: {"ok":true,"data":null}, or data {"preferred","used","model","reason",
 * "http_status"?} (reason codes as above). null again once another provider's summary
 * replaces it. whimbrel_llm_summarize_meeting's data carries the same object as "fallback"
 * when that call fell back. Returns NULL only on a null handle. */
char *whimbrel_meeting_summary_fallback(StoreHandle *handle, int64_t meeting_id);

/* FR-CHAT-2 governance: today's spend-so-far, using the same UTC-midnight day boundary
 * as check_spend_cap. Returns a JSON-encoded {"user_cents": <n>, "global_cents": <n>},
 * or NULL on a null handle. user_id may be NULL (Whimbrel's typical single-device case —
 * the "anonymous" identity); global_cents always reflects total spend across all
 * identities regardless of user_id. A query for a future Settings UI to display current
 * usage against configured caps; not currently called from Swift. */
char *whimbrel_llm_spend_today(StoreHandle *handle, const char *user_id);

/* On-device transcription via whisper.cpp (FR-MTG-4). `wav_path` must already be a
 * 16kHz PCM WAV (mono or stereo) — this does not resample; convert captured audio
 * first (see apps/macos's AudioConversion.swift). `model_path` is a GGML whisper model
 * file (e.g. ggml-tiny.en.bin), loaded fresh on every call (no cross-call caching).
 * Returns a JSON array of {"start_cs", "end_cs", "text"} (timestamps in centiseconds),
 * or NULL on a null/invalid path, a missing/bad model, or a non-16kHz WAV. */
char *whimbrel_transcribe_wav(const char *model_path, const char *wav_path);
/* whimbrel_transcribe_wav in `language` (a whisper code; NULL detects). Returns
 * {"segments":[...],"language":"es"|null}, or NULL as whimbrel_transcribe_wav does. */
char *whimbrel_transcribe_wav_lang(const char *model_path, const char *wav_path, const char *language);
/* whimbrel_transcribe_wav_lang on a model already loaded by whimbrel_live_transcriber_new,
 * so one meeting loads the model once. The handle's own language is neither used nor
 * changed. NULL on a NULL handle or path, or as whimbrel_transcribe_wav does. */
char *whimbrel_transcriber_transcribe_wav_lang(LiveTranscriberHandle *handle, const char *wav_path, const char *language);

/* A recording decoded once to 16 kHz mono f32 and shared read-only by whisper and diarization.
 * whimbrel_audio_load reads a 16 kHz WAV or a 16-bit linear PCM CAF (what the Mac records), so
 * no temp WAV copy is needed. NULL on a bad path, another format or another rate. Free it with
 * whimbrel_audio_free (NULL is a no-op). Safe to use from two threads at once. */
typedef struct AudioHandle AudioHandle;
AudioHandle *whimbrel_audio_load(const char *path);
void whimbrel_audio_free(AudioHandle *handle);
/* whimbrel_transcriber_transcribe_wav_lang on audio already decoded by whimbrel_audio_load. */
char *whimbrel_transcriber_transcribe_audio_lang(LiveTranscriberHandle *handle, const AudioHandle *audio, const char *language);

/* whimbrel_diarize_wav and whimbrel_label_speakers exist only when core/ffi is built
 * with the `diarize` cargo feature (default on; off for iOS/Android).
 *
 * Runs speaker diarization on a WAV file alone (no transcript needed — can run
 * concurrently with whimbrel_transcribe_wav on the same file). expected_speaker_count
 * > 0 forces clustering to produce exactly that many speakers; pass 0 or negative for
 * threshold-based auto-clustering. Returns a JSON array of SpeakerSegment, or NULL on
 * any failure. */
char *whimbrel_diarize_wav(const char *segmentation_model_path, const char *embedding_model_path, const char *wav_path, int32_t expected_speaker_count);

/* Merges transcript segments with speaker segments (from the two calls above) into one
 * labeled list. Returns a JSON array of LabeledSegment, or NULL on malformed input. */
char *whimbrel_label_speakers(const char *transcript_segments_json, const char *speaker_segments_json);

/* Diarization (diarize feature only, like whimbrel_diarize_wav) with one voice per speaker:
 * {"segments":[SpeakerSegment],"voices":[{"speaker_id","embedding":[f32],"speech_cs"}]},
 * or NULL on any failure. */
char *whimbrel_diarize_wav_voices(const char *segmentation_model_path, const char *embedding_model_path, const char *wav_path, int32_t expected_speaker_count);

/* whimbrel_diarize_wav_voices on audio already decoded by whimbrel_audio_load (diarize feature only). */
char *whimbrel_diarize_audio_voices(const char *segmentation_model_path, const char *embedding_model_path, const AudioHandle *audio, int32_t expected_speaker_count);

/* Write-time transcript post-processing (core/transcribe::postprocess). Both inputs
 * are JSON arrays of {"speaker_label","start_cs","text"}: the mic channel (labeled
 * "Me") and the system-audio channel (labeled "Speaker N"/"Others"; pass "[]" for a
 * mic-only session). Drops bleed-through mic lines, interleaves chronologically, merges
 * adjacent same-speaker lines. Pure, no I/O. Returns {"lines":[...],"mic_lines_kept":N},
 * or NULL on malformed input. */
char *whimbrel_transcript_postprocess(const char *mic_lines_json, const char *system_lines_json);

/* FR-MTG-2: which meeting service a browser address-bar value is on (exact host).
 * Returns "googleMeet", "teams" or "zoom", or NULL when it isn't a meeting URL.
 * Free with whimbrel_core_free_string. */
char *whimbrel_meeting_url_provider(const char *address);

/* FR-MTG-5: one poll of the meeting end rules (api::meetings::end_rule) with the
 * default thresholds. signals_json matches EndSignals, state_json matches EndState
 * ("{}" to start). Returns {"reason": "app_quit"|"capture_released"|"browser_tab_gone"|
 * "scheduled_end_hard_ceiling"|"max_duration"|"silence"|null, "state": {...}}, or NULL
 * on malformed JSON. Free with whimbrel_core_free_string. */
char *whimbrel_meeting_end_evaluate(const char *signals_json, const char *state_json);

/* Parses a flat "[HH:mm:ss] Speaker: text"-per-line transcript into display turns
 * (consecutive same-speaker lines within 2 s merge). Returns a JSON array of
 * {"speaker","timestamp","text"}; "[]" when nothing parses (caller renders the raw
 * text). NULL only on a null/non-UTF-8 pointer. */
char *whimbrel_transcript_parse_turns(const char *raw);

/* Records a meeting (FR-MTG-1/2) — a qualifying calendar event or a heuristically
 * detected one. meeting_json matches memory::NewMeeting: {"device_id", "start_unix_ms",
 * "end_unix_ms" (nullable), "title", "attendees" (string array), "trigger"
 * ("calendar"|"detected"), "audio_path" (nullable), "status"
 * ("scheduled"|"recording"|"completed"|"cancelled")}. Returns JSON {"id": <n>} on
 * success, or NULL on a null/invalid handle, malformed JSON, or a DB error. */
char *whimbrel_memory_insert_meeting(StoreHandle *handle, const char *meeting_json);

/* Inserts a batch of transcript segments for one meeting. segments_json is a JSON array
 * of {"start_cs": int, "speaker_label": string, "text": string} and optionally "end_cs": int (the
 * line's end on the same clock, kept on this device only, never synced). Returns true on
 * success, false on a null/invalid handle, malformed JSON, or a DB error. */
bool whimbrel_memory_insert_transcript_segments(StoreHandle *handle, int64_t meeting_id, const char *segments_json);

/* Calendar events starting in [from_unix_ms, until_unix_ms), soonest first, at most limit.
 * Returns a JSON array of {external_id, source, title, start_unix_ms, attendees}, or NULL
 * on a null/invalid handle or a DB error. Caller frees with whimbrel_core_free_string. */
char *whimbrel_memory_upcoming_calendar_events(StoreHandle *handle, int64_t from_unix_ms, int64_t until_unix_ms, uint64_t limit);

/* Upserts calendar-event items, keyed on (kind='calendar_event', source, external_id) so
 * re-polling the same event updates its existing row instead of duplicating it.
 * items_json is a JSON array of {"device_id", "source", "external_id", "ts_unix_ms",
 * "title", "actors" (string array)}. Returns true on success, false on a null/invalid
 * handle, malformed JSON, or a DB error. */
bool whimbrel_memory_upsert_calendar_event_items(StoreHandle *handle, const char *items_json);

/* Reads the persisted Google Calendar sync token for one account. Returns the token as
 * a C string, or NULL if there is none (never synced yet, or cleared after expiry) or
 * on any error. Caller frees with whimbrel_core_free_string. */
char *whimbrel_memory_get_calendar_sync_token(StoreHandle *handle, const char *account_email);

/* Persists a new sync token for one account. Returns whether the write succeeded. */
bool whimbrel_memory_set_calendar_sync_token(StoreHandle *handle, const char *account_email, const char *token);

/* Discards a stale sync token for one account. Returns whether the write succeeded. */
bool whimbrel_memory_clear_calendar_sync_token(StoreHandle *handle, const char *account_email);

/* Deletes items rows for cancelled Google Calendar events. external_ids_json is a JSON
 * array of strings. Returns the count actually deleted, or -1 if handle/external_ids_json
 * is null or the JSON fails to parse. */
int64_t whimbrel_memory_delete_calendar_event_items(StoreHandle *handle, const char *external_ids_json);

/* Reads the persisted Gmail historyId for one account. Returns the id as a C string,
 * or NULL if there is none (never synced yet, or cleared after expiry) or on any
 * error. Caller frees with whimbrel_core_free_string. */
char *whimbrel_memory_get_gmail_history_id(StoreHandle *handle, const char *account_email);

/* Persists a new historyId for one account. Returns whether the write succeeded. */
bool whimbrel_memory_set_gmail_history_id(StoreHandle *handle, const char *account_email, const char *history_id);

/* Discards a stale historyId for one account. Returns whether the write succeeded. */
bool whimbrel_memory_clear_gmail_history_id(StoreHandle *handle, const char *account_email);

/* Upserts email items. items_json is a JSON array of {"device_id", "external_id",
 * "ts_unix_ms", "from", "to", "subject", "body_text", "gmail_thread_id"}. Returns true
 * on success, false on a null/invalid handle, malformed JSON, or a DB error. */
bool whimbrel_memory_upsert_email_items(StoreHandle *handle, const char *items_json);

/* Deletes items rows for permanently-deleted Gmail messages. external_ids_json is a
 * JSON array of strings. Returns the count actually deleted, or -1 if
 * handle/external_ids_json is null or the JSON fails to parse. */
int64_t whimbrel_memory_delete_email_items(StoreHandle *handle, const char *external_ids_json);

/* Updates a meeting's status only. status is one of
 * scheduled/recording/completed/cancelled. Returns true on success, false on a
 * null/invalid handle, unknown status string, or DB error. */
bool whimbrel_memory_update_meeting_status(StoreHandle *handle, int64_t id, const char *status);

/* Sets a meeting's title (synced). Returns whether the meeting existed and was updated. */
bool whimbrel_memory_set_meeting_title(StoreHandle *handle, int64_t id, const char *title);

/* Limited Use: states which calendar a calendar-triggered meeting came from, "google" or
 * "other" (device-local). Core records it itself when the meeting is created; call this only
 * when the shell knows the event's account. A calendar meeting of unknown source is treated
 * as Google Calendar text. Returns whether the meeting existed and the name was valid. */
bool whimbrel_memory_set_meeting_calendar_source(StoreHandle *handle, int64_t id, const char *source);

/* Re-roots stored meeting audio/transcript paths that start with old_prefix onto
 * new_prefix, after the shell moved its data folder. Local only (no sync entry).
 * Returns the number of meetings changed, or -1 on a null handle, invalid string or
 * DB error. */
int64_t whimbrel_memory_replace_meeting_path_prefix(StoreHandle *handle, const char *old_prefix, const char *new_prefix);

/* Sets one meeting's estimated_speaker_count (the heuristic speaker-count hint).
 * Returns whether the update succeeded (false on a null/invalid handle). */
bool whimbrel_memory_set_meeting_estimated_speaker_count(StoreHandle *handle, int64_t id, int64_t count);

/* Records an Away Mode outcome (snake_case AwayOutcome string, e.g. "waiting_room") on one
 * meeting. at_unix_ms is stored only for "removed". Returns whether the update succeeded
 * (false on a null handle, unknown outcome, or DB error). */
bool whimbrel_memory_set_meeting_away_outcome(StoreHandle *handle, int64_t meeting_id, const char *outcome, int64_t at_unix_ms);

/* Permanently deletes one meeting's database row (file cleanup is the caller's job).
 * Returns true if a row existed and was deleted, false on a null/invalid handle,
 * unknown id, or DB error. */
bool whimbrel_memory_delete_meeting(StoreHandle *handle, int64_t id);

/* "Clean up duplicate meetings": deletes the copy drop after moving what only it holds
 * (its transcript, slides, action items) to keep. False when nothing changed. */
bool whimbrel_memory_fold_duplicate_meeting(StoreHandle *handle, int64_t keep, int64_t drop);

/* Meeting snapshots (slide images). insert takes JSON {meeting_id,captured_unix_ms,file_path,width,height,ocr_text}
 * and returns the new id, or -1 on failure/missing meeting. replace takes JSON {file_path,width,height,ocr_text}.
 * delete returns the removed row's file path (free with whimbrel_core_free_string) or NULL. list returns a JSON
 * array. info returns {"dir":string|null,"keep":bool} or NULL if the meeting is missing. */
int64_t whimbrel_memory_insert_meeting_snapshot(StoreHandle *handle, const char *json);
bool whimbrel_memory_replace_meeting_snapshot(StoreHandle *handle, int64_t id, const char *json);
char *whimbrel_memory_delete_meeting_snapshot(StoreHandle *handle, int64_t id);
char *whimbrel_memory_list_meeting_snapshots(StoreHandle *handle, int64_t meeting_id);
bool whimbrel_memory_set_meeting_snapshots_dir(StoreHandle *handle, int64_t meeting_id, const char *dir);
bool whimbrel_memory_set_keep_snapshots(StoreHandle *handle, int64_t meeting_id, bool keep);
/* Sets a meeting's "Keep media" flag and queues it for sync. Returns whether a row changed. */
bool whimbrel_memory_set_keep_media(StoreHandle *handle, int64_t meeting_id, bool keep);
/* The language a meeting was transcribed in (a whisper code, device-local): set (NULL
 * clears; false on error) and get (NULL when unknown). */
bool whimbrel_memory_set_meeting_spoken_language(StoreHandle *handle, int64_t meeting_id, const char *language);
char *whimbrel_memory_meeting_spoken_language(StoreHandle *handle, int64_t meeting_id);
char *whimbrel_memory_meeting_snapshots_info(StoreHandle *handle, int64_t meeting_id);

/* FR-CHAT-6: creates a new conversation with a placeholder title truncated from
 * first_query. Returns JSON {"id": <int>} on success, or NULL on a null/invalid handle,
 * malformed first_query, or a DB error. Caller frees with whimbrel_core_free_string. */
char *whimbrel_conversations_create(StoreHandle *handle, const char *first_query);

/* Appends one exchange to an existing conversation, bumping its updated_at_unix_ms.
 * citations_json is stored as-is; model (nullable) is the model that answered.
 * Returns true on success. */
bool whimbrel_conversations_append_exchange(
    StoreHandle *handle, int64_t conversation_id, const char *query, const char *answer, const char *citations_json,
    const char *model);

/* Returns a JSON array of {"id", "title", "starred", "updated_at_unix_ms"}, starred
 * first then most-recently-updated. NULL on a null/invalid handle or a DB error. Caller
 * frees with whimbrel_core_free_string. */
char *whimbrel_conversations_list(StoreHandle *handle);

/* Full conversation including all exchanges, oldest first. NULL if the id doesn't
 * exist, on a null/invalid handle, or a DB error. Caller frees with
 * whimbrel_core_free_string. */
char *whimbrel_conversations_get(StoreHandle *handle, int64_t conversation_id);

/* Manual rename -- always wins over any in-flight background title-generation call.
 * Returns true on success. */
bool whimbrel_conversations_rename(StoreHandle *handle, int64_t conversation_id, const char *new_title);

/* The background title-generation call's write path -- a no-op if the conversation was
 * already manually renamed. Returns true if the DB call succeeded (regardless of
 * whether it actually updated anything). */
bool whimbrel_conversations_set_title_if_placeholder(StoreHandle *handle, int64_t conversation_id, const char *generated_title);

bool whimbrel_conversations_set_starred(StoreHandle *handle, int64_t conversation_id, bool starred);

/* Permanently deletes one conversation and its exchanges. Returns true if a row existed
 * and was deleted. */
bool whimbrel_conversations_delete(StoreHandle *handle, int64_t conversation_id);

/* What a conversation's Ask answers from. scope_json is {"kind":"everything"},
 * {"kind":"topic","id":N} or {"kind":"meeting","id":N}. Returns true on success, false on a
 * null/invalid handle, null or malformed scope_json, or a DB error. */
bool whimbrel_conversation_set_scope(StoreHandle *handle, int64_t conversation_id, const char *scope_json);

/* A conversation's scope as JSON ({"kind":"everything"} for a new or unknown conversation).
 * NULL on a null/invalid handle or a DB error. Caller frees with whimbrel_core_free_string. */
char *whimbrel_conversation_scope(StoreHandle *handle, int64_t conversation_id);

/* whimbrel_conversations_create for a Find conversation: made with the filters it was asked under
 * (filter_json in whimbrel_conversation_set_find_filter's shape; a person is never kept) in the same
 * write. Same JSON as whimbrel_conversations_create. NULL on a null/invalid handle, a null or
 * malformed argument, or a DB error. Caller frees with whimbrel_core_free_string. */
char *whimbrel_conversations_create_with_find_filter(StoreHandle *handle, const char *first_query, const char *filter_json);

/* Keeps the Find filters an everything conversation was asked under. filter_json is
 * {"start_unix_ms":N,"end_unix_ms":N,"app_bundle_id":"...","people_left_out":bool}, any field
 * optional; a person is never kept. An empty filter clears them. Returns false on a null/invalid
 * handle, null or malformed JSON, a missing conversation, one scoped to a topic or meeting, or a
 * DB error. */
bool whimbrel_conversation_set_find_filter(StoreHandle *handle, int64_t conversation_id, const char *filter_json);

/* The Find filters an everything conversation was asked under, in
 * whimbrel_conversation_set_find_filter's shape. NULL when there are none (or the conversation is
 * scoped to a topic or meeting), on a null/invalid handle or a DB error. Caller frees with
 * whimbrel_core_free_string. */
char *whimbrel_conversation_find_filter(StoreHandle *handle, int64_t conversation_id);

/* The scope a conversation's next question is asked with, in whimbrel_conversation_scope's
 * JSON shape: a topic followed through merges to the topic it became, and a topic or meeting
 * that no longer exists reads as {"kind":"everything"}. The stored scope is unchanged. NULL on
 * a null/invalid handle or a DB error (never a wider scope). Caller frees with
 * whimbrel_core_free_string. */
char *whimbrel_conversation_resolved_scope(StoreHandle *handle, int64_t conversation_id);

/* Links a conversation to a topic, or clears the link when topic_id is negative. by_user
 * records that the user chose it (auto-attach never overrides that, removal included).
 * Returns true on success. */
bool whimbrel_conversation_set_topic(StoreHandle *handle, int64_t conversation_id, int64_t topic_id, bool by_user);

/* A conversation's topic link as JSON {"topic": {"topic_id","key","name"} | null,
 * "set_by_user": bool}. NULL on a null/invalid handle or a DB error. Caller frees with
 * whimbrel_core_free_string. */
char *whimbrel_conversation_topic(StoreHandle *handle, int64_t conversation_id);

/* Attaches a conversation to the topic most of its cited items belong to, unless the user
 * already chose. Returns the linked TopicRef JSON {"topic_id","key","name"}, or the JSON text
 * null when none. NULL on a null/invalid handle, an unknown conversation, or a DB error.
 * An exchange's cited items are its saved sources ({"n","kind","id"}) when it has them, else its
 * citations_json. Caller frees with whimbrel_core_free_string. */
char *whimbrel_conversation_auto_topic(StoreHandle *handle, int64_t conversation_id);

/* Whether a saved Ask exchange touches an excluded client's material, so its generated title
 * must never go to a hosted model. scope_json is {"kind":"everything"}, {"kind":"topic","id":N}
 * or {"kind":"meeting","id":N}; cited_json is [{"n","kind","id"}] (the exchange's saved
 * sources). Checks the question, the answer, the scope and each cited row now. Fails closed:
 * true on a null/invalid handle, a null or malformed argument, or anything it cannot read.
 * False only when no client is excluded or nothing in the exchange touches one. */
bool whimbrel_conversation_exchange_touches_excluded_client(StoreHandle *handle, const char *scope_json, const char *query, const char *answer, const char *cited_json);

/* The ids of a conversation's exchanges answered on this computer from an excluded client's
 * material: a JSON array of integers, oldest first. NULL on a null/invalid handle or a DB
 * error. Caller frees with whimbrel_core_free_string. */
char *whimbrel_conversation_local_only_exchanges(StoreHandle *handle, int64_t conversation_id);

/* The live topics a conversation's stored citations belong to, each once in first-cited order:
 * a JSON array of TopicRef {"topic_id","key","name"}. Reads saved sources and legacy
 * citations_json alike. NULL on a null/invalid handle, an unknown conversation, or a DB error.
 * Caller frees with whimbrel_core_free_string. */
char *whimbrel_conversation_cited_topics(StoreHandle *handle, int64_t conversation_id);

/* Conversations linked to a topic: a JSON array of {"id","title","starred",
 * "updated_at_unix_ms"}. NULL on a null/invalid handle or a DB error. Caller frees with
 * whimbrel_core_free_string. */
char *whimbrel_topic_conversations(StoreHandle *handle, int64_t topic_id);

/* Every conversation as a Conversations list row, starred first and then most recently updated:
 * a JSON array of {"id","title","starred","updated_at_unix_ms","topic","latest_answer_line"}.
 * "topic" is a TopicRef {"topic_id","key","name"} or null (none, or gone); "latest_answer_line"
 * is the first line of the latest answer, or null before any answer. NULL on a null/invalid
 * handle or a DB error. Caller frees with whimbrel_core_free_string. */
char *whimbrel_conversation_rows(StoreHandle *handle);

/* FR-CHAT-6: generates a short title for a conversation's first exchange, in the
 * background. Same spend-cap-check + provider-chain shape as whimbrel_llm_daily_digest.
 * Returns {"ok":true,"data":{"title": "..."}} on success, a provider_failure/spend_cap
 * envelope on failure -- caller should treat any non-ok envelope as "leave the
 * placeholder," never retry. Caller frees with whimbrel_core_free_string. */
char *whimbrel_llm_generate_conversation_title(
    StoreHandle *handle, const char *model, const char *query, const char *answer, const char *routing_config_json);

/* Peer-sourced meeting rows that duplicate an already-applied logical meeting —
 * cleanup for meetings duplicated by the pre-fix sync bug. own_device_id must be this
 * device's own sync device id, so the scan excludes this device's own meetings (which
 * cannot self-duplicate). Returns a JSON array of DuplicateMeetingGroup, or NULL on a
 * null/invalid handle, a null own_device_id, or a DB error. Caller frees with
 * whimbrel_core_free_string. */
char *whimbrel_memory_find_duplicate_meeting_groups(StoreHandle *handle, const char *own_device_id);

/* This device's own meetings with no recorded audio at all (excludes meetings still
 * status='recording' -- their audio_path legitimately hasn't been stamped yet -- and
 * meetings synced from other devices, which never have local audio). Returns a JSON
 * array of MeetingWithoutAudioSummary {id, title, start_unix_ms}, or NULL on a
 * null/invalid handle, a null/invalid own_device_id, or a DB error. Caller frees with
 * whimbrel_core_free_string. */
char *whimbrel_memory_find_meetings_without_audio(StoreHandle *handle, const char *own_device_id);

/* docs/adr/0001 slice 2: tells the store which sync device id is this device's own, so
 * meeting/transcript writes enqueue outbox rows for rows this device authored. Call once
 * after whimbrel_memory_open, before any meeting mutation; until then nothing is enqueued.
 * Returns false on a null/invalid handle or a NULL or empty device_id. */
bool whimbrel_memory_set_device_id(StoreHandle *handle, const char *device_id);

/**
 * Sets how long this connection waits for another connection's write lock before a statement
 * fails with "database is locked" (`ms`, 0 to 600000). A connection starts with 5 s. The Mac
 * app raises it on its screen, slow and background connections. Returns `false` on a null
 * handle or an out-of-range value.
 */
bool whimbrel_memory_set_busy_timeout(StoreHandle *handle, uint64_t ms);

/* Marks a meeting completed with its actual end time and (if captured) the audio file
 * path. audio_path may be NULL. Returns true on success, false on a null/invalid handle
 * or DB error. */
bool whimbrel_memory_complete_meeting(StoreHandle *handle, int64_t id, int64_t end_unix_ms, const char *audio_path);

/* FR-MTG-5: records the transcript file path and captured notes for a completed
 * meeting, independent of whether summary generation subsequently succeeds. `notes`
 * may be NULL (no notes were taken). Returns true on success, false on a null/invalid
 * handle, a null transcript_path, or a DB error. */
bool whimbrel_memory_set_meeting_transcript(
    StoreHandle *handle, int64_t id, const char *transcript_path, const char *notes);

/* Most recent meetings, newest first. Returns a JSON array of Meeting, or NULL on a
 * null/invalid handle. */
char *whimbrel_memory_recent_meetings(StoreHandle *handle, size_t limit);

/* whimbrel_memory_recent_meetings for display: copies of one call collapse into one
 * entry with an "also_recorded" array of {id, device_id, title}. NULL on failure. */
char *whimbrel_meetings_recent_grouped(StoreHandle *handle, size_t limit);

/* Number of meetings after grouping copies, over every meeting (no list cap).
 * Returns -1 on a null handle or DB error. */
int64_t whimbrel_meetings_grouped_count(StoreHandle *handle);

/* Captures per device in [start_unix_ms, end_unix_ms), busiest first. Returns a JSON
 * array of {"device_id", "captures", "last_ts_unix_ms"}, or NULL on a null handle or a
 * DB error. */
char *whimbrel_memory_capture_activity_by_device(
    StoreHandle *handle, int64_t start_unix_ms, int64_t end_unix_ms);

/* Fetches one meeting by id. Returns JSON Meeting on success, or NULL on a
 * null/invalid handle, a missing meeting, or a DB error. */
char *whimbrel_memory_get_meeting(StoreHandle *handle, int64_t id);

/* Fetches one meeting's editable-overlay draft. Returns JSON MeetingNoteDraft, or NULL
 * if no draft exists yet, or on a null/invalid handle or a DB error. */
char *whimbrel_memory_get_meeting_note_draft(StoreHandle *handle, int64_t meeting_id);

/* Autosaves the During-state live personal-notes field. Returns true on success. */
bool whimbrel_memory_save_meeting_personal_notes(
    StoreHandle *handle, int64_t meeting_id, const char *notes, int64_t now_unix_ms);

/* Writes structured overrides for Summary/Decisions/Open-questions. overrides_json is
 * {"summary_edited": string|null, "decisions_edited": string[]|null,
 * "open_questions_edited": string[]|null} -- a null/absent field leaves that column
 * untouched. Returns true on success. */
bool whimbrel_memory_save_meeting_note_overrides(
    StoreHandle *handle, int64_t meeting_id, const char *overrides_json, int64_t now_unix_ms);

/* "Replace editable draft" -- discards structured overrides, keeps personal notes.
 * Returns true on success. */
bool whimbrel_memory_reset_meeting_note_draft(StoreHandle *handle, int64_t meeting_id, int64_t now_unix_ms);

/* Marks a generation as seen for the regeneration-conflict prompt. Returns true on
 * success. */
bool whimbrel_memory_mark_meeting_regeneration_seen(
    StoreHandle *handle, int64_t meeting_id, int64_t regenerated_unix_ms);

/* Lists a meeting's action items, ordered. Returns a bare JSON array of
 * MeetingActionItem, or NULL on a null/invalid handle or a DB error. */
char *whimbrel_memory_list_meeting_action_items(StoreHandle *handle, int64_t meeting_id);

/* Seeds generated action items. texts_json is a JSON string array. Idempotent -- a
 * no-op if any rows already exist for this meeting. Returns true on success. */
bool whimbrel_memory_seed_meeting_action_items(
    StoreHandle *handle, int64_t meeting_id, const char *texts_json, int64_t now_unix_ms);

/* Adds a user-authored action item. Returns JSON {"id": <n>} on success, or NULL on a
 * null/invalid handle or a DB error. */
char *whimbrel_memory_insert_meeting_action_item(
    StoreHandle *handle, int64_t meeting_id, const char *text, int64_t order_index, int64_t now_unix_ms);

/* Edits an action item's text. Returns true on success. */
bool whimbrel_memory_update_meeting_action_item_text(
    StoreHandle *handle, int64_t id, const char *text, int64_t now_unix_ms);

/* Toggles an action item's completion. Returns true on success. */
bool whimbrel_memory_set_meeting_action_item_completed(
    StoreHandle *handle, int64_t id, bool completed, int64_t now_unix_ms);

/* Deletes an action item. Returns true on success. */
bool whimbrel_memory_delete_meeting_action_item(StoreHandle *handle, int64_t id);

/* Applies a new display order. ordered_ids_json is a JSON array of ids in their new
 * order. Returns true on success. */
bool whimbrel_memory_reorder_meeting_action_items(
    StoreHandle *handle, int64_t meeting_id, const char *ordered_ids_json, int64_t now_unix_ms);

/* "Replace editable draft" for action items -- drops stale generated items, keeps
 * user-added ones, appends fresh generated items. texts_json is a JSON string array.
 * Returns true on success. */
bool whimbrel_memory_replace_meeting_action_items_from_generated(
    StoreHandle *handle, int64_t meeting_id, const char *texts_json, int64_t now_unix_ms);

/* Fetches one capture item by id, fresh from the store, for a detail window. Returns a
 * JSON-encoded CaptureItem, or NULL on a null/invalid handle, a missing item, or a DB
 * error. */
char *whimbrel_memory_get_capture_item(StoreHandle *handle, int64_t id);
/* One transcript segment by id (a citation), JSON MeetingTranscriptSegment, or NULL when missing. */
char *whimbrel_memory_get_transcript_segment(StoreHandle *handle, int64_t id);

/* M4.2: display cards for an answer's citations. refs_json is a JSON array of
 * ContextItemRef ({"kind":"capture"|"transcript"|"routine_run"|"episode"|"thread"|
 * "snapshot","id":N}). Returns a JSON array of cards in input order (a ref whose row is
 * missing becomes a card with found:false, never dropped). Returns NULL on a null handle,
 * null refs_json, or malformed JSON. */
char *whimbrel_citations_resolve(StoreHandle *handle, const char *refs_json);

/* A page of a meeting's transcript, ordered by start_cs — the source of truth for
 * transcript display on any device, since transcript_segment rows sync independently
 * of the meeting row's own transcript_path (a local file path that never transfers
 * between devices). Returns JSON {"segments": [MeetingTranscriptSegment...], "total":
 * <n>}, or NULL on a null/invalid handle or a DB error. A segment is {"id","meeting_id",
 * "meeting_title","start_cs","end_cs"?,"speaker_label","text"}: end_cs is the line's end
 * on the clock of start_cs, present only for a line stored with one (new recordings), and
 * id is the segment_id of whimbrel_meeting_note_sources. */
char *whimbrel_memory_get_transcript_segments_page(
    StoreHandle *handle, int64_t meeting_id, size_t offset, size_t limit);

/* Per-data-class retention sweep plus file cleanup (FR-MEM-4; core/api::retention).
 * capture_item_days/meeting_days/conversation_days are the window in days per data
 * class, or -1 (any negative value) to keep that class forever. now_unix_ms is the
 * caller's job to compute. After deleting the rows, every deleted meeting's audio
 * (both mic/system siblings) and transcript files inside recordings_dir or media_dir
 * (NULL: none) are removed best-effort. Returns JSON {"capture_items_deleted": <n>, "meetings_deleted":
 * <n>, "conversations_deleted": <n>, "deleted_meeting_files": [{"audio_path":
 * <string-or-null>, "transcript_path": <string-or-null>}, ...]}, or NULL on a null
 * handle/path or a DB error. */
char *whimbrel_retention_apply(
    StoreHandle *handle, int64_t capture_item_days, int64_t meeting_days, int64_t conversation_days,
    int64_t now_unix_ms, const char *recordings_dir, const char *media_dir);

/* Finds recording files (.caf, .wav, .m4a) in recordings_dir and, when media_audio_dir
 * is non-NULL, in that folder too (the media folder's Audio), that no meeting.audio_path
 * claims, directly or via the mic/system sibling rule. Only system-audio-* and
 * mic-audio-* names are ever orphans; dotfiles are skipped; files modified in the last
 * 7 days are kept; a folder that can't be read is skipped. excluded_paths_json is a JSON array of full paths to
 * leave alone (files a live recording is writing right now). Returns JSON
 * {"orphaned": [<full path>, ...], "total_bytes": <n>} (an unreadable directory yields
 * an empty scan), or NULL on a null handle/path, malformed JSON, or a DB error. Deletes
 * nothing. */
char *whimbrel_retention_scan_orphans(StoreHandle *handle, const char *recordings_dir,
                                      const char *media_audio_dir /* nullable */, const char *excluded_paths_json);

/* Storage retention media plan. policy_json: {"compress_after_days","delete_audio_after_days",
 * "shrink_images_after_days"} (null or missing = off). media_root may be NULL (no moves).
 * busy_ids_json: JSON array of meeting ids to skip. Returns MediaPlan JSON
 * {"work":[{"meeting_id","steps":["move_audio"|"move_snapshots"|"compress"|"delete_audio"|
 * "shrink_images"],"audio_paths","shrink_snapshot_ids"}],"disconnected_meetings",
 * "usage":{"audio_full_bytes","audio_compressed_bytes","image_bytes"}}, or NULL on error. */
char *whimbrel_media_plan(StoreHandle *handle, const char *policy_json, int64_t now_unix_ms,
                          const char *media_root /* nullable */, const char *busy_ids_json);

/* Permanently deletes the files in paths_json (a JSON array of full paths, normally the
 * "orphaned" array from whimbrel_retention_scan_orphans). Returns how many were actually
 * removed, or -1 on a null pointer/malformed JSON. */
int32_t whimbrel_retention_delete_orphans(const char *paths_json);

/* Best-effort deletion of one meeting's on-disk files after its row is gone: the audio's
 * mic/system siblings and the transcript, only Whimbrel-named files inside recordings_dir or
 * media_dir (NULL: none), never through a symlink. audio_path, transcript_path and media_dir
 * may be NULL. A missing file is never an error. */
void whimbrel_retention_delete_meeting_files(const char *audio_path, const char *transcript_path, const char *snapshots_dir, const char *recordings_dir, const char *media_dir);

/* Meeting continue (meeting parts). JSON out, NULL on a null handle or error (free with
 * whimbrel_core_free_string); unit-returning writes return bool. */

/* {"part_index":N} for the part just added. continue_key may be NULL. */
char *whimbrel_meeting_begin_part(StoreHandle *handle, int64_t meeting_id, int64_t start_unix_ms, const char *continue_key);

/* {"id":N} or {"id":null} when no completed meeting with that key ended in the window. */
char *whimbrel_meeting_find_continuable(StoreHandle *handle, const char *continue_key, int64_t now_unix_ms);

/* Same, with the caller's window in ms. */
char *whimbrel_meeting_find_continuable_within(StoreHandle *handle, const char *continue_key, int64_t now_unix_ms, int64_t window_ms);

bool whimbrel_meeting_reopen(StoreHandle *handle, int64_t id);
bool whimbrel_meeting_undo_reopen(StoreHandle *handle, int64_t meeting_id, int64_t part_index);

bool whimbrel_meeting_complete_part(StoreHandle *handle, int64_t meeting_id, int64_t part_index, int64_t end_unix_ms, const char *audio_path);

/* Writes only meeting.notes; NULL clears them. */
bool whimbrel_meeting_set_notes(StoreHandle *handle, int64_t meeting_id, const char *notes);

bool whimbrel_meeting_set_part_transcript(StoreHandle *handle, int64_t meeting_id, int64_t part_index, const char *transcript_path);

/* JSON array of {part_index,start_unix_ms,end_unix_ms,audio_path,transcript_path,transcribed}. */
char *whimbrel_meeting_parts(StoreHandle *handle, int64_t meeting_id);

/* Mark this moment (live meeting). Markers are device-local: never synced, deleted with their
 * meeting, trimmed with it, moved with it on a split or merge. at_cs is centiseconds from the start
 * of the recording on the meeting-absolute clock (paused time included), the clock live alerts and
 * transcript seek use. A marker is {"id","meeting_id","at_cs","label","created_unix_ms"} with label
 * a string (trimmed, at most 200 characters) or null. Free returned strings with
 * whimbrel_core_free_string. */

/* Adds a marker; label may be NULL (blank also stores null). Returns the stored marker object, or
 * NULL on a null handle, a negative at_cs or a meeting that does not exist. */
char *whimbrel_meeting_marker_add(StoreHandle *handle, int64_t meeting_id, int64_t at_cs, const char *label, int64_t created_unix_ms);

/* The meeting's markers as a JSON array ordered by at_cs then id ([] for none), or NULL on a null
 * handle or a DB error. */
char *whimbrel_meeting_marker_list(StoreHandle *handle, int64_t meeting_id);

/* true when a marker was removed; false for no such marker, a null handle or an error. */
bool whimbrel_meeting_marker_delete(StoreHandle *handle, int64_t id);

/* Sets a marker's label (NULL or blank clears it). true when the marker exists. */
bool whimbrel_meeting_marker_set_label(StoreHandle *handle, int64_t id, const char *label);

/* segments_json: [{"start_cs","speaker_label","text"}] with part-relative start_cs, each
 * optionally with "end_cs" (the line's end on the same part-relative clock, kept on this device
 * only, never synced). Returns {"inserted":N}. */
char *whimbrel_meeting_replace_part_segments(StoreHandle *handle, int64_t meeting_id, int64_t part_index, const char *segments_json);

/* The meeting's current decisions, open questions and action items with the sources that still
 * hold on this device: {"decisions":[{"text","source"?}],"open_questions":[{"text","source"?}],
 * "action_items":[{"item_id"|null,"text","owner"?,"due"?,"source"?}]}, where source is
 * {"segment_id","start_cs","speaker_label","text"} (segment_id is the id in
 * whimbrel_memory_get_transcript_segments_page; text is the line's own stored words). A source
 * shows only for a line exactly equal to the one it was stored for, so an edited line, or a
 * summary regenerated on another device, has none, and only while the transcript line is still
 * in the meeting. Lines are the edited ones when edited, else the generated ones. Action items
 * come from the meeting's action item rows once seeded (item_id is the row id; owner, due and
 * source attach by the item's exact text; a person's own item gets none), else from the generated
 * strings with item_id null. Absent keys mean none. NULL on a null handle, an error or a missing
 * meeting. Local: never synced, exported and deleted with the meeting. */
char *whimbrel_meeting_note_sources(StoreHandle *handle, int64_t meeting_id);

/* The whole-meeting transcript as plain text (not JSON). */
char *whimbrel_meeting_transcript_text(StoreHandle *handle, int64_t meeting_id);

/* {"new_meeting_id":N,"moved_snapshot_paths":[...]}. */
char *whimbrel_meeting_split(StoreHandle *handle, int64_t meeting_id, int64_t from_part_index);

/* Trim: keeps the first keep_ms (transcript clock) of a meeting this device recorded.
 * {"ok":true,"data":{"removed_parts":[N],"spanning_part":[part_index,keep_ms]|null,
 * "removed_snapshot_paths":[...]}}; anything at or after the cut goes. "data":null when
 * nothing changed (recording, another device's or this device's id unknown, keep not
 * shorter), {"ok":false,"error":{"kind":"store"}} on a database error. */
char *whimbrel_trim_meeting(StoreHandle *handle, int64_t meeting_id, int64_t keep_ms);

/* Whether the meeting was trimmed: it can't be continued or merged into, so hide those.
 * False on a null handle or a database error. */
bool whimbrel_meeting_is_trimmed(StoreHandle *handle, int64_t meeting_id);

/* The meeting's length in ms on the transcript clock (the trim sheet's default and bound).
 * 0 for a missing meeting, -1 on a null handle or a database error. */
int64_t whimbrel_meeting_length_ms(StoreHandle *handle, int64_t meeting_id);

/* "Keep together": moves from's snapshot rows and continue key to into. JSON array of the
 * moved file paths, oldest first. */
char *whimbrel_meeting_absorb_split(StoreHandle *handle, int64_t into, int64_t from);

/* "Merge with previous meeting": the earlier meeting meeting_id can merge into, or 0. */
int64_t whimbrel_meeting_previous_mergeable(StoreHandle *handle, int64_t meeting_id, const char *device_id);

/* "Merge with previous meeting", after the slides moved: from's parts join into and from is
 * deleted (its audio files stay). False when nothing changed. */
bool whimbrel_meeting_merge_into_previous(StoreHandle *handle, int64_t into, int64_t from);

/* moves_json: [[old_path,new_path],...]. False, with nothing changed, when any old path
 * matches no snapshot row of this meeting. */
bool whimbrel_meeting_set_snapshot_paths(StoreHandle *handle, int64_t meeting_id, const char *moves_json, const char *snapshots_dir);

/* moves_json: [[old_path,new_path],...]. Rewrites meeting.audio_path and every
 * meeting_part.audio_path of the meeting that equals an old path. Local only. Returns
 * false, changing nothing, if any old path matches no stored path. */
bool whimbrel_meeting_set_audio_paths(StoreHandle *handle, int64_t meeting_id, const char *moves_json);

/* After a path rewrite: true only once the commit is on stable storage (FULL WAL
 * checkpoint, F_FULLFSYNC). False: the rows may be rewritten but not durable, so the
 * caller deletes nothing, neither the originals nor the new files. */
bool whimbrel_store_checkpoint(StoreHandle *handle);

/* Deletes the meeting row; returns DeletedMeetingFiles JSON (every part's audio_paths and
 * transcript_paths, snapshots_dir only when no other meeting still has snapshots in it).
 * NULL if there was no such meeting. */
char *whimbrel_meeting_delete_returning_files(StoreHandle *handle, int64_t id);

/* The user's "Forget meeting": as whimbrel_meeting_delete_returning_files (same JSON, NULL if
 * there was no such meeting), and also queues a tombstone so every other device deletes it. */
char *whimbrel_meeting_forget(StoreHandle *handle, int64_t id);

/* Best-effort deletion of the files in a DeletedMeetingFiles JSON (all parts + snapshot folder).
 * Removes only files inside recordings_dir or media_dir (NULL: none), never through a symlink. */
void whimbrel_retention_delete_all_meeting_files(const char *files_json, const char *recordings_dir, const char *media_dir);

/* Generates a fresh device keypair (FR: device enrollment). Returns a JSON
 * object {"public_key_base64": ..., "secret_key_base64": ...}, or NULL if
 * internal serialization somehow fails. Caller frees with
 * whimbrel_core_free_string. Persist secret_key_base64 in secure storage
 * (e.g. the Keychain); send public_key_base64 to the server as the
 * device's devicePublicKey. */
char *whimbrel_sync_generate_device_keypair(void);

/* Re-derives a device's public key from its persisted secret key bytes.
 * Returns a JSON object {"public_key_base64": ...}, or NULL on a null,
 * malformed-base64, or wrong-length secret_key_base64. */
char *whimbrel_sync_device_public_key(const char *secret_key_base64);

/* Comparison code for a base64 device public key, e.g. "K7 · 4Q · 92 · 9K · 3M" (50 bits
 * of SHA-256, Crockford base32, grouped 2·2·2·2·2). Plain C string, free with
 * whimbrel_core_free_string. NULL on null, malformed, or non-32-byte input. */
char *whimbrel_device_comparison_code(const char *public_key_b64);

/* Generates a fresh group key. Returns a JSON object {"group_key_base64":
 * ...}, or NULL if internal serialization somehow fails. Caller frees with
 * whimbrel_core_free_string. */
char *whimbrel_sync_generate_group_key(void);

/* Wraps group_key_base64 so only the device holding
 * recipient_public_key_base64's matching secret key can recover it.
 * sender_secret_key_base64 is the calling (approving) device's own
 * persisted secret key. Returns a JSON object
 * {"wrapped_group_key_base64": ...} (a single base64 blob, nonce ||
 * ciphertext, matching the wire shape the server's wrappedGroupKey field
 * carries end to end), or NULL on any null/malformed input or a low-order
 * recipient public key. Caller frees with whimbrel_core_free_string. */
char *whimbrel_sync_wrap_group_key(
    const char *sender_secret_key_base64, const char *recipient_public_key_base64, const char *group_key_base64);

/* Recovers the group key from a wrapped blob produced by
 * whimbrel_sync_wrap_group_key. recipient_secret_key_base64 is the
 * calling (pending) device's own persisted secret key.
 * sender_public_key_base64 must come from an already-trusted source, never
 * from a field inside the wrapped blob itself. Returns a JSON object
 * {"group_key_base64": ...}, or NULL on any null/malformed/too-short input
 * or an unwrap failure (wrong recipient, wrong claimed sender, tampered
 * ciphertext, or a low-order sender public key — indistinguishable by
 * design). Caller frees with whimbrel_core_free_string. */
char *whimbrel_sync_unwrap_group_key(
    const char *recipient_secret_key_base64, const char *sender_public_key_base64, const char *wrapped_group_key_base64);

/* Encrypts plaintext_base64 (already-serialized payload bytes) under the
 * group key. aad (additional authenticated data, e.g.
 * "account_id||device_id||sequence_number") is authenticated but not
 * encrypted, and must be supplied unchanged to whimbrel_sync_decrypt_payload
 * for this same ciphertext. Returns a JSON object {"ciphertext_base64":
 * ...}, or NULL on any null/malformed-base64 input. Caller frees with
 * whimbrel_core_free_string. */
char *whimbrel_sync_encrypt_payload(const char *group_key_base64, const char *plaintext_base64, const char *aad);

/* Decrypts a blob produced by whimbrel_sync_encrypt_payload. aad must
 * exactly match what was passed to whimbrel_sync_encrypt_payload for
 * this blob. Returns a JSON object {"plaintext_base64": ...}, or NULL on
 * any null/malformed input or a decrypt failure (too-short input, unknown
 * format version, wrong group key, wrong aad, or tampered ciphertext —
 * indistinguishable by design). Caller frees with
 * whimbrel_core_free_string. */
char *whimbrel_sync_decrypt_payload(const char *group_key_base64, const char *ciphertext_base64, const char *aad);

/* One settings-sync iteration (core/api::sync_ops::coordinators, M3.0 Task 12).
 * local_json: {"fields": {"<field_key>": {"value": "...", "updated_at_unix_ms": N}},
 *   "api_keys": [{"field_key": "apiKey.<provider>", "sync_enabled": bool, "key": string-or-null,
 *     "key_updated_at_unix_ms": N, "toggle_updated_at_unix_ms": N}],
 *   "hidden_episode_marks": {"<field_key>": {"value", "updated_at_unix_ms", "is_deleted"}}}
 * The core plans the push (the API-key tombstone timestamp rule lives there), runs the
 * round trip, and returns {"pushed_count": N, "pulled": {<field map>}} where pulled is
 * the delta to hand to whimbrel_sync_settings_apply_plan. Blocking network call: never
 * run it on the UI thread or under the store handle. Returns NULL on any null/malformed
 * input or a sync failure. Caller frees a non-null result with whimbrel_core_free_string. */
char *whimbrel_sync_settings_iteration(const char *turso_url, const char *turso_token, const char *group_key_base64, const char *local_json);

/* Pure. Filters a pulled delta down to what the shell should apply: only fields
 * strictly newer than local_timestamps_json ({"<field_key>": unix_ms}, read AFTER the
 * round trip so an edit made during the network wait wins; missing = 0), API-key
 * fields only while this device's toggle in api_key_sync_enabled_json
 * ({"apiKey.<provider>": bool}) is on (neither saved nor deleted otherwise), and
 * episode.hidden.* marks split out for whimbrel_memory_apply_hidden_episode_sync_fields.
 * Returns {"fields": [{"field_key", "value", "updated_at_unix_ms", "is_deleted"}, ...]
 * sorted by field_key, "hidden_episode_marks": {<field map>}}; after applying a field the
 * shell sets that field's local timestamp to updated_at_unix_ms (not "now"), and leaves
 * it alone for a field it could not apply so it is re-pulled next time. NULL on
 * null/malformed input. */
char *whimbrel_sync_settings_apply_plan(const char *pulled_json, const char *local_timestamps_json, const char *api_key_sync_enabled_json);

bool whimbrel_sync_content(StoreHandle *handle, const char *turso_url, const char *turso_token, const char *group_key_base64, const char *device_id);

/* After a fresh start: push cursor to 0 (every local row goes up again) and the skin re-push
 * flag. false on a null handle or a failed write. */
bool whimbrel_sync_reset_push_cursor(StoreHandle *handle);

/* Start fresh with this library, first step: push cursor to 0, the scan offers every author's
 * rows, and the topic, topic page and routine backfills run again. false on a null handle or a
 * failed write. */
bool whimbrel_backup_begin_start_fresh(StoreHandle *handle);

/* Start fresh with this library: the server makes a new, empty sync database, signs every other
 * computer out and keeps the old one 30 days. request_json: base_url, id_token, device_public_key
 * and request_id (made once per attempt, reused on a retry). Result {"ok":true,"turso_token":..,
 * "turso_database_url":..} or the server's code. The token is a secret: never log it. */
char *whimbrel_backup_start_fresh(const char *request_json);

/* Start fresh, second step: queues every row this computer made (briefs, alerts, people,
 * speakers, runs, spend, tombstones) for the new sync copy. The number queued, or -1 on a null
 * handle or a failed write. */
int64_t whimbrel_backup_republish_own_rows(StoreHandle *handle);

/* Start fresh, last step: the re-push is done, the scan goes back to this computer's own rows. */
bool whimbrel_backup_end_start_fresh(StoreHandle *handle);

/* After a sync round: ends a Start fresh re-push once everything has gone up. true when it ended
 * or none was running; false while more is to send. */
bool whimbrel_backup_end_start_fresh_if_pushed(StoreHandle *handle);

/* A computer that joins a new sync copy made by another computer's Start fresh: every peer is
 * pulled again from the start. Deletes nothing. */
bool whimbrel_sync_reset_pull_cursors(StoreHandle *handle);

/* Skins Task 16. Queues the user skin skin_id as the folder skins_root now holds it (a missing
 * folder sends a deletion), after a save, rename, delete, undo or import. Nothing for a built-in
 * or before the handle has a device id. false on a null handle, malformed arguments or a failure. */
bool whimbrel_skin_sync_enqueue(StoreHandle *handle, const char *skins_root, const char *skin_id);

/* Queues every skin in skins_root again, under the version already known for each. Call when
 * whimbrel_skin_sync_reconcile answers push_all. false as whimbrel_skin_sync_enqueue. */
bool whimbrel_skin_sync_enqueue_all(StoreHandle *handle, const char *skins_root);

/* After each content sync round: writes the skins pulled from other devices into skins_root,
 * then takes the first-run and re-push flags. Envelope data is
 * {"changed": [id], "deleted": [id], "push_all": bool, "error": string|null}; a failed
 * reconcile still takes the flags, with empty lists and its message in error. NULL on a null handle or malformed
 * arguments. Caller frees with whimbrel_core_free_string. */
char *whimbrel_skin_sync_reconcile(StoreHandle *handle, const char *skins_root);

/* An image (base64) at most 1600 px on its long side, same format; one that fits is unchanged.
 * Envelope data is the image as base64; an undecodable image is provider_failure. NULL on
 * malformed arguments. Caller frees with whimbrel_core_free_string. */
char *whimbrel_skin_downscale(const char *image_base64);

/* Pull-only content sync (the iPhone in M4.0): applies peer rows like
 * whimbrel_sync_content but never pushes or drains the outbox. capture_window_days > 0
 * skips screen-capture items older than that many days (meetings, transcripts and all
 * other row types are always pulled); <= 0 pulls everything. Errors are reported via
 * whimbrel_sync_content_last_error. */
bool whimbrel_sync_content_pull_only(StoreHandle *handle, const char *turso_url, const char *turso_token, const char *group_key_base64, const char *device_id, int32_t capture_window_days);

/* Why the most recent whimbrel_sync_content or whimbrel_sync_content_pull_only failed,
 * and in which phase; NULL if it succeeded or has not run. Caller frees with
 * whimbrel_core_free_string. */
char *whimbrel_sync_content_last_error(void);
/* Whether the last content sync left rows on the relay, so another round should follow soon. */
bool whimbrel_sync_content_more_to_pull(void);
/* The last pull round's per-peer stats as a JSON array: hashed peer tags, cursors and
 * row counts only. Since #572 each entry also has gap_opened, gap_fetched, gap_lo and
 * gap_hi (null once that peer's older history is in). Caller frees with
 * whimbrel_core_free_string. */
char *whimbrel_sync_content_last_pull_stats(void);
/* Whether older history is still loading (#572): the phone pulls each peer's backlog
 * newest first, and this stays true until every peer's older rows are in. Read from the
 * store, so it is right after a relaunch. False on a NULL handle. */
bool whimbrel_sync_content_older_history_loading(StoreHandle *handle);

/* JSON array of DeletedMeetingFiles: meetings other devices forgot that content sync deleted
 * here since the last call ("[]" if none). Call after every round, failed or not, and delete each
 * with whimbrel_retention_delete_all_meeting_files. Caller frees with whimbrel_core_free_string. */
char *whimbrel_sync_take_forgotten_meeting_files(void);

/* {"pending": N, "oldest_unix_ms": T|null}: outbox operations not yet sent and when the oldest was
 * made, for "N changes waiting since ...". NULL on a null handle or store error. Caller frees with
 * whimbrel_core_free_string. */
char *whimbrel_sync_outbox_backlog(StoreHandle *handle);

/* How far the one-time kind_tag backfill has got, 0 to 99, for "Indexing history: N%". -1 when nothing
 * should show: it has not run, it finished, nothing to count, a NULL handle or a store error. Read from
 * the store, so it is right after a relaunch. */
int32_t whimbrel_sync_kind_backfill_percent(StoreHandle *handle);

typedef struct McpHostHandle McpHostHandle;

/* Opens a new MCP host registry. Never fails. Caller closes with
 * whimbrel_mcp_close. */
McpHostHandle *whimbrel_mcp_open(void);

/* Closes an MCP host registry. Any connectors still open on it have their
 * child processes killed. */
void whimbrel_mcp_close(McpHostHandle *handle);

/* Spawns command with the given args/env and performs the MCP initialize
 * handshake. args_json is a JSON array of strings; env_json is a JSON
 * array of [key, value] two-element string arrays. Returns a non-negative
 * connector id on success, or -1 on any failure. */
int64_t whimbrel_mcp_connect(McpHostHandle *handle, const char *command, const char *args_json, const char *env_json);

/* Lists the tools the connector at connector_id exposes. Returns a JSON
 * array of {"name": ..., "description": ...}, or NULL on any failure.
 * Caller frees with whimbrel_core_free_string. */
char *whimbrel_mcp_list_tools(McpHostHandle *handle, int64_t connector_id);

/* Calls tool_name on the connector at connector_id with arguments_json (a
 * JSON object string). Returns the tool's raw text result as a JSON
 * string, {"error": "<message>"} when the tool call itself or the
 * protocol fails, or NULL on any other failure (invalid handle, unknown
 * connector, malformed arguments). Caller frees with
 * whimbrel_core_free_string. */
char *whimbrel_mcp_call_tool(McpHostHandle *handle, int64_t connector_id, const char *tool_name, const char *arguments_json);

/* Disconnects the connector at connector_id, killing its child process.
 * Returns true on success, false on any failure. */
bool whimbrel_mcp_disconnect(McpHostHandle *handle, int64_t connector_id);

/* Generates a new named, scoped MCP client token. scopes_json is a JSON array
 * of strings (e.g. ["memory","meetings"]). Returns JSON {"id":N,"token":"kmcp_N.<secret>"}
 * on success — the token string is the ONLY time the plaintext secret is ever
 * exposed; store it nowhere, show it to the user once. NULL on any failure,
 * including a blank name, an unknown scope, or no scope that opens anything.
 * write_confirmed must be true when scopes include "write": the user confirmed
 * the Write dialog. */
char *whimbrel_mcp_generate_client_token(StoreHandle *handle, const char *name, const char *scopes_json, bool write_confirmed);

/* Lists all MCP client tokens (metadata only — id/name/scopes/timestamps,
 * never the secret or its hash/salt). Returns a JSON array, NULL on failure. */
char *whimbrel_mcp_list_client_tokens(StoreHandle *handle);

/* The cloud apps approved through the MCP relay and not revoked, newest first: a JSON array of
 * {id, name, scopes, created_at_unix_ms, approved_at_unix_ms} (no redirect URIs, no secret). Revoke one with
 * whimbrel_mcp_revoke_client_token_with_items. NULL on a null handle or a DB error. */
char *whimbrel_mcp_list_remote_clients(StoreHandle *handle);

/* Revokes one MCP client token by id. Returns whether the update succeeded. */
bool whimbrel_mcp_revoke_client_token(StoreHandle *handle, int64_t id);

/* Bridge phase 2, for Settings (phase 3 builds the UI on these). A client's
 * sources as a JSON array of {label, count, last_write_unix_ms, cursor, blocked}
 * (no item text). NULL on a null handle or a DB error. Caller frees with
 * whimbrel_core_free_string. */
char *whimbrel_mcp_client_sources(StoreHandle *handle, int64_t token_id);

/* Deletes everything a client added to one source and clears its cursor; with
 * block, new items from it are refused (without, a block set earlier is lifted).
 * Returns how many items were deleted, -1 on a null handle, a null label or a
 * DB error. */
int64_t whimbrel_mcp_delete_client_source(StoreHandle *handle, int64_t token_id, const char *label, bool block);

/* Stops (blocked true) or starts again accepting new items from one of a
 * client's sources. False on a null handle, a null label or a DB error. */
bool whimbrel_mcp_set_client_source_blocked(StoreHandle *handle, int64_t token_id, const char *label, bool blocked);

/* Revokes a client and, with delete_items, deletes everything it added, in one
 * transaction (all or nothing, so a failed call can be made again). Returns how
 * many items were deleted (0 when not asked), -1 on a null handle or a DB
 * error. */
int64_t whimbrel_mcp_revoke_client_token_with_items(StoreHandle *handle, int64_t id, bool delete_items);

/* What is left of each limit for a client at now_unix_ms, as JSON
 * {hourly_left_fifths, daily_left, stored, paused_until_unix_ms}. NULL on a
 * null handle or a DB error. Caller frees with whimbrel_core_free_string. */
char *whimbrel_mcp_client_limit_state(StoreHandle *handle, int64_t token_id, int64_t now_unix_ms);

/* Streaming inference (docs/adr/0001, docs/adr/0002). Deliberately takes NO StoreHandle —
 * this runs on its own process-lifetime Tokio runtime, entirely separate from any
 * StoreHandle/accessQueue, so a slow/stalled provider can never delay unrelated store
 * work. Adapters: Ollama (NDJSON) and Google Gemini (SSE, #83).
 *
 * whimbrel_inference_start returns immediately with {"run_id":"..."} and begins streaming
 * in the background. provider is "ollama" (or NULL) or "google"; api_key is required for
 * "google" and ignored for Ollama. Returns NULL on invalid prompt/model, an unknown
 * provider, or a hosted provider with no key (never silently substitutes a provider).
 * base_url_override may be NULL (Ollama: http://localhost:11434, Gemini: Google's API
 * host) — non-NULL is a test-only override. */
char *whimbrel_inference_start(const char *prompt, const char *model, const char *provider, const char *api_key, const char *base_url_override);

/* Drains every event buffered for run_id since the last poll, as a JSON array of
 * InferenceEvent (possibly "[]" if nothing new arrived yet). NULL only if run_id is
 * unknown (never started, or already released). Caller frees with
 * whimbrel_core_free_string. Call on a timer/Task from the Swift side, never from
 * CoreMemoryStore.accessQueue. */
char *whimbrel_inference_poll(const char *run_id);

/* Requests cancellation of run_id. Returns true if the run was known (the terminal
 * Cancelled event still arrives asynchronously via whimbrel_inference_poll — this does
 * not block waiting for it); false for an unknown/already-released run_id. */
bool whimbrel_inference_cancel(const char *run_id);

/* Frees the registry entry for run_id. Call exactly once per run, after observing its
 * terminal event via whimbrel_inference_poll (or after giving up on it). Safe to call
 * more than once or with an unknown run_id (a no-op). */
void whimbrel_inference_release(const char *run_id);

/* ---- Model download (core/api::models, M3.0 Task 3) ----
 * Downloads the three model files transcription and diarization need (whisper
 * ggml-tiny.en.bin, the pyannote segmentation model unpacked from its .tar.bz2, the
 * wespeaker embedding model) on the registry's own thread, never behind StoreHandle.
 *
 * whimbrel_models_download_start takes {"whisper_model_path","segmentation_model_path",
 * "embedding_model_path"} (already-present files are skipped) and returns
 * {"job_id":"..."} immediately, or NULL on a null pointer/malformed JSON. */
char *whimbrel_models_download_start(const char *destinations_json);
/* Starts downloading the semantic-search embedding model into its own folder under
 * models_dir (the store's models directory). Returns {"job_id":...}, polled with
 * whimbrel_models_download_poll; NULL on a NULL path. */
char *whimbrel_embedding_download_start(const char *models_dir);
/* Imports transcript files (paths_json, a string array) as meetings. Returns
 * {"meeting_ids":[...],"notes":n,"skipped":n,"failed":[...]}; NULL on bad input. */
char *whimbrel_import_files(StoreHandle *handle, const char *device_id, const char *paths_json, int64_t now_unix_ms);
/* Imports a folder of Markdown as searchable items. Same result as whimbrel_import_files. */
char *whimbrel_import_markdown_folder(StoreHandle *handle, const char *device_id, const char *folder, int64_t now_unix_ms);
/* Starts downloading large-v3-turbo to destination. Returns {"job_id":...}, polled with
 * whimbrel_models_download_poll; NULL on a NULL path. */
char *whimbrel_turbo_download_start(const char *destination);
/* Starts downloading the local model to destination. Returns {"job_id":...}, polled with
 * whimbrel_models_download_poll; NULL on a NULL path. */
char *whimbrel_local_model_download_start(const char *destination);
/* Adds the local model to every chain. NULL paths remove it and stop the helper. */
void whimbrel_local_model_configure(const char *server, const char *model);
/* Starts the local model helper and waits for it. Blocks; false when it can't start. */
bool whimbrel_local_model_ensure_running(void);
/* Stops the local model helper. The next model call starts it again. */
void whimbrel_local_model_stop(void);
/* Picks the engines for this machine. Takes and returns JSON (transcribe::engine::Inputs and
 * Choice); NULL on bad input. */
char *whimbrel_choose_engine(const char *inputs_json);
/* large-v3-turbo's estimated realtime speed from a timed run of a small model. */
double whimbrel_estimated_turbo_speed(double small_model_speed, bool small_model_is_base);
/* The folder the current embedding model lives in under models_dir; NULL on a NULL path. */
char *whimbrel_embedding_model_dir(const char *models_dir);

/* Latest progress for job_id: {"fraction": 0..1, "status": "...", "done": bool,
 * "cancelled": bool, "error": string-or-null}. NULL if job_id is unknown (never
 * started, or already released). Poll from a timer/Task, never from the store queue. */
char *whimbrel_models_download_poll(const char *job_id);

/* Requests cancellation. true if the job was known; "cancelled" arrives through
 * whimbrel_models_download_poll once the download thread notices. */
bool whimbrel_models_download_cancel(const char *job_id);

/* Frees the registry entry. Safe to call twice or with an unknown job_id. */
void whimbrel_models_download_release(const char *job_id);
/* ---- Update check (core/api::update, M3.0 Task 4) ----
 * Decodes a version manifest and compares it against current_version. Returns JSON
 * {"manifest": {"version", "url", "sha256", "commit", "tag", "published_at",
 * "release_notes_url"}, "newer": bool} (optional fields null when absent), or NULL on a
 * null pointer or a manifest missing version/url. A malformed current_version yields
 * "newer": false, never a phantom update. */
char *whimbrel_update_check_manifest(const char *manifest_json, const char *current_version);

/* true if the file at path hashes (SHA-256, streamed) to expected_sha256,
 * case-insensitively. A NULL expected_sha256 is the legacy no-hash manifest and passes.
 * A NULL path or an unreadable file is a mismatch. */
bool whimbrel_update_verify_sha256(const char *path, const char *expected_sha256);

/* ---- Recording gate (memory::background_gate) ----
 * Background work (embeddings, summaries, topics, profile suggestions, routines other
 * than Meeting Prep) must not start while a meeting records. Process-wide; no handle. */

/* true marks a meeting as recording and holds that for 10 minutes: call it again about
 * every 2 minutes to renew. false clears it (stop, failure, cancel). A flag nobody renews
 * lapses by itself and a new process starts clear. Core's batch entry points (jobs,
 * segmentation, summaries, topics, profile suggestions, routine ticks) do nothing while set. */
void whimbrel_set_recording_active(bool active);

/* Whether a recording lease is held right now. */
bool whimbrel_is_recording_active(void);

/* One rule for a shell loop: false while recording, and false unless on_ac and
 * idle_seconds >= 60. exempt = true (Meeting Prep only) always allows. For work without an
 * AC/idle gate pass on_ac = true and a large idle_seconds to ask only about recording. */
bool whimbrel_background_work_allowed(bool on_ac, double idle_seconds, bool exempt);

/* ---- Hosted model defaults (core/api::model_defaults, 2026-11-11) ----
 * Each hosted provider's default model comes from defaults.json on the updates server,
 * cached in the store, with core's built-in table as the fallback. Opening the store puts
 * the cached defaults in force for the chain builders. Strings returned here are freed
 * with whimbrel_core_free_string.
 *
 * The defaults in force, as JSON:
 * {"providers": {"google": {"default", "family", "previous": [...]}, "anthropic": {...},
 * "openai": {...}}, "source": "builtin" | "file", "fetched_at_ms": int or null}.
 * "previous" lists earlier defaults: a stored copy of one counts as never chosen. Also
 * puts them in force. NULL on a NULL handle. */
char *whimbrel_model_defaults_json(StoreHandle *handle);

/* Fetches defaults.json now and caches it when usable; call once a day, off the main
 * thread (one HTTPS request, up to about 20 s). false when the fetch failed or the file
 * was unusable (the cached file or the built-in table stays in force), or on NULL. */
bool whimbrel_model_defaults_refresh(StoreHandle *handle);

/* The model to use for provider ("google", "anthropic", "openai", ...) given the stored
 * value (nullable): stored when the user chose it, else the current default (empty, or
 * an earlier default, counts as never chosen). For a provider without a default (e.g.
 * "openrouter"), stored or "". A plain string, not JSON. NULL on a NULL provider. */
char *whimbrel_model_resolve(const char *provider, const char *stored);

/* Chosen models a provider answered "no such model" for, with the default that answered
 * instead: JSON [{"provider", "model", "using", "since_ms"}] (empty when none). Settings
 * shows "<model> isn't available to your <provider> key; using <using> for now." under a
 * provider whose chosen model matches "model". Blocking calls record and clear these
 * themselves. NULL on a NULL handle. */
char *whimbrel_model_unavailable_json(StoreHandle *handle);

/* For a streaming run: requested is the model it was started with, answered the model
 * its "streaming" state event named (nullable). A different answered records requested
 * as unavailable; the same (or NULL) clears its record. Log the run's usage under
 * answered. false on a NULL handle, provider or requested. */
bool whimbrel_model_note_answer(StoreHandle *handle, const char *provider, const char *requested,
                                const char *answered, int64_t now_unix_ms);

/* Drops provider's unavailable record, e.g. when the user picks another model. false on a
 * NULL handle or unknown provider. */
bool whimbrel_model_unavailable_clear(StoreHandle *handle, const char *provider);

/* ---- Database space (Settings → Storage) ---- */

/* {"file_bytes":int,"free_bytes":int} for the open database. Free with
 * whimbrel_core_free_string. NULL on a NULL handle or a database error. */
char *whimbrel_store_space_json(StoreHandle *handle);

/* Whether the database has enough free pages to be worth compacting: at least a tenth of the file and
 * 256 MB. Cheap (two pragmas, no rewrite); the hourly idle check asks this before queueing a compaction.
 * false on a NULL handle or a database error. */
bool whimbrel_store_worth_compacting(StoreHandle *handle);

/* Compacts the database (VACUUM) when it frees at least a tenth of the file and 256 MB, or
 * whenever `forced` (the user's "Compact now"), and never when volume_free_bytes (free space on
 * the database's volume) is under twice the file's size. Holds the store for the whole rewrite: call on
 * the store queue. Needs twice the file's size free (WAL mode). {"ran":bool,
 * "reason":"ran"|"not_worth_it"|"not_enough_disk","need_bytes":int|null,"file_bytes_before":int,
 * "file_bytes_after":int,"space_pending":bool}; space_pending: another connection's read kept the
 * space in the WAL for now. NULL on a NULL handle or
 * a database error. */
char *whimbrel_store_compact(StoreHandle *handle, int64_t volume_free_bytes, bool forced);

/* {"count":int,"text_bytes":int}: screen captures older than cutoff_unix_ms (what retention at
 * that cutoff deletes). NULL on a NULL handle or a database error. */
char *whimbrel_captures_older_than_json(StoreHandle *handle, int64_t cutoff_unix_ms);

/* ---- Ask-surface helpers (core/api::prompts, core/api::hosted_models, M3.0 Task 5) ----
 * The built-in Ask starter prompts as a JSON array of {"id", "title", "query"}, in `lang`
 * (BCP 47; NULL or "" is English). */
char *whimbrel_prompts_starters(const char *lang);

/* Whether an Ask-mode question needs a fast response rather than tolerating a slower
 * local model. A NULL query is time-critical (never downgraded). */
bool whimbrel_ask_is_time_critical(const char *query);

/* Fetches the sorted model ids for provider ("anthropic", "openai", "google", "ollama")
 * from that provider's own listing endpoint. api_key may be NULL for Ollama;
 * base_url_override is NULL in production. BLOCKING (up to 30 s): call off the main
 * thread and never from the store queue. Returns {"models": [...]} or
 * {"error": "<display-ready message>"}; NULL only on a NULL or unknown provider. */
char *whimbrel_hosted_models_fetch(const char *provider, const char *api_key, const char *base_url_override);

/* The installed Ollama model to use instead of `configured`, or NULL to keep it: the user
 * never chose one (user_chose false) and the default isn't among installed_json (a JSON
 * array of model ids, as whimbrel_hosted_models_fetch returns them). Pure, no I/O. */
char *whimbrel_installed_ollama_choice(const char *configured, bool user_chose, const char *installed_json);

/* ---- Key on-ramp and Model usage (core/api::hosted_models, providers, usage) ----
 * Validates a pasted key by fetching the provider's model list. BLOCKING like
 * whimbrel_hosted_models_fetch. Returns {"status":"valid","models":[...]} (plus
 * "prices" for openrouter), {"status":"refused","message":...},
 * {"status":"unreachable","message":...} or {"status":"other","message":...}; refused and
 * unreachable also carry "code" ("key_refused"/"key_unreachable") and
 * "params":{"provider"}. NULL only on a NULL or unknown provider ("anthropic", "openai", "google", "ollama", "openrouter"). */
char *whimbrel_key_check(const char *provider, const char *api_key, const char *base_url_override);

/* Asks the user's own OpenAI-compatible server for its models, for its settings card. api_key may be NULL.
 * {"scope":"this_computer"|"private_network"|"public"|null,"models":[...],"problem":null|"invalid"|
 * "has_credentials"|"needs_https"|"not_found"|"became_public"|"refused"|"unreachable"|"no_model_list"}. The key is
 * never in the answer. NULL only on a NULL address. Blocking (up to 30 s): never on the main thread or the store
 * queue. */
char *whimbrel_custom_server_check(const char *address, const char *api_key);

/* Whether a model server on the user's private network or Tailscale counts as local. On until set. Call at launch
 * and whenever the user changes it. */
void whimbrel_set_lan_server_is_local(bool on);

/* What the address of the user's own server says, with no request to it:
 * {"usable":bool,"this_computer":bool,"local":bool,"https":bool,"pending":bool,"problem":null|"invalid"|
 * "has_credentials"|"needs_https"}. usable: it parsed, so with a model the server is set up. local: on this computer,
 * or (unless whimbrel_set_lan_server_is_local turned it off) on a private network or Tailscale, and model is not one
 * of Ollama's cloud models; this is what Local-only mode and excluded clients allow. Never blocks: for a name that has
 * to be looked up, local is false and pending true. NULL only on a NULL address. */
char *whimbrel_custom_server_place(const char *address, const char *model);

/* whimbrel_custom_server_place with a name looked up. Blocking: never on the main thread. */
char *whimbrel_custom_server_place_looked_up(const char *address, const char *model);

/* The provider table: a JSON array of {"id","name","key_page_url","policy_url",
 * "key_prefix","data_terms":{"note_id","text","checked"}|null,"cheap_model"}. */
char *whimbrel_providers(void);

/* A one-line warning when key does not look like provider's key (wrong prefix), as a
 * plain string; NULL when it does or there is nothing to say. Advisory: save anyway. */
char *whimbrel_key_format_hint(const char *provider, const char *key);

/* Spend totals in cents, every window ending now, UTC days: {"today_cents",
 * "last_30_days_cents","month_to_date_cents","last_30_days_by_provider":[{"provider",
 * "cents"}],"month_to_date_by_provider":[{"provider","cents"}]} (this UTC month, paid providers,
 * including the user's other computers). NULL on a NULL/invalid handle. */
char *whimbrel_usage_totals(StoreHandle *handle);

/* Replaces every monthly provider budget from {"anthropic":2500,...} (integer cents; 0 or a
 * free provider sets none). Envelope {"ok":true,"data":{}} or {"ok":false,"error":{"kind":
 * "invalid"}}. NULL on a NULL handle. Free with whimbrel_core_free_string. */
char *whimbrel_set_provider_budgets(StoreHandle *handle, const char *budgets_json);

/* {"ok":true,"data":{"anthropic":2500,...}}: every budget set. NULL on a NULL handle. */
char *whimbrel_provider_budgets(StoreHandle *handle);

/* Thresholds newly reached, each returned once: {"ok":true,"data":[{"provider","threshold"
 * (80|100),"spent_cents","budget_cents","month"}]}. NULL on a NULL handle. */
char *whimbrel_take_budget_notices(StoreHandle *handle);

/* The Your data pane's counts (memory::Store::data_counts) as DataCounts JSON. Null on a
 * null/invalid handle. */
char *whimbrel_data_counts(StoreHandle *handle);

/* Export everything (api::your_data::export_all) into `root`, the folder the user picked:
 * writes "Whimbrel export <date>/" inside it and returns ExportAllReport JSON. Null on a
 * null/invalid handle, a bad path, or a write failure. */
char *whimbrel_export_all(StoreHandle *handle, const char *root);

/* The newest `limit` calls with since_unix_ms <= ts < until_unix_ms, as a JSON array of
 * {"ts_unix_ms","task","provider","model","input_tokens","output_tokens",
 * "estimated_cost_cents","local"}. NULL on a NULL/invalid handle. */
char *whimbrel_usage_list(StoreHandle *handle, int64_t since_unix_ms, int64_t until_unix_ms, uint32_t limit);
/* ---- Meeting workspace state (core/api::meeting_workspace, M3.0 Task 6) ----
 * The ONLY place the Before/During/After/Cancelled decision is made. Pure: takes the
 * rows the shell already holds plus its in-process signals, no StoreHandle, so a view
 * may call it synchronously on every render. meeting_json is a Meeting, draft_json a
 * MeetingNoteDraft or NULL/"null", action_items_json an array of MeetingActionItem,
 * signals_json {"active_meeting_id", "processing_meeting_id", "processing_stage",
 * "now_unix_ms"}. Returns {"state": "before"|"during"|"after"|"cancelled", "meeting":
 * {...}} plus, for "during", "elapsed_seconds"/"is_processing"/"processing_stage" and,
 * for "after", "draft"/"action_items"/"is_processing"/"processing_stage". NULL on
 * malformed input. */
char *whimbrel_meeting_workspace_state(const char *meeting_json, const char *draft_json, const char *action_items_json, const char *signals_json);
/* ---- Routine write-action round trip (core/api::write_action, M3.0 Task 7) ----
 * ADR 0001 shape: the shell claims and plans under the store (plan), makes the
 * connector call itself (network, no StoreHandle), then settles under the store.
 *
 * whimbrel_routines_plan_write_action atomically claims run_id's drafted action and
 * builds the connector call. Returns JSON {"status": "not_claimable"} (already
 * claimed, finalized or rejected: a benign race), {"status": "undecodable"} (the
 * draft was unreadable and the run has been finalized as failed), or {"status":
 * "planned", "plan": {"run_id", "connector": "google-calendar"|"gmail", "tool",
 * "args_json", "token_env", "no_token_message", "success_summary",
 * "terminal_failure_summary"}}; summaries are in `lang` (BCP 47; NULL or "" is English).
 * NULL on a null handle or DB error. */
char *whimbrel_routines_plan_write_action(StoreHandle *handle, int64_t run_id, const char *lang);

/* Records the connector call's outcome for a planned run. plan_json is the "plan"
 * object from whimbrel_routines_plan_write_action, verbatim; outcome_json is one of
 * {"kind": "success", "result_json": "..."}, {"kind": "terminal_failure", "reason": "..."}
 * (reason optional: the connector's error, kept in parentheses after the run's summary),
 * {"kind": "retryable_failure", "reason": "..."}, {"kind": "no_token"}. success and
 * terminal_failure finalize the run; the other two release it back to pending
 * approval so the draft survives. Returns JSON {"finalized": bool, "user_message":
 * string-or-null} (the message the shell surfaces when the run stays pending), plus
 * "code":"action_retryable" and "params":{"reason"} on a retryable failure, or
 * "code":"connector_not_connected" and "params":{"connector"} on no_token; or
 * NULL on a null handle, malformed JSON, or DB error. */
char *whimbrel_routines_settle_write_action(StoreHandle *handle, int64_t run_id, const char *plan_json, const char *outcome_json);
/* ---- Connector sync, one iteration per account (core/api::connectors, M3.0 Task 8) ----
 * ADR 0001 shape per connector: *_request reads the persisted cursor under the store
 * and returns the tool call; the shell makes the McpHost call (network, no
 * StoreHandle); *_apply decodes the result and applies it under the store.
 *
 * whimbrel_connector_calendar_request returns JSON {"tool": "sync_events", "args_json":
 * "..."} (args carry the account's stored sync token, or are "{}" for a baseline). */
char *whimbrel_connector_calendar_request(StoreHandle *handle, const char *account_email);

/* Applies one sync_events result for account_email: the result is recorded in the
 * device-local calendar presence table and this device's own rows that no account
 * reports any more are marked removed (nothing is deleted; reappearing meetings are
 * unmarked). The new sync token is saved only if that write succeeded, and the
 * account's known meetings (existing_meetings_json, an array of QualifyingMeeting) are
 * folded with the incremental result (cancelled removed, active replaced/added, ended
 * pruned against now_unix_ms). existing_schedule_json (an array of ScheduleEvent) is the
 * account's every event, meeting or not, folded the same way into "schedule" in the result
 * (Ask answers schedule questions from it). A needsFullResync response clears the stored token and
 * returns the existing list unchanged with "needs_full_resync": true, so the shell
 * re-requests once. Returns JSON {"needs_full_resync": bool, "meetings": [...],
 * "cancelled_count": n, "deletion_failed": bool (the presence write failed), "token_saved":
 * bool, "marked": n, "unmarked": n}; NULL on a null
 * handle/pointer, malformed existing_meetings_json, or a DB error. A malformed result
 * decodes as an empty, non-resync result (a background poll never crashes). */
char *whimbrel_connector_calendar_apply(StoreHandle *handle, const char *account_email, const char *result_json, const char *existing_meetings_json, const char *existing_schedule_json, int64_t now_unix_ms);

/* Classifies a Google Calendar connector failure: message is McpHost's last error text
 * (e.g. "tool call failed: Google Calendar API returned 403 (insufficientPermissions)").
 * Returns JSON {"code": "calendar_access_not_granted" | "calendar_access_blocked",
 * "status": 403, "reason": string-or-null}, or the JSON null when the message isn't one
 * of these access problems (other statuses, 403 rate limits and quotas). NULL on a null
 * or non-UTF-8 pointer. Free with whimbrel_core_free_string. */
char *whimbrel_connector_classify_calendar_error(const char *message);

/* Returns JSON {"tool": "sync_messages", "args_json": "..."} (args carry the stored
 * historyId, or are "{}" for a baseline). */
char *whimbrel_connector_gmail_request(StoreHandle *handle, const char *account_email);

/* Applies one sync_messages result for account_email: deleted messages are removed
 * from items, changed messages upserted (device_id stamps them), and the new
 * historyId is saved only if both succeeded. A needsFullResync response clears the
 * cursor and returns "needs_full_resync": true so the shell re-requests once. Returns
 * JSON {"needs_full_resync": bool, "deleted": n, "upserted": n, "applied": bool,
 * "history_saved": bool}; NULL on a null handle/pointer or a DB error. */
char *whimbrel_connector_gmail_apply(StoreHandle *handle, const char *account_email, const char *device_id, const char *result_json);

/* Merges EventKit's meetings with the OAuth connector's (both arrays of
 * QualifyingMeeting), deduping by exact start time + case-insensitive title; the OAuth
 * copy wins. Sorted by start time. NULL on malformed JSON. */
char *whimbrel_calendar_merge_meetings(const char *event_kit_json, const char *oauth_json);

/* Other devices' calendar events (items of kind calendar_event that sync delivered)
 * starting in [from_unix_ms, until_unix_ms) that local_meetings_json (a JSON array of this
 * device's own QualifyingMeeting, unfiltered) does not already show. Rows last written by
 * exclude_device_id (this device) and rows marked removed are left out; the same meeting
 * from several sources is one row (same start second + normalized title, or the same
 * external id as a local meeting; the local copy wins, then Google's). Returns a JSON
 * array of QualifyingMeeting: id is the sending device's event id, end is start + 30 min
 * (the item has no end), source "calendar" or "googleCalendar", no RSVP/link/organizer.
 * DISPLAY ONLY: never start a recording prompt from these. NULL on a null handle/pointer,
 * malformed JSON or a DB error. Caller frees with whimbrel_core_free_string. */
char *whimbrel_calendar_synced_meetings(StoreHandle *handle, const char *exclude_device_id, int64_t from_unix_ms, int64_t until_unix_ms, const char *local_meetings_json);

/* Maps one QualifyingMeeting to the items table's calendar-event upsert input
 * ({"device_id", "source", "external_id", "ts_unix_ms", "title", "actors"}), or "null"
 * for a detected meeting (no calendar entry). NULL on malformed JSON. */
char *whimbrel_calendar_event_item(const char *meeting_json, const char *device_id);

/* First recognized conferencing link in text: {"provider": "zoom"|"googleMeet"|
 * "teams"|"webex", "url": "..."} or "null". NULL on a null pointer. */
char *whimbrel_meeting_link_detect(const char *text);

/* EventKit's full list of meetings for (source, account) over [window_start,
 * window_end) unix ms. present_json is [{"external_id", "start_unix_ms"}]. Entries in
 * the window that are not listed become absent; this device's own future rows that no
 * account reports are marked removed, and ones reported again are unmarked. Returns
 * {"marked": n, "unmarked": n}; NULL on a null handle/pointer, malformed JSON or a DB
 * error. */
char *whimbrel_calendar_presence_replace(StoreHandle *handle, const char *source, const char *account, int64_t window_start, int64_t window_end, const char *present_json, int64_t now_unix_ms);

/* The account was disconnected: everything it reported is now absent. Same return as
 * whimbrel_calendar_presence_replace. */
char *whimbrel_calendar_forget_account(StoreHandle *handle, const char *source, const char *account, int64_t now_unix_ms);

/* Deletes what was imported from one calendar account: calendar events only that account
 * reports, its presence entries and sync token. sole_account = no other account of source
 * stays connected (rows older than presence then go too). A future event this device owns
 * is emptied and kept marked removed so other devices still hear of it. Recorded meetings
 * are never touched. Returns {"deleted": n, "emptied": n}; NULL on a null handle/pointer or
 * DB error. */
char *whimbrel_calendar_delete_account_data(StoreHandle *handle, const char *source, const char *account, bool sole_account, int64_t now_unix_ms);

/* Deletes everything stored from one Gmail account: its messages and search entries, threads,
 * summaries, Reply Priorities scores, pending jobs and history id. Returns {"removed": n};
 * NULL on a null handle/pointer or DB error. */
char *whimbrel_gmail_delete_account_data(StoreHandle *handle, const char *account_email);
/* ---- Connector account registry (core/api::connectors::accounts, M3.0 Task 9) ----
 * Which accounts are connected per connector ("calendar", "gmail", "outlook365") and
 * which is the default, in the connector_account table. Device-local, outside settings
 * sync: the OAuth tokens live in the shell's secret store keyed by (connector, email).
 *
 * whimbrel_connector_accounts_list returns {"emails": [...], "default_email":
 * string-or-null} in connection order; NULL on a NULL handle/pointer or DB error. */
char *whimbrel_connector_accounts_list(StoreHandle *handle, const char *connector);

/* Adds email; the connector's first account becomes default automatically. Returns 1
 * if added, 0 if it was already connected (a no-op, never a duplicate), -1 on a NULL
 * handle/pointer or DB error. */
int32_t whimbrel_connector_accounts_add(StoreHandle *handle, const char *connector, const char *email, int64_t now_unix_ms);

/* Removes email. If it was the default and others remain, the next in connection
 * order becomes default; if none remain there is no default. An unknown email is a
 * no-op. false on a NULL handle/pointer or DB error. */
bool whimbrel_connector_accounts_remove(StoreHandle *handle, const char *connector, const char *email);

/* Makes email the default; a no-op if it isn't connected (the default is always a
 * connected account, or none). false on a NULL handle/pointer or DB error. */
bool whimbrel_connector_accounts_set_default(StoreHandle *handle, const char *connector, const char *email);
/* ---- OAuth 2.0 + PKCE over a loopback redirect (core/api::oauth, M3.0 Task 10) ----
 * No StoreHandle anywhere. The shell opens auth_url in its browser and keeps the
 * returned tokens in its own secret store; the core owns PKCE, state, the loopback
 * listener (bound to 127.0.0.1 only), the code exchange and refresh.
 *
 * whimbrel_oauth_begin takes {"provider": "google"|"microsoft", "client_id",
 * "client_secret" (Google only), "scope"} and returns {"session_id", "auth_url",
 * "redirect_uri"}, or NULL on malformed JSON, an unknown provider, or a bind failure. */
char *whimbrel_oauth_begin(const char *config_json);

/* BLOCKING, up to timeout_ms: waits for the provider's redirect, ignores incidental
 * connections, rejects a mismatched state, serves the "you can close this window"
 * page, exchanges the code. Consumes the session. Returns {"tokens": {"accessToken",
 * "refreshToken", "idToken", "expiresAtUnixMs" (now_unix_ms + expires_in),
 * "grantedScope"}} or {"error": "state_mismatch"|"timed_out"|"authorization_denied"
 * (+ "reason")|"token_exchange_failed"|"no_refresh_token_returned"|"cancelled"|
 * "listener_failed"|"unknown_session"}. NULL only on a NULL pointer. Never call this on
 * the store queue or the UI thread. */
char *whimbrel_oauth_wait(const char *session_id, uint64_t timeout_ms, int64_t now_unix_ms);

/* Asks a pending whimbrel_oauth_wait to return {"error": "cancelled"} (the shell's auth
 * window was closed). true if the session was known. */
bool whimbrel_oauth_cancel(const char *session_id);

/* BLOCKING: refreshes stored_json (the {"tokens": ...} blob above) and returns the
 * merged blob in the same envelope; a provider that omits refreshToken/idToken/scope
 * on refresh keeps the stored values. Errors: {"error": "refresh_token_revoked"} when
 * the provider answers 400 invalid_grant (sign in again), otherwise
 * "token_refresh_failed". NULL on a NULL pointer or malformed JSON. */
char *whimbrel_oauth_refresh(const char *config_json, const char *stored_json, int64_t now_unix_ms);

/* Whether granted_scope (NULL = unknown, never sufficient) covers every
 * whitespace-separated scope in required, honouring Google's hierarchy (calendar ⊇
 * calendar.events/readonly; mail.google.com and gmail.compose ⊇ gmail.send). */
bool whimbrel_oauth_scope_satisfies(const char *granted_scope, const char *required);

/* BLOCKING (up to 30 s; off the UI thread): revokes a Google token with
 * https://oauth2.googleapis.com/revoke (the token goes in the POST form body, never the
 * URL). Pass the refresh token. Returns the outcome as a plain string, not JSON:
 * "revoked", "already_invalid", "rejected", "unreachable" or "nothing_to_revoke". Best
 * effort: delete the stored copy whatever it says, and log only this code, never the
 * token. NULL on a NULL pointer. */
char *whimbrel_oauth_revoke_google_token(const char *token);

/* The unverified payload claims of a JWT as a JSON object (read for account identity
 * only, never as an authorization decision), or NULL if it is not a three-segment token
 * with a JSON object payload. */
char *whimbrel_oauth_jwt_claims(const char *jwt);
/* ---- Sync enrollment (core/api::sync_ops::enrollment, M3.0 Task 11) ----
 * The sync auth Worker's routes over ureq (BLOCKING, up to 30 s: call off the UI
 * thread and never on the store queue; no StoreHandle) and the pure enrollment
 * helpers. The ID token and device keys are arguments; nothing is stored here.
 *
 * whimbrel_sync_worker_authenticate_google: POST /v1/auth/google. Returns JSON
 * {"status": "approved", "turso_token", "turso_database_url", "wrapped_group_key":
 * string-or-null} or {"status": "pending"}, or on failure {"error": {"kind": "http",
 * "status": n, "body": "..."} | {"kind": "network"} | {"kind": "malformed_response"}}.
 * `platform` is "mac" or "windows"; NULL or "" sends none (the iPhone). A 409
 * device_limit comes back as {"status": "deviceLimit", "kind", "devices": [{"id",
 * "name", "platform"}]}. NULL only on a NULL pointer. */
char *whimbrel_sync_worker_authenticate_google(const char *base_url, const char *id_token, const char *device_public_key, const char *platform);

/**
 * whimbrel_sync_worker_authenticate_google for a sign-in the user started by hand (startFresh).
 */
char *whimbrel_sync_worker_authenticate_google_start_fresh(const char *base_url, const char *id_token, const char *device_public_key, const char *platform);

/**
 * whimbrel_sync_worker_authenticate_google for "Ask to Join Again" on a device removed from sync (startFresh and
 * requestAgain): the Worker enrols the key again as a new device, pending approval.
 */
char *whimbrel_sync_worker_authenticate_google_request_again(const char *base_url, const char *id_token, const char *device_public_key, const char *platform);

/* POST /v1/devices: {"devices": [{"id", "accountId", "publicKey", "name", "platform",
 * "status", "enrolledAtUnixMs", "revokedAtUnixMs"}, ...]} or the {"error": ...}
 * envelope above. */
char *whimbrel_sync_worker_list_devices(const char *base_url, const char *id_token, const char *device_public_key);

/* POST /v1/devices/:id/approve, /v1/devices/:id/revoke, /v1/devices/name. Each
 * returns {"ok": true} or the {"error": ...} envelope. */
char *whimbrel_sync_worker_approve_device(const char *base_url, const char *id_token, const char *device_public_key, const char *target_device_id, const char *wrapped_group_key);
char *whimbrel_sync_worker_revoke_device(const char *base_url, const char *id_token, const char *device_public_key, const char *target_device_id);
char *whimbrel_sync_worker_set_device_name(const char *base_url, const char *id_token, const char *device_public_key, const char *name);
/* POST /v1/devices/runner: this device (its secret key, base64) registers the cloud runner whose
 * public key `whimbrel-cloud-runner init` printed, with the group key (base64). Returns
 * {"provision_bundle": base64, "approver_public_key": base64} for the runner's host, or the {"error": ...}
 * envelope (a runner key that does not decode to 32 bytes is malformed_response, no request made).
 * NULL on a NULL argument or a secret/group key that does not decode. Never log or store the bundle. */
char *whimbrel_sync_worker_register_runner(const char *base_url, const char *id_token, const char *device_secret_key_base64, const char *runner_public_key_base64, const char *name, const char *group_key_base64);
/* Open sign-in routes, same envelope as above. swap: POST /v1/devices/swap (platform NULL or
 * "" sends none) -> {"ok":true}. join_waitlist: POST /v1/waitlist, wants_json a JSON array of
 * the Worker's wants strings -> {"ok":true}. reset_account: POST /v1/account/reset with
 * confirm -> the authenticate_google approved shape (wrappedGroupKey null). delete_account:
 * POST /v1/account/delete with confirm -> {"ok":true}. */
char *whimbrel_sync_worker_swap_device(const char *base_url, const char *id_token, const char *device_public_key, const char *platform, const char *replace_device_id);
char *whimbrel_sync_worker_join_waitlist(const char *base_url, const char *id_token, const char *device_public_key, const char *wants_json, const char *platform);
char *whimbrel_sync_worker_reset_account(const char *base_url, const char *id_token, const char *device_public_key);
char *whimbrel_sync_worker_delete_account(const char *base_url, const char *id_token, const char *device_public_key);

/* Billing routes, same envelope. account_plan: POST /v1/account/plan -> {"plan","until",
 * "interval","billing"} (until ms, interval "month"|"year", both null off Cloud). billing_checkout:
 * POST /v1/billing/checkout, interval "month" or "year" -> {"url"}. billing_portal:
 * POST /v1/billing/portal -> {"url"}. A reply without a url is a malformed_response error. */
char *whimbrel_sync_worker_account_plan(const char *base_url, const char *id_token, const char *device_public_key);
char *whimbrel_sync_worker_billing_checkout(const char *base_url, const char *id_token, const char *device_public_key, const char *interval);
char *whimbrel_sync_worker_billing_portal(const char *base_url, const char *id_token, const char *device_public_key);

/* The enrollment status machine. state_json is {"status": "notSignedIn"|"signingIn"|
 * "waitingForApproval"|"waitingForGroupKey"|"ready" (+ "turso_token",
 * "turso_database_url")|"error" (+ "message")}; event_json is {"event":
 * "sign_in_started"|"auth_pending"|"auth_approved" (+ "turso_token",
 * "turso_database_url", "group_key_held")|"sign_in_cancelled"|"failed" (+ "message")}.
 * Returns the next state in the same shape; NULL on malformed JSON. */
char *whimbrel_sync_enrollment_step(const char *state_json, const char *event_json);

/* How to obtain the group key after an "approved" auth: "unwrap" (a wrapped key came
 * back), "keep" (routine re-auth), "generate" (the account's first device) or
 * "wait_for_handoff" (an Nth device whose 5-minute handoff TTL expired: never mint a
 * divergent key). Returned as a JSON string. */
char *whimbrel_sync_group_key_decision(bool wrapped_key_present, bool local_key_held, bool another_approved_device_exists);

/* Whether the open library needs a new device identity (#1510): {"decision":
 * "unchanged"|"record"|"replace","library":"<epoch>"}. `recorded` is the record the app keeps
 * beside the device key, {"device_id":...,"library":...}, NULL when there is none (do not call
 * when reading it failed). restore_unsettled: a restore is under way or not yet chosen about.
 * Call once per launch, after the database opens and before anything is stamped with a device
 * id. NULL for a null store or device id, or when the library cannot be read. */
char *whimbrel_sync_library_identity(StoreHandle *store, const char *recorded, const char *device_id, bool restore_unsettled);

/* For a Worker {"error": ...} object: whether polling should stop (401/403 are
 * permanent for this device/account), and the user-facing message. */
bool whimbrel_sync_worker_error_is_permanent(const char *error_json);
char *whimbrel_sync_worker_error_message(const char *error_json);
/* The same failure as {"code","params","message"}: a stable snake_case code and its
 * params for the shell to localize, beside the English message. NULL on bad JSON. */
char *whimbrel_sync_worker_error_code(const char *error_json);

/* Speaker names. Each returns {"ok":true,"data":...}, {"ok":false,"error":{"kind":"store"}}
 * on a database error, or NULL on a null handle or unreadable argument; free with
 * whimbrel_core_free_string. MeetingSpeaker is {"speaker_id","person_key","name","status"}
 * (status "confirmed"|"guess"|null); VoicePerson is {"person_key","name","confirmed_count"}. */

/* Names the meeting's unnamed speakers from voices_json (whimbrel_diarize_wav_voices's
 * "voices"): a strong voice match to an invitee is confirmed; the rest are guesses from
 * the conversation (model and routing_config_json as for whimbrel_llm_summarize_meeting)
 * or one-and-one elimination. Speakers already named keep their names. remember=false
 * stores no embeddings. A model failure or spend cap leaves the rest unnamed, still ok.
 * data: [MeetingSpeaker]. */
char *whimbrel_assign_meeting_speakers(StoreHandle *handle, int64_t meeting_id, const char *voices_json, const char *model, const char *routing_config_json, bool remember);

/* Stores the meeting's invitees with their emails: attendees_json is [{"name","email"}]
 * (email may be null), the user left out. data: null. */
char *whimbrel_set_meeting_attendee_details(StoreHandle *handle, int64_t meeting_id, const char *attendees_json);

/* data: the meeting's invitees [{"name","email"}]; without stored details, its attendee
 * names with a null email. */
char *whimbrel_meeting_attendee_details(StoreHandle *handle, int64_t meeting_id);

/* --- A meeting's recap (copy formats, email to attendees). Each returns {"ok":true,"data":...},
 * {"ok":false,"error":{"kind":"store"}} on a database error, or NULL on a null handle or an
 * unreadable argument. Free with whimbrel_core_free_string. */

/* data: the recap text. summary_json: {"title","tldr","decisions","action_items",
 * "open_questions"} as the page shows it; labels_json: the app's translated
 * {"decisions","action_items","open_questions","footer"}; format: "plain", "markdown",
 * "slack" or "email" (plain text plus the footer and https://whimbrelapp.com). Empty
 * sections are left out; an empty summary gives "". Never includes notes or transcript. */
char *whimbrel_recap_render(const char *summary_json, const char *labels_json, const char *format);

/* data: [{"name","email"}], who the meeting's recap can go to: invitees with a usable address,
 * once each (case-insensitive), minus self_emails_json (["me@x.com"]). */
char *whimbrel_meeting_recap_recipients(StoreHandle *handle, int64_t meeting_id, const char *self_emails_json);

/* data: {"url","body_in_url"}, the mailto: draft for a mail app when Gmail isn't connected.
 * When body_in_url is false the body was too long for the URL: copy it to the clipboard; the
 * draft's body is paste_hint. to_json: ["a@x.com"]; unusable addresses are dropped. */
char *whimbrel_recap_mailto(const char *to_json, const char *subject, const char *body, const char *paste_hint);

/* Records a recap send (device-local, no addresses). data: false when the meeting doesn't exist. */
char *whimbrel_meeting_record_recap_sent(StoreHandle *handle, int64_t meeting_id, int64_t recipient_count, int64_t now_unix_ms);

/* data: {"sent_unix_ms","recipient_count"} of the meeting's last recap send, or null. */
char *whimbrel_meeting_recap_sent(StoreHandle *handle, int64_t meeting_id);

/* Records a thumbs answer ("up" or "down") about the meeting's summary on screen, with the model, provider, prompt
   version, meeting length and spoken language read from the meeting (device-local, no note or transcript text).
   data: {"id","meeting_id","rating","at_unix_ms","summary_model","summary_provider","summary_prompt_version",
   "meeting_length_s","spoken_language"}, or null when the meeting doesn't exist. */
char *whimbrel_summary_feedback_record(StoreHandle *handle, int64_t meeting_id, const char *rating, int64_t now_unix_ms);

/* The optional email about a stored answer, for the person to read and send. `app` is the app name and version.
   data: {"subject","body"}, or null for an unknown id. */
char *whimbrel_summary_feedback_email(StoreHandle *handle, int64_t id, const char *app);

/* data: [MeetingSpeaker]. */
char *whimbrel_meeting_speakers(StoreHandle *handle, int64_t meeting_id);

/* Mike's pick for a speaker, confirmed (and learned when its voice is remembered). email may
 * be NULL: then an invitee with that name (trimmed, any case) is the person, keeping their
 * email; otherwise a person known by name. data: the meeting's [MeetingSpeaker]. */
char *whimbrel_set_meeting_speaker(StoreHandle *handle, int64_t meeting_id, int32_t speaker_id, const char *name, const char *email);

/* "Yes, that's X": confirms the speaker as person_key, the person it was shown as (never
 * re-resolved by name). A speaker that is no longer that person is left as is.
 * data: the meeting's [MeetingSpeaker]. */
char *whimbrel_confirm_meeting_speaker(StoreHandle *handle, int64_t meeting_id, int32_t speaker_id, const char *person_key);

/* "Confirm all": every guessed speaker of the meeting becomes confirmed as the person it was
 * shown as. data: the meeting's [MeetingSpeaker]. */
char *whimbrel_confirm_all_meeting_guesses(StoreHandle *handle, int64_t meeting_id);

/* labels_json: raw transcript labels (["Speaker 1","Me",...]). data: [{"label","guess",
 * "person_key"}] in the same order; "Speaker N" becomes its assigned name (person_key that
 * person's, else null), anything else stays. */
char *whimbrel_display_labels(StoreHandle *handle, int64_t meeting_id, const char *labels_json);

/* data: [VoicePerson], people with a remembered voice. */
char *whimbrel_voice_people(StoreHandle *handle);

/* Forgets one person's voice (names stay). data: the remaining [VoicePerson]. */
char *whimbrel_forget_voice(StoreHandle *handle, const char *person_key);

/* ---- Client controls (X6 Task 9; core/ffi/src/client_controls_ffi.rs) ----
 * Every *_json call returns an envelope: {"ok":true,"data":..} or {"ok":false,"error":{"kind":..}} with kind
 * "not_found" | "no_device_id" | "invalid_input" | "selection_changed" | "busy" | "folder_not_allowed" | "failed" (never a client's
 * name). selection_changed: reload the review screen; busy: background work is finishing, try again shortly. NULL only on a NULL
 * handle or argument. Items cross as {"kind","id"} (kind: "meeting","email","thread","calendar_event",
 * "capture","episode","conversation","step","vault_note","export_folder"; a capture id may be "i:<n>").
 * Delete, expire and export-write are slow: run them on the slow lane, never a queue the UI waits on. */

/* data: {"linked":[ClientItem],"possible":[ClientItem],"possible_truncated":bool,"counts":[[kind,n]],
 * "left_for_you":[LeftForYou]}. ClientItem: {"kind","id","also_client":null|"..","date_unix_ms","removed",
 * "label":null|".."}. label: the row's short name (title, subject, step text; one line, at most 80 characters)
 * for the user's own screen only: never in a receipt, a saved receipt or a log line; null shows kind and date.
 * LeftForYou: "mailbox_originals" | "backups_and_cloud" | "relay_copies_before_this_release" |
 * "copies_on_other_devices" | "vault_sync_off" | {"media_folder":path} | {"vault_folder":path} |
 * {"export_folders":[path]} | {"files_not_removed":[path]} | {"expired_here_only":n}. folders_json may be NULL:
 * {"media_roots":[path],"vault":path|null,"vault_sync_off":bool} (media_roots[0] is the media folder shown as
 * left for you). vault_sync_off: the vault integration is off on this device; then the vault is never touched
 * (pass no vault) and left_for_you says "vault_sync_off". The delete and expiry requests take the same fields. */
char *whimbrel_client_inventory_json(StoreHandle *handle, const char *key, const char *folders_json);

/* Deletes a client and its material ("Delete this client"). request_json: {"key","include_possible":[{"kind","id"}] (required; []
 * for none),"delete_exports":bool,"media_roots":[path],"vault":path|null}. A ticked item a fresh inventory does
 * not list: "selection_changed", nothing touched. Background work not finished in time: "busy", nothing
 * touched. device_id: this device's sync id, set on the store first (NULL keeps the one set before; with none,
 * or the legacy "spike-device": "no_device_id", nothing touched). A delete drops the client's export media
 * tokens. group_key_base64: NULL when sync is not set up; a malformed key is "invalid_input". Job loops are
 * paused while it runs. data: {"date_unix_ms","counts":[[kind,n]],"not_sent":[[kind,n]],"local_only":
 * [[kind,n]],"client":"removed"|"removed_here_only"|"still_present","left_for_you":[LeftForYou],
 * "pending_devices":n|null,"failed":[kind],"failed_stages":["derived_text"|"client_record"|"cleanup"|"files"|
 * "no_device_id"],"complete":bool,"retry_helps":bool}. retry_helps: running it again can finish it, but only
 * with a selection rebuilt from a fresh whimbrel_client_inventory_json: an item the partial run already removed is
 * no longer listed, so sending the same ticked items again answers "selection_changed". */
char *whimbrel_client_delete_json(StoreHandle *handle, const char *request_json, const char *device_id, const char *group_key_base64);

/* {"pending_devices": n | null, "topic_rows_held_devices": n | null} (not an envelope): devices that still need to
 * update before they apply client deletes; and devices that hold back this device's client records, and with them
 * the exclude setting (warn on the exclude toggle while > 0: another device may not learn the client is excluded).
 * null when not known yet (never show it as 0). */
char *whimbrel_client_pending_devices_json(StoreHandle *handle);

/* {"devices": [id] | null} (not an envelope): the sync device ids (public keys) of the devices
 * whimbrel_client_pending_devices_json counts, for naming them in Settings. NULL on a NULL handle. */
char *whimbrel_client_pending_device_ids_json(StoreHandle *handle);

/* "Remove this device" (desktop Settings only: the Mac here, Windows through the same api call in its Tauri
 * command client_retire_device; never from a phone): stops counting device_id, one of
 * whimbrel_client_pending_device_ids_json's, in the devices still to update, here at once and on every device
 * after this desktop's next content-sync round. Releases nothing (client deletes are never held). data:
 * {"pending_devices": n|null} after it. "not_found": this device's own id, or one not listed. */
char *whimbrel_client_retire_device_json(StoreHandle *handle, const char *device_id);

/* data: {"exclude_hosted":bool,"keep_months":n|null}. */
char *whimbrel_client_control_get_json(StoreHandle *handle, const char *key);
/* Saves {"exclude_hosted","keep_months"} (it syncs) and republishes the streaming gate. data: the saved value. */
char *whimbrel_client_control_set_json(StoreHandle *handle, const char *key, const char *control_json);
/* data: {"meetings":[id],"already_left_note":".."}: meetings a hosted model summarised, to offer summarising
 * again with whimbrel_llm_summarize_meeting (which keeps an excluded client's meeting on this computer). */
char *whimbrel_client_resummary_offer_json(StoreHandle *handle, const char *key);

/* data: [{"key","items":[ClientItem]}], every client's items past its keep period. Read only. */
char *whimbrel_client_due_items_json(StoreHandle *handle);
/* data: [ClientItem] for one client. Read only. */
char *whimbrel_client_due_items_for_json(StoreHandle *handle, const char *key);
/* item_json {"kind","id"}; decision_json {"decision":"keep"} | {"decision":"snooze","until_ms":n}. This
 * device only. data: null. */
char *whimbrel_client_retention_decide_json(StoreHandle *handle, const char *key, const char *item_json, const char *decision_json);
/* data: {"clients","items","raised_at_unix_ms"} or null: the weekly "items ready to review" flag. */
char *whimbrel_client_review_flag_json(StoreHandle *handle);
/* "Later": puts the review prompt off for a week. data: null. */
char *whimbrel_client_review_flag_dismiss_json(StoreHandle *handle);
/* Deletes confirmed due items on this device only. request_json: {"key","items":[{"kind","id"}],
 * "media_roots":[path],"vault":path|null}. sync_on: sync is set up here (unsent material waits; the store must
 * know this device's id, else "no_device_id" with nothing touched). Stops starting
 * new items after budget_ms; call again while data.more. "busy" as for delete. data: {"date_unix_ms","counts","not_due",
 * "waiting_to_sync" (all [[kind,n]]),"more","failed","failed_stages","left_for_you","complete"}. */
char *whimbrel_client_expire_json(StoreHandle *handle, const char *request_json, bool sync_on, uint64_t budget_ms);

/* Writes a client export's text. request_json: {"key","dest_parent":path,"include_possible":[{"kind","id"}],
 * "include_media":bool,"media_roots":[path]}. data: {"folder":path,"media_token":n|null}. With a token, call
 * whimbrel_client_export_copy_media_json next, off the store's queue, within an hour. A network share (UNC
 * path) as dest_parent: "folder_not_allowed". */
char *whimbrel_client_export_write_json(StoreHandle *handle, const char *request_json);
/* Copies that export's media (no store). data: {"folder","media":{"files","skipped","failed"},"partial":bool};
 * partial: the text is complete but some media was not copied. A used, unknown or expired token, or one of a
 * client since deleted: "not_found". */
char *whimbrel_client_export_copy_media_json(uint64_t media_token);

/* A client delete that waits for running background work as long as it takes, in two steps so the wait holds no
 * store. Step 1, whimbrel_client_pause_wait(token): pauses the job loops (no new tick starts), blocks until the
 * running ticks are gone, and keeps the pause held under `token` (a number not used before). 0 = held; 1 =
 * cancelled, nothing held. Step 2, whimbrel_client_delete_held_json: whimbrel_client_delete_json with the held
 * pause, on the slow-lane store. The request may add "reviewed_linked":[{"kind","id"}], the linked items the user
 * saw: when the linked set differs after the wait the answer is "selection_changed", nothing touched. Without a
 * held pause, or after a cancel: "cancelled"/"busy", nothing touched. Every way out releases the pause. */
int32_t whimbrel_client_pause_wait(uint64_t token);
char *whimbrel_client_delete_held_json(StoreHandle *handle, const char *request_json, const char *device_id, const char *group_key_base64, uint64_t token);

/* Cancels the delete with `token` before step 2 starts (waiting or queued): the pause is released, nothing is
 * deleted. true = cancelled; false = too late, the delete has started. A cancel sent before step 1 also counts. */
bool whimbrel_client_cancel_wait(uint64_t token);

/* Drops the pause held under `token` (step 2 could not run). */
void whimbrel_client_release_pause(uint64_t token);

/* Background ticks running now: what a waiting delete is waiting for. */
uint32_t whimbrel_client_jobs_running(void);

/* A job loop's tick may start: true = go, then call whimbrel_client_job_end once; false = a client delete or
 * expiry is running, skip the tick. */
bool whimbrel_client_job_begin(void);
void whimbrel_client_job_end(void);

/* ---- Backups and restore (docs/superpowers/specs/2026-11-29-backups-restore-design.md) ----
 * Every call returns a JSON string; free it with whimbrel_core_free_string (the two that return a secret:
 * whimbrel_core_free_secret_string). {"ok":true,...} or {"ok":false,"code":"...","message":"..."} with the
 * pinned codes wrong_passphrase, newer_than_this_app, damaged, incomplete, source_corrupt, incompatible, io,
 * invalid, cancelled. Secrets cross as (pointer, 32) bytes and a C string passphrase; give a sync key OR a
 * passphrase, never both. */

/* Backs the library up into one file. request_json: library, scratch_dir, out (must not exist), device_id,
 * device_name, app_version, created_at_unix_ms, account_id (group-key mode). library_key: 32 bytes when the
 * library is encrypted, else NULL/0. Result carries "manifest" and "stats". */
char *whimbrel_backup_to_file(
    const char *request_json, const uint8_t *group_key, size_t group_key_len,
    const char *passphrase, const uint8_t *library_key, size_t library_key_len);

/* What a backup file holds, for the restore screen ("manifest": created_at_unix_ms, device_name,
 * old_device_id, app_version, rows, tables, chunks). */
char *whimbrel_backup_inspect_file(
    const char *path, const char *app_version, const uint8_t *group_key, size_t group_key_len,
    const char *passphrase);

/* Restores a backup file into a NEW library under a NEW device id. request_json: file, dest_library (must
 * not exist), models_dir, new_device_id, app_version. new_library_key (32 bytes): encrypt the new library,
 * else NULL/0. The current library is not touched. The first sync round of the new library sends what the old
 * computer had not pushed, under the old computer's id, before anything of its own. */
char *whimbrel_backup_restore_file(
    const char *request_json, const uint8_t *group_key, size_t group_key_len,
    const char *passphrase, const uint8_t *new_library_key, size_t new_library_key_len);

/* "Go back" on a working computer: keep the (closed) library aside for 30 days, list, delete the expired,
 * and put it back ("Go back to what I had"). */
char *whimbrel_backup_set_aside(const char *library, const char *aside_root, int64_t now_unix_ms);
char *whimbrel_backup_list_aside(const char *aside_root);
char *whimbrel_backup_purge_expired(const char *aside_root, int64_t now_unix_ms);
char *whimbrel_backup_put_back(const char *aside_folder, const char *library);

/* Which snapshots a series keeps: 14 daily, 8 weekly, 12 monthly. snapshots_json: [{"id","created_at_unix_ms"}]. */
char *whimbrel_backup_retention_keep(const char *snapshots_json);

/* After a restore: {"done","total"} of the embedding rebuild, and "flush_owed" (the old computer's id until
 * its unpushed rows reached the relay, else null). NULL for a null store. */
char *whimbrel_backup_restore_state(StoreHandle *store);

/* ---- Hosted backups (spec section 19). The shell passes a fresh Google ID token and the device public key in
 * every request_json ("base_url", "id_token", "device_public_key") and never stores them here. Failures use the
 * pinned shape above, with the server's stable codes: not_available, not_rolled_out, storage_full,
 * retired_bytes, already_done, too_many_computers, busy, incomplete_upload, already_committed, proof_required,
 * wrong_key, recovery_paused, no_recovery_key, device_unavailable, signed_out, session_expired, not_set_up,
 * not_found, too_large, forbidden, offline, server_error. */

/* What the server says about the account's backups: {"ok":true,"status":{available, eligible, access, reason,
 * message, account_id, last_backup_at, bytes_stored, retired_bytes, soft_cap_bytes, hard_cap_bytes,
 * soft_cap_reached, hard_cap_reached, series, restorable_until, recovery_key:{exists, version, updated_at,
 * reconfirm_needed}}}. */
char *whimbrel_backup_status(const char *request_json);

/* "Remove from backups too" (irreversible): deletes every snapshot of the account and its objects on the
 * server. One call, blocking (call it off the main thread). request_json: base_url, id_token,
 * device_public_key. Result: {"ok":true,"done":bool,"removed_snapshots":n,"removed_objects":n}; call again
 * while done is false. Errors: {"ok":false,"code":"busy"} while an upload holds the slot, "recovery_paused"
 * (with retry_after_s when the server says) after 10 calls an hour, or the server's other codes. */
char *whimbrel_backup_remove_all(const char *request_json);

/* One hosted backup, blocking (call it off the main thread). request_json adds: library, scratch_dir,
 * device_id, device_name, app_version, created_at_unix_ms, manual ("Back up now"). group_key: 32 bytes.
 * library_key: 32 bytes when the library is encrypted, else NULL/0. cancel: NULL or a flag from
 * whimbrel_backup_cancel_new (set it from any thread; the run stops at the next piece with code "cancelled").
 * progress: NULL or a callback on the running thread with {"table","tables_done","tables_total","rows_done"}
 * (the string is valid only during the call). Result: {"ok":true,"outcome":"verified","report":{...}},
 * {"ok":true,"outcome":"already_done"} or {"ok":true,"outcome":"busy"}. */
typedef void (*whimbrel_backup_progress_fn)(const char *json, void *ctx);
char *whimbrel_backup_run(
    const char *request_json, const uint8_t *group_key, size_t group_key_len,
    const uint8_t *library_key, size_t library_key_len, void *cancel,
    whimbrel_backup_progress_fn progress, void *progress_ctx);
void *whimbrel_backup_cancel_new(void);
void whimbrel_backup_cancel_set(void *flag);
void whimbrel_backup_cancel_free(void *flag);

/* The scheduler's rules (schedule::decide, or decide_manual for "Back up now"). state_json: enabled,
 * key_confirmed, last_verified_ms, last_attempt_ms, attempts_today, failures_in_row, last_test_restore_ms.
 * conditions_json: signed_in, on_ac, asleep, free_disk_bytes, scratch_needed_bytes, metered. Result:
 * {"ok":true,"decision":"run"} or {"decision":"wait","wait":"off|needs_key|signed_out|not_due|asleep|power|
 * disk|daily_limit|backoff|wifi"} ("disk" adds needed_bytes, "backoff" adds until_ms). */
char *whimbrel_backup_decide(int64_t now_unix_ms, const char *state_json, const char *conditions_json, bool manual);
/* {"ok":true,"health":"no_backup_yet|healthy|behind|overdue|failing"}; last_verified_ms < 0 means never. */
char *whimbrel_backup_health(int64_t now_unix_ms, int64_t last_verified_ms, uint32_t failures_in_row);
/* {"ok":true,"bytes":n}: scratch space a snapshot of the library needs (keep 1.2 times this free). */
char *whimbrel_backup_scratch_needed(const char *library);
/* The library kv the backup shell keeps (last_attempt, failures_in_row, ...). Keys start with "backup:";
 * others are refused. get: {"ok":true,"value":"..."|null}; set with a NULL value deletes. NULL for a null store. */
char *whimbrel_backup_kv_get(StoreHandle *store, const char *key);
char *whimbrel_backup_kv_set(StoreHandle *store, const char *key, const char *value);

/* The account recovery key: 24 words (free with whimbrel_core_free_secret_string), three positions to type
 * back, the check (1 = right), and locking/unlocking the group key under the words. */
char *whimbrel_recovery_key_generate(void);
char *whimbrel_recovery_check_positions(void);
int32_t whimbrel_recovery_check_words(const char *words_json, const char *positions_json, const char *typed_json);
char *whimbrel_recovery_wrap_group_key(
    const char *words_json, const uint8_t *group_key, size_t group_key_len, const char *account_id);
char *whimbrel_recovery_unwrap_group_key(
    const char *words_json, const char *blob_base64, const char *account_id);

/* The account recovery key sealed under a passphrase: {"ok":true,"file":"..."} (first line
 * "whimbrel-account-recovery 1"; the library key's file is a different format). A short passphrase fails with code
 * "invalid". Free with whimbrel_core_free_secret_string. */
char *whimbrel_recovery_make_file(const char *words_json, const char *passphrase);

/* Stores the account's FIRST recovery key: the group key (32 bytes) locked under the words, and the verifier.
 * request_json: base_url, id_token, device_public_key, account_id (exactly as status gave it). {"ok":true}, or
 * the server's code; a key that already exists answers "proof_required". The words never leave this computer. */
char *whimbrel_backup_recovery_put_first(
    const char *request_json, const char *words_json, const uint8_t *group_key, size_t group_key_len);

/* ---- Restore on a new computer (spec section 9.2; core/ffi/src/backup_restore_ffi.rs) ----
 * Every request is JSON: base_url, id_token, device_public_key (a fresh token per call, never stored here). Every answer
 * is {"ok":true,...} or {"ok":false,"code":...,"message":...}. Calls that block (enrol, list, check, run) go off the
 * main thread. Nothing here logs a word, a key or a token. */

/* Typed words, before anything is sent: {"ok":true}, or code "bad_word" with "word": the position 1 to 24 (never the
 * word), or code "bad_checksum". */
char *whimbrel_recovery_diagnose_words(const char *words_json);

/* Whether the account has a recovery key, for a computer the server has not approved: {"ok":true,"account_id"} or code
 * "no_recovery_key", or "recovery_paused" (with retry_after_s when the server said how long). */
char *whimbrel_backup_recovery_probe(const char *request_json);

/* Proves the recovery key, enrols this computer (every earlier one is signed out) and opens the group key. request_json
 * adds an optional "platform" ("mac"). Give words_json (24 words) OR file_text and passphrase (NULL for what is not used).
 * Tried once, never retried. A SECRET answer, free with whimbrel_core_free_secret_string: {"ok":true,"account_id",
 * "turso_token","turso_database_url","group_key_base64","recovery_version","recovery_blob"}. Codes: "wrong_key", "recovery_paused"
 * (retry_after_s), "wrong_passphrase", "device_unavailable", "no_recovery_key". */
char *whimbrel_backup_recover_enrol(const char *request_json, const char *words_json, const char *file_text, const char *passphrase);

/* Confirms the key that just enrolled this computer: the server's own blob is stored again with a proof, so it stops
 * asking. request_json adds "recovery_blob" and "recovery_version" from the enrolment. The key is given as for
 * whimbrel_backup_recover_enrol. {"ok":true} or a code. */
char *whimbrel_backup_recovery_confirm_enrolled(
    const char *request_json, const char *words_json, const char *file_text, const char *passphrase);

/* Proves the key given is the one on file and stores new_words_json in its place; NULL stores the same key, which
 * confirms it. request_json adds "account_id". The proof is sent once. {"ok":true}, or "wrong_key" (counts toward the
 * pause), "recovery_paused" (retry_after_s), "wrong_passphrase" (nothing sent) or another server code. */
char *whimbrel_backup_recovery_replace(
    const char *request_json, const char *words_json, const char *file_text, const char *passphrase,
    const char *new_words_json, const uint8_t *group_key, size_t group_key_len);

/* The picker. request_json adds "app_version". {"ok":true,"snapshots":[{"id","series","kind","created_at","bytes",
 * "device_name"|null,"state":"openable"|"newer"|"unreadable"}]}, newest first; empty is not an error. A plan with no
 * hosted backups is the server's code "not_available" or "not_rolled_out". */
char *whimbrel_backup_restore_list(const char *request_json, const uint8_t *group_key, size_t group_key_len);

/* The dry run. request_json adds snapshot_id, app_version, cache_dir. cancel is from whimbrel_backup_cancel_new (or NULL).
 * progress gets {"phase":"check","bytes_done":n}. {"ok":true,"chunks","rows"} or a code ("damaged", "incomplete",
 * "newer_than_this_app", "offline", "cancelled", ...). */
char *whimbrel_backup_restore_check(
    const char *request_json, const uint8_t *group_key, size_t group_key_len, void *cancel,
    whimbrel_backup_progress_fn progress, void *progress_ctx);

/* Builds the restored library at dest_library (must not exist) under new_library_key (32 bytes, or NULL for plain) and
 * new_device_id, runs the owed client cleanup, removes the piece cache on success. request_json adds snapshot_id,
 * app_version, dest_library, models_dir, new_device_id, cache_dir. progress gets {"phase":"restore","bytes_done":n}.
 * {"ok":true,"rows","tables_loaded"}. The current library is not touched; a failure keeps the cache for a retry. */
char *whimbrel_backup_restore_run(
    const char *request_json, const uint8_t *group_key, size_t group_key_len, const uint8_t *new_library_key,
    size_t new_library_key_len, void *cancel, whimbrel_backup_progress_fn progress, void *progress_ctx);

/* Removes the piece cache of a restore the person gave up on: {"ok":true}. */
char *whimbrel_backup_restore_clear_cache(const char *cache_dir);

/* The switch onto a restored library (backups c4). Stage: the built library is closed, checked (integrity_check, off
 * the main thread) and marked ready; request_json: root, library, staged (relative to root), kind
 * ("new_computer" or "go_back"), now_unix_ms; library_key is the restored library's key or NULL when plain.
 * Resume: at launch, before anything opens the library; finishes or undoes a half-done switch (request_json: root,
 * now_unix_ms). Status: what is on record. Act: request_json root, now_unix_ms, action: "keep", "go_back"
 * (the next launch puts the old library back), "promoted" or "clear_ready". All answer {"ok":true,"state":null or
 * {"kind","phase","keyed","started_ms","window_ends_ms","promoted","failure","restored_is_live"}}. */
char *whimbrel_backup_swap_stage(const char *request_json, const uint8_t *library_key, size_t library_key_len);
char *whimbrel_backup_swap_resume(const char *request_json, const uint8_t *library_key, size_t library_key_len);
char *whimbrel_backup_swap_status(const char *root);
char *whimbrel_backup_swap_act(const char *request_json);

/* A backup restored over this computer's own library, then kept: puts the id the library had before the restore on the
 * list of ids this computer sends for, so edits to meetings recorded before the restore reach the other computers.
 * root is the data folder; its swap marker must say a "go_back" restore that was "kept", or nothing is listed (on a
 * new computer the old computer can come back with that id, and rows would be lost). Core refuses after a Start
 * fresh. Call before sync starts, at Keep and at every launch; safe to call again. {"ok":true,"listed":bool}.
 * NULL for a null store. */
char *whimbrel_backup_list_kept_former_device(StoreHandle *store, const char *root);

/* What the library knows about the computer device_id: {"ok":true,"former":bool,"restored_from":bool}. former: an id
 * this computer had before, whose meetings it still sends whole. restored_from: the computer the library was restored
 * from, whose meetings' titles and summaries go up as edits under this computer's id. NULL for a null store. */
char *whimbrel_backup_device_standing(StoreHandle *store, const char *device_id);

/* ---- MCP relay (macOS and Windows builds only) ----
 * What the app calls so a cloud MCP client can reach this computer at https://<label>.mcp.whimbrelapp.com:
 * a label, a ticket and a certificate from the Whimbrel Worker, which the app then hands to the MCP server
 * over its admin channel. JSON in, JSON out, blocking: call off the main thread. Every request_json has
 * base_url, id_token, device_public_key and device_secret_key (this device's sync secret key, standard base64;
 * it opens the Worker's device challenge in this process and is never sent). A failure is {"error":"<code>"} with one of plus_required,
 * not_signed_in, network, acme_failed, dns_timeout, bad_request, relay_not_enabled,
 * not_found (a Worker with no relay routes) and nothing more.
 * The ticket and certificate results hold secrets: free them with whimbrel_core_free_secret_string. */

/* {"enabled":true} or {"enabled":false}: whether this account may use the relay (the Worker's allow-list).
 * Any {"error":...} means the answer is unknown. Makes no label. */
char *whimbrel_mcp_relay_status(const char *request_json);

/* {"label":"..."}: this device's label, made on the first call. */
char *whimbrel_mcp_relay_label(const char *request_json);

/* {"ticket":"...","exp_unix":n}, or {"error":"plus_required"} when the account is not on Plus. */
char *whimbrel_mcp_relay_ticket(const char *request_json);

/* A certificate for <label>.mcp.whimbrelapp.com from the ACME directory at directory_url (Let's Encrypt
 * staging for development, production for real use), with a fresh P-256 key, answered by DNS-01 through the
 * Worker. The challenge record is cleared afterwards on success, on failure and on an internal error; a
 * failed clear is not reported (the next issuance replaces the record). Can take a few minutes. request_json
 * adds label (exactly as whimbrel_mcp_relay_label gave it), directory_url and optionally doh_resolver_url.
 * {"cert_chain_pem":"...","key_pem":"...","not_after_unix":n}. The key comes back this once: keep it in the
 * keychain. */
char *whimbrel_mcp_relay_issue_cert(const char *request_json);

/* {"ok":true}: gives this device's label back. */
char *whimbrel_mcp_relay_release(const char *request_json);

#endif /* WHIMBREL_CORE_H */
