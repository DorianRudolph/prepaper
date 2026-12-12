use super::*;
use crate::doc::{PaperMeta, VersionContent};
use crate::{doc, papers};

fn submit(c: &mut Connection, pid: Option<i64>, title: &str, requested: bool) -> i64 {
    let v = VersionContent {
        title: title.into(),
        authors: vec![doc::Author { name: "Ada".into() }],
        abstract_: "Abstract".into(),
        body: "Result".into(),
        evidence: vec![],
        ai_disclosure: Default::default(),
        macros: Default::default(),
        bib: String::new(),
    };
    let source = doc::yaml::emit_source(&doc::assemble(&v, &PaperMeta::default()), &v.body);
    let tx = db::write_tx(c).unwrap();
    let outcome = papers::submit(
        &tx,
        1,
        pid,
        &papers::NewVersion {
            content: &v,
            source: &source,
            figures: &[],
        },
        PaperMeta::default(),
    )
    .unwrap();
    submitted(&tx, &outcome, requested, &Config::default()).unwrap();
    tx.commit().unwrap();
    c.query_row("SELECT MAX(id) FROM paper_versions", [], |r| r.get(0))
        .unwrap()
}

fn status(c: &Connection, vid: i64) -> rusqlite::Result<Option<Status>> {
    Ok(for_paper(c, 1)?.remove(&vid))
}

fn setup(c: &mut Connection) {
    c.pragma_update(None, "foreign_keys", true).unwrap();
    db::initialize_schema(c).unwrap();
    c.execute("INSERT INTO users (id,name,created_at) VALUES (1,'Ada',0)", [])
        .unwrap();
}

fn stamp(at: i64) -> Result<Stamp, Failure> {
    Ok(Stamp {
        at,
        response: vec![1, 2, 3],
    })
}

#[test]
fn opt_in_is_per_version_and_late_results_cannot_recreate_receipts() {
    let mut c = Connection::open_in_memory().unwrap();
    setup(&mut c);
    let v1 = submit(&mut c, None, "First", false);
    assert!(status(&c, v1).unwrap().is_none());
    let now = db::now() + 10;
    assert_eq!(submit(&mut c, Some(1), "Replacement", true), v1);
    let job = due(&mut c, now).unwrap().unwrap();
    submit(&mut c, Some(1), "Another", false);
    finish(&c, job, stamp(now), now).unwrap();
    assert!(status(&c, v1).unwrap().is_none());
    submit(&mut c, Some(1), "Final", true);
    let job = due(&mut c, now).unwrap().unwrap();
    let old = job.id.clone();
    finish(&c, job, stamp(now), now).unwrap();
    c.execute_batch(
        "UPDATE papers SET state='announced',public_id='pp:20261212:0001',announced_at=1;
                     UPDATE paper_versions SET announced_at=1;",
    )
    .unwrap();
    let v2 = submit(&mut c, Some(1), "Revision", false);
    assert_ne!(v1, v2);
    assert_eq!(status(&c, v1).unwrap().unwrap().at, Some(now));
    assert!(status(&c, v2).unwrap().is_none());
    papers::change_byline(&c, 1, 1, Some("A. Example")).unwrap();
    assert!(status(&c, v2).unwrap().is_none());
    let corrected = status(&c, v1).unwrap().unwrap();
    assert_ne!(corrected.id, old);
    assert!(corrected.at.is_none());
    let late = due(&mut c, now).unwrap().unwrap();
    papers::change_byline(&c, 1, 1, Some("Another Name")).unwrap();
    finish(&c, late, stamp(now), now).unwrap();
    assert!(status(&c, v1).unwrap().unwrap().at.is_none());
    let late = due(&mut c, now).unwrap().unwrap();
    papers::delete(&c, 1, false).unwrap();
    finish(&c, late, stamp(now), now).unwrap();
    assert!(status(&c, v1).unwrap().is_none());
}

