//! A private way for the operator to contact an account holder.

use axum::Form;
use axum::extract::State;
use axum::response::{Html, Redirect};
use axum_extra::extract::CookieJar;
use maud::{Markup, html};
use serde::Deserialize;

use super::auth::AuthUser;
use super::layout::{self, Ctx, Opts};
use super::{AppState, passkeys};
use crate::error::{AppError, AppResult};
use crate::{db, local_accounts as local};

// Check ordinary mailbox syntax only. Preserve the address as supplied,
// including case and tags, and never query the domain or send a test message.
pub(super) fn validate(input: &str) -> AppResult<Option<String>> {
    let email = input.trim_matches(' ');
    if email.is_empty() {
        return Ok(None);
    }
    let invalid = || {
        AppError::bad("Enter an email address such as name@example.org or leave the field blank.")
    };
    let (mailbox, domain) = email.split_once('@').ok_or_else(invalid)?;
    if email.len() > 254
        || mailbox.len() > 64
        || !mailbox.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~".contains(&b))
        })
        || !domain.contains('.')
        || !domain.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Err(invalid());
    }
    Ok(Some(email.to_owned()))
}

pub(super) fn field(current: Option<&str>) -> Markup {
    html! {
        label {
            @if current.is_some() { "Email address (unverified)" }
            @else { "Contact email (optional)" }
            input type="email" name="contact_email" value=(current.unwrap_or_default())
                autocomplete="off" autocapitalize="none" spellcheck="false" maxlength="254"
                aria-describedby="contact-help";
        }
        div.small.muted #contact-help {
            "By providing an address, you agree that the operator may email you about your account or submissions. "
            "We keep it private and don’t verify it or use it for account recovery."
        }
    }
}

pub(super) async fn settings(
    State(st): State<AppState>,
    AuthUser(s): AuthUser,
) -> AppResult<Html<String>> {
    let uid = s.user.id;
    let (email, (password, keys)) = db::run(&st.db, move |c| {
        Ok((local::contact_email(c, uid)?, passkeys::methods(c, uid)?))
    })
    .await?;
    let ctx = Ctx::new(&st, Some(s));
    Ok(layout::page_with(
        &ctx,
        "Contact email",
        Opts {
            noindex: true,
            ..Default::default()
        },
        html! {
            (passkeys::script())
            h1 { "Contact email" }
            form.stack method="post" action="/account/contact-email" {
                (ctx.csrf_field())
                (field(email.as_deref()))
                @if email.is_some() {
                    p { "To remove your address, clear the field and save." }
                }
                (passkeys::confirmation(password, keys > 0, "Save contact email"))
            }
            p.small { a href="/account" { "Back to your account" } }
        },
    ))
}

#[derive(Deserialize)]
pub(super) struct ContactForm {
    contact_email: String,
    #[serde(flatten)]
    confirmation: passkeys::Confirmation,
}

