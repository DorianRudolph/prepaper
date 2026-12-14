use std::sync::OnceLock;

use axum::http::StatusCode;
use axum::response::Html;
use maud::{DOCTYPE, Markup, html};

use super::AppState;
use super::assets;
use super::auth::{Session, User};

/// Repository linked in the footer (`source_url`). Global so that error pages,
/// which are rendered without the app state, show it too.
static SOURCE_URL: OnceLock<String> = OnceLock::new();

pub fn set_source_url(url: &str) {
    let _ = SOURCE_URL.set(url.to_string());
}

pub fn source_url() -> Option<&'static str> {
    SOURCE_URL.get().map(String::as_str).filter(|u| !u.is_empty())
}

fn source_label(url: &str) -> &'static str {
    if url.starts_with("https://github.com/") { "GitHub" } else { "Source code" }
}

pub struct Ctx {
    pub session: Option<Session>,
    pub dev: bool,
    pub notice: Option<&'static str>,
}

impl Ctx {
    pub fn new(st: &AppState, session: Option<Session>) -> Ctx {
        Ctx { session, dev: st.cfg.is_dev(), notice: None }
    }

    pub fn with_notice(mut self, key: Option<&str>) -> Ctx {
        self.notice = key.and_then(notice_text);
        self
    }

    pub fn user(&self) -> Option<&User> {
        self.session.as_ref().map(|s| &s.user)
    }

    pub fn csrf(&self) -> &str {
        self.session.as_ref().map(|s| s.csrf.as_str()).unwrap_or("")
    }

    /// Hidden CSRF field for forms.
    pub fn csrf_field(&self) -> Markup {
        html! { input type="hidden" name="csrf" value=(self.csrf()); }
    }
}

fn notice_text(key: &str) -> Option<&'static str> {
    Some(match key {
        "submitted" => "Submitted.",
        "invitation_accepted" => "Invitation accepted. You can now submit new announcements.",
        "revised" => "Revision submitted.",
        "meta" => "Saved. These changes are visible immediately.",
        "retracted" => "The announcement has been retracted.",
        "deleted" => "The announcement has been deleted.",
        "name_corrected" => "Your name has been corrected on the selected announcement.",
        "name_removed" => "Your name has been removed from every version of the announcement.",
        "removed_self" => "Submitted. The new version, without you, replaces the current one once it is announced.",
        "cancelled" => "The pending submission has been withdrawn.",
        "orcid_connected" => "ORCID iD connected.",
        "orcid_disconnected" => "ORCID iD disconnected.",
        "orcid_display" => "ORCID display preference saved.",
        "orcid_cancelled" => "ORCID connection cancelled.",
        "profile" => "Profile saved.",
        "contact_saved" => "Contact email saved.",
        "contact_removed" => "Contact email removed.",
        "passkey_added" => "Passkey added.",
        "passkey_removed" => "Passkey removed. Other devices have been signed out.",
        "categories" => "Feed categories saved.",
        "announced" => "Pending submissions have been announced.",
        "announced_one" => "The submission has been announced.",
        "returned" => "The submission has been returned to its authors.",
        "draft_deleted" => "Draft discarded.",
        "account_deleted" => "Your account and its data have been deleted.",
        _ => return None,
    })
}

pub struct Opts<'a> {
    pub scripts: &'a [&'a str],
    pub wide: bool,
    pub noindex: bool,
    pub head: Option<Markup>,
}

impl Default for Opts<'_> {
    fn default() -> Self {
        Opts { scripts: &[], wide: false, noindex: false, head: None }
    }
}

pub fn page(ctx: &Ctx, title: &str, body: Markup) -> Html<String> {
    page_with(ctx, title, Opts::default(), body)
}

pub fn page_with(ctx: &Ctx, title: &str, opts: Opts, body: Markup) -> Html<String> {
    let full_title = if title.is_empty() { "prepaper".to_string() } else { format!("{title} – prepaper") };
    let m = html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { (full_title) }
                link rel="stylesheet" href=(assets::url("mathmlfixes.css"));
                link rel="stylesheet" href=(assets::url("app.css"));
                link rel="icon" href=(assets::url("favicon.svg")) type="image/svg+xml";
                link rel="preload" href="/static/fonts/IBMPlexSerif-Regular.woff2" as="font" type="font/woff2" crossorigin;
                @if opts.noindex || ctx.dev { meta name="robots" content="noindex"; }
                @if ctx.session.is_some() { meta name="csrf-token" content=(ctx.csrf()); }
                @if let Some(h) = &opts.head { (h) }
                script src=(assets::url("app.js")) defer {}
                @for s in opts.scripts { script src=(assets::url(s)) defer {} }
            }
            body.wide[opts.wide] {
                @if ctx.dev { (dev_bar(ctx)) }
                (status_bar())
                header.site {
                    div.bar {
                        a.logo href="/" { span.pre { "pre" } "paper" }
                        nav {
                            a href="/feed" { "Feed" }
                            a href="/submit" { "Announce" }
                            @if let Some(u) = ctx.user() {
                                a href="/updates" { "Updates" }
                                a href="/account" title="Account" { (first_name(&u.name)) }
                            } @else {
                                a href="/login" { "Sign in" }
                            }
                        }
                        form.search action="/search" method="get" role="search" {
                            input type="search" name="q" placeholder="Search" aria-label="Search";
                        }
                    }
                }
                main {
                    @if let Some(n) = ctx.notice { p.notice role="status" { (n) } }
                    (body)
                }
                footer.site {
                    a href="/about" { "About" }
                    a href="/rules" { "Rules" }
                    a href="/help" { "Format" }
                    a href="/categories" { "Categories" }
                    a href="/privacy" { "Privacy" }
                    a href="/legal" { "Legal notice" }
                    a href="/licenses" { "Licenses" }
                    @if let Some(url) = source_url() { a href=(url) { (source_label(url)) } }
                }
            }
        }
    };
    Html(m.into_string())
}

fn first_name(name: &str) -> &str {
    name.split_whitespace().next().unwrap_or(name)
}

/// Shown on every page while prepaper is a prototype.
fn status_bar() -> Markup {
    html! {
        div.statusbar {
            "prepaper is running an invite-only pilot. We welcome "
            a href="/about" { "feedback and institutional support" } "."
        }
    }
}

fn dev_bar(ctx: &Ctx) -> Markup {
    html! {
        div.devbar {
            strong { "Development mode" }
            @if ctx.user().is_some_and(|u| u.is_admin) {
                " · " a href="/admin" { "Administration" }
            }
        }
    }
}

pub fn error_page(status: StatusCode, message: &str) -> Html<String> {
    let ctx = Ctx { session: None, dev: false, notice: None };
    page(
        &ctx,
        status.canonical_reason().unwrap_or("Error"),
        html! {
            h1 { (status.canonical_reason().unwrap_or("Error")) }
            p { (message) }
            p { a href="/" { "Front page" } }
        },
    )
}
