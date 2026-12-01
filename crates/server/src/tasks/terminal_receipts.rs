//! Proof that a supplied terminal is already represented by durable state.
//! A confirmed tail alone is not proof: reconciliation may fill the tail of
//! a task Metro already ended for an unrelated reason.

use super::*;

pub(super) fn init(conn: &Connection) -> rusqlite::Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    // NULL means there is no durable proof. Do not infer provenance or
    // terminal receipts from pre-upgrade rows.
    for (table, column, kind) in [
        ("runner_tasks", "runner_terminal_stop_pending", "INTEGER"),
        ("runner_task_paging", "receipt_terminal_ids", "TEXT"),
    ] {
        let present: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
            params![table, column],
            |row| row.get(0),
        )?;
        if !present {
            tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {kind}"))?;
        }
    }
    // Additive so installation works beside the existing retirement
    // trigger, regardless of which trigger SQLite executes first.
    tx.execute_batch(
        "CREATE TRIGGER IF NOT EXISTS runner_task_paging_retire_terminal_receipt
         AFTER UPDATE OF runner_token_hash ON spaces
         WHEN OLD.runner_token_hash IS NOT NULL AND NEW.runner_token_hash IS NULL
         BEGIN
            UPDATE runner_task_paging SET receipt_terminal_ids = NULL
                WHERE runner_key = 'space:' || OLD.id;
         END;",
    )?;
    tx.commit()
}

/// Only called for an explicit Ended report or a verified exited start
/// result. Keep the pre-terminal stop state to normalize future retries
/// exactly as the first end was normalized.
pub(super) fn end_from_runner(
    tx: &Connection,
    row: &TaskRow,
    end: End,
) -> anyhow::Result<Option<TaskEnded>> {
    let ended = end_in(tx, &row.id, end)?;
    if ended.is_some() {
        tx.execute(
            "UPDATE runner_tasks SET runner_terminal_stop_pending = ?2 WHERE id = ?1",
            params![row.id, row.state == TaskState::Stopping],
        )?;
    }
    Ok(ended)
}

/// Call only for an entry that passed the caller's live assignment and
/// originating instance/epoch checks. This adds no state and cannot turn a
/// deferred start into a terminal.
pub(super) fn matches_entry(
    tx: &Connection,
    row: &TaskRow,
    report: &ParsedReport,
    entry: &ReportedTask,
) -> rusqlite::Result<bool> {
    if entry.state != ReportedState::Ended
        || row.state.is_live()
        || !row.start_ack
        || row.instance.as_deref() != Some(report.instance.as_str())
        || !registered_by(row, report)
        || !row.final_tail_confirmed
        || !entry
            .tail
            .as_deref()
            .is_some_and(|tail| row.final_tail.as_deref() == Some(tail))
    {
        return Ok(false);
    }
    Ok(compatible_outcome(tx, row, entry)? == Some(true))
}

/// Keep the prior display-only late-tail behavior for unrelated ends,
/// without letting an old snapshot or mismatched outcome replace the
/// provisional tail of a proven end.
pub(super) fn permits_late_tail(
    tx: &Connection,
    row: &TaskRow,
    report: &ParsedReport,
    entry: &ReportedTask,
) -> rusqlite::Result<bool> {
    Ok(compatible_outcome(tx, row, entry)?
        .is_none_or(|matches| matches && registered_by(row, report)))
}

fn registered_by(row: &TaskRow, report: &ParsedReport) -> bool {
    row.reg_gen.is_some_and(|g| g as u64 <= report.generation)
}

fn compatible_outcome(
    tx: &Connection,
    row: &TaskRow,
    entry: &ReportedTask,
) -> rusqlite::Result<Option<bool>> {
    let pending: Option<bool> = tx.query_row(
        "SELECT runner_terminal_stop_pending FROM runner_tasks WHERE id = ?1",
        [&row.id],
        |r| r.get(0),
    )?;
    Ok(pending.map(|pending| {
        let outcome = outcome_of(entry.ended.as_ref(), pending);
        normalize_end(outcome, pending, row.stop_reason.as_deref())
            == (
                row.state,
                row.stop_reason.as_deref(),
                row.exit_code,
                row.signal,
            )
    }))
}