#[test]
fn interrupted_jobs_survive_reopening_and_back_off_until_verified() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.db");
    let mut c = Connection::open(&path).unwrap();
    setup(&mut c);
    let vid = submit(&mut c, None, "Queued", true);
    let mut now = db::now() + 5;
    let interrupted = due(&mut c, now).unwrap().unwrap();
    drop(c);
    let mut c = Connection::open(path).unwrap();
    db::initialize_schema(&mut c).unwrap();
    assert!(due(&mut c, now + 59).unwrap().is_none());
    now += 60;
    for delay in [30, 120, 600, 3600, 21600, 21600] {
        let job = due(&mut c, now).unwrap().unwrap();
        assert_eq!(job.imprint, interrupted.imprint);
        finish(&c, job, Err(Failure::Temporary), now).unwrap();
        now += delay;
        assert!(due(&mut c, now - 1).unwrap().is_none());
    }
    assert_eq!(alerts(&c, now).unwrap().len(), 1);
    let job = due(&mut c, now).unwrap().unwrap();
    finish(&c, job, stamp(now), now).unwrap();
    assert!(alerts(&c, now).unwrap().is_empty());
    assert_eq!(status(&c, vid).unwrap().unwrap().at, Some(now));
    assert!(due(&mut c, now + 99999).unwrap().is_none());
}

#[test]
fn invalid_receipts_require_operator_attention() {
    let mut c = Connection::open_in_memory().unwrap();
    setup(&mut c);
    let vid = submit(&mut c, None, "Queued", true);
    let now = db::now() + 5;
    let job = due(&mut c, now).unwrap().unwrap();
    finish(&c, job, Err(Failure::Verification), now).unwrap();
    assert!(status(&c, vid).unwrap().unwrap().blocked);
    assert!(due(&mut c, now + 99999).unwrap().is_none());
    assert_eq!(alerts(&c, now).unwrap()[0].1, 1);
}

#[test]
fn real_and_simulated_queues_are_isolated_before_the_worker_starts() {
    let dev = Config::default();
    let prod = Config {
        mode: crate::config::Mode::Prod,
        dfn_timestamps: true,
        ..Default::default()
    };
    let mut c = Connection::open_in_memory().unwrap();
    setup(&mut c);
    let vid = submit(&mut c, None, "Example", false);
    assert!(check_mode(&c, &prod).is_ok());
    let outcome = SubmitOutcome::Versioned { paper_id: 1 };
    let tx = db::write_tx(&mut c).unwrap();
    let disabled = Config {
        dfn_timestamps: false,
        ..prod.clone()
    };
    submitted(&tx, &outcome, true, &disabled).unwrap();
    assert!(status(&tx, vid).unwrap().is_none());
    submitted(&tx, &outcome, true, &prod).unwrap();
    assert!(status(&tx, vid).unwrap().is_some());
    assert!(check_mode(&tx, &prod).is_ok());
    assert!(check_mode(&tx, &dev).is_err());
    tx.rollback().unwrap();
    submit(&mut c, Some(1), "Simulated", true);
    assert!(check_mode(&c, &dev).is_ok());
    assert!(check_mode(&c, &prod).is_err());
}

