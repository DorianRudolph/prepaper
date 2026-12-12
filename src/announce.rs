//! arXiv-style announcements: submissions stay private until the next
//! scheduled announcement time, when they receive their public identifier
//! (`pp:YYYYMMDD:NNNN`, see [`crate::ids`]) and appear in the listings.

use chrono::{DateTime, Datelike, Duration, NaiveTime, TimeZone, Utc, Weekday};
use rusqlite::{Connection, OptionalExtension, params};

use crate::config::AnnounceConfig;
use crate::db::{self, now};
use crate::papers;
use crate::web::AppState;

#[derive(Debug, Clone)]
pub struct Schedule {
    times: Vec<NaiveTime>,
    days: Vec<Weekday>,
    /// How long before an announcement its deadline is.
    cutoff: Duration,
}

impl Schedule {
    pub fn parse(cfg: &AnnounceConfig) -> anyhow::Result<Schedule> {
        let mut times = Vec::new();
        for t in &cfg.times_utc {
            times.push(NaiveTime::parse_from_str(t, "%H:%M").map_err(|_| anyhow::anyhow!("announce.times_utc: bad time `{t}` (use HH:MM)"))?);
        }
        times.sort();
        let mut days = Vec::new();
        for d in &cfg.weekdays {
            days.push(d.parse::<Weekday>().map_err(|_| anyhow::anyhow!("announce.weekdays: bad day `{d}`"))?);
        }
        anyhow::ensure!(!times.is_empty() && !days.is_empty(), "announce: need at least one time and one weekday");
        anyhow::ensure!(cfg.cutoff_hours <= 72, "announce.cutoff_hours: at most 72");
        Ok(Schedule { times, days, cutoff: Duration::hours(cfg.cutoff_hours.into()) })
    }

    /// The deadline of the announcement at `slot`.
    pub fn deadline(&self, slot: DateTime<Utc>) -> DateTime<Utc> {
        slot - self.cutoff
    }

    /// When a submission made or last edited at `submitted_at` is announced,
    /// once it is ready: at the first time whose deadline is not before it,
    /// and after `now`.
    pub fn slot_for(&self, submitted_at: DateTime<Utc>, now: DateTime<Utc>) -> DateTime<Utc> {
        self.next_after(now.max(submitted_at + self.cutoff - Duration::seconds(1)))
    }

    fn slots_on(&self, day: chrono::NaiveDate) -> Vec<DateTime<Utc>> {
        if !self.days.contains(&day.weekday()) {
            return vec![];
        }
        self.times.iter().map(|t| Utc.from_utc_datetime(&day.and_time(*t))).collect()
    }

    /// First slot strictly after `t`.
    pub fn next_after(&self, t: DateTime<Utc>) -> DateTime<Utc> {
        let mut day = t.date_naive();
        for _ in 0..15 {
            if let Some(s) = self.slots_on(day).into_iter().find(|s| *s > t) {
                return s;
            }
            day += Duration::days(1);
        }
        t + Duration::days(1)
    }

    /// Last slot at or before `t`.
    pub fn last_at_or_before(&self, t: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let mut day = t.date_naive();
        for _ in 0..15 {
            if let Some(s) = self.slots_on(day).into_iter().rev().find(|s| *s <= t) {
                return Some(s);
            }
            day -= Duration::days(1);
        }
        None
    }
}

#[derive(Debug, Default)]
pub struct Summary {
    pub new: usize,
    pub revised: usize,
}

fn next_public_id(conn: &Connection, at: i64) -> rusqlite::Result<String> {
    let day = crate::util::ts(at).format("%Y%m%d").to_string();
    let n: i64 = conn
        .query_row("SELECT next FROM id_counters WHERE day = ?1", [&day], |r| r.get(0))
        .optional()?
        .unwrap_or(1);
    conn.execute(
        "INSERT INTO id_counters (day, next) VALUES (?1, ?2) ON CONFLICT(day) DO UPDATE SET next = excluded.next",
        params![day, n + 1],
    )?;
    Ok(crate::ids::format(&day, n))
}

/// Where a pending version stands. Without `[announce] review`, it is
/// announced at the next announcement time unless an administrator holds
/// it; with it, only once one approves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Announced at the next time, without review.
    Scheduled,
    /// Approved by an administrator: announced at the next time.
    Approved,
    /// Waiting for an administrator's approval.
    AwaitingReview,
    /// Held back by an administrator.
    Held,
    /// A new announcement whose submitter's endorsement is revoked (see
    /// `endorse::revoke`): it waits until the account is endorsed again.
    SubmitterRevoked,
}

