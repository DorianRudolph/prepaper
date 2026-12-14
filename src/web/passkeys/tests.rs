use super::*;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use serde_json::Value;
use tower::ServiceExt;

const ORIGIN: &str = "https://prepaper.example.org";

fn state() -> AppState {
    let cfg = Config {
        base_url: ORIGIN.into(),
        ..Config::default()
    };
    let pool = db::Pool::builder()
        .max_size(1)
        .build(r2d2_sqlite::SqliteConnectionManager::memory())
        .unwrap();
    {
        let mut c = pool.get().unwrap();
        c.pragma_update(None, "foreign_keys", true).unwrap();
        db::initialize_schema(&mut c).unwrap();
    }
    AppState::new(cfg, pool).unwrap()
}

async fn post(st: &AppState, path: &str, body: &str, origin: &str, cookie: &str) -> Response {
    let req = Request::post(path)
        .header(header::ORIGIN, origin)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(header::COOKIE, cookie)
        .body(Body::from(body.to_string()))
        .unwrap();
    crate::web::router(st.clone()).oneshot(req).await.unwrap()
}

async fn options(response: Response) -> (Value, CookieJar) {
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers();
    assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
    let cookie = headers[header::SET_COOKIE].to_str().unwrap();
    for flag in ["Secure", "HttpOnly", "SameSite=Strict", "Max-Age=300"] {
        assert!(cookie.contains(flag));
    }
    let cookie = Cookie::parse(cookie.to_owned()).unwrap();
    let data = to_bytes(response.into_body(), 65536).await.unwrap();
    (
        serde_json::from_slice(&data).unwrap(),
        CookieJar::new().add(cookie),
    )
}

