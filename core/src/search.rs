//! The search index of one space, as decision ZIB0008 describes: SQLite with FTS5 for text, plain
//! tables for filter fields and backlinks.

use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use crate::body;
use crate::schema::{self, SearchMode, Value};
use crate::space::FileHash;
use crate::{Id, Result, Space};

mod query;
pub mod saved;
mod snippets;
mod structured;
mod timestamp;

pub use structured::{Sort, search_indexes};

/// Marks the start of a match in a snippet, for the app to highlight.
pub const MATCH_START: char = '\u{2}';
/// Marks the end of a match in a snippet.
pub const MATCH_END: char = '\u{3}';

const ARCHIVED_FIELD: &str = "archived";
const ID_FIELD: &str = "id";
const TYPE_FIELD: &str = "type";

/// Searchable field names and built-in metadata names for the supplied spaces.
pub fn field_names<'a>(indexes: impl IntoIterator<Item = &'a Index>) -> Vec<String> {
    let mut names = BTreeSet::from([
        ARCHIVED_FIELD,
        "created-at",
        ID_FIELD,
        "project",
        TYPE_FIELD,
        "updated-at",
    ]);
    for index in indexes {
        for ty in &index.types {
            names.extend(ty.fields.iter().filter_map(|(name, def)| {
                (def.search != SearchMode::None).then_some(name.as_str())
            }));
        }
    }
    names.into_iter().map(str::to_owned).collect()
}

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS notes (
        id TEXT PRIMARY KEY,
        type TEXT NOT NULL,
        title TEXT NOT NULL,
        updated INTEGER NOT NULL,
        archived INTEGER NOT NULL DEFAULT 0
    );
    CREATE VIRTUAL TABLE IF NOT EXISTS text USING fts5(
        id UNINDEXED, title, body, fields, tokenize = 'unicode61 remove_diacritics 2'
    );
    CREATE TABLE IF NOT EXISTS filters (
        note TEXT NOT NULL,
        field TEXT NOT NULL,
        text TEXT,
        number INTEGER
    );
    CREATE INDEX IF NOT EXISTS filters_text ON filters (field, text);
    CREATE INDEX IF NOT EXISTS filters_number ON filters (field, number);
    CREATE INDEX IF NOT EXISTS filters_note ON filters (note);
    CREATE VIRTUAL TABLE IF NOT EXISTS field_text USING fts5(
        note UNINDEXED, field UNINDEXED, content, tokenize = 'unicode61 remove_diacritics 2'
    );
    CREATE TABLE IF NOT EXISTS field_text_rows (rowid INTEGER PRIMARY KEY, note TEXT NOT NULL);
    CREATE INDEX IF NOT EXISTS field_text_note ON field_text_rows (note);
    CREATE TABLE IF NOT EXISTS links (source TEXT NOT NULL, target TEXT NOT NULL);
    CREATE INDEX IF NOT EXISTS links_target ON links (target);
    CREATE INDEX IF NOT EXISTS links_source ON links (source);
";

const INSERT_FILTER: &str =
    "INSERT INTO filters (note, field, text, number) VALUES (?1, ?2, ?3, ?4)";

/// One result of a search.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Hit {
    pub archived: bool,
    pub id: Id,
    /// The note's title as plain text.
    pub title: String,
    pub type_name: String,
    /// Every matching passage, preserving match markers.
    pub snippets: Vec<String>,
    /// Words around the matches, with each match between `MATCH_START` and `MATCH_END`.
    pub snippet: String,
}

/// A space's search index.
pub struct Index {
    db: Connection,
    types: Vec<schema::TypeDef>,
}