impl Status {
    pub fn of(review_required: bool, review: Option<&str>, submitter_revoked: bool) -> Status {
        match review {
            Some("held") => Status::Held,
            _ if submitter_revoked => Status::SubmitterRevoked,
            Some("approved") => Status::Approved,
            _ if review_required => Status::AwaitingReview,
            _ => Status::Scheduled,
        }
    }

    /// Whether the next announcement includes it.
    pub fn goes_out(self) -> bool {
        matches!(self, Status::Scheduled | Status::Approved)
    }

    /// For the administrators' queue.
    pub fn label(self) -> &'static str {
        match self {
            Status::Scheduled => "scheduled",
            Status::Approved => "approved",
            Status::AwaitingReview => "awaiting review",
            Status::Held => "held",
            Status::SubmitterRevoked => "held: the submitter’s endorsement is revoked",
        }
    }

    /// For the authors: when it will be announced, given when it would be if
    /// it is ready (see `announcement_for`).
    pub fn for_authors(self, slot: i64) -> String {
        let when = crate::util::fmt_datetime(slot);
        match self {
            Status::Scheduled | Status::Approved => format!("It will be announced {when}."),
            Status::AwaitingReview => {
                format!("If an administrator approves it in time, it will appear on {when}. Otherwise it will appear at the next scheduled time after approval.")
            }
            Status::Held | Status::SubmitterRevoked => "It is on hold until an administrator releases it.".into(),
        }
    }
}

/// A version waiting to be announced.
pub struct Pending {
    pub version_id: i64,
    pub paper_id: i64,
    pub public_id: Option<String>,
    pub version: i64,
    pub title: String,
    /// JSON, as stored.
    pub macros: String,
    pub authors: Vec<crate::doc::Author>,
    pub submitted_at: i64,
    pub review: Option<String>,
    pub review_revision: i64,
    pub submitter_revoked: bool,
}

impl Pending {
    pub fn status(&self, review_required: bool) -> Status {
        Status::of(review_required, self.review.as_deref(), self.submitter_revoked)
    }
}

/// Every pending version, oldest submission first.
pub fn pending(conn: &Connection) -> rusqlite::Result<Vec<Pending>> {
    let mut st = conn.prepare(
        "SELECT v.id, v.paper_id, p.public_id, v.version, v.title, v.macros, v.authors, v.submitted_at, v.review,
                p.public_id IS NULL AND EXISTS
                  (SELECT 1 FROM users u WHERE u.id = p.submitter_id AND u.endorsement_revoked_at IS NOT NULL), v.review_revision
         FROM paper_versions v JOIN papers p ON p.id = v.paper_id
         WHERE v.announced_at IS NULL
         ORDER BY v.submitted_at, v.id",
    )?;
    st.query_map([], |r| {
        let authors: String = r.get(6)?;
        Ok(Pending {
            version_id: r.get(0)?,
            paper_id: r.get(1)?,
            public_id: r.get(2)?,
            version: r.get(3)?,
            title: r.get(4)?,
            macros: r.get(5)?,
            authors: serde_json::from_str(&authors).unwrap_or_default(),
            submitted_at: r.get(7)?,
            review: r.get(8)?,
            submitter_revoked: r.get(9)?,
            review_revision: r.get(10)?,
        })
    })?
    .collect()
}

/// Record an administrator's decision on a pending version: "approved" or
/// "held". An approval is for the text the administrator saw: it fails if the
/// version was edited since (`seen` is the submission time they saw). False
/// if it is no longer pending or changed.
pub fn set_review(conn: &Connection, version_id: i64, seen: i64, revision: i64, review: &str) -> rusqlite::Result<bool> {
    let n = conn.execute(
        "UPDATE paper_versions SET review = ?3
         WHERE id = ?1 AND announced_at IS NULL AND ((submitted_at = ?2 AND review_revision = ?4) OR ?3 = 'held')",
        params![version_id, seen, review, revision],
    )?;
    Ok(n == 1)
}

