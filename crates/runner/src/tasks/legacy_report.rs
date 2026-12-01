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
        final_report: bool,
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
        // Only a final report puts owed ends ahead of everything else:
        // there may be no next turn. Otherwise rotate under contention.
        let order = if final_report {
            [2, 0, 1]
        } else {
            [self.first, (self.first + 1) % 3, (self.first + 2) % 3]
        };
        for class in order {
            match class {
                0 => self.pack_reads(report, reads, available, &mut remaining),
                1 => pack_tails(
                    report,
                    &mut live,
                    &mut self.live_after,
                    available,
                    &mut remaining,
                    false,
                ),
                _ => pack_tails(
                    report,
                    &mut ends,
                    &mut self.ends_after,
                    available,
                    &mut remaining,
                    final_report,
                ),
            }
        }
        if !final_report {
            self.first = (self.first + 1) % 3;
        }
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
    skip_blocked: bool,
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
            if skip_blocked {
                continue;
            }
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
    // Geometric probes plus a constant-size boundary search keep total
    // decoding work linear in the raw window.
    let mut shorter = answer.clone();
    let probes =
        std::iter::successors(Some(window.len() / 2), |n| Some(n / 2)).take_while(|n| *n > 4);
    // Cleaning isn't monotone in the prefix length: an incomplete UTF-8
    // scalar becomes a replacement character. Check every length around
    // the first scalar. At least one of these prefixes has minimum text
    // cost: the first decoded scalar (at most four bytes) can't be removed
    // by later bytes, except a leading ESC already cleans to empty at one
    // byte, and CR already has the cost of CRLF at one byte. `to`'s
    // decimal width also cannot shrink as the prefix grows.
    let boundary = (1..=window.len().saturating_sub(1).min(4)).rev();
    for len in probes.chain(boundary) {
        // `from` was resolved using the original request, including
        // null offset (last original max bytes). Only shorten `to`.
        shorter.to = Some(from + len as u64);
        shorter.text = Some(wire::clean_output(&window[..len]));
        let size = json_size(&shorter);
        if size <= budget {
            return Some((shorter, size));
        }
    }
    // Never fake an empty success when there were bytes in the window.
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order() -> ReadOrder {
        ReadOrder {
            id: wire::read_id(1),
            task_id: wire::task_id(1),
            offset: Some(42),
            max: wire::READ_MAX,
        }
    }

    #[test]
    fn final_report_packs_an_owed_tail_before_a_mutually_exclusive_read() {
        let order = order();
        let tail = "t".repeat(250);
        let mut end = ReportedTask::ended(
            &order.task_id,
            "s-1",
            1,
            250,
            tail.clone(),
            Ended::exited_code(0),
            2,
        );
        let full_tail = end.tail.take();
        let mut report = TaskReport {
            instance: "ri-0000000000000001".into(),
            generation: 1,
            tasks: vec![end],
            reads: vec![],
        };
        let bare = report.to_json().len();
        let limit = bare + ",\"tail\":".len() + json_size(&tail);
        report.tasks[0].tail = full_tail;
        let answer = ReadAnswer::ok(&order, 42, &[b'r'; 64], 250, 0);
        let reads = BTreeMap::from([(
            order.id.clone(),
            PendingRead {
                expires: Instant::now() + Duration::from_secs(10),
                answer: Some(answer.clone()),
                legacy_window: None, // Already attempted; it cannot shrink.
            },
        )]);
        let mut packing = Packing::default();
        let mut final_report = report.clone();
        packing.fit(&mut final_report, &reads, limit, true).unwrap();
        assert_eq!(final_report.tasks[0].tail.as_deref(), Some(tail.as_str()));
        assert!(final_report.reads.is_empty());
        assert_eq!(final_report.to_json().len(), limit);

        packing.fit(&mut report, &reads, limit, false).unwrap();
        assert_eq!(report.reads, vec![answer]);
        assert!(report.tasks[0].tail.is_none());
    }

    #[test]
    fn short_read_finds_the_first_complete_scalar_and_accepts_cleaned_escape_prefixes() {
        let order = order();
        let raw = "éx".as_bytes();
        let answer = ReadAnswer::ok(&order, 42, raw, 45, 0);
        let exact = ReadAnswer::ok(&order, 42, &raw[..2], 45, 0);
        let budget = json_size(&exact);
        assert!(json_size(&ReadAnswer::ok(&order, 42, &raw[..1], 45, 0)) > budget);
        assert!(json_size(&answer) > budget);
        assert_eq!(fit_read(&answer, Some(raw), budget), Some((exact, budget)));
        assert!(
            fit_read(&answer, None, budget).is_none(),
            "attempted answers stay exact"
        );

        let raw = b"\x1b[31mX";
        let answer = ReadAnswer::ok(&order, 42, raw, 48, 0);
        let budget = json_size(&ReadAnswer::ok(&order, 42, &raw[..1], 48, 0));
        let (prefix, size) = fit_read(&answer, Some(raw), budget).unwrap();
        assert_eq!(size, budget);
        let raw_len = (prefix.to.unwrap() - 42) as usize;
        assert!(raw_len > 0 && raw_len < raw.len());
        assert_eq!(prefix, ReadAnswer::ok(&order, 42, &raw[..raw_len], 48, 0));
    }
}
