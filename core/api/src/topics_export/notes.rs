//! Notes in the living vault (issue 1402, task 7): `Whimbrel/Notes/<first line>.md`, the note as typed,
//! then its topics as wikilinks. One way: nothing is read back.
//!
//! Each file's frontmatter records the note, the name Whimbrel gave the file and a hash of what it wrote
//! under the frontmatter. Whimbrel overwrites, renames or removes a file only while it is still at
//! `Notes/<that name>.md` with exactly that frontmatter and that text. A file edited, renamed or moved is
//! the person's: it stays as it is, and a note that changes afterwards gets a new file beside it. A file
//! with no note id is never touched, and nor is one naming a note this library does not know.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use memory::notes::{note_title, Note};
use memory::Store;
use sha2::{Digest, Sha256};

use super::{
    check_inside, db, ensure_dir, file_stem, ioe, unique_stem, walk, write_atomic, ExportReport, Stamp, MAX_SCAN_BYTES,
};
use crate::envelope::ApiResult;

pub(super) const FOLDER: &str = "Notes";
/// The longest name before `.md`, in bytes: file systems allow 255, and [`file_stem`] counts characters.
const MAX_STEM_BYTES: usize = 200;

/// A file under Whimbrel that names a note.
struct NoteFile {
    path: PathBuf,
    stamp: Stamp,
    text: String,
    id: String,
    /// The name the note's first line gave when it was written, and the name the file was given (a
    /// second note of the same first line gets `name (2)`).
    title: String,
    name: String,
    hash: String,
    /// Where the text under the frontmatter starts.
    body_at: usize,
}

impl NoteFile {
    fn body(&self) -> &str {
        &self.text[self.body_at..]
    }

    /// Still where and as Whimbrel wrote it, so it may be overwritten, renamed or removed. `now` is what
    /// would be written today: a file already holding it is as good as unchanged (Obsidian rewrites links
    /// when a topic's file is renamed).
    fn untouched(&self, dir: &Path, now: Option<&str>) -> bool {
        self.path == dir.join(format!("{}.md", self.name))
            && self.text[..self.body_at] == header(&self.id, &self.title, &self.name, &self.hash)
            && (hash(self.body()) == self.hash || now == Some(self.body()))
    }
}