/// Finds notes by title word prefixes across spaces, preferring exact titles and recent edits.
/// A blank query lists the most recently edited notes.
pub fn search_titles<'a>(
    indexes: impl IntoIterator<Item = (Id, &'a Index)>,
    query: &str,
    limit: usize,
) -> Result<Vec<(Id, Hit)>> {
    let query = query.trim();
    let words = fts_query(query).map(|words| format!("title : ({words})"));
    if words.is_none() && !query.is_empty() {
        return Ok(Vec::new());
    }
    let sql = if words.is_some() {
        "SELECT n.id, n.title, n.updated, n.title = ?2 COLLATE NOCASE AS exact, n.type, n.archived \
            FROM text JOIN notes n ON n.id = text.id WHERE text MATCH ?1 \
            ORDER BY n.archived, exact DESC, n.updated DESC, n.id LIMIT ?3"
    } else {
        "SELECT id, title, updated, 0, type, archived FROM notes \
            ORDER BY archived, updated DESC, id LIMIT ?1"
    };
    let sql_limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let mut hits = Vec::new();
    for (space, index) in indexes {
        let mut statement = index.db.prepare_cached(sql)?;
        let mut rows = if let Some(words) = &words {
            statement.query(params![words, query, sql_limit])?
        } else {
            statement.query([sql_limit])?
        };
        while let Some(row) = rows.next()? {
            let note = Id::parse(&row.get::<_, String>(0)?)?;
            let title: String = row.get(1)?;
            let updated: i64 = row.get(2)?;
            let exact: bool = row.get(3)?;
            let type_name: String = row.get(4)?;
            let archived: bool = row.get(5)?;
            hits.push((archived, Reverse(exact), Reverse(updated), note, space, title, type_name));
        }
    }
    hits.sort_unstable();
    hits.truncate(limit);
    Ok(hits
        .into_iter()
        .map(|(archived, _, _, id, space, title, type_name)| {
            (
                space,
                Hit {
                    archived,
                    id,
                    title,
                    type_name,
                    snippets: Vec::new(),
                    snippet: String::new(),
                },
            )
        })
        .collect())
}