fn announce_version(tx: &Connection, vid: i64, pid: i64, version: i64, at: i64, summary: &mut Summary) -> rusqlite::Result<()> {
    let pending_meta: Option<String> = tx.query_row("SELECT pending_meta FROM paper_versions WHERE id = ?1", [vid], |r| r.get(0))?;
    if let Some(raw) = pending_meta {
        let paper = papers::load(tx, pid)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        let pending: papers::PendingMeta = serde_json::from_str(&raw).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
        })?;
        let mut meta = pending.apply(&paper.meta);
        for (kind, detail) in papers::meta_changes(&paper.meta, &mut meta) {
            papers::add_event(tx, pid, kind, &detail, at)?;
        }
        papers::save_meta(tx, pid, &meta)?;
    }
    tx.execute("UPDATE paper_versions SET announced_at = ?2, pending_meta = NULL WHERE id = ?1", params![vid, at])?;
    let public_id: Option<String> = tx.query_row("SELECT public_id FROM papers WHERE id = ?1", [pid], |r| r.get(0))?;
    if public_id.is_none() {
        let id = next_public_id(tx, at)?;
        tx.execute(
            "UPDATE papers SET public_id = ?2, state = 'announced', announced_at = ?3 WHERE id = ?1",
            params![pid, id, at],
        )?;
        papers::add_event(tx, pid, "announced", "v1", at)?;
        summary.new += 1;
    } else {
        papers::add_event(tx, pid, "revised", &format!("v{version}"), at)?;
        summary.revised += 1;
    }
    papers::update_fts(tx, pid)
}

fn record(tx: &Connection, at: i64, summary: &Summary) -> rusqlite::Result<()> {
    if summary.new + summary.revised > 0 {
        tx.execute(
            "INSERT INTO announcements (at, new_count, rev_count) VALUES (?1, ?2, ?3)
             ON CONFLICT(at) DO UPDATE SET new_count = new_count + excluded.new_count, rev_count = rev_count + excluded.rev_count",
            params![at, summary.new as i64, summary.revised as i64],
        )?;
    }
    Ok(())
}

/// Announce, as of `at`, every pending version submitted or last edited at or
/// before `deadline` that is ready (see [`Status`]).
pub fn run(conn: &mut Connection, at: i64, deadline: i64, review_required: bool) -> rusqlite::Result<Summary> {
    let tx = db::write_tx(conn)?;
    let mut summary = Summary::default();
    for p in pending(&tx)? {
        if p.submitted_at <= deadline && p.status(review_required).goes_out() {
            announce_version(&tx, p.version_id, p.paper_id, p.version, at, &mut summary)?;
        }
    }
    record(&tx, at, &summary)?;
    db::meta_set(&tx, "last_announcement_slot", &at.to_string())?;
    tx.commit()?;
    Ok(summary)
}

