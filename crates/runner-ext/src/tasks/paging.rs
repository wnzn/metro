//! Opt-in `tasks_paged_v1` wire contract. See design §3.8 for transaction,
//! authentication, replay, and sweep requirements. This module does no I/O.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{self, Write};
use std::marker::PhantomData;

use super::*;
use serde::de::{
    DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor, value::MapAccessDeserializer,
};
use serde_json::value::RawValue;

pub const FEATURE: &str = "tasks_paged_v1";
pub const OFFER_HEADER: &str = "Metro-Tasks-Paging";
pub const OPEN_PATH: &str = "/v1/runner/tasks/paged/open";
pub const REPORT_PATH: &str = "/v1/runner/tasks/paged";
pub const MAX_PAGE_TASKS: usize = 256;
pub const MAX_READ_ANSWERS: usize = MAX_READS_PER_ORDER;
/// Per list, not per runner. Leaves room for page-specific orders and a
/// rotating batch of independent orders.
pub const MAX_STOP_ORDERS: usize = 2 * MAX_PAGE_TASKS;
pub const SUPERSEDED_STATUS: u16 = 410;
pub const FENCE_HEADER: &str = "Metro-Tasks-Fence";
pub const SUPERSEDED_MARKER: &str = "superseded";

/// Add the opt-in to the claim's `runner` object after publishing v1 presence.
pub fn advertise(runner: &mut Map<String, Value>, instance: &str) -> Result<(), String> {
    if !valid_instance(instance) || !supports(runner, FEATURE_TASKS_V1) {
        return Err("paging requires a valid instance and tasks_v1".into());
    }
    if !supports(runner, FEATURE) {
        runner
            .get_mut("features")
            .and_then(Value::as_array_mut)
            .expect("tasks_v1 was checked")
            .push(FEATURE.into());
    }
    runner.insert(
        "task_paging".into(),
        serde_json::json!({ "instance": instance }),
    );
    Ok(())
}

fn supports(runner: &Map<String, Value>, feature: &str) -> bool {
    runner
        .get("features")
        .and_then(Value::as_array)
        .is_some_and(|names| names.iter().any(|name| name.as_str() == Some(feature)))
}

/// Read the instance from an opted-in, already authenticated claim.
pub fn advertised_instance(runner: &Map<String, Value>) -> Option<&str> {
    if !supports(runner, FEATURE_TASKS_V1) || !supports(runner, FEATURE) {
        return None;
    }
    runner
        .get("task_paging")?
        .get("instance")?
        .as_str()
        .filter(|id| valid_instance(id))
}

