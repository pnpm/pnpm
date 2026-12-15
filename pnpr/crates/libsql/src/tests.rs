use crate::{
    is_transaction_conflict,
    is_unique_violation,
};
use libsql::Error as LibsqlError;

fn hrana(message: &str) -> LibsqlError {
    LibsqlError::Hrana(std::io::Error::other(message.to_string()).into())
}

#[test]
fn a_lock_reported_by_its_message_alone_is_a_conflict() {
    assert!(is_transaction_conflict(&hrana("SQLite failure: `database is locked`")));
    assert!(is_transaction_conflict(&hrana("SQLite failure: `database table is locked`")));
    assert!(!is_transaction_conflict(&hrana("SQLite failure: `UNIQUE constraint failed`")));
}

#[test]
fn only_uniqueness_constraints_are_unique_violations() {
    let sqlite = |code, message: &str| LibsqlError::SqliteFailure(code, message.to_string());
    assert!(is_unique_violation(&sqlite(19, "UNIQUE constraint failed: users.username")));
    assert!(is_unique_violation(&sqlite(2067, "constraint failed")));
    assert!(is_unique_violation(&sqlite(1555, "constraint failed")));
    assert!(!is_unique_violation(&sqlite(19, "NOT NULL constraint failed: users.username")));
    assert!(!is_unique_violation(&sqlite(275, "CHECK constraint failed: status")));
    assert!(!is_unique_violation(&sqlite(787, "FOREIGN KEY constraint failed")));
    assert!(is_unique_violation(&hrana(
        r#"Error { message: "constraint failed", code: "SQLITE_CONSTRAINT_UNIQUE" }"#
    )));
    assert!(is_unique_violation(&hrana(
        r#"Error { message: "constraint failed", code: "SQLITE_CONSTRAINT_PRIMARYKEY" }"#
    )));
    assert!(!is_unique_violation(&hrana(
        r#"Error { message: "NOT NULL constraint failed: users.username", code: "SQLITE_CONSTRAINT" }"#
    )));
    assert!(!is_unique_violation(&hrana(
        r#"Error { message: "CHECK constraint failed: status", code: "SQLITE_CONSTRAINT_CHECK" }"#
    )));
}