/// Announce one pending version now, at an administrator's request, whatever
/// its status. False if it is no longer pending or was edited since `seen`.
pub fn announce_now(conn: &mut Connection, version_id: i64, seen: i64, revision: i64, at: i64) -> rusqlite::Result<bool> {
    let tx = db::write_tx(conn)?;
    let row: Option<(i64, i64)> = tx
        .query_row(
            "SELECT paper_id, version FROM paper_versions WHERE id = ?1 AND announced_at IS NULL AND submitted_at = ?2 AND review_revision = ?3",
            params![version_id, seen, revision],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((pid, version)) = row else { return Ok(false) };
    let mut summary = Summary::default();
    announce_version(&tx, version_id, pid, version, at, &mut summary)?;
    record(&tx, at, &summary)?;
    tx.commit()?;
    Ok(true)
}

pub fn next_announcement(state: &AppState) -> i64 {
    state.schedule.next_after(Utc::now()).timestamp()
}

/// When a submission made or last edited at `submitted_at` is announced, once
/// it is ready, and that announcement's deadline.
pub fn announcement_for(state: &AppState, submitted_at: i64) -> (i64, i64) {
    let slot = state.schedule.slot_for(crate::util::ts(submitted_at), Utc::now());
    (slot.timestamp(), state.schedule.deadline(slot).timestamp())
}

pub async fn scheduler(state: AppState) {
    loop {
        // Catch up on a slot missed while the server was down.
        let st = state.clone();
        let res = db::run(&state.db, move |c| {
            let last: i64 = db::meta_get(c, "last_announcement_slot")?.and_then(|s| s.parse().ok()).unwrap_or(0);
            if let Some(slot) = st.schedule.last_at_or_before(Utc::now()) {
                let deadline = st.schedule.deadline(slot).timestamp();
                let slot = slot.timestamp();
                if slot > last {
                    return Ok(Some((slot, run(c, slot, deadline, st.cfg.announce.review)?)));
                }
            }
            Ok(None)
        })
        .await;
        match res {
            Ok(Some((slot, s))) => tracing::info!(slot, new = s.new, revised = s.revised, "announcement"),
            Ok(None) => {}
            Err(e) => tracing::error!("announcement failed: {e}"),
        }
        let next = state.schedule.next_after(Utc::now());
        let wait = (next.timestamp() - now()).max(1) as u64;
        tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_secs(wait.min(3600))) => {}
            _ = state.announce_notify.notified() => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{self, Author, PaperMeta, VersionContent};
    use crate::papers::{NewVersion, SubmitOutcome, submit};

    fn setup() -> Connection {
        let mut c = Connection::open_in_memory().unwrap();
        db::initialize_schema(&mut c).unwrap();
        c.execute("INSERT INTO users (name, created_at) VALUES ('A. Example', 0)", []).unwrap();
        c
    }

    fn submit_as(c: &Connection, pid: Option<i64>, title: &str) -> i64 {
        let content = VersionContent {
            title: title.into(),
            authors: vec![Author { name: "A. Example".into() }],
            abstract_: "Abstract.".into(),
            body: String::new(),
            evidence: vec![],
            ai_disclosure: Default::default(),
            macros: Default::default(),
            bib: String::new(),
        };
        let source = doc::yaml::emit_source(&doc::assemble(&content, &PaperMeta::default()), &content.body);
        match submit(c, 1, pid, &NewVersion { content: &content, source: &source, figures: &[] }, PaperMeta::default()).unwrap() {
            SubmitOutcome::Created { paper_id } | SubmitOutcome::Versioned { paper_id } | SubmitOutcome::MetaOnly { paper_id } => paper_id,
        }
    }

    fn find(c: &Connection, title: &str) -> Pending {
        pending(c).unwrap().into_iter().find(|p| p.title == title).unwrap()
    }

    fn announced(c: &Connection) -> Vec<String> {
        let mut st = c.prepare("SELECT title FROM paper_versions WHERE announced_at IS NOT NULL ORDER BY title").unwrap();
        st.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
    }

    #[test]
    fn pilot_schedule_announces_friday_submissions_on_saturday() {
        let cfg: crate::config::Config = toml::from_str(include_str!("../prepaper.example.toml")).unwrap();
        let schedule = Schedule::parse(&cfg.announce).unwrap();
        let friday = Utc.with_ymd_and_hms(2026, 12, 11, 9, 0, 0).unwrap();
        let saturday = Utc.with_ymd_and_hms(2026, 12, 12, 0, 0, 0).unwrap();
        let tuesday = Utc.with_ymd_and_hms(2026, 12, 15, 0, 0, 0).unwrap();
        assert_eq!(schedule.deadline(saturday), friday);
        assert_eq!(schedule.next_after(friday), saturday);
        assert_eq!(schedule.slot_for(friday, friday), saturday);
        assert_eq!(schedule.slot_for(friday + Duration::seconds(1), friday), tuesday);
    }

    #[test]
    fn submissions_after_the_deadline_wait_for_the_next_announcement() {
        let cfg = AnnounceConfig { times_utc: vec!["20:00".into()], weekdays: vec!["wed".into(), "thu".into()], cutoff_hours: 6, review: false };
        let s = Schedule::parse(&cfg).unwrap();
        let at = |d: u32, h: u32, m: u32| Utc.with_ymd_and_hms(2026, 12, d, h, m, 0).unwrap(); // 9 Dec 2026 is a Wednesday
        let now = at(9, 10, 0);
        assert_eq!(s.slot_for(at(9, 13, 59), now), at(9, 20, 0));
        assert_eq!(s.slot_for(at(9, 14, 0), now), at(9, 20, 0));
        assert_eq!(s.slot_for(at(9, 14, 1), now), at(10, 20, 0));
        // Thursday's deadline missed: next Wednesday.
        assert_eq!(s.slot_for(at(10, 15, 0), now), at(16, 20, 0));
        // Released after its announcement time: the next one.
        assert_eq!(s.slot_for(at(9, 13, 0), at(9, 21, 0)), at(10, 20, 0));
        assert_eq!(s.deadline(at(9, 20, 0)), at(9, 14, 0));

        // A run includes only what was submitted by the deadline.
        let mut c = setup();
        submit_as(&c, None, "Early");
        submit_as(&c, None, "Late");
        c.execute("UPDATE paper_versions SET submitted_at = submitted_at - 100 WHERE title = 'Early'", []).unwrap();
        let early = find(&c, "Early").submitted_at;
        run(&mut c, early + 1000, early + 50, false).unwrap();
        assert_eq!(announced(&c), ["Early"]);
    }

    #[test]
    fn holds_and_approvals_decide_what_is_announced() {
        let mut c = setup();
        for t in ["A", "B", "C"] {
            submit_as(&c, None, t);
        }
        let b = find(&c, "B");
        assert!(set_review(&c, b.version_id, 0, 0, "held").unwrap(), "a hold needs no matching edit time");
        let later = db::now() + 10;
        run(&mut c, later, later, false).unwrap();
        assert_eq!(announced(&c), ["A", "C"]);

        // With review, only approved submissions go out.
        submit_as(&c, None, "D");
        run(&mut c, later + 10, later + 10, true).unwrap();
        assert_eq!(announced(&c), ["A", "C"]);
        let d = find(&c, "D");
        assert_eq!(d.status(true), Status::AwaitingReview);
        assert!(set_review(&c, d.version_id, d.submitted_at, 0, "approved").unwrap());
        run(&mut c, later + 20, later + 20, true).unwrap();
        assert_eq!(announced(&c), ["A", "C", "D"]);

        // Announcing now ignores the hold, but not a stale view.
        assert!(!announce_now(&mut c, b.version_id, b.submitted_at - 1, 0, later + 30).unwrap());
        assert!(announce_now(&mut c, b.version_id, b.submitted_at, 0, later + 30).unwrap());
        assert_eq!(announced(&c), ["A", "B", "C", "D"]);
        let ids: i64 = c.query_row("SELECT COUNT(DISTINCT public_id) FROM papers", [], |r| r.get(0)).unwrap();
        assert_eq!(ids, 4);
    }

    #[test]
    fn an_edit_undoes_an_approval_but_not_a_hold() {
        let c = setup();
        let pid = submit_as(&c, None, "First");
        let v = find(&c, "First");
        assert!(set_review(&c, v.version_id, v.submitted_at, 0, "approved").unwrap());
        c.execute("UPDATE paper_versions SET submitted_at = submitted_at - 5", []).unwrap(); // the edit comes later
        submit_as(&c, Some(pid), "First, corrected");
        let v2 = find(&c, "First, corrected");
        assert_eq!(v2.version_id, v.version_id);
        assert_eq!(v2.status(false), Status::Scheduled);
        // An approval of the text seen before the edit is refused.
        assert!(!set_review(&c, v.version_id, v2.submitted_at, v.review_revision, "approved").unwrap());

        assert!(set_review(&c, v2.version_id, v2.submitted_at, 0, "held").unwrap());
        submit_as(&c, Some(pid), "First, corrected again");
        assert_eq!(find(&c, "First, corrected again").status(false), Status::Held);
    }

    #[test]
    fn a_returned_submission_goes_back_as_a_draft_with_the_reason() {
        let mut c = setup();
        // A new announcement: the paper disappears, the submitter keeps a draft.
        let pid = submit_as(&c, None, "New");
        assert!(papers::return_to_authors(&c, pid, "Please state the result precisely.").unwrap());
        assert!(papers::load(&c, pid).unwrap().is_none());
        let (paper, reason, source): (Option<i64>, String, String) = c
            .query_row("SELECT paper_id, returned_reason, source FROM drafts WHERE user_id = 1", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        assert_eq!((paper, reason.as_str()), (None, "Please state the result precisely."));
        assert!(source.contains("New"));
        c.execute("DELETE FROM drafts", []).unwrap();

        // A revision: the announced version stays, the draft revises the paper.
        let pid = submit_as(&c, None, "Old");
        run(&mut c, db::now() + 10, db::now() + 10, false).unwrap();
        submit_as(&c, Some(pid), "Revised");
        assert!(papers::return_to_authors(&c, pid, "Spam.").unwrap());
        let titles: Vec<String> = papers::versions(&c, pid).unwrap().into_iter().map(|v| v.content.title).collect();
        assert_eq!(titles, ["Old"]);
        let paper: Option<i64> = c.query_row("SELECT paper_id FROM drafts WHERE user_id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(paper, Some(pid));
        assert!(!papers::return_to_authors(&c, pid, "Nothing pending.").unwrap());
    }
}