/// Canonical decimal `OFFER_HEADER` value; zero means no previous epoch.
/// An absent header is not an offer.
pub fn parse_offer(value: &str) -> Option<u64> {
    if value.len() > 16 || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u64 = value.parse().ok()?;
    (n <= MAX_SAFE_INT && n.to_string() == value).then_some(n)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenRequest {
    pub instance: String,
    pub previous_epoch: u64,
}

/// Server's durable CAS state for the authenticated logical runner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    /// None for a retired head. Retiring advances the epoch; it never
    /// restores the initial `previous_epoch: 0` compare-and-swap value.
    pub instance: Option<String>,
    pub epoch: u64,
    pub opened_after: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenDecision {
    Resume,
    Create,
    Superseded,
}

impl OpenRequest {
    pub fn parse(body: &[u8]) -> Result<Self, String> {
        let req: Self = parse_object(body, "paging open")?;
        req.validate()?;
        Ok(req)
    }

    pub fn encode(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        encode_bounded(self)
    }

    fn validate(&self) -> Result<(), String> {
        if !valid_instance(&self.instance) {
            return Err("invalid instance".into());
        }
        check_count(self.previous_epoch, "previous_epoch")
    }

    /// Call only after authentication, inside the transaction that reads and
    /// updates the current head. `None` means there has never been a head.
    pub fn decide(&self, head: Option<&Session>) -> OpenDecision {
        match head {
            Some(s) if s.instance.as_deref() == Some(self.instance.as_str()) => {
                if self.previous_epoch == s.epoch || self.previous_epoch == s.opened_after {
                    OpenDecision::Resume
                } else {
                    OpenDecision::Superseded
                }
            }
            _ if self.previous_epoch == head.map_or(0, |s| s.epoch) => OpenDecision::Create,
            _ => OpenDecision::Superseded,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Position {
    pub snapshot: u64,
    pub page: u64,
}

impl<'de> Deserialize<'de> for Position {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Fields {
            snapshot: u64,
            page: u64,
        }
        let Fields { snapshot, page } = object_only(d)?;
        Ok(Self { snapshot, page })
    }
}

impl Position {
    pub const FIRST: Self = Self {
        snapshot: 1,
        page: 0,
    };

    fn validate(self) -> Result<(), String> {
        positive(self.snapshot, "snapshot")?;
        check_count(self.page, "page")
    }

    pub fn after(self, final_page: bool) -> Option<Self> {
        let p = if final_page {
            Self {
                snapshot: self.snapshot.checked_add(1)?,
                page: 0,
            }
        } else {
            Self {
                snapshot: self.snapshot,
                page: self.page.checked_add(1)?,
            }
        };
        p.validate().ok()?;
        Some(p)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenReply {
    pub epoch: u64,
    pub next: Position,
    pub sweep_pending: bool,
}

impl OpenReply {
    pub fn parse(body: &[u8]) -> Result<Self, String> {
        let reply: Self = parse_object(body, "paging open reply")?;
        reply.validate()?;
        Ok(reply)
    }

    pub fn encode(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        encode_bounded(self)
    }

    fn validate(self) -> Result<(), String> {
        positive(self.epoch, "epoch")?;
        self.next.validate()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page {
    pub position: Position,
    #[serde(rename = "gen")]
    pub generation: u64,
    #[serde(rename = "final")]
    pub final_page: bool,
    pub tasks: Vec<ReportedTask>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Request {
    pub instance: String,
    pub epoch: u64,
    /// Omitted for control-only exchanges. Explicit null is invalid.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<Page>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reads: Vec<ReadAnswer>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedRequest {
    pub request: Request,
    pub rejected_tasks: Vec<String>,
    pub rejected_reads: Vec<String>,
    pub unnamed_rejects: usize,
}

impl Request {
    /// Server side. Treat envelope errors as whole-request failures, never
    /// as an authoritative empty page. Task/read entries are parsed leniently.
    pub fn parse(body: &[u8]) -> Result<ParsedRequest, String> {
        #[derive(Deserialize)]
        struct Envelope {
            instance: String,
            epoch: u64,
            #[serde(default, deserialize_with = "present")]
            page: Option<PageEnvelope>,
            #[serde(default)]
            reads: Vec<Value>,
        }

        #[derive(Deserialize)]
        struct PageEnvelope {
            position: Position,
            #[serde(rename = "gen")]
            generation: u64,
            #[serde(rename = "final")]
            final_page: bool,
            tasks: Vec<Value>,
        }

        let wire: Envelope = parse_object(body, "paging report")?;
        validate_identity(&wire.instance, wire.epoch)?;
        check_entries(wire.reads.len(), MAX_READ_ANSWERS)?;
        let (reads, rejected_reads, mut unnamed_rejects) = lenient_entries(
            &wire.reads,
            valid_read_id,
            |v| {
                serde_json::from_value::<ReadAnswer>(v.clone())
                    .ok()
                    .filter(|r| r.validate().is_ok())
            },
            |r| r.id.clone(),
        );
        let mut rejected_tasks = Vec::new();
        let page = if let Some(p) = wire.page {
            validate_page(p.position, p.generation, p.final_page, p.tasks.len())?;
            let (tasks, rejected, unnamed) = lenient_entries(
                &p.tasks,
                valid_task_id,
                |v| {
                    serde_json::from_value::<ReportedTask>(v.clone())
                        .ok()
                        .filter(|t| t.validate().is_ok())
                },
                |t| t.id.clone(),
            );
            rejected_tasks = rejected;
            unnamed_rejects += unnamed;
            Some(Page {
                position: p.position,
                generation: p.generation,
                final_page: p.final_page,
                tasks,
            })
        } else {
            None
        };
        Ok(ParsedRequest {
            request: Request {
                instance: wire.instance,
                epoch: wire.epoch,
                page,
                reads,
            },
            rejected_tasks,
            rejected_reads,
            unnamed_rejects,
        })
    }

    /// Runner side. If too large, put fewer entries on the page or send reads
    /// separately before sending. Once sent, retain these exact bytes until
    /// acknowledged. Never re-encode a sent page with different content.
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        validate_identity(&self.instance, self.epoch)?;
        check_entries(self.reads.len(), MAX_READ_ANSWERS)?;
        validate_entries(&self.reads, |r| &r.id, ReadAnswer::validate)?;
        if let Some(p) = &self.page {
            validate_page(p.position, p.generation, p.final_page, p.tasks.len())?;
            validate_entries(&p.tasks, |t| &t.id, ReportedTask::validate)?;
        }
        encode_bounded(self)
    }
}

fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    object_only(d).map(Some)
}

fn object_only<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<T, D::Error> {
    struct Object<T>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for Object<T> {
        type Value = T;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a JSON object")
        }

        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(MapAccessDeserializer::new(map))
        }
    }
    d.deserialize_map(Object(PhantomData))
}

fn validate_page(
    p: Position,
    generation: u64,
    final_page: bool,
    count: usize,
) -> Result<(), String> {
    p.validate()?;
    check_count(generation, "gen")?;
    check_entries(count, MAX_PAGE_TASKS)?;
    if p.after(final_page).is_none() {
        return Err("page has no representable successor".into());
    }
    if !final_page && count == 0 {
        return Err("only a final page may be empty".into());
    }
    Ok(())
}

fn validate_entries<T>(
    entries: &[T],
    id: impl Fn(&T) -> &String,
    validate: impl Fn(&T) -> Result<(), String>,
) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for entry in entries {
        validate(entry)?;
        if !seen.insert(id(entry)) {
            return Err("duplicate entry id".into());
        }
    }
    Ok(())
}

/// SHA-256 of the exact authenticated HTTP request bytes, computed by L4
/// before parsing. Persist the receipt with the cursor in the same commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Receipt {
    pub position: Position,
    pub digest: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageDecision {
    Accept,
    Replay,
    Conflict,
    SweepPending,
}

/// Call after the epoch/instance/fence checks, under the cursor transaction.
/// The caller also checks that accepted pages have a consistent cutoff.
/// Only one outstanding page is allowed, so only the last receipt is needed.
pub fn decide_page(
    next: Position,
    last: Option<Receipt>,
    incoming: Receipt,
    sweep_pending: bool,
) -> PageDecision {
    if let Some(last) = last.filter(|last| last.position == incoming.position) {
        return if last == incoming {
            PageDecision::Replay
        } else {
            PageDecision::Conflict
        };
    }
    if incoming.position != next {
        return PageDecision::Conflict;
    }
    if sweep_pending {
        return PageDecision::SweepPending;
    }
    PageDecision::Accept
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Disposition {
    Ack { accepted: Position },
    Conflict,
    SweepPending,
    Control,
}

impl<'de> Deserialize<'de> for Disposition {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Fields {
            kind: String,
            accepted: Option<Position>,
        }
        let Fields { kind, accepted } = object_only(d)?;
        match (kind.as_str(), accepted) {
            ("ack", Some(accepted)) => Ok(Self::Ack { accepted }),
            ("conflict", None) => Ok(Self::Conflict),
            ("sweep_pending", None) => Ok(Self::SweepPending),
            ("control", None) => Ok(Self::Control),
            _ => Err(D::Error::custom("invalid paging disposition")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub next: Position,
    pub sweep_pending: bool,
    pub disposition: Disposition,
}

impl Progress {
    fn validate(self) -> Result<(), String> {
        self.next.validate()?;
        match self.disposition {
            Disposition::Ack { accepted } => {
                accepted.validate()?;
                if accepted.after(false) != Some(self.next)
                    && accepted.after(true) != Some(self.next)
                {
                    return Err("ack does not precede next position".into());
                }
            }
            Disposition::SweepPending if !self.sweep_pending => {
                return Err("sweep pending disposition requires sweep_pending".into());
            }
            _ => {}
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Reply {
    pub progress: Progress,
    pub orders: TaskOrders,
}

/// The maximum number of terminal IDs in either reply format.
pub const MAX_TERMINAL_IDS: usize = MAX_PAGE_TASKS;

/// The server's bounded, unique list of durable terminal confirmations.
/// Persist these IDs with the accepted page digest and cursor; replay the
/// same list, rather than deriving it again from live state.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct TerminalIds(Vec<String>);

impl TerminalIds {
    pub fn try_new(ids: Vec<String>) -> Result<Self, String> {
        check_entries(ids.len(), MAX_TERMINAL_IDS)?;
        let mut seen = BTreeSet::new();
        if ids.iter().any(|id| !valid_task_id(id) || !seen.insert(id)) {
            return Err("invalid or duplicate terminal id".into());
        }
        Ok(Self(ids))
    }

    pub fn as_slice(&self) -> &[String] {
        &self.0
    }

    fn parse(raw: &RawValue) -> Option<Self> {
        serde_json::from_str(raw.get()).ok()
    }

    fn matching<'a>(&self, sent: &'a [SentTerminal]) -> Vec<&'a SentTerminal> {
        if self.0.is_empty() {
            return Vec::new();
        }
        let mut sent_by_id: BTreeMap<&str, Option<&SentTerminal>> =
            self.0.iter().map(|id| (id.as_str(), None)).collect();
        for t in sent {
            if let Some(slot) = sent_by_id.get_mut(t.id())
                && slot.replace(t).is_some()
            {
                return Vec::new();
            }
        }
        // An unsolicited ID invalidates the entire optional receipt.
        self.0
            .iter()
            .map(|id| sent_by_id[id.as_str()])
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default()
    }
}

impl<'de> Deserialize<'de> for TerminalIds {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Ids;
        impl<'de> Visitor<'de> for Ids {
            type Value = TerminalIds;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "an array of at most {MAX_TERMINAL_IDS} terminal IDs")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut ids = Vec::new();
                while ids.len() < MAX_TERMINAL_IDS {
                    let Some(id) = seq.next_element::<String>()? else {
                        return TerminalIds::try_new(ids).map_err(A::Error::custom);
                    };
                    ids.push(id);
                }
                if seq.next_element::<IgnoredAny>()?.is_some() {
                    return Err(A::Error::custom("too many terminal IDs"));
                }
                TerminalIds::try_new(ids).map_err(A::Error::custom)
            }
        }
        d.deserialize_seq(Ids)
    }
}

/// Evidence of an ended entry with an explicit final tail in the frozen
/// outbound body. Use the task's registration generation, not the page's
/// snapshot cutoff. Check that the local entry still has this generation
/// before applying a confirmation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SentTerminal {
    id: String,
    registration_generation: u64,
}

impl SentTerminal {
    pub fn from_entry(entry: &ReportedTask, registration_generation: u64) -> Option<Self> {
        if entry.state != ReportedState::Ended
            || entry.tail.is_none()
            || entry.validate().is_err()
            || check_count(registration_generation, "registration generation").is_err()
        {
            return None;
        }
        Some(Self {
            id: entry.id.clone(),
            registration_generation,
        })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn registration_generation(&self) -> u64 {
        self.registration_generation
    }
}

/// Parsed reply to an authenticated paged exchange.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedReply {
    pub progress: Option<Progress>,
    pub orders: TaskOrders,
    receipt: TerminalIds,
}

impl ParsedReply {
    /// Pass the position, successor and sent terminals of the exact
    /// outstanding page on the current authenticated transport. Never call
    /// on a control exchange, even if the peer replied with a page ACK.
    pub fn confirmed_terminals<'a>(
        &self,
        position: Position,
        successor: Position,
        sent: &'a [SentTerminal],
    ) -> Vec<&'a SentTerminal> {
        if self.progress.is_some_and(|p| {
            p.disposition == (Disposition::Ack { accepted: position }) && p.next == successor
        }) {
            self.receipt.matching(sent)
        } else {
            Vec::new()
        }
    }
}

impl Reply {
    /// Parse progress and orders independently. Valid orders remain usable
    /// when progress is unknown or invalid. Never advance without a matching
    /// acknowledgement (including its expected successor).
    pub fn parse(body: &[u8]) -> Result<(Option<Progress>, TaskOrders), String> {
        let parsed = Self::parse_with_terminal(body)?;
        Ok((parsed.progress, parsed.orders))
    }

    /// Parse optional terminal proof independently of progress and orders.
    /// Bad, duplicate or misplaced receipt fields never make a valid cursor
    /// unusable, but invalidate the entire optional receipt.
    pub fn parse_with_terminal(body: &[u8]) -> Result<ParsedReply, String> {
        let fields = reply_fields(body, &["progress", "orders"])?;
        let raw_progress = fields.get("progress").and_then(|f| *f);
        let progress = raw_progress
            .and_then(|p| parse_object::<Progress>(p.get().as_bytes(), "paging progress").ok())
            .filter(|p| p.validate().is_ok());
        let orders = fields
            .get("orders")
            .and_then(|f| *f)
            .map_or_else(TaskOrders::default, parse_reply_orders);
        let receipt = if matches!(
            progress.map(|p| p.disposition),
            Some(Disposition::Ack { .. })
        ) {
            raw_progress
                .and_then(|raw| reply_fields(raw.get().as_bytes(), &["disposition"]).ok())
                .and_then(|f| f.get("disposition").copied().flatten())
                .and_then(|raw| reply_fields(raw.get().as_bytes(), &["terminal_ids"]).ok())
                .and_then(|f| f.get("terminal_ids").copied().flatten())
                .and_then(TerminalIds::parse)
                .filter(|_| exclusive_terminal_path(body, ReceiptPath::Disposition))
                .unwrap_or_default()
        } else {
            TerminalIds::default()
        };
        Ok(ParsedReply {
            progress,
            orders,
            receipt,
        })
    }

    /// Server side. Select bounded lists before constructing this value.
    /// If mandatory stop orders cannot fit even alone, reply 413, not 200.
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        encode_bounded(self)
    }

    /// Encode a page ACK with its original, durably committed receipt.
    /// An empty receipt leaves the wire shape unchanged.
    pub fn encode_with_terminal(&self, ids: &TerminalIds) -> Result<Vec<u8>, String> {
        if ids.0.is_empty() {
            return self.encode();
        }
        self.validate()?;
        if !matches!(self.progress.disposition, Disposition::Ack { .. }) {
            return Err("only page acknowledgements carry terminal ids".into());
        }
        let mut value = serde_json::to_value(self).map_err(|e| json_error("paging reply", e))?;
        value["progress"]["disposition"]["terminal_ids"] = serde_json::json!(ids);
        encode_bounded(&value)
    }

    fn validate(&self) -> Result<(), String> {
        self.progress.validate()?;
        check_entries(self.orders.stop.len(), MAX_STOP_ORDERS)?;
        check_entries(self.orders.forget.len(), MAX_STOP_ORDERS)?;
        self.orders.validate()
    }
}