pub(super) async fn save(
    State(st): State<AppState>,
    AuthUser(s): AuthUser,
    jar: CookieJar,
    Form(f): Form<ContactForm>,
) -> AppResult<Redirect> {
    let email = validate(&f.contact_email)?;
    let notice = if email.is_some() {
        "contact_saved"
    } else {
        "contact_removed"
    };
    passkeys::confirmed(&st, &s, &jar, f.confirmation, move |tx, uid| {
        local::set_contact_email(tx, uid, email.as_deref())?;
        Ok(())
    })
    .await?;
    Ok(Redirect::to(&format!("/account?notice={notice}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode, header};
    use tower::ServiceExt;

    #[test]
    fn optional_mailbox_syntax() {
        assert_eq!(validate("   ").unwrap(), None);
        assert_eq!(
            validate(" First.Last+tag@cs.example.org ")
                .unwrap()
                .as_deref(),
            Some("First.Last+tag@cs.example.org")
        );
        for bad in [
            "user",
            "@example.org",
            "user@localhost",
            "a@b@c.org",
            ".a@example.org",
            "a..b@example.org",
            "user@-host.org",
            "user@host..org",
            "a@b.org\r\nBcc:x@y.org",
            "a b@example.org",
            "a@b.org,c@d.org",
            "a@example.org\0",
        ] {
            assert!(validate(bad).is_err(), "{bad:?}");
        }
        assert!(validate(&format!("{}@example.org", "a".repeat(65))).is_err());
        assert!(validate(&format!("a@{}org", "example.".repeat(32))).is_err());
    }

    #[tokio::test]
    async fn private_email_requires_confirmation_and_can_be_erased() {
        let dir = tempfile::tempdir().unwrap();
        let pool = db::open(&dir.path().join("test.db")).unwrap();
        let state = AppState::new(Default::default(), pool.clone()).unwrap();
        let origin = state.cfg.base_url.clone();
        let app = crate::web::router(state);
        let post = |path: &str, body: String, cookie: &str| {
            let request = Request::post(path)
                .header(header::ORIGIN, &origin)
                .header(header::COOKIE, cookie)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(body))
                .unwrap();
            app.clone().oneshot(request)
        };
        let token = local::issue_invite(&pool.get().unwrap(), None, db::now()).unwrap();
        let signup = |address: &str| {
            post(
                "/invite",
                format!(
                    "token={token}&username=first.last&name=Example&password=example-password&contact_email={address}"
                ),
                "",
            )
        };
        assert_eq!(
            signup("wrong").await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
        let registered = signup("First%2Btest%40example.org").await.unwrap();
        assert_eq!(registered.status(), StatusCode::OK);
        let cookie = registered.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let (uid, csrf): (i64, String) = pool
            .get()
            .unwrap()
            .query_row("SELECT user_id, csrf FROM sessions", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        let export = || crate::web::account::export_json(&pool.get().unwrap(), uid).unwrap();
        let original = "First+test@example.org";
        assert_eq!(export()["account"]["unverified_contact_email"], original);
        let path = "/account/contact-email";
        let page = app
            .clone()
            .oneshot(
                Request::get(path)
                    .header(header::COOKIE, cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(page.headers()[header::CACHE_CONTROL], "private, no-store");
        let body =
            String::from_utf8(to_bytes(page.into_body(), 65536).await.unwrap().to_vec()).unwrap();
        assert!(body.contains(original) && body.contains("unverified"));
        let change = |csrf: &str, password: &str, address: &str| {
            post(
                path,
                format!("csrf={csrf}&password={password}&contact_email={address}"),
                cookie,
            )
        };
        assert_eq!(
            change("wrong", "example-password", "")
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            change(&csrf, "wrong", "").await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            change(&csrf, "example-password", "bad")
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            local::contact_email(&pool.get().unwrap(), uid)
                .unwrap()
                .as_deref(),
            Some(original)
        );
        let save = |address: &str| change(&csrf, "example-password", address);
        assert_eq!(
            save("new%40example.org").await.unwrap().status(),
            StatusCode::SEE_OTHER
        );
        assert_eq!(
            export()["account"]["unverified_contact_email"],
            "new@example.org"
        );
        assert!(!export().to_string().contains(original));
        assert_eq!(save("").await.unwrap().status(), StatusCode::SEE_OTHER);
        assert!(export()["account"]["unverified_contact_email"].is_null());
        assert!(export()["account"]["contact_email_saved_at"].is_null());
        assert!(!export().to_string().contains("new@example.org"));
        assert_eq!(
            save("added%40example.org").await.unwrap().status(),
            StatusCode::SEE_OTHER
        );
        let mut c = pool.get().unwrap();
        db::initialize_schema(&mut c).unwrap();
        assert_eq!(
            local::contact_email(&c, uid).unwrap().as_deref(),
            Some("added@example.org")
        );
        c.execute("DELETE FROM users WHERE id=?1", [uid]).unwrap();
        assert!(local::contact_email(&c, uid).unwrap().is_none());
    }
}
