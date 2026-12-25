//! Whether two files are the same database. A database is told by the id of
//! its root group, which renaming the file or changing its key keeps, and two
//! databases made apart differ in it. A merge keeps one id: the other is
//! recorded in the database, so that a file still under it is known.

use keepass::db::{CustomDataItem, CustomDataValue};
use keepass::Database;

/// Before the id of a database merged into this one, in the names of the
/// database's custom data. A name for each, so that two copies' records add up
/// in a merge; when it was written is not kept, as KDBX 4.0 has no time for it.
const MERGED: &str = "PSWM_MERGED_";

/// The ids a database goes by: its own, then those of the ones merged into it.
#[derive(Debug, Clone, PartialEq)]
pub struct Identity {
    own: String,
    merged: Vec<String>,
}

impl Identity {
    pub fn of(db: &Database) -> Identity {
        let mut merged: Vec<String> = db.meta.custom_data.keys().filter_map(|name| name.strip_prefix(MERGED)).map(str::to_string).collect();
        merged.sort();
        Identity { own: root_id(db), merged }
    }

    /// The id it has now.
    pub(crate) fn own(&self) -> &str {
        &self.own
    }

    /// As the state file keeps it ([crate::store::Known]), its own id first.
    pub(crate) fn to_ids(&self) -> Vec<String> {
        std::iter::once(&self.own).chain(&self.merged).cloned().collect()
    }

    pub(crate) fn from_ids(ids: &[String]) -> Option<Identity> {
        let (own, merged) = ids.split_first()?;
        Some(Identity { own: own.clone(), merged: merged.to_vec() })
    }

    /// Whether both are one database: under one id, or one merged into the other.
    pub fn is_same(&self, other: &Identity) -> bool {
        self.own == other.own || self.merged.contains(&other.own) || other.merged.contains(&self.own)
    }
}

fn root_id(db: &Database) -> String {
    db.root().id().uuid().simple().to_string()
}

/// Records in `db` that `other`, a database under another id, was merged into it.
pub(crate) fn record(db: &mut Database, other: &Database) {
    let id = root_id(other);
    if id != root_id(db) {
        let there = CustomDataItem { value: Some(CustomDataValue::String("1".into())), last_modification_time: None };
        db.meta.custom_data.entry(format!("{MERGED}{id}")).or_insert(there);
    }
}