#[tokio::test]
async fn simulated_receipt_access_follows_publication_and_removal() {
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode, header},
    };
    use std::io::{Cursor, Read};
    use tower::ServiceExt;
    let pool = db::Pool::builder()
        .max_size(1)
        .build(r2d2_sqlite::SqliteConnectionManager::memory())
        .unwrap();
    let url = {
        let mut c = pool.get().unwrap();
        setup(&mut c);
        let vid = submit(&mut c, None, "Example", true);
        c.execute_batch(
            "INSERT INTO users (id,name,created_at) VALUES (2,'Guest',0);
            INSERT INTO local_accounts (user_id,username,salt,password_hash) VALUES
                (1,'private_login',X'00',X'00'), (2,'reader',X'00',X'00');",
        )
        .unwrap();
        for (uid, token) in [(1, "author"), (2, "reader")] {
            c.execute(
                "INSERT INTO sessions VALUES (?1,?2,'csrf',0,?3)",
                params![crate::util::sha256_hex(token.as_bytes()), uid, db::now() + 600],
            )
            .unwrap();
        }
        let blob = b"test figure";
        let hash = crate::util::sha256_hex(blob);
        c.execute(
            "INSERT INTO blobs(hash,mime,size,width,height,data,created_at) VALUES (?1,'image/png',11,1,1,?2,0)",
            params![hash, blob],
        )
        .unwrap();
        c.execute(
            "INSERT INTO version_figures VALUES (?1,'one.png',?2)",
            params![vid, hash],
        )
        .unwrap();
        format!("/receipt/{}", status(&c, vid).unwrap().unwrap().id)
    };
    let state = AppState::new(Default::default(), pool.clone()).unwrap();
    assert!(process(&state).await.unwrap());
    let app = crate::web::router(state);
    let request = async |token: &str, remove: bool| {
        let req = if remove {
            Request::post(format!("{url}/remove"))
        } else {
            Request::get(&url)
        }
        .header(header::COOKIE, format!("pp_session={token}"))
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(if remove { "csrf=csrf" } else { "" }))
        .unwrap();
        app.clone().oneshot(req).await.unwrap()
    };
    for token in ["", "reader"] {
        assert_eq!(request(token, false).await.status(), StatusCode::NOT_FOUND);
    }
    let private = request("author", false).await;
    assert_eq!(private.status(), StatusCode::OK);
    assert_eq!(private.headers()[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(
        private.headers()[header::CONTENT_DISPOSITION],
        "attachment; filename=\"pp-pending-1v1-receipt.zip\""
    );
    let bytes = to_bytes(private.into_body(), 1_000_000).await.unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
    let mut sums = String::new();
    zip.by_name("receipt.txt").unwrap().read_to_string(&mut sums).unwrap();
    assert!(sums.contains("# Version       1\n"));
    assert!(sums.contains("# Submitted by  \"Ada\"\n"));
    assert!(sums.contains(url.strip_prefix("/receipt/").unwrap()));
    assert!(!sums.contains("private_login"));
    for absent in [
        "submission.json",
        "SHA256SUMS",
        "proof/timestamp.tsr",
        "proof/dfn-root.pem",
    ] {
        assert!(zip.by_name(absent).is_err());
    }
    let mut note = String::new();
    zip.by_name("proof/simulated-timestamp.txt")
        .unwrap()
        .read_to_string(&mut note)
        .unwrap();
    assert!(note.contains("Simulated timestamp"));
    assert!(note.contains(&crate::util::sha256_hex(sums.as_bytes())));
    let checksums = sums.lines().filter(|line| !line.starts_with('#'));
    assert_eq!(checksums.clone().count(), 3);
    for line in checksums {
        let (hash, file) = line.split_once("  ").unwrap();
        let mut data = Vec::new();
        zip.by_name(file).unwrap().read_to_end(&mut data).unwrap();
        assert_eq!(crate::util::sha256_hex(&data), hash);
        assert!(!String::from_utf8_lossy(&data).contains("private_login"));
    }
    pool.get()
        .unwrap()
        .execute_batch(
            "UPDATE papers SET state='announced',public_id='pp:20261212:0001',announced_at=1;
                     UPDATE paper_versions SET announced_at=1;",
        )
        .unwrap();
    let public = request("", false).await;
    assert_eq!(public.status(), StatusCode::OK);
    assert_eq!(public.headers()[header::CACHE_CONTROL], "private, no-store");
    let filename = "pp-20261212-0001v1-receipt.zip";
    let named = async |file: &str| {
        let req = Request::get(format!("{url}/{file}")).body(Body::empty()).unwrap();
        app.clone().oneshot(req).await.unwrap()
    };
    let download = named(filename).await;
    assert_eq!(download.status(), StatusCode::OK);
    for response in [&public, &download] {
        assert_eq!(
            response.headers()[header::CONTENT_DISPOSITION],
            format!("attachment; filename=\"{filename}\"")
        );
    }
    assert_eq!(
        named("pp-20261212-0001v2-receipt.zip").await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(request("reader", true).await.status(), StatusCode::FORBIDDEN);
    assert_eq!(request("author", true).await.status(), StatusCode::SEE_OTHER);
    assert_eq!(request("", false).await.status(), StatusCode::NOT_FOUND);
    assert_eq!(named(filename).await.status(), StatusCode::NOT_FOUND);
}
