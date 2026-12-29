use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use toml_edit::{DocumentMut, Item, Table, TableLike, value};

use super::StoreError;
use super::files::{PRIVATE_FILE, create_folder_of, replace};
use crate::config::line_number;

const FAVORITES: &str = "favorites";
const SQL: &str = "sql";

/// A query that the user saved under a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Favorite {
    pub name: String,
    pub sql: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IfExists {
    Refuse,
    Replace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveOutcome {
    Saved,
    /// Nothing changed.
    NameTaken,
}

/// Sorted by name. A missing file means no favorites.
pub fn load(path: &Path) -> Result<Vec<Favorite>, StoreError> {
    let document = read(path)?;
    let mut favorites: Vec<_> = favorites_in(&document)
        .into_iter()
        .flat_map(TableLike::iter)
        .map(|(name, favorite)| Favorite {
            name: name.to_owned(),
            sql: sql_of(favorite).unwrap_or_default().to_owned(),
        })
        .collect();
    favorites.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(favorites)
}

/// Keeps everything else in the file as the user wrote it.
pub fn save(
    path: &Path,
    favorite: &Favorite,
    if_exists: IfExists,
) -> Result<SaveOutcome, StoreError> {
    let mut document = read(path)?;
    let is_taken = favorites_in(&document).is_some_and(|table| table.contains_key(&favorite.name));
    if is_taken && if_exists == IfExists::Refuse {
        return Ok(SaveOutcome::NameTaken);
    }
    put(&mut document, favorite);
    write(path, &document)?;
    Ok(SaveOutcome::Saved)
}

/// Succeeds also if the favorite is already gone.
pub fn delete(path: &Path, name: &str) -> Result<(), StoreError> {
    let mut document = read(path)?;
    if !remove(&mut document, name) {
        return Ok(());
    }
    write(path, &document)
}

/// Returns only documents in which every favorite is valid.
fn read(path: &Path) -> Result<DocumentMut, StoreError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(error) => return Err(StoreError::read(path, error)),
    };
    parse(&text).map_err(|problem| StoreError::InvalidFavorites {
        path: path.to_owned(),
        problem,
    })
}

fn parse(text: &str) -> Result<DocumentMut, String> {
    let document: DocumentMut = text.parse().map_err(|error: toml_edit::TomlError| {
        let line = line_number(text, error.span().map_or(0, |span| span.start));
        format!("line {line}: {}", error.message())
    })?;
    for (key, item) in document.iter() {
        if key != FAVORITES {
            return Err(format!("unknown key `{key}`; expected `{FAVORITES}`"));
        }
        let favorites = item
            .as_table_like()
            .ok_or_else(|| format!("`{FAVORITES}` must be a table"))?;
        for (name, favorite) in favorites.iter() {
            check(favorite).map_err(|problem| format!("`{FAVORITES}.{name}` {problem}"))?;
        }
    }
    Ok(document)
}

fn check(favorite: &Item) -> Result<(), String> {
    let fields = favorite
        .as_table_like()
        .ok_or_else(|| format!("must be a table with `{SQL}`"))?;
    if let Some((key, _)) = fields.iter().find(|(key, _)| *key != SQL) {
        return Err(format!("has an unknown key `{key}`; expected `{SQL}`"));
    }
    match sql_of(favorite) {
        Some(_) => Ok(()),
        None => Err(format!("needs a string for `{SQL}`")),
    }
}

fn favorites_in(document: &DocumentMut) -> Option<&dyn TableLike> {
    document.get(FAVORITES)?.as_table_like()
}

fn sql_of(favorite: &Item) -> Option<&str> {
    favorite.as_table_like()?.get(SQL)?.as_str()
}

