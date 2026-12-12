//! Local ORCID privacy controls, available even when linking is disabled.
use axum::{Form, extract::State, response::Redirect};
use rusqlite::params;
use serde::Deserialize;

use super::{
    AppState,
    auth::{AuthUser, CsrfForm},
};
use crate::{
    db,
    error::{AppError, AppResult},
};

#[cfg(feature = "orcid-linking")]
mod connect;
#[cfg(feature = "orcid-linking")]
pub(super) use connect::{callback, confirm, start};

/// Keep the disclosure on the consent form and in the privacy notice in sync.
pub(super) fn transfer_notice(dev: bool) -> maud::Markup {
    maud::html! {
        @if dev {
            p.notice { "This demo simulates verification locally. It uses example iDs and sends nothing to ORCID." }
        } @else {
            p {
                "Only after you give explicit consent will we redirect you to ORCID, Inc. in the United States. "
                "ORCID receives your IP address and learns that you are connecting to prepaper. "
                "If you approve, we exchange a one-time code for your iD. ORCID also returns access tokens and may send your public name."
            }
            p {
                "We immediately ask ORCID to revoke the tokens. We save the iD only if revocation succeeds. "
                "We discard the tokens and any name ORCID sends. We never sync your profile."
            }
            p {
                strong { "Risks of this transfer. " }
                "ORCID is outside the EU–US Data Privacy Framework. We rely on your explicit consent for this transfer "
                "without contractual safeguards (Article 49(1)(a) GDPR). US authorities may be able to access your data, "
                "and you may have fewer ways to challenge that access than in the EU."
            }
        }
    }
}

pub async fn disconnect(
    State(st): State<AppState>,
    AuthUser(s): AuthUser,
    Form(f): Form<CsrfForm>,
) -> AppResult<Redirect> {
    s.check_csrf(&f.csrf)?;
    db::run(&st.db, move |c| {
        let tx = db::write_tx(c)?;
        crate::local_accounts::clear_orcid_requests(&tx, s.user.id)?;
        tx.execute("DELETE FROM orcid_links WHERE user_id = ?1", [s.user.id])?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    Ok(Redirect::to("/account?notice=orcid_disconnected#orcid"))
}

#[derive(Deserialize)]
pub struct DisplayForm {
    csrf: String,
    public: Option<String>,
    link_id: i64,
}

pub async fn display(
    State(st): State<AppState>,
    AuthUser(s): AuthUser,
    Form(f): Form<DisplayForm>,
) -> AppResult<Redirect> {
    s.check_csrf(&f.csrf)?;
    let public = f.public.as_deref() == Some("yes");
    if public && !(st.cfg.orcid.enabled && s.user.can_link_orcid) {
        return Err(AppError::NotFound);
    }
    db::run(&st.db, move |c| {
        if c.execute(
            "UPDATE orcid_links SET show_byline = ?1 WHERE user_id = ?2 AND link_id = ?3
             AND (?1 = 0 OR EXISTS (SELECT 1 FROM local_accounts WHERE user_id = ?2 AND can_link_orcid = 1))",
            params![public, s.user.id, f.link_id],
        )? == 0
        {
            return Err(AppError::bad("The connection has changed. Reload Account before updating display."));
        }
        Ok(())
    })
    .await?;
    Ok(Redirect::to("/account?notice=orcid_display#orcid"))
}