/// Optional terminal receipt on a full, legacy v1 report response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyReply {
    pub orders: TaskOrders,
    receipt: TerminalIds,
}

impl LegacyReply {
    pub fn parse(body: &[u8]) -> Result<Self, String> {
        // Keep v1 order semantics, including its handling of repeated
        // fields. Only the additive terminal receipt needs a strict parse.
        let orders = TaskOrders::parse(body)?;
        let receipt = reply_fields(body, &["terminal_ids"])
            .ok()
            .and_then(|fields| fields.get("terminal_ids").copied().flatten())
            .and_then(TerminalIds::parse)
            .filter(|_| exclusive_terminal_path(body, ReceiptPath::Root))
            .unwrap_or_default();
        Ok(Self { orders, receipt })
    }

    /// Pass only the terminals of the exact full report that received this
    /// authenticated 200 on the still-current legacy transport. A bare 200
    /// or an old server's reply does not confirm anything.
    pub fn confirmed_terminals<'a>(&self, sent: &'a [SentTerminal]) -> Vec<&'a SentTerminal> {
        self.receipt.matching(sent)
    }
}

/// Server side, v1 only. Fit orders first, then spend remaining wire bytes
/// on a prefix of the optional receipt. Omitted IDs remain owed.
pub fn encode_legacy_reply(orders: TaskOrders, ids: &TerminalIds) -> OrdersResponse {
    let mut response = orders.into_response();
    if let OrdersResponse::Send { body, .. } = &mut response {
        const PREFIX: &str = ",\"terminal_ids\":";
        // An ID has 19 unescaped bytes, plus quotes and a comma. The JSON
        // array of n IDs is exactly 22 * n + 1 bytes for nonempty n.
        let room = MAX_REPORT_BYTES.saturating_sub(body.len() + PREFIX.len() + 1);
        let count = (room / 22).min(ids.0.len());
        if count != 0 {
            let payload = serde_json::to_string(&ids.0[..count]).expect("terminal IDs are strings");
            body.pop(); // the orders object's closing brace
            body.push_str(PREFIX);
            body.push_str(&payload);
            body.push('}');
        }
    }
    response
}