fn hash(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

fn header(id: &str, title: &str, name: &str, hash: &str) -> String {
    format!("---\nwhimbrel_note_id: {id}\nwhimbrel_title: \"{title}\"\nwhimbrel_file: \"{name}\"\nwhimbrel_hash: {hash}\n---\n")
}

fn parse(path: PathBuf, stamp: Stamp, text: String) -> Option<NoteFile> {
    let mut lines = text.strip_prefix('\u{FEFF}').unwrap_or(&text).split_inclusive('\n');
    let mut at = text.len() - text.strip_prefix('\u{FEFF}').unwrap_or(&text).len();
    let first = lines.next()?;
    if first.trim_end() != "---" {
        return None;
    }
    at += first.len();
    let (mut id, mut title, mut name, mut hash) = (None, String::new(), String::new(), String::new());
    for line in lines {
        at += line.len();
        let line = line.trim_end();
        if line == "---" {
            return Some(NoteFile { id: id?, title, name, hash, body_at: at, path, stamp, text });
        }
        let Some((key, value)) = line.split_once(": ") else { continue };
        let value = value.trim().trim_matches('"').to_string();
        match key {
            "whimbrel_note_id" => id = Some(value),
            "whimbrel_title" => title = value,
            "whimbrel_file" => name = value,
            "whimbrel_hash" => hash = value,
            _ => {}
        }
    }
    None
}

/// Whether the start of the file at `path` holds a note's id, as its frontmatter does.
fn names_a_note(path: &Path) -> bool {
    let mut head = Vec::new();
    let read = fs::File::open(path).and_then(|f| f.take(4096).read_to_end(&mut head));
    read.is_ok() && head.windows(KEY.len()).any(|w| w == KEY)
}

const KEY: &[u8] = b"whimbrel_note_id:";

/// The file name the first line gives, without `.md`: safe on every system.
fn base_stem(body: &str) -> String {
    let mut stem = file_stem(&note_title(body));
    let mut end = stem.len().min(MAX_STEM_BYTES);
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    stem.truncate(end);
    stem.trim_end_matches(['.', ' ']).to_string()
}

/// What goes under the frontmatter. A topic with no file yet (the export writes one once the topic has
/// enough in it) is linked by the name its file would get; that name is added to `used`, so no note takes it.
fn render(store: &Store, note: &Note, topics: &HashMap<i64, String>, used: &mut HashSet<String>) -> ApiResult<String> {
    let mut out = note.body.clone();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    let links: Vec<String> = store
        .note_topics(&note.id)
        .map_err(|_| crate::envelope::ApiError::ProviderFailure)?
        .iter()
        .map(|t| {
            let stem = topics.get(&t.topic_id).cloned().unwrap_or_else(|| file_stem(&t.name));
            used.insert(stem.to_lowercase());
            format!("- [[{stem}]]\n")
        })
        .collect();
    if !links.is_empty() {
        out.push_str("\n## Topics\n");
        out.push_str(&links.concat());
    }
    Ok(out)
}

/// Brings `wh/Notes` up to date. `topics` is each live topic's file name, `used` every name taken under
/// `wh` (lower case). Returns the files it keeps current, so a change to one is seen next tick.
pub(super) fn write(
    store: &Store,
    wh: &Path,
    topics: &HashMap<i64, String>,
    used: &mut HashSet<String>,
    report: &mut ExportReport,
) -> ApiResult<Vec<PathBuf>> {
    let dir = wh.join(FOLDER);
    // Every file that names a note, wherever the person may have put it.
    // ponytail: opened on every run that is not skipped; cache by stamp, as topic files are, if vaults grow large.
    let mut paths = vec![];
    walk(wh, &mut paths).map_err(ioe)?;
    let mut files: HashMap<String, Vec<NoteFile>> = HashMap::new();
    for path in paths {
        let Ok(meta) = fs::metadata(&path) else { continue };
        if meta.len() > MAX_SCAN_BYTES {
            continue;
        }
        // The rest of the vault (topics, people, meetings, the person's own) is not read whole.
        if !names_a_note(&path) {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else { continue };
        if let Some(f) = parse(path, Stamp::of(&meta), text) {
            files.entry(f.id.clone()).or_default().push(f);
        }
    }

    let mut expected = vec![];
    // Oldest first, so of two notes with one first line the older keeps the plain name.
    let mut live = store.list_notes(None, 0, usize::MAX).map_err(db)?;
    live.sort_by(|a, b| a.created_ms.cmp(&b.created_ms).then_with(|| a.id.cmp(&b.id)));
    // All rendered first, so every linked topic's name is taken before a note is named.
    let mut rendered = vec![];
    for summary in live {
        let Some(note) = store.get_note(&summary.id).map_err(db)? else { continue };
        let body = render(store, &note, topics, used)?;
        rendered.push((note, body));
    }
    for (note, body) in rendered {
        let written = hash(&body);
        let base = base_stem(&note.body);
        let found = files.remove(&note.id).unwrap_or_default();
        let (path, name, old) = match found.iter().find(|f| f.untouched(&dir, Some(&body))) {
            Some(f) if f.title != base => {
                used.remove(&f.name.to_lowercase());
                // A change of capitals alone is the same name to most disks.
                // (On a disk that tells capitals apart, the new spelling can be another file.)
                let taken = fs::read_dir(&dir)
                    .map_err(ioe)?
                    .any(|entry| entry.is_ok_and(|x| x.file_name().to_str() == Some(&format!("{base}.md"))));
                let name = if base.to_lowercase() == f.name.to_lowercase() && !taken {
                    used.insert(base.to_lowercase());
                    base.clone()
                } else {
                    unique_stem(&base, used, &dir)
                };
                (dir.join(format!("{name}.md")), name, Some(f))
            }
            Some(f) => (f.path.clone(), f.name.clone(), Some(f)),
            // Only the person's files hold it, and it has not changed since one was written.
            None if found.iter().any(|f| f.hash == written) => {
                report.unchanged += 1;
                continue;
            }
            None => {
                ensure_dir(&dir).map_err(ioe)?;
                let name = unique_stem(&base, used, &dir);
                (dir.join(format!("{name}.md")), name, None)
            }
        };
        let content = header(&note.id, &base, &name, &written) + &body;
        check_inside(wh, &dir, &path).map_err(ioe)?;
        if let Some(f) = old {
            if f.path == path && f.text == content {
                report.unchanged += 1;
                expected.push(path);
                continue;
            }
            if !f.stamp.still_current(&f.path) {
                report.deferred += 1;
                continue;
            }
            if f.path != path {
                fs::rename(&f.path, &path).map_err(ioe)?;
            }
        }
        write_atomic(&path, &content).map_err(ioe)?;
        report.written += 1;
        expected.push(path);
    }

    // Notes deleted here or for good. A file naming any other note is left alone.
    for (id, found) in files {
        if !store.note_was_deleted(&id).map_err(db)? {
            continue;
        }
        for f in found.iter().filter(|f| f.untouched(&dir, None)) {
            if !f.stamp.still_current(&f.path) {
                report.deferred += 1;
                continue;
            }
            check_inside(wh, &dir, &f.path).map_err(ioe)?;
            fs::remove_file(&f.path).map_err(ioe)?;
            report.deleted += 1;
        }
    }
    Ok(expected)
}

#[cfg(test)]
mod tests {
    use super::super::update_vault;
    use super::*;
    use crate::your_data::NOTES_ON;

    const DEV: &str = "dev-a";
    const NOW: i64 = 1_700_000_000_000;

    struct Env {
        _d: tempfile::TempDir,
        store: Store,
        root: PathBuf,
    }

    fn env() -> Env {
        NOTES_ON.with(|c| c.set(Some(true)));
        let d = tempfile::tempdir().unwrap();
        let store = Store::open(&d.path().join("m.db"), d.path()).unwrap();
        let root = d.path().join("vault");
        fs::create_dir_all(&root).unwrap();
        Env { _d: d, store, root }
    }

    impl Env {
        fn note(&self, body: &str, at: i64) -> String {
            self.store.create_note(body, DEV, at).unwrap().id
        }
        fn save(&self, id: &str, body: &str) {
            self.store.save_note(id, body, DEV, NOW).unwrap();
        }
        fn run(&self) -> ExportReport {
            update_vault(&self.store, &self.root, NOW).unwrap()
        }
        fn path(&self, name: &str) -> PathBuf {
            self.root.join("Whimbrel").join(FOLDER).join(name)
        }
        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.path(name)).unwrap_or_else(|e| panic!("{name}: {e}; have {:?}", self.files()))
        }
        fn files(&self) -> Vec<String> {
            let mut out: Vec<String> = fs::read_dir(self.root.join("Whimbrel").join(FOLDER))
                .map(|d| d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect())
                .unwrap_or_default();
            out.sort();
            out
        }
    }

    #[test]
    fn a_note_is_written_as_typed_with_its_topics_as_links_and_only_while_the_switch_is_on() {
        let e = env();
        let topic = e.store.create_seed_topic("Acme", &[], None).unwrap();
        let id = e.note("Call with the landlord\n\n- **ask** about the deposit", NOW);
        e.store.file_note(&id, &topic.key, NOW).unwrap();

        NOTES_ON.with(|c| c.set(Some(false)));
        // A topic with enough in it for a file, so what that file says can be checked.
        let second = e.note("Second filed note\nbody", NOW);
        e.store.file_note(&second, &topic.key, NOW).unwrap();
        // Notes alone give a topic no file: two other members do.
        let db = rusqlite::Connection::open(e._d.path().join("m.db")).unwrap();
        for n in [1, 2] {
            db.execute(
                "INSERT INTO topic_source (kind, ref_id, ts_unix_ms, title, indexed_at_unix_ms) VALUES ('episode', ?1, ?2, 'Draft deck', 0)",
                [n, NOW],
            )
            .unwrap();
            db.execute("INSERT INTO topic_member (topic_id, source_id, origin) VALUES (?1, ?2, 'auto')", [topic.topic_id, db.last_insert_rowid()]).unwrap();
        }
        e.run();
        assert!(!e.root.join("Whimbrel").join(FOLDER).exists());
        let page = fs::read_to_string(e.root.join("Whimbrel/Topics/Acme.md")).unwrap();
        assert!(!page.contains("Call with the landlord") && !page.contains("Second filed note"), "{page}");
        e.store.delete_note(&second, DEV, NOW + 1).unwrap();

        NOTES_ON.with(|c| c.set(Some(true)));
        // The database did not change: a new run all the same, since nothing was remembered for this path.
        e.store.save_note(&id, "Call with the landlord\n\n- **ask** about the lease", DEV, NOW).unwrap();
        e.run();
        let text = e.read("Call with the landlord.md");
        assert!(text.starts_with(&format!("---\nwhimbrel_note_id: {id}\n")), "{text}");
        assert!(text.ends_with("---\nCall with the landlord\n\n- **ask** about the lease\n\n## Topics\n- [[Acme]]\n"), "{text}");
        // The topic's name is its own, whether or not it has a file yet: no note takes it.
        e.note("Acme\nnot the topic", NOW + 1);
        e.run();
        assert!(e.files().contains(&"Acme (2).md".to_string()), "{:?}", e.files());
        let before = fs::metadata(e.path("Call with the landlord.md")).unwrap().modified().unwrap();
        e.run();
        assert_eq!(fs::metadata(e.path("Call with the landlord.md")).unwrap().modified().unwrap(), before);
    }

    #[test]
    fn any_first_line_gives_a_safe_and_distinct_file_name() {
        let e = env();
        let lines = [
            "../../etc/passwd".to_string(),
            "a/b\\c".to_string(),
            "...".to_string(),
            "CON".to_string(),
            "con.txt".to_string(),
            "LPT1 . notes".to_string(),
            "Nul".to_string(),
            "a".repeat(300),
            "\u{1F600}".repeat(300),
            "Plan".to_string(),
            "plan".to_string(),
            "PLAN".to_string(),
        ];
        for (i, line) in lines.iter().enumerate() {
            e.note(&format!("{line}\nbody {i}"), NOW + i as i64);
        }
        e.run();
        let files = e.files();
        assert_eq!(files.len(), lines.len(), "{files:?}");
        let mut folded: Vec<String> = files.iter().map(|f| f.to_lowercase()).collect();
        folded.dedup();
        assert_eq!(folded.len(), lines.len(), "no two differ only in capitals: {files:?}");
        for f in &files {
            assert!(f.len() <= 255 && !f.starts_with('.') && !f.contains(['/', '\\']), "{f}");
            let device = f.split('.').next().unwrap().trim_end().to_ascii_uppercase();
            assert!(!["CON", "NUL", "LPT1"].contains(&device.as_str()), "{f}");
        }
        for name in ["Plan.md", "plan (2).md", "PLAN (3).md", "CON_.md", "con_.txt.md", "Untitled.md"] {
            assert!(files.iter().any(|f| f == name), "{name}: {files:?}");
        }
        // Nothing was written outside the folder.
        assert!(!e.root.parent().unwrap().join("etc").exists() && !e.root.join("etc").exists());
        // And a second run renames nothing.
        e.store.save_note(&e.note("another", NOW + 99), "another one", DEV, NOW + 99).unwrap();
        e.run();
        assert_eq!(e.files().len(), lines.len() + 1);
    }

    #[test]
    fn a_changed_first_line_renames_the_file() {
        let e = env();
        let id = e.note("Offsite\nvenue", NOW);
        e.run();
        e.save(&id, "Offsite 2027\nvenue");
        e.run();
        assert_eq!(e.files(), ["Offsite 2027.md"]);
        // Capitals alone.
        e.save(&id, "OFFSITE 2027\nvenue");
        e.run();
        assert_eq!(e.files(), ["OFFSITE 2027.md"]);
        assert!(e.read("OFFSITE 2027.md").ends_with("OFFSITE 2027\nvenue\n"));
    }

    #[test]
    fn a_deleted_notes_file_goes_only_if_the_person_did_not_change_it() {
        let e = env();
        let ids: Vec<String> = ["plain", "edited", "tagged", "renamed", "moved", "purged", "purged edited"]
            .iter()
            .enumerate()
            .map(|(i, t)| e.note(t, NOW + i as i64))
            .collect();
        e.run();
        fs::write(e.path("edited.md"), e.read("edited.md") + "my addition\n").unwrap();
        fs::write(e.path("tagged.md"), e.read("tagged.md").replacen("---\n", "---\ntags: [x]\n", 1)).unwrap();
        fs::rename(e.path("renamed.md"), e.path("mine.md")).unwrap();
        fs::create_dir(e.path("Kept")).unwrap();
        fs::rename(e.path("moved.md"), e.path("Kept/moved.md")).unwrap();
        fs::write(e.path("purged edited.md"), e.read("purged edited.md") + "my addition\n").unwrap();
        for id in &ids[..5] {
            e.store.delete_note(id, DEV, NOW + 100).unwrap();
        }
        for id in &ids[5..] {
            let item = e.store.notes_in_window(0, i64::MAX, 100).unwrap().into_iter().find(|n| &n.note_id == id).unwrap().id;
            e.store.delete_client_item(memory::ClientItemKind::Note, &item.to_string()).unwrap();
        }
        assert_eq!(e.run().deleted, 2);
        assert_eq!(e.files(), ["Kept", "edited.md", "mine.md", "purged edited.md", "tagged.md"]);
        assert!(e.path("Kept/moved.md").exists());
    }

    #[test]
    fn a_file_the_person_changed_is_left_and_a_changed_note_gets_a_new_one() {
        let e = env();
        let id = e.note("Offsite\nvenue", NOW);
        e.run();
        let theirs = e.read("Offsite.md") + "my addition\n";
        fs::write(e.path("Offsite.md"), &theirs).unwrap();
        e.run();
        assert_eq!(e.files(), ["Offsite.md"], "the note did not change: no second file");
        e.save(&id, "Offsite\nbudget");
        e.run();
        assert_eq!(e.files(), ["Offsite (2).md", "Offsite.md"]);
        assert_eq!(e.read("Offsite.md"), theirs);
        assert!(e.read("Offsite (2).md").ends_with("Offsite\nbudget\n"));
        // The new file is Whimbrel's and is the one kept current.
        e.save(&id, "Offsite\nfinal");
        e.run();
        assert_eq!(e.files(), ["Offsite (2).md", "Offsite.md"]);
        assert!(e.read("Offsite (2).md").ends_with("Offsite\nfinal\n"));
    }

    #[test]
    fn files_whimbrel_did_not_write_are_never_touched() {
        let e = env();
        fs::create_dir_all(e.root.join("Whimbrel").join(FOLDER)).unwrap();
        fs::write(e.path("Offsite.md"), "mine\n").unwrap();
        let stranger = header("0123", "Gone", "Gone", &hash("from another library\n")) + "from another library\n";
        fs::write(e.path("Gone.md"), &stranger).unwrap();
        let id = e.note("Offsite\nvenue", NOW);
        e.run();
        e.store.delete_note(&id, DEV, NOW + 1).unwrap();
        e.run();
        assert_eq!(e.files(), ["Gone.md", "Offsite.md"]);
        assert_eq!((e.read("Offsite.md"), e.read("Gone.md")), ("mine\n".to_string(), stranger));
    }
}