impl Index {
    /// Opens the index at `path`, creating it if it's missing.
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.pragma_update(None, "journal_mode", "wal")?;
        db.pragma_update(None, "synchronous", "normal")?;
        Self::with(db)
    }

    /// An index in memory, for tests and for spaces opened only briefly.
    pub fn in_memory() -> Result<Self> {
        Self::with(Connection::open_in_memory()?)
    }

    fn with(db: Connection) -> Result<Self> {
        db.execute_batch(SCHEMA)?;
        if !db.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('notes') WHERE name = 'archived')",
            [],
            |row| row.get::<_, bool>(0),
        )? {
            db.execute("ALTER TABLE notes ADD COLUMN archived INTEGER NOT NULL DEFAULT 0", [])?;
        }
        Ok(Self { db, types: Vec::new() })
    }

    /// Rebuilds the whole index from the space. `file_text` gives the text of a blob the machine
    /// holds, for file fields with the `text` search mode.
    pub fn rebuild(
        &mut self,
        space: &Space,
        file_text: &dyn Fn(FileHash) -> Option<String>,
    ) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute_batch(
            "DELETE FROM notes; DELETE FROM text; DELETE FROM filters; \
            DELETE FROM field_text; DELETE FROM field_text_rows; DELETE FROM links;",
        )?;
        tx.commit()?;
        self.types = space
            .doc()
            .get_map(schema::SCHEMAS)
            .keys()
            .filter_map(|name| schema::read_type(space.doc(), &name))
            .collect();
        let tree = crate::work::Tree::read(space);
        for id in space.note_ids() {
            self.update_note_rows(space, id, file_text, &tree)?;
        }
        Ok(())
    }

    /// Updates one note's rows, or removes them if the space no longer holds the note.
    pub fn update_note(
        &mut self,
        space: &Space,
        id: Id,
        file_text: &dyn Fn(FileHash) -> Option<String>,
    ) -> Result<()> {
        let previous: Option<(String, bool)> = self
            .db
            .query_row("SELECT type, archived FROM notes WHERE id = ?1", [id.to_string()], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()?;
        let current = space.note(id).ok().map(|note| {
            let archived = note.archive_source(space).is_some();
            (note.type_name, archived)
        });
        if !previous.as_ref().is_some_and(|(kind, _)| crate::work::is_work(kind))
            && !current.as_ref().is_some_and(|(kind, _)| crate::work::is_work(kind))
        {
            return self.update_note_rows(space, id, file_text, &crate::work::Tree::default());
        }
        let tree = crate::work::Tree::read(space);
        let before = self.work_signature(id)?;
        self.update_note_rows(space, id, file_text, &tree)?;
        if previous.is_some() && previous == current && before == self.work_signature(id)? {
            return Ok(());
        }
        // Include indexed work items: deleted descendants no longer appear in the current tree.
        let previous = self
            .db
            .prepare("SELECT id FROM notes WHERE type IN (?1, ?2)")?
            .query_map([schema::PROJECT, schema::TASK], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut affected: BTreeSet<_> = tree.items.keys().copied().collect();
        for key in previous {
            affected.insert(Id::parse(&key)?);
        }
        // Parent edits, moves, and deletions can change any descendant's effective fields.
        for child in affected.into_iter().filter(|child| *child != id) {
            self.update_note_rows(space, child, file_text, &tree)?;
        }
        Ok(())
    }

    fn work_signature(&self, id: Id) -> Result<Vec<(String, String)>> {
        let mut statement = self.db.prepare(
            "SELECT field, text FROM filters WHERE note = ?1 AND \
            field IN ('due-on', 'parent-id', 'project', 'scheduled-on', \
            'status', 'waiting-for') AND text IS NOT NULL \
            ORDER BY field, text",
        )?;
        Ok(statement
            .query_map([id.to_string()], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn update_note_rows(
        &mut self,
        space: &Space,
        id: Id,
        file_text: &dyn Fn(FileHash) -> Option<String>,
        tree: &crate::work::Tree,
    ) -> Result<()> {
        let key = id.to_string();
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM notes WHERE id = ?1", [&key])?;
        tx.execute("DELETE FROM text WHERE id = ?1", [&key])?;
        tx.execute("DELETE FROM filters WHERE note = ?1", [&key])?;
        tx.execute(
            "DELETE FROM field_text WHERE rowid IN (
                SELECT rowid FROM field_text_rows WHERE note = ?1
            )",
            [&key],
        )?;
        tx.execute("DELETE FROM field_text_rows WHERE note = ?1", [&key])?;
        tx.execute("DELETE FROM links WHERE source = ?1", [&key])?;
        if let Ok(note) = space.note(id) {
            let archived = note.archive_source(space).is_some();
            let title = space.title(id)?.plain;
            let mut texts = vec![note.type_name.clone()];
            if let Some(ty) = schema::read_type(space.doc(), &note.type_name) {
                for (name, def) in &ty.fields {
                    if def.search == SearchMode::None
                        || matches!(name.as_str(), "created-at" | "updated-at")
                        || archived && matches!(name.as_str(), "due-on" | "scheduled-on")
                    {
                        continue;
                    }
                    let value = search_value(tree, &note, name, def);
                    let Some(value) = value else {
                        continue;
                    };
                    let mut content = Vec::new();
                    for item in flatten(value) {
                        if def.search == SearchMode::Text {
                            match &item {
                                Value::File(hash) => content.extend(file_text(*hash)),
                                other => content.extend(text_of(other)),
                            }
                        }
                        let (text, number) = filter_of(&item);
                        tx.execute(INSERT_FILTER, params![key, name, text, number])?;
                    }
                    if !content.is_empty() {
                        tx.execute(
                            "INSERT INTO field_text (note, field, content) VALUES (?1, ?2, ?3)",
                            params![key, name, content.join("\n\n")],
                        )?;
                        tx.execute(
                            "INSERT INTO field_text_rows (rowid, note) VALUES (?1, ?2)",
                            params![tx.last_insert_rowid(), key],
                        )?;
                        texts.extend(content);
                    }
                }
            }
            for (field, timestamp) in
                [("created-at", note.meta.created_at), ("updated-at", note.meta.updated_at)]
            {
                tx.execute(INSERT_FILTER, params![key, field, Option::<String>::None, timestamp])?;
            }
            for project in tree.projects(id) {
                tx.execute(
                    INSERT_FILTER,
                    params![key, "project", project.to_string(), Option::<i64>::None],
                )?;
            }
            tx.execute(
                "INSERT INTO notes (id, type, title, updated, archived) \
                VALUES (?1, ?2, ?3, ?4, ?5)",
                params![key, note.type_name, title, note.meta.updated_at, archived],
            )?;
            tx.execute(
                "INSERT INTO text (id, title, body, fields) VALUES (?1, ?2, ?3, ?4)",
                params![key, title, note.body, texts.join("\n\n")],
            )?;
            for target in body::link_targets(&note.body) {
                tx.execute(
                    "INSERT INTO links (source, target) VALUES (?1, ?2)",
                    [&key, &target.to_string()],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Notes that match every word of `query`, each as a prefix, best matches first.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<Hit>> {
        self.search_words(query, limit, false)
    }

    /// Finds word prefixes for the link picker, with archived notes after active matches.
    pub fn search_including_archived(&self, query: &str, limit: usize) -> Result<Vec<Hit>> {
        self.search_words(query, limit, true)
    }

    fn search_words(&self, query: &str, limit: usize, include_archived: bool) -> Result<Vec<Hit>> {
        let Some(query) = fts_query(query) else {
            return Ok(Vec::new());
        };
        let excerpt = snippets::highlight("text", &[1, 2, 3], "?2", "?3");
        let sql = format!(
            "SELECT n.id, n.title, {excerpt}, n.type, n.archived \
              FROM text JOIN notes n ON n.id = text.id \
              WHERE text MATCH ?1 AND (?5 OR NOT n.archived) \
              ORDER BY n.archived, bm25(text, 0.0, 10.0, 1.0, 1.0) LIMIT ?4"
        );
        let mut statement = self.db.prepare(&sql)?;
        let hits = statement
            .query_map(
                params![
                    query,
                    MATCH_START.to_string(),
                    MATCH_END.to_string(),
                    i64::try_from(limit).unwrap_or(i64::MAX),
                    include_archived
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, bool>(4)?,
                    ))
                },
            )?
            .filter_map(|row| {
                let (id, title, highlighted, type_name, archived) = row.ok()?;
                let snippets = snippets::collect([highlighted]);
                let snippet = snippets.first().cloned().unwrap_or_default();
                Some(Hit {
                    archived,
                    id: Id::parse(&id).ok()?,
                    title,
                    type_name,
                    snippets,
                    snippet,
                })
            })
            .collect();
        Ok(hits)
    }

    /// The notes whose bodies link to `target`.
    pub fn backlinks(&self, target: Id) -> Result<Vec<Id>> {
        let mut statement =
            self.db.prepare("SELECT DISTINCT source FROM links WHERE target = ?1")?;
        let ids = statement
            .query_map([target.to_string()], |row| row.get::<_, String>(0))?
            .filter_map(|id| Id::parse(&id.ok()?).ok())
            .collect();
        Ok(ids)
    }

    /// The plain title the index holds for a note.
    pub fn title(&self, id: Id) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row("SELECT title FROM notes WHERE id = ?1", [id.to_string()], |row| row.get(0))
            .optional()?)
    }
}

fn search_value(
    tree: &crate::work::Tree,
    note: &crate::space::Note,
    name: &str,
    def: &schema::FieldDef,
) -> Option<Value> {
    let id = note.id;
    if let Some(item) = tree.items.get(&id) {
        match name {
            "due-on" | "scheduled-on" => tree.date(id, name).map(|d| Value::Date(d.value)),
            "parent-id" if note.is_task_occurrence() => None,
            "parent-id" => item.parent.map(Value::Link),
            "completed-on" | "skipped-on" | "superseded-on" => {
                item.explicit_date(name).map(Value::Date)
            }
            "recurrence-on" => {
                tree.occurrences.get(&id).map(|occurrence| Value::Date(occurrence.day.to_string()))
            }
            "series-id" => {
                tree.occurrences.get(&id).map(|occurrence| Value::Link(occurrence.series))
            }
            "status" => tree.status(id).map(|status| Value::Choice(status.value)),
            "waiting-for" => tree.status(id).and_then(|status| status.waiting_for).map(Value::Text),
            _ => note.fields.get(name).and_then(|v| Value::from_loro(def, v)),
        }
    } else {
        note.fields.get(name).and_then(|v| Value::from_loro(def, v))
    }
}

fn flatten(value: Value) -> Vec<Value> {
    match value {
        Value::List(items) => items,
        other => vec![other],
    }
}

fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::Text(s) | Value::Decimal(s) | Value::Date(s) | Value::Time(s) | Value::Choice(s) => {
            Some(s.clone())
        }
        Value::Integer(n) | Value::Timestamp(n) => Some(n.to_string()),
        Value::Boolean(b) => Some(b.to_string()),
        Value::Link(_) | Value::File(_) | Value::List(_) => None,
    }
}

/// A filter value as text for exact matches and sorting, or as a number for ranges.
fn filter_of(value: &Value) -> (Option<String>, Option<i64>) {
    match value {
        Value::Boolean(b) => (None, Some(i64::from(*b))),
        Value::Decimal(s) => (Some(query::decimal_key(s)), None),
        Value::Integer(n) | Value::Timestamp(n) => (None, Some(*n)),
        Value::Link(id) => (Some(id.to_string()), None),
        Value::Time(s) => (Some(query::time_key(s)), None),
        other => (text_of(other), None),
    }
}

/// Turns what the owner typed into an FTS5 query that matches every word as a prefix.
fn fts_query(text: &str) -> Option<String> {
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{w}\"*"))
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archived_notes_sort_after_active_matches_across_spaces_before_the_limit() {
        let machine = Id::generate();
        let mut first = Space::create(machine).unwrap();
        let mut second = Space::create(machine).unwrap();
        let archived = first.create_note(schema::NOTE, "Garden\n\nOld plans").unwrap();
        let active = second.create_note(schema::NOTE, "Garden notes\n\nNew plans").unwrap();
        let local = first.create_note(schema::NOTE, "Notes\n\nGarden plans").unwrap();
        first.set_archived(archived, true).unwrap();
        let mut first_index = Index::in_memory().unwrap();
        let mut second_index = Index::in_memory().unwrap();
        first_index.rebuild(&first, &|_| None).unwrap();
        second_index.rebuild(&second, &|_| None).unwrap();
        let indexes = [(first.id().unwrap(), &first_index), (second.id().unwrap(), &second_index)];

        assert_eq!(search_titles(indexes, "Garden", 1).unwrap()[0].1.id, active);
        assert!(!search_titles(indexes, "", 2).unwrap().iter().any(|(_, hit)| hit.archived));
        assert_eq!(first_index.search("garden", 5).unwrap()[0].id, local);
        let link_matches = first_index.search_including_archived("garden", 5).unwrap();
        assert_eq!(link_matches.iter().map(|hit| hit.id).collect::<Vec<_>>(), [local, archived]);

        for sort in [Sort::Due, Sort::Modified, Sort::Recurrence, Sort::Relevance, Sort::Title] {
            let hits = search_indexes(indexes, "garden AND @archived=any", sort, 3).unwrap();
            assert!(!hits[0].1.archived && !hits[1].1.archived);
            assert_eq!(hits[2].1.id, archived);
        }
        let hits = search_indexes(indexes, "garden AND @archived=true", Sort::Title, 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].1.id, archived);
        assert!(hits[0].1.snippet.contains(MATCH_START));
        assert_eq!(search_indexes(indexes, "@archived=false", Sort::Title, 10).unwrap().len(), 2);
        assert!(search_indexes(indexes, "@archived=maybe", Sort::Title, 10).is_err());
    }

    #[test]
    fn archives_hide_work_and_its_dates_until_restored() {
        use crate::work::{ALL_TASKS_QUERY, WORK_QUERY};

        let mut space = Space::create(Id::generate()).unwrap();
        let project = space.create_work(schema::PROJECT, "Garden", None).unwrap();
        let task = space.create_work(schema::TASK, "Plant", Some(project)).unwrap();
        space.set_field(project, "scheduled-on", &Value::Date("2000-01-01".into())).unwrap();
        space.set_field(project, "due-on", &Value::Date("2000-01-01".into())).unwrap();
        let mut index = Index::in_memory().unwrap();
        index.rebuild(&space, &|_| None).unwrap();
        let id = space.id().unwrap();
        let search = |index: &Index, query: &str| {
            search_indexes([(id, index)], query, Sort::Due, 10)
                .unwrap()
                .into_iter()
                .map(|(_, hit)| hit.id)
                .collect::<Vec<_>>()
        };

        space.set_archived(project, true).unwrap();
        index.update_note(&space, project, &|_| None).unwrap();
        assert_eq!(search(&index, WORK_QUERY), [task]);
        assert_eq!(search(&index, "@archived=any AND @due-on?"), Vec::<Id>::new());
        assert_eq!(search(&index, "@archived=any AND @scheduled-on?"), Vec::<Id>::new());

        space.set_archived(task, true).unwrap();
        index.update_note(&space, task, &|_| None).unwrap();
        assert_eq!(search(&index, ALL_TASKS_QUERY), Vec::<Id>::new());
        assert_eq!(search(&index, WORK_QUERY), Vec::<Id>::new());
        assert_eq!(search(&index, "@type=task AND @archived=true"), [task]);

        space.set_archived(project, false).unwrap();
        index.update_note(&space, project, &|_| None).unwrap();
        assert_eq!(search(&index, "@archived=any AND @due-on?"), [project]);
        space.set_archived(task, false).unwrap();
        index.update_note(&space, task, &|_| None).unwrap();
        assert_eq!(search(&index, WORK_QUERY), [task]);
        assert_eq!(search(&index, "@type=task AND @due-on? AND @scheduled-on?"), [task]);
    }

    #[test]
    fn title_search_matches_only_titles_and_prioritizes_exact_matches_across_spaces() {
        let machine = Id::generate();
        let mut first = Space::create(machine).unwrap();
        let exact = first.create_note(schema::NOTE, "# Garden").unwrap();
        let mut second = Space::create(machine).unwrap();
        let prefix = second.create_note(schema::NOTE, "# Garden plans").unwrap();
        second.create_note(schema::NOTE, "# Groceries\n\nGarden supplies").unwrap();
        let mut first_index = Index::in_memory().unwrap();
        let mut second_index = Index::in_memory().unwrap();
        first_index.rebuild(&first, &|_| None).unwrap();
        second_index.rebuild(&second, &|_| None).unwrap();
        let first = first.id().unwrap();
        let second = second.id().unwrap();
        let indexes = [(second, &second_index), (first, &first_index)];

        let titles = |query, limit| {
            search_titles(indexes, query, limit)
                .unwrap()
                .into_iter()
                .map(|(space, hit)| (space, hit.id, hit.title, hit.type_name))
                .collect::<Vec<_>>()
        };
        assert_eq!(titles(" GARDEN ", 1), [(first, exact, "Garden".into(), schema::NOTE.into())]);
        assert_eq!(
            titles("garden plan", 20),
            [(second, prefix, "Garden plans".into(), schema::NOTE.into())]
        );
        assert_eq!(search_titles(indexes, "supplies", 20).unwrap(), Vec::new());
        assert_eq!(search_titles(indexes, "  ", 20).unwrap().len(), 3);
    }

    #[test]
    fn searches_note_types_and_body_text_together() {
        let mut space = Space::create(Id::generate()).unwrap();
        let video = space.create_note(schema::VIDEO, "# Garden tour\nSpring planting").unwrap();
        space.create_note(schema::NOTE, "# Groceries").unwrap();
        let mut index = Index::in_memory().unwrap();
        index.rebuild(&space, &|_| None).unwrap();

        let mention = space.create_note(schema::NOTE, "# Links\nWatch this video").unwrap();
        index.update_note(&space, mention, &|_| None).unwrap();

        let hits = index.search("video", 10).unwrap();
        assert_eq!(hits.len(), 2);
        assert!(hits.iter().any(|hit| hit.id == mention));
        assert!(hits.iter().any(|hit| {
            hit.id == video && hit.snippet.contains(&format!("{MATCH_START}video{MATCH_END}"))
        }));

        let hits = index.search("vid planting", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, video);
    }

    #[test]
    fn searches_titles_bodies_and_file_text() {
        let mut space = Space::create(Id::generate()).unwrap();
        let ideas =
            space.create_note(schema::NOTE, "# Garden ideas\nPlant tomatoes in spring.").unwrap();
        let other =
            space.create_note(schema::NOTE, &format!("Groceries\nSee [[{ideas}]].")).unwrap();
        let file = space.create_note(schema::FILE, "manual.pdf").unwrap();
        let text_hash = FileHash::of(b"text");
        space.add_file(text_hash, 4, "text/plain").unwrap();
        space.set_field(file, "text", &Value::File(text_hash)).unwrap();

        let mut index = Index::in_memory().unwrap();
        let text =
            |hash: FileHash| (hash == text_hash).then(|| "Torque the bolts carefully".to_owned());
        index.rebuild(&space, &text).unwrap();

        let hits = index.search("tomat", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, ideas);
        assert_eq!(hits[0].title, "Garden ideas");
        assert!(hits[0].snippet.contains(&format!("{MATCH_START}tomatoes{MATCH_END}")));
        assert_eq!(index.search("torque", 10).unwrap()[0].id, file);
        assert_eq!(index.backlinks(ideas).unwrap(), vec![other]);

        space.delete_note(ideas).unwrap();
        index.update_note(&space, ideas, &text).unwrap();
        assert_eq!(index.search("tomatoes", 10).unwrap(), Vec::new());
        assert_eq!(index.search("  ", 10).unwrap(), Vec::new());
    }
}