/// Classify a response from the negotiated paged endpoint. Pass a fence
/// marker only when the authenticated origin returned exactly one such
/// header. A bare (or ambiguously marked) 410 is retryable, not a stop.
pub fn outcome(status: u16, fence_marker: Option<&str>) -> ReportOutcome {
    if status == SUPERSEDED_STATUS && fence_marker == Some(SUPERSEDED_MARKER) {
        ReportOutcome::StopAll
    } else {
        ReportOutcome::of_status(status)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReceiptPath {
    Root,
    Progress,
    Disposition,
    Other,
}

/// Check field placement without materializing a tree or collapsing
/// duplicate keys. Count a misplaced key as two, so only exactly one
/// correctly placed key can pass. Run only on byte-bounded replies with a
/// candidate receipt. `deserialize_any` keeps serde_json's container depth
/// limit enabled; a scan error only invalidates the optional receipt.
fn exclusive_terminal_path(body: &[u8], allowed: ReceiptPath) -> bool {
    struct Scan<'a> {
        path: ReceiptPath,
        allowed: ReceiptPath,
        hits: &'a mut u8,
    }

    impl<'de> DeserializeSeed<'de> for Scan<'_> {
        type Value = ();

        fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
            d.deserialize_any(self)
        }
    }

    impl<'de> Visitor<'de> for Scan<'_> {
        type Value = ();

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a JSON value")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            while let Some(key) = map.next_key::<String>()? {
                if key == "terminal_ids" {
                    *self.hits =
                        self.hits
                            .saturating_add(if self.path == self.allowed { 1 } else { 2 });
                }
                let path = match (self.path, key.as_str()) {
                    (ReceiptPath::Root, "progress") => ReceiptPath::Progress,
                    (ReceiptPath::Progress, "disposition") => ReceiptPath::Disposition,
                    _ => ReceiptPath::Other,
                };
                map.next_value_seed(Scan {
                    path,
                    allowed: self.allowed,
                    hits: &mut *self.hits,
                })?;
            }
            Ok(())
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
            while seq
                .next_element_seed(Scan {
                    path: ReceiptPath::Other,
                    allowed: self.allowed,
                    hits: &mut *self.hits,
                })?
                .is_some()
            {}
            Ok(())
        }

        fn visit_bool<E>(self, _: bool) -> Result<(), E> {
            Ok(())
        }

        fn visit_i64<E>(self, _: i64) -> Result<(), E> {
            Ok(())
        }

        fn visit_u64<E>(self, _: u64) -> Result<(), E> {
            Ok(())
        }

        fn visit_f64<E>(self, _: f64) -> Result<(), E> {
            Ok(())
        }

        fn visit_str<E>(self, _: &str) -> Result<(), E> {
            Ok(())
        }

        fn visit_unit<E>(self) -> Result<(), E> {
            Ok(())
        }
    }

    let mut hits = 0;
    let mut d = serde_json::Deserializer::from_slice(body);
    Scan {
        path: ReceiptPath::Root,
        allowed,
        hits: &mut hits,
    }
    .deserialize(&mut d)
    .is_ok()
        && d.end().is_ok()
        && hits == 1
}

/// Keep slices of known fields so nested duplicate keys cannot be silently
/// collapsed by Value. Mark any repeated known field unusable, independently
/// of its siblings. Unknown fields are not retained.
fn reply_fields<'a>(
    body: &'a [u8],
    names: &[&str],
) -> Result<BTreeMap<String, Option<&'a RawValue>>, String> {
    struct Fields<'a>(&'a [&'a str]);
    impl<'de> Visitor<'de> for Fields<'_> {
        type Value = BTreeMap<String, Option<&'de RawValue>>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a JSON object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut fields = BTreeMap::new();
            while let Some(key) = map.next_key::<String>()? {
                if self.0.contains(&key.as_str()) {
                    let raw = map.next_value::<&RawValue>()?;
                    fields
                        .entry(key)
                        .and_modify(|value| *value = None)
                        .or_insert(Some(raw));
                } else {
                    map.next_value::<IgnoredAny>()?;
                }
            }
            Ok(fields)
        }
    }
    check_body(body, "paging reply")?;
    let mut d = serde_json::Deserializer::from_slice(body);
    let fields = d
        .deserialize_map(Fields(names))
        .map_err(|e| json_error("paging reply", e))?;
    d.end().map_err(|e| json_error("paging reply", e))?;
    Ok(fields)
}

fn parse_reply_orders(raw: &RawValue) -> TaskOrders {
    let Ok(fields) = reply_fields(raw.get().as_bytes(), &["stop", "forget", "reads"]) else {
        return TaskOrders::default();
    };
    orders_from_fields(&fields)
}

fn orders_from_fields(fields: &BTreeMap<String, Option<&RawValue>>) -> TaskOrders {
    let list = |key: &str| -> Vec<&RawValue> {
        fields
            .get(key)
            .and_then(|f| *f)
            .and_then(|f| serde_json::from_str(f.get()).ok())
            .unwrap_or_default()
    };
    let ids = |key| {
        let mut seen = BTreeSet::new();
        list(key)
            .into_iter()
            .filter_map(|raw| serde_json::from_str::<String>(raw.get()).ok())
            .filter(|id| valid_task_id(id) && seen.insert(id.clone()))
            .collect()
    };
    let mut seen = BTreeSet::new();
    let reads = list("reads")
        .into_iter()
        .filter_map(|raw| parse_object::<ReadOrder>(raw.get().as_bytes(), "paging read order").ok())
        .filter(|r| r.validate().is_ok() && seen.insert(r.id.clone()))
        .take(MAX_READS_PER_ORDER)
        .collect();
    TaskOrders {
        stop: ids("stop"),
        forget: ids("forget"),
        reads,
    }
}

