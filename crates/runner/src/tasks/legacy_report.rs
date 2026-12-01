//! Pack optional data into a complete legacy report. Paged exchanges do not
//! use this policy.
use super::*;

#[derive(Debug, Default)]
pub(super) struct Packing {
    first: usize,
    reads_after: Option<String>,
    live_after: Option<String>,
    ends_after: Option<String>,
}

impl Packing {
    pub(super) fn fit(
        &mut self,
        report: &mut TaskReport,
        reads: &BTreeMap<String, PendingRead>,
        limit: usize,
    ) -> Result<(), String> {
        report.reads = reads.values().filter_map(|r| r.answer.clone()).collect();
        if report.to_json().len() <= limit {
            return Ok(());
        }

        // The bare snapshot is mandatory. The optional fields share only
        // the space left after serializing that exact snapshot.
        report.reads.clear();
        let mut live = Vec::new();
        let mut ends = Vec::new();
        for (index, task) in report.tasks.iter_mut().enumerate() {
            if let Some(tail) = task.tail.take() {
                let queue = if task.is_ended() {
                    &mut ends
                } else {
                    &mut live
                };
                queue.push((index, tail));
            }
        }
        let available = limit.checked_sub(report.to_json().len()).ok_or_else(|| {
            format!(
                "{} tasks don't fit in one report of {limit} bytes",
                report.tasks.len()
            )
        })?;
        let mut remaining = available;
        // Under contention take turns going first. Within each class,
        // resume after the last entry that fit on the previous turn.
        for turn in 0..3 {
            match (self.first + turn) % 3 {
                0 => self.pack_reads(report, reads, available, &mut remaining),
                1 => pack_tails(
                    report,
                    &mut live,
                    &mut self.live_after,
                    available,
                    &mut remaining,
                ),
                _ => pack_tails(
                    report,
                    &mut ends,
                    &mut self.ends_after,
                    available,
                    &mut remaining,
                ),
            }
        }
        self.first = (self.first + 1) % 3;
        debug_assert!(report.to_json().len() <= limit);
        Ok(())
    }

    fn pack_reads(
        &mut self,
        report: &mut TaskReport,
        reads: &BTreeMap<String, PendingRead>,
        available: usize,
        remaining: &mut usize,
    ) {
        const FIRST: usize = ",\"reads\":[]".len();
        let pivot = self.reads_after.clone();
        let pivot = pivot.as_deref();
        let ordered = reads
            .iter()
            .filter(|(id, _)| pivot.is_none_or(|p| id.as_str() > p))
            .chain(
                reads
                    .iter()
                    .filter(|(id, _)| pivot.is_some_and(|p| id.as_str() <= p)),
            )
            .filter_map(|(id, read)| Some((id, read, read.answer.as_ref()?)));
        let mut left = ordered.clone().count();
        for (id, read, answer) in ordered {
            let overhead = if report.reads.is_empty() { FIRST } else { 1 };
            let select = |bytes: usize| {
                bytes
                    .checked_sub(overhead)
                    .and_then(|budget| fit_read(answer, read.legacy_window.as_deref(), budget))
            };
            // Leave room for the other reads in this turn if possible.
            // When a share cannot fit one byte or a frozen answer, try
            // the remaining budget instead of leaving the turn idle.
            let share = *remaining / left;
            left -= 1;
            let selected = select(share)
                .or_else(|| (share < *remaining).then(|| select(*remaining)).flatten());
            if let Some((answer, bytes)) = selected {
                *remaining -= bytes + overhead;
                report.reads.push(answer);
                self.reads_after = Some(id.clone());
            } else if available.checked_sub(FIRST).is_some_and(|budget| {
                fit_read(answer, read.legacy_window.as_deref(), budget).is_some()
            }) {
                // Give this answer first use of the read budget next time
                // instead of perpetually passing it over for smaller IDs.
                break;
            }
        }
    }
}

fn pack_tails(
    report: &mut TaskReport,
    tails: &mut [(usize, String)],
    after: &mut Option<String>,
    available: usize,
    remaining: &mut usize,
) {
    let first = tails.partition_point(|(index, _)| {
        after
            .as_ref()
            .is_some_and(|id| report.tasks[*index].id <= *id)
    });
    let (before, rest) = tails.split_at_mut(first);
    for (index, tail) in rest.iter_mut().chain(before) {
        let cost = ",\"tail\":".len() + json_size(tail);
        if cost > available {
            continue;
        }
        if cost > *remaining {
            break;
        }
        *remaining -= cost;
        let task = &mut report.tasks[*index];
        *after = Some(task.id.clone());
        task.tail = Some(std::mem::take(tail));
    }
}

fn json_size(value: &impl Serialize) -> usize {
    serde_json::to_vec(value).expect("task report JSON").len()
}

fn fit_read(
    answer: &ReadAnswer,
    window: Option<&[u8]>,
    budget: usize,
) -> Option<(ReadAnswer, usize)> {
    let size = json_size(answer);
    if size <= budget {
        return Some((answer.clone(), size));
    }
    let window = window?;
    let from = answer.from?;
    // Exact encode each candidate: decoded UTF-8 length isn't the wire
    // size, and cutting raw bytes changes sanitization at the boundary.
    // Geometric probes keep total decoding work linear in the raw window.
    let mut shorter = answer.clone();
    let mut len = window.len() / 2;
    while len > 0 {
        // `from` was resolved using the original request, including
        // null offset (last original max bytes). Only shorten `to`.
        shorter.to = Some(from + len as u64);
        shorter.text = Some(wire::clean_output(&window[..len]));
        let size = json_size(&shorter);
        if size <= budget {
            return Some((shorter, size));
        }
        len /= 2;
    }
    // Never fake an empty success when there were bytes in the window.
    None
}