#[tokio::test]
async fn authentication_is_discoverable_verified_and_single_use() {
    let st = state();
    let path = "/passkeys/request";
    assert_eq!(
        post(&st, path, "", "https://elsewhere.example.org", "")
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let (data, jar) = options(post(&st, path, "", ORIGIN, "").await).await;
    assert_eq!(data["publicKey"]["rpId"], "prepaper.example.org");
    assert_eq!(data["publicKey"]["userVerification"], "required");
    assert!(
        data["publicKey"]["allowCredentials"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
    let flow = data["flow"].as_str().unwrap();
    assert!(matches!(
        st.passkeys.take(&jar, flow).unwrap(),
        Operation::Authenticate(None, _)
    ));
    assert!(st.passkeys.take(&jar, flow).is_err());
    let (data, _) = options(post(&st, path, "", ORIGIN, "").await).await;
    assert!(
        st.passkeys
            .take(&jar, data["flow"].as_str().unwrap())
            .is_err()
    );
    let (data, jar) = options(post(&st, path, "", ORIGIN, "").await).await;
    let flow = data["flow"].as_str().unwrap();
    st.passkeys
        .pending
        .lock()
        .unwrap()
        .get_mut(flow)
        .unwrap()
        .expires = Instant::now();
    assert!(st.passkeys.take(&jar, flow).is_err());
}

#[tokio::test]
async fn registration_requires_a_valid_link_and_keeps_it_until_success() {
    let st = state();
    let token = local::issue_invite(&st.db.get().unwrap(), None, now()).unwrap();
    let path = "/passkeys/register";
    let fields = format!("username=First.Last&name=Example&token={token}");
    let form = format!("via=invitation&{fields}");
    assert_eq!(
        post(
            &st,
            path,
            &format!("{form}&contact_email=invalid"),
            ORIGIN,
            ""
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );
    let form = format!("{form}&contact_email=private%40example.org");
    assert!(
        !post(&st, path, &format!("via=coauthor&{fields}"), ORIGIN, "")
            .await
            .status()
            .is_success()
    );
    assert!(
        !post(&st, path, &form.replace(&token, "invalid"), ORIGIN, "")
            .await
            .status()
            .is_success()
    );
    let (data, jar) = options(post(&st, path, &form, ORIGIN, "").await).await;
    assert!(!data.to_string().contains("private@example.org"));
    let pk = &data["publicKey"];
    assert_eq!(pk["user"]["name"], "first.last");
    assert_eq!(pk["authenticatorSelection"]["residentKey"], "required");
    assert_eq!(pk["authenticatorSelection"]["userVerification"], "required");
    assert_ne!(pk["user"]["id"], "first.last");
    let flow = data["flow"].as_str().unwrap();
    let reply = json!({"flow":flow,"credential":{"type":"public-key","id":"AQ","rawId":"AQ",
        "response":{"attestationObject":"AQ","clientDataJSON":"AQ"}}});
    let cookie = format!("{}={}", BINDING, jar.get(BINDING).unwrap().value());
    let bad = format!("{fields}&passkey={}", util::urlencode(&reply.to_string()));
    assert_eq!(
        post(&st, "/invite", &bad, ORIGIN, &cookie).await.status(),
        StatusCode::FORBIDDEN
    );
    assert!(st.passkeys.take(&jar, flow).is_err());
    assert!(
        local::invite_valid(&st.db.get().unwrap(), &local::secret_hash(&token), now()).unwrap()
    );
    // Password signup and login remain available, including dotted names.
    let fields = format!("{fields}&password=correct-test-password");
    assert_eq!(
        post(&st, "/invite", &fields, ORIGIN, "").await.status(),
        StatusCode::OK
    );
    assert_eq!(
        st.db
            .get()
            .unwrap()
            .query_row("SELECT count(*) FROM contact_emails", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        post(
            &st,
            "/login",
            "username=first.last&password=correct-test-password",
            ORIGIN,
            ""
        )
        .await
        .status(),
        StatusCode::SEE_OTHER
    );
}

#[test]
fn existing_database_gets_passkeys_and_account_deletion_cascades() {
    let mut c = Connection::open_in_memory().unwrap();
    c.pragma_update(None, "foreign_keys", true).unwrap();
    c.execute_batch(include_str!("../../schema.sql")).unwrap();
    c.pragma_update(None, "user_version", 17).unwrap();
    let token = local::issue_invite(&c, None, now()).unwrap();
    let tx = db::write_tx(&mut c).unwrap();
    let (uid, _) = local::register(
        &tx,
        &local::secret_hash(&token),
        "test.user",
        "Test",
        None,
        now(),
    )
    .unwrap();
    tx.commit().unwrap();
    db::initialize_schema(&mut c).unwrap();
    assert!(!local::password_matches("", &[], &[]));
    c.execute(
        "INSERT INTO passkeys (user_id,user_handle,credential_id,credential,label,created_at)
        VALUES (?1,randomblob(16),randomblob(32),'private key metadata','Laptop',0)",
        [uid],
    )
    .unwrap();
    db::initialize_schema(&mut c).unwrap();
    assert_eq!(methods(&c, uid).unwrap(), (false, 1));
    let export = super::super::account::export_json(&c, uid).unwrap();
    assert_eq!(export["passkeys"][0]["label"], "Laptop");
    assert!(!export.to_string().contains("private key metadata"));
    c.execute("DELETE FROM users WHERE id=?1", [uid]).unwrap();
    assert_eq!(
        c.query_row("SELECT count(*) FROM passkeys", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn the_only_sign_in_method_cannot_be_removed() {
    let st = state();
    let mut c = st.db.get().unwrap();
    let tx = db::write_tx(&mut c).unwrap();
    let (uid, _) = local::register_coauthor(&tx, "key.only", "Test", None, now()).unwrap();
    let add = || {
        tx.query_row(
            "INSERT INTO passkeys (user_id,user_handle,credential_id,credential,label,created_at)
        VALUES (?1,zeroblob(16),randomblob(32),'{}','Test key',0) RETURNING id",
            [uid],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    let id = add();
    add();
    tx.commit().unwrap();
    {
        let tx = db::write_tx(&mut c).unwrap();
        assert!(remove_key(&tx, uid + 1, id).is_err());
        remove_key(&tx, uid, id).unwrap();
        tx.commit().unwrap();
    }
    {
        let tx = db::write_tx(&mut c).unwrap();
        let remaining = tx
            .query_row("SELECT id FROM passkeys", [], |r| r.get::<_, i64>(0))
            .unwrap();
        assert!(matches!(
            remove_key(&tx, uid, remaining),
            Err(AppError::BadRequest(_))
        ));
    }
    assert_eq!(methods(&c, uid).unwrap(), (false, 1));
}

#[tokio::test]
async fn password_account_needs_fresh_confirmation_to_add_a_passkey() {
    let st = state();
    let (cookie, csrf) = {
        let mut c = st.db.get().unwrap();
        let tx = db::write_tx(&mut c).unwrap();
        let (uid, _) = local::register_coauthor(
            &tx,
            "valid.user",
            "Test",
            Some(&local::password_hash("valid-test-password")),
            now(),
        )
        .unwrap();
        let token = util::random_token();
        auth::store_session(&tx, uid, &auth::token_hash(&token), None, 1).unwrap();
        let csrf = tx
            .query_row("SELECT csrf FROM sessions", [], |r| r.get::<_, String>(0))
            .unwrap();
        tx.commit().unwrap();
        (format!("{}={}", auth::SESSION_COOKIE, token), csrf)
    };
    let path = "/account/passkeys/add";
    for form in [
        "csrf=wrong&password=valid-test-password".to_owned(),
        format!("csrf={csrf}&password=wrong"),
    ] {
        assert_eq!(
            post(&st, path, &form, ORIGIN, &cookie).await.status(),
            StatusCode::FORBIDDEN
        );
    }
    assert!(st.passkeys.pending.lock().unwrap().is_empty());
    let form = format!("csrf={csrf}&password=valid-test-password");
    let (data, _) = options(post(&st, path, &form, ORIGIN, &cookie).await).await;
    assert_eq!(data["publicKey"]["user"]["name"], "valid.user");
}