fn validate_identity(instance: &str, epoch: u64) -> Result<(), String> {
    if !valid_instance(instance) {
        return Err("invalid instance".into());
    }
    positive(epoch, "epoch")
}

fn positive(n: u64, name: &str) -> Result<(), String> {
    if n == 0 {
        return Err(format!("invalid {name}"));
    }
    check_count(n, name)
}

fn check_entries(count: usize, max: usize) -> Result<(), String> {
    if count > max {
        return Err(format!("at most {max} entries in this list"));
    }
    Ok(())
}

fn parse_object<T: serde::de::DeserializeOwned>(body: &[u8], what: &str) -> Result<T, String> {
    check_body(body, what)?;
    serde_json::from_slice(body).map_err(|e| json_error(what, e))
}

struct Bounded(Vec<u8>);

impl Write for Bounded {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_REPORT_BYTES - self.0.len() {
            return Err(io::Error::other("paging message exceeds byte limit"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encode_bounded(value: &impl Serialize) -> Result<Vec<u8>, String> {
    let mut writer = Bounded(Vec::new());
    serde_json::to_writer(&mut writer, value).map_err(|e| json_error("paging message", e))?;
    Ok(writer.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const INSTANCE: &str = "ri-0123456789abcdef";
    const OTHER: &str = "ri-fedcba9876543210";

    #[test]
    fn terminal_receipts_only_confirm_exact_ack_and_sent_final_tails() {
        let id = task_id(1);
        let other = task_id(2);
        let mut entry =
            ReportedTask::ended(&id, "s-1", 1, 0, String::new(), Ended::exited_code(0), 2);
        let sent = [SentTerminal::from_entry(&entry, 42).expect("explicit empty tail")];
        entry.tail = None;
        assert!(SentTerminal::from_entry(&entry, 42).is_none());
        let running = ReportedTask::running(&other, "s-1", 1, 0, Some(String::new()));
        assert!(SentTerminal::from_entry(&running, 42).is_none());
        entry.state = ReportedState::Unknown;
        entry.tail = Some(String::new());
        assert!(SentTerminal::from_entry(&entry, 42).is_none());

        let pos = Position::FIRST;
        let next = pos.after(true).unwrap();
        let ack = Reply {
            progress: Progress {
                next,
                sweep_pending: true,
                disposition: Disposition::Ack { accepted: pos },
            },
            orders: TaskOrders {
                stop: vec![other.clone()],
                reads: vec![ReadOrder {
                    id: read_id(1),
                    task_id: other.clone(),
                    offset: None,
                    max: 1,
                }],
                ..Default::default()
            },
        };
        let ids = TerminalIds::try_new(vec![id.clone()]).unwrap();
        let body = ack.encode_with_terminal(&ids).unwrap();
        assert_eq!(
            Reply::parse(&body).unwrap(),
            (Some(ack.progress), ack.orders.clone())
        );
        let parsed = Reply::parse_with_terminal(&body).unwrap();
        let confirmed = parsed.confirmed_terminals(pos, next, &sent);
        assert_eq!(confirmed, [&sent[0]]);
        assert_eq!(confirmed[0].id(), id);
        assert_eq!(confirmed[0].registration_generation(), 42);
        assert!(parsed.confirmed_terminals(next, next, &sent).is_empty());
        assert!(
            parsed
                .confirmed_terminals(pos, pos.after(false).unwrap(), &sent)
                .is_empty()
        );
        assert!(parsed.confirmed_terminals(pos, next, &[]).is_empty());
        assert!(
            parsed
                .confirmed_terminals(pos, next, &[sent[0].clone(), sent[0].clone()])
                .is_empty()
        );

        let old = ack.encode().unwrap();
        let old = Reply::parse_with_terminal(&old).unwrap();
        assert_eq!(old.progress, Some(ack.progress));
        assert!(old.confirmed_terminals(pos, next, &sent).is_empty());

        let body = String::from_utf8(body).unwrap();
        let field = format!(r#""terminal_ids":["{id}"]"#);
        let too_many: Vec<_> = (0..=MAX_TERMINAL_IDS as u64).map(task_id).collect();
        let over = format!(
            r#""terminal_ids":{}"#,
            serde_json::to_string(&too_many).unwrap()
        );
        for invalid in [
            r#""terminal_ids":null"#.to_owned(),
            r#""terminal_ids":{"id":"bad"}"#.to_owned(),
            r#""terminal_ids":[3]"#.to_owned(),
            format!(r#""terminal_ids":["{id}","{id}"]"#),
            format!(r#""terminal_ids":["{id}","{other}"]"#),
            format!(r#""terminal_ids":[],"terminal_ids":["{id}"]"#),
            over,
        ] {
            let malformed = body.replace(&field, &invalid);
            assert_ne!(malformed, body);
            let parsed = Reply::parse_with_terminal(malformed.as_bytes()).unwrap();
            assert_eq!(parsed.progress, Some(ack.progress), "{invalid}");
            assert_eq!(parsed.orders, ack.orders, "{invalid}");
            assert!(
                parsed.confirmed_terminals(pos, next, &sent).is_empty(),
                "{invalid}"
            );
        }
        for scope in ["root", "progress", "orders", "next", "accepted"] {
            for nested in [true, false] {
                for misplaced in [json!([id]), json!([other]), Value::Null] {
                    let mut misplaced_body: Value = serde_json::from_str(&body).unwrap();
                    if !nested {
                        misplaced_body["progress"]["disposition"]
                            .as_object_mut()
                            .unwrap()
                            .remove("terminal_ids");
                    }
                    let fields = match scope {
                        "root" => &mut misplaced_body,
                        "progress" => &mut misplaced_body["progress"],
                        "orders" => &mut misplaced_body["orders"],
                        "next" => &mut misplaced_body["progress"]["next"],
                        "accepted" => &mut misplaced_body["progress"]["disposition"]["accepted"],
                        _ => unreachable!(),
                    };
                    fields["terminal_ids"] = misplaced;
                    let parsed =
                        Reply::parse_with_terminal(misplaced_body.to_string().as_bytes()).unwrap();
                    assert_eq!(parsed.progress, Some(ack.progress), "{misplaced_body}");
                    assert_eq!(parsed.orders, ack.orders, "{misplaced_body}");
                    assert!(
                        parsed.confirmed_terminals(pos, next, &sent).is_empty(),
                        "{misplaced_body}"
                    );
                }
            }
        }
        // A duplicate unknown container cannot hide a misplaced key. A
        // decoded JSON key counts, but mentions in string values do not.
        for (extension, valid) in [
            (
                r#""extension":[{"terminal_\u0069ds":null}],"extension":{}"#,
                false,
            ),
            (
                r#""extension":[{"note":"terminal_ids"}, "terminal_ids"]"#,
                true,
            ),
        ] {
            let with_extension = format!("{{{extension},{}", &body[1..]);
            let parsed = Reply::parse_with_terminal(with_extension.as_bytes()).unwrap();
            assert_eq!(parsed.progress, Some(ack.progress));
            assert_eq!(parsed.orders, ack.orders);
            assert_eq!(
                parsed.confirmed_terminals(pos, next, &sent).len(),
                usize::from(valid)
            );
        }
        let mut control = ack;
        control.progress.disposition = Disposition::Control;
        assert!(control.encode_with_terminal(&ids).is_err());
        let mut unsolicited = serde_json::to_value(control).unwrap();
        unsolicited["progress"]["disposition"]["terminal_ids"] = json!([id]);
        let parsed = Reply::parse_with_terminal(unsolicited.to_string().as_bytes()).unwrap();
        assert_eq!(parsed.progress.unwrap().disposition, Disposition::Control);
        assert!(parsed.confirmed_terminals(pos, next, &sent).is_empty());
        assert!(TerminalIds::try_new(too_many).is_err());
    }

    #[test]
    fn legacy_receipts_are_optional_and_yield_to_stop_orders() {
        let id = task_id(1);
        let ids = TerminalIds::try_new(vec![id.clone()]).unwrap();
        assert!(TerminalIds::try_new(vec![id.clone(), id.clone()]).is_err());
        assert!(TerminalIds::try_new(vec!["bad".into()]).is_err());
        let sent = [SentTerminal::from_entry(
            &ReportedTask::ended(&id, "s-1", 1, 0, String::new(), Ended::exited_code(0), 2),
            1,
        )
        .unwrap()];
        let orders = TaskOrders {
            stop: vec![task_id(0)],
            ..Default::default()
        };
        let OrdersResponse::Send { body, .. } = encode_legacy_reply(orders.clone(), &ids) else {
            panic!("small reply fits");
        };
        let parsed = LegacyReply::parse(body.as_bytes()).unwrap();
        assert_eq!(parsed.orders, orders);
        assert_eq!(parsed.confirmed_terminals(&sent), [&sent[0]]);
        assert_eq!(TaskOrders::parse(body.as_bytes()).unwrap(), orders);
        for body in [
            orders.to_json(),
            format!(
                r#"{{"stop":["{}"],"terminal_ids":[3],"terminal_ids":["{id}"]}}"#,
                orders.stop[0]
            ),
            format!(
                r#"{{"stop":["{}"],"extension":[{{"terminal_ids":null}}],"terminal_ids":["{id}"]}}"#,
                orders.stop[0]
            ),
        ] {
            let parsed = LegacyReply::parse(body.as_bytes()).unwrap();
            assert_eq!(parsed.orders, orders);
            assert!(parsed.confirmed_terminals(&sent).is_empty());
        }
        let stop = &orders.stop[0];
        for first in [stop, &task_id(2)] {
            let body = format!(
                r#"{{"stop":["{first}"],"stop":["{stop}"],"terminal_ids":["{id}","{id}"]}}"#
            );
            let parsed = LegacyReply::parse(body.as_bytes()).unwrap();
            assert_eq!(parsed.orders, TaskOrders::parse(body.as_bytes()).unwrap());
            assert_eq!(parsed.orders, orders);
            assert!(parsed.confirmed_terminals(&sent).is_empty());
        }

        let mut large = TaskOrders::default();
        let baseline = large.to_json().len();
        // The first stop ID costs 21 bytes and later ones cost 22.
        let stop_count = (MAX_REPORT_BYTES - baseline + 1) / 22;
        large.stop = (0..stop_count as u64).map(task_id).collect();
        let OrdersResponse::Send { body, .. } = encode_legacy_reply(large.clone(), &ids) else {
            panic!("mandatory stops fit without optional receipt");
        };
        assert!(body.len() <= MAX_REPORT_BYTES);
        assert_eq!(body, large.to_json());
        large.stop.push(task_id(stop_count as u64));
        assert_eq!(encode_legacy_reply(large, &ids), OrdersResponse::TooLarge);
    }

    #[test]
    fn receipt_placement_scan_keeps_json_depth_limit() {
        let nested = format!(
            r#"{{"terminal_ids":[],"extension":{}null{}}}"#,
            "[".repeat(200),
            "]".repeat(200),
        );
        assert!(!exclusive_terminal_path(
            nested.as_bytes(),
            ReceiptPath::Root
        ));
    }

    fn startup() -> Request {
        Request {
            instance: INSTANCE.into(),
            epoch: 8,
            page: Some(Page {
                position: Position::FIRST,
                generation: 0,
                final_page: true,
                tasks: Vec::new(),
            }),
            reads: Vec::new(),
        }
    }

    #[test]
    fn opt_in_does_not_change_v1_features() {
        let mut runner = Map::new();
        assert!(advertise(&mut runner, INSTANCE).is_err());
        runner.insert("features".into(), json!(["tasks_v1", "future"]));
        assert_eq!(advertised_instance(&runner), None);
        assert!(advertise(&mut runner, "bad").is_err());
        advertise(&mut runner, INSTANCE).unwrap();
        advertise(&mut runner, INSTANCE).unwrap();
        assert_eq!(advertised_instance(&runner), Some(INSTANCE));
        assert_eq!(runner["features"], json!(["tasks_v1", "future", FEATURE]));
        assert!(Features::sanitize(&runner["features"]).tasks_v1);
        assert_eq!(parse_offer("0"), Some(0));
        assert_eq!(parse_offer(&MAX_SAFE_INT.to_string()), Some(MAX_SAFE_INT));
        for bad in [
            "",
            " 0",
            "+1",
            "01",
            "9007199254740992",
            "18446744073709551616",
        ] {
            assert_eq!(parse_offer(bad), None, "{bad}");
        }
    }

    #[test]
    fn open_cas_and_late_retry() {
        let a = OpenRequest {
            instance: INSTANCE.into(),
            previous_epoch: 0,
        };
        assert_eq!(OpenRequest::parse(&a.encode().unwrap()).unwrap(), a);
        assert_eq!(a.decide(None), OpenDecision::Create);
        let head = Session {
            instance: Some(INSTANCE.into()),
            epoch: 8,
            opened_after: 0,
        };
        assert_eq!(a.decide(Some(&head)), OpenDecision::Resume);
        let b = OpenRequest {
            instance: OTHER.into(),
            previous_epoch: 8,
        };
        assert_eq!(b.decide(Some(&head)), OpenDecision::Create);
        let head = Session {
            instance: Some(OTHER.into()),
            epoch: 9,
            opened_after: 8,
        };
        assert_eq!(b.decide(Some(&head)), OpenDecision::Resume);
        assert_eq!(a.decide(Some(&head)), OpenDecision::Superseded);
        let too_new = OpenRequest {
            previous_epoch: 10,
            ..b.clone()
        };
        assert_eq!(too_new.decide(Some(&head)), OpenDecision::Superseded);
        let current = OpenRequest {
            previous_epoch: 9,
            ..b
        };
        assert_eq!(current.decide(Some(&head)), OpenDecision::Resume);
        let retired = Session {
            instance: None,
            epoch: 10,
            opened_after: 9,
        };
        assert_eq!(current.decide(Some(&retired)), OpenDecision::Superseded);
        let fresh = OpenRequest {
            instance: INSTANCE.into(),
            previous_epoch: 10,
        };
        assert_eq!(fresh.decide(Some(&retired)), OpenDecision::Create);
        let reply = OpenReply {
            epoch: 9,
            next: Position::FIRST,
            sweep_pending: true,
        };
        assert_eq!(OpenReply::parse(&reply.encode().unwrap()).unwrap(), reply);
        assert_eq!(
            outcome(SUPERSEDED_STATUS, Some(SUPERSEDED_MARKER)),
            ReportOutcome::StopAll
        );
        assert_eq!(outcome(SUPERSEDED_STATUS, None), ReportOutcome::Retry);
        assert_eq!(
            outcome(SUPERSEDED_STATUS, Some("superseded, superseded")),
            ReportOutcome::Retry
        );
        assert_eq!(outcome(503, Some(SUPERSEDED_MARKER)), ReportOutcome::Retry);
        assert_eq!(
            ReportOutcome::of_status(SUPERSEDED_STATUS),
            ReportOutcome::Retry
        );
    }

    #[test]
    fn startup_and_control_are_distinct() {
        let r = startup();
        let encoded = r.encode().unwrap();
        let v: Value = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(v["page"]["tasks"], json!([]));
        assert_eq!(v["page"]["final"], true);
        assert_eq!(Request::parse(&encoded).unwrap().request, r);
        let control = Request { page: None, ..r };
        let encoded = control.encode().unwrap();
        let v: Value = serde_json::from_slice(&encoded).unwrap();
        assert!(v.get("page").is_none());
        assert_eq!(Request::parse(&encoded).unwrap().request, control);
    }

    #[test]
    fn malformed_envelopes_are_not_empty_pages() {
        for bad in [
            "[]".into(),
            json!({"instance": INSTANCE, "epoch": 0}).to_string(),
            json!({"instance": INSTANCE, "epoch": 1, "page": null}).to_string(),
            json!({"instance": INSTANCE, "epoch": 1, "page": []}).to_string(),
            json!({"instance": INSTANCE, "epoch": 1, "reads": null}).to_string(),
            format!(r#"{{"instance":"{INSTANCE}","epoch":1,"epoch":2}}"#),
            format!(
                r#"{{"instance":"{INSTANCE}","epoch":1,"page":{{"position":{{"snapshot":1,"page":0}},"gen":0,"final":true,"tasks":null,"tasks":[]}}}}"#
            ),
        ] {
            assert!(Request::parse(bad.as_bytes()).is_err(), "{bad}");
        }
        let original = serde_json::to_value(startup()).unwrap();
        for (key, value) in [
            ("tasks", Value::Null),
            ("tasks", json!(vec![Value::Null; MAX_PAGE_TASKS + 1])),
            ("position", json!([1, 0])),
            ("position", json!({"snapshot":0,"page":0})),
            ("position", json!({"snapshot":MAX_SAFE_INT,"page":0})),
            ("gen", json!(MAX_SAFE_INT + 1)),
            ("final", json!(false)), // non-final empty page
        ] {
            let mut bad = original.clone();
            bad["page"][key] = value;
            assert!(Request::parse(bad.to_string().as_bytes()).is_err(), "{bad}");
        }
        let mut bad = original;
        bad["page"].as_object_mut().unwrap().remove("tasks");
        assert!(Request::parse(bad.to_string().as_bytes()).is_err());
    }

    #[test]
    fn entries_are_lenient_but_counted_before_filtering() {
        let mut v = serde_json::to_value(startup()).unwrap();
        let id = task_id(1);
        let read = read_id(2);
        v["page"]["tasks"] = json!([{"id": id}, null]);
        v["reads"] = json!([{"id": read}]);
        v["extension"] = json!("ignored");
        let got = Request::parse(v.to_string().as_bytes()).unwrap();
        assert_eq!(got.rejected_tasks, [id]);
        assert_eq!(got.rejected_reads, [read]);
        assert_eq!(got.unnamed_rejects, 1);
        assert!(got.request.page.unwrap().tasks.is_empty());
        v["reads"] = json!(vec![Value::Null; MAX_READ_ANSWERS + 1]);
        assert!(Request::parse(v.to_string().as_bytes()).is_err());
    }

    #[test]
    fn byte_limits_and_large_snapshot_pages() {
        let mut at = startup().encode().unwrap();
        at.resize(MAX_REPORT_BYTES, b' ');
        Request::parse(&at).unwrap();
        at.push(b' ');
        assert!(Request::parse(&at).is_err());
        assert!(Reply::parse(&at).is_err());
        assert_eq!(
            encode_bounded(&"a".repeat(MAX_REPORT_BYTES - 2))
                .unwrap()
                .len(),
            MAX_REPORT_BYTES
        );
        assert!(encode_bounded(&"a".repeat(MAX_REPORT_BYTES - 1)).is_err());

        let mut r = startup();
        let p = r.page.as_mut().unwrap();
        p.final_page = false;
        p.tasks = (0..MAX_PAGE_TASKS as u64)
            .map(|i| {
                ReportedTask::running(
                    &task_id(i),
                    "s-1",
                    1,
                    TAIL_BYTES as u64,
                    Some("\n".repeat(TAIL_BYTES)),
                )
            })
            .collect();
        assert!(
            r.encode().is_err(),
            "byte bound applies even below entry bound"
        );
        let mut rest = r.page.as_mut().unwrap().tasks.split_off(32);
        let mut total = r.encode().unwrap().len();
        let mut sent = 32;
        let mut pos = Position::FIRST.after(false).unwrap();
        while !rest.is_empty() {
            let after = rest.split_off(rest.len().min(32));
            let p = r.page.as_mut().unwrap();
            p.position = pos;
            p.tasks = rest;
            p.final_page = after.is_empty();
            sent += p.tasks.len();
            let body = r.encode().unwrap();
            total += body.len();
            Request::parse(&body).unwrap();
            pos = pos.after(false).unwrap();
            rest = after;
        }
        assert_eq!(sent, MAX_PAGE_TASKS);
        assert!(total > MAX_REPORT_BYTES);
    }

    #[test]
    fn only_the_original_page_replays_even_during_sweep() {
        let first = Receipt {
            position: Position::FIRST,
            digest: [1; 32],
        };
        let next = first.position.after(true).unwrap();
        let new = Receipt {
            position: next,
            digest: [2; 32],
        };
        assert_eq!(
            decide_page(first.position, None, first, false),
            PageDecision::Accept
        );
        assert_eq!(
            decide_page(next, Some(first), first, true),
            PageDecision::Replay
        );
        let changed = Receipt {
            digest: [9; 32],
            ..first
        };
        assert_eq!(
            decide_page(next, Some(first), changed, true),
            PageDecision::Conflict
        );
        assert_eq!(
            decide_page(next, Some(first), new, true),
            PageDecision::SweepPending
        );
        assert_eq!(
            decide_page(next, Some(first), new, false),
            PageDecision::Accept
        );
        let gap = Receipt {
            position: next.after(false).unwrap(),
            ..new
        };
        assert_eq!(
            decide_page(next, Some(first), gap, false),
            PageDecision::Conflict
        );
    }

    #[test]
    fn orders_survive_unknown_progress_and_server_reply_is_bounded() {
        let id = task_id(1);
        let next = Position::FIRST.after(true).unwrap();
        let future = json!({
            "progress": {"next": next, "sweep_pending": false, "disposition": {"kind":"future"}},
            "orders": {"stop":[id, "invalid"], "reads":[{"max":0}]}
        });
        let (p, o) = Reply::parse(future.to_string().as_bytes()).unwrap();
        assert_eq!(p, None);
        assert_eq!(o.stop, [id]);
        assert!(o.reads.is_empty());
        let mut reply = Reply {
            progress: Progress {
                next,
                sweep_pending: true,
                disposition: Disposition::Ack {
                    accepted: Position::FIRST,
                },
            },
            orders: TaskOrders {
                stop: (0..MAX_STOP_ORDERS as u64).map(task_id).collect(),
                forget: (0..MAX_STOP_ORDERS as u64).map(task_id).collect(),
                reads: Vec::new(),
            },
        };
        let body = reply.encode().unwrap();
        assert!(body.len() < MAX_REPORT_BYTES);
        assert_eq!(
            Reply::parse(&body).unwrap(),
            (Some(reply.progress), reply.orders.clone())
        );
        reply.orders.stop.push(task_id(MAX_STOP_ORDERS as u64));
        assert!(reply.encode().is_err());
    }

    #[test]
    fn ambiguous_progress_never_acknowledges_or_loses_orders() {
        let id = task_id(1);
        let rd = read_id(2);
        let orders =
            format!(r#"{{"stop":["{id}"],"reads":[{{"id":"{rd}","task_id":"{id}","max":1}}]}}"#);
        let next = r#"{"snapshot":2,"page":0}"#;
        let accepted = r#"{"snapshot":1,"page":0}"#;
        let ack = format!(r#"{{"kind":"ack","accepted":{accepted}}}"#);
        let ok = format!(r#""next":{next},"sweep_pending":false,"disposition":{ack}"#);
        let conflict = r#"{"kind":"conflict"}"#;
        let bad = [
            format!(
                r#""progress":{{"next":{next},"sweep_pending":false,"disposition":{conflict}}},"progress":{{{ok}}}"#
            ),
            format!(r#""progress":{{"disposition":{conflict},{ok}}}"#),
            format!(r#""progress":{{"next":{next},{ok}}}"#),
            format!(r#""progress":{{"sweep_pending":true,{ok}}}"#),
            format!(
                r#""progress":{{"next":{next},"sweep_pending":false,"disposition":{{"kind":"conflict","kind":"ack","accepted":{accepted}}}}}"#
            ),
            format!(
                r#""progress":{{"next":{next},"sweep_pending":false,"disposition":{{"kind":"ack","accepted":{accepted},"accepted":{accepted}}}}}"#
            ),
            format!(
                r#""progress":{{"next":{{"snapshot":3,"snapshot":2,"page":0}},"sweep_pending":false,"disposition":{ack}}}"#
            ),
            format!(
                r#""progress":{{"next":{next},"sweep_pending":false,"disposition":{{"kind":"ack","accepted":{{"snapshot":1,"page":1,"page":0}}}}}}"#
            ),
            format!(
                r#""progress":{{"next":{next},"sweep_pending":false,"disposition":{{"kind":"conflict","accepted":null,"accepted":null}}}}"#
            ),
        ];
        for fields in bad {
            let body = format!(r#"{{{fields},"orders":{orders}}}"#);
            let (progress, parsed) = Reply::parse(body.as_bytes()).unwrap();
            assert!(progress.is_none(), "{body}");
            assert_eq!(parsed.stop, std::slice::from_ref(&id), "{body}");
            assert_eq!(parsed.reads[0].id, rd, "{body}");
        }

        let body = format!(r#"{{"progress":{{{ok}}},"orders":{orders},"orders":{{}}}}"#);
        let (progress, parsed) = Reply::parse(body.as_bytes()).unwrap();
        assert_eq!(
            progress.unwrap().disposition,
            Disposition::Ack {
                accepted: Position::FIRST
            }
        );
        assert_eq!(parsed, TaskOrders::default());

        let body = format!(
            r#"{{"progress":{{{ok}}},"orders":{{"stop":[],"stop":["{id}"],"forget":["{id}"],"reads":[{{"id":"{rd}","task_id":"{id}","max":2,"max":1}},{{"id":"{rd}","task_id":"{id}","max":1}}]}}}}"#
        );
        let (progress, parsed) = Reply::parse(body.as_bytes()).unwrap();
        assert!(progress.is_some());
        assert!(parsed.stop.is_empty());
        assert_eq!(parsed.forget, [id]);
        assert_eq!(parsed.reads.len(), 1);
        assert_eq!(parsed.reads[0].id, rd);
    }

    #[test]
    fn disposition_kind_must_be_an_exact_string_literal() {
        let id = task_id(1);
        let rd = read_id(2);
        for (kind, valid) in [
            (json!({"ack": null}), false),
            (json!("Ack"), false),
            (json!("ack "), false),
            (json!("ack"), true),
        ] {
            let body = json!({
                "progress": {
                    "next": {"snapshot": 2, "page": 0},
                    "sweep_pending": false,
                    "disposition": {"kind": kind, "accepted": Position::FIRST},
                },
                "orders": {"stop": [id], "reads": [{"id": rd, "task_id": id, "max": 1}]},
            });
            let (progress, orders) = Reply::parse(body.to_string().as_bytes()).unwrap();
            assert_eq!(
                progress.map(|p| p.disposition),
                valid.then_some(Disposition::Ack {
                    accepted: Position::FIRST,
                }),
                "{body}"
            );
            assert_eq!(orders.stop, std::slice::from_ref(&id));
            assert_eq!(orders.reads.len(), 1);
            assert_eq!(orders.reads[0].id, rd);
        }
    }
}