fn put(document: &mut DocumentMut, favorite: &Favorite) {
    let favorites = document
        .entry(FAVORITES)
        .or_insert_with(|| {
            let mut table = Table::new();
            // Leaves out a `[favorites]` line that says nothing.
            table.set_implicit(true);
            Item::Table(table)
        })
        .as_table_like_mut()
        .expect("a document that was read has only valid favorites");

    let mut sql = value(&favorite.sql);
    let old_sql = favorites
        .get_mut(&favorite.name)
        .and_then(Item::as_table_like_mut)
        .and_then(|fields| fields.get_mut(SQL));
    if let Some(old_sql) = old_sql {
        if let (Some(old), Some(new)) = (old_sql.as_value(), sql.as_value_mut()) {
            // Holds a comment at the end of the line.
            *new.decor_mut() = old.decor().clone();
        }
        *old_sql = sql;
        return;
    }
    let mut table = Table::new();
    table.insert(SQL, sql);
    favorites.insert(&favorite.name, Item::Table(table));
}

fn remove(document: &mut DocumentMut, name: &str) -> bool {
    let Some(favorites) = document
        .get_mut(FAVORITES)
        .and_then(Item::as_table_like_mut)
    else {
        return false;
    };
    let Some(removed) = favorites.remove(name) else {
        return false;
    };
    if let Some(comments) = removed.as_table().and_then(independent_comments) {
        let position = removed.as_table().and_then(Table::position);
        let next = favorites
            .iter_mut()
            .filter_map(|(_, item)| item.as_table_mut())
            .filter(|table| table.position() > position)
            .min_by_key(|table| table.position());
        match next {
            Some(table) => {
                let old = table.decor().prefix().and_then(|prefix| prefix.as_str());
                let prefix = format!("{comments}{}", old.unwrap_or_default());
                table.decor_mut().set_prefix(prefix);
            }
            None => {
                let trailing = document.trailing().as_str().unwrap_or_default();
                let trailing = format!("{comments}{trailing}");
                document.set_trailing(trailing);
            }
        }
    }
    true
}

/// The comments above a table, except those directly above it, which describe that table.
fn independent_comments(table: &Table) -> Option<String> {
    let above = table.decor().prefix()?.as_str()?;
    let (independent, _) = above.rsplit_once("\n\n")?;
    independent
        .contains('#')
        .then(|| format!("{independent}\n"))
}

fn write(path: &Path, document: &DocumentMut) -> Result<(), StoreError> {
    let mode = fs::metadata(path).map_or(PRIVATE_FILE, |metadata| metadata.permissions().mode());
    create_folder_of(path)
        .and_then(|()| replace(path, document.to_string().as_bytes(), mode))
        .map_err(|error| StoreError::write(path, error))
}

#[cfg(test)]
mod tests {
    use std::fs::Permissions;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    use tempfile::TempDir;

    use super::*;

    fn file(text: &str) -> (TempDir, PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("favorites.toml");
        fs::write(&path, text).unwrap();
        (folder, path)
    }

    fn favorite(name: &str, sql: &str) -> Favorite {
        Favorite {
            name: name.into(),
            sql: sql.into(),
        }
    }

    fn text(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn a_new_file_has_exactly_the_documented_format() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("hord/favorites.toml");
        assert_eq!(load(&path).unwrap(), []);
        let active = favorite("active users", "SELECT * FROM users WHERE active");
        let outcome = save(&path, &active, IfExists::Refuse).unwrap();
        assert_eq!(outcome, SaveOutcome::Saved);
        let expected = "[favorites.\"active users\"]\nsql = \"SELECT * FROM users WHERE active\"\n";
        assert_eq!(text(&path), expected);
        assert_eq!(mode(&path), 0o600);
        assert_eq!(load(&path).unwrap(), [active]);
    }

    #[test]
    fn any_name_and_query_read_back_sorted_by_name() {
        let (_folder, path) = file("");
        let favorites = [
            favorite("", "select 1"),
            favorite(
                "a.b \"c\" 日本",
                "select '\\', \"x\"\n\t-- \"\"\" '''\nfrom t;",
            ),
            favorite("z", "\nselect e'\\n'\r\n\u{1}"),
        ];
        for favorite in favorites.iter().rev() {
            save(&path, favorite, IfExists::Refuse).unwrap();
        }
        assert_eq!(load(&path).unwrap(), favorites, "{}", text(&path));
    }

    #[test]
    fn a_taken_name_is_replaced_only_on_request() {
        let original = "[favorites.a]\nsql = 'select 1' # one\n";
        let (_folder, path) = file(original);
        let new = favorite("a", "select 2");
        let outcome = save(&path, &new, IfExists::Refuse).unwrap();
        assert_eq!(outcome, SaveOutcome::NameTaken);
        assert_eq!(text(&path), original);
        save(&path, &new, IfExists::Replace).unwrap();
        assert_eq!(text(&path), "[favorites.a]\nsql = \"select 2\" # one\n");
    }

    #[test]
    fn saving_and_deleting_keep_hand_made_comments() {
        let (_folder, path) = file(
            "# Mine\n\n# the first\n[favorites.a]\nsql = 'select 1'\n\n# the second\n\
             [favorites.b] # b\n# why\nsql = 'select 2'\n\n# the end\n",
        );
        save(&path, &favorite("c", "select 3"), IfExists::Refuse).unwrap();
        delete(&path, "a").unwrap();
        delete(&path, "missing").unwrap();
        insta::assert_snapshot!(text(&path));
        delete(&path, "b").unwrap();
        delete(&path, "c").unwrap();
        assert!(text(&path).starts_with("# Mine\n"), "{}", text(&path));
        assert!(text(&path).ends_with("# the end\n"), "{}", text(&path));
    }

    #[test]
    fn every_way_to_write_the_tables_works() {
        for original in [
            "[favorites]\na = { sql = 'select 1' }\n",
            "favorites = { a = { sql = 'select 1' } }\n",
            "favorites.a.sql = 'select 1'\n",
            "[favorites]\na.sql = 'select 1'\n",
            "[favorites]\n[favorites.a]\nsql = 'select 1'",
        ] {
            let (_folder, path) = file(original);
            let b = favorite("b", "select 2");
            save(&path, &b, IfExists::Refuse).unwrap();
            let saved = load(&path).unwrap();
            assert_eq!(saved, [favorite("a", "select 1"), b.clone()], "{original}");
            delete(&path, "a").unwrap();
            assert_eq!(load(&path).unwrap(), [b], "{original}");
        }
    }

    #[test]
    fn an_invalid_file_is_an_error_and_never_overwritten() {
        for (original, problem) in [
            ("[favorites.a]\nsql = 'select", "line 2"),
            ("[favorite.a]\nsql = 'x'", "unknown key `favorite`"),
            ("favorites = 1", "must be a table"),
            ("[favorites]\na = 'select 1'", "`favorites.a` must be"),
            ("[favorites.a]", "needs a string for `sql`"),
            ("[favorites.a]\nsql = 1", "needs a string for `sql`"),
            ("[favorites.a]\nsql = ''\nx = 1", "unknown key `x`"),
        ] {
            let (_folder, path) = file(original);
            let new = favorite("b", "select 2");
            let errors = [
                load(&path).unwrap_err(),
                save(&path, &new, IfExists::Replace).unwrap_err(),
                delete(&path, "a").unwrap_err(),
            ];
            for error in errors {
                let error = error.to_string();
                assert!(error.contains("favorites.toml"), "{error}");
                assert!(error.contains(problem), "{error}");
            }
            assert_eq!(text(&path), original);
        }
    }

    #[test]
    fn unreadable_and_read_only_files_are_errors() {
        let (folder, path) = file("");
        let error = load(folder.path()).unwrap_err().to_string();
        assert!(error.contains("cannot read"), "{error}");

        fs::set_permissions(&path, Permissions::from_mode(0o400)).unwrap();
        let result = save(&path, &favorite("a", "select 1"), IfExists::Refuse);
        let error = result.unwrap_err().to_string();
        assert!(error.contains("cannot write"), "{error}");
        assert_eq!(text(&path), "");
    }

    #[test]
    fn symbolic_links_and_file_modes_survive() {
        let (folder, target) = file("");
        fs::set_permissions(&target, Permissions::from_mode(0o644)).unwrap();
        let link = folder.path().join("link.toml");
        symlink(&target, &link).unwrap();
        save(&link, &favorite("a", "select 1"), IfExists::Refuse).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(load(&target).unwrap().len(), 1);
        assert_eq!(mode(&target), 0o644);
    }
}
