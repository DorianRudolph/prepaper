//! Static pages: about, privacy, format reference.

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use maud::html;

use super::AppState;
use super::auth::MaybeUser;
use super::layout::{self, Ctx};
use crate::doc;
use crate::util;

pub async fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        layout::error_page(
            StatusCode::NOT_FOUND,
            "The page you requested does not exist.",
        ),
    )
        .into_response()
}

pub async fn robots(State(st): State<AppState>) -> Response {
    let body = if st.cfg.is_dev() {
        "User-agent: *\nDisallow: /\n"
    } else {
        "User-agent: *\nDisallow: /api/\nDisallow: /drafts/\nDisallow: /account\nDisallow: /s/\nDisallow: /_mock/\n"
    };
    ([("content-type", "text/plain; charset=utf-8")], body).into_response()
}

/// The deadline of an announcement at `time`, `cutoff_hours` earlier:
/// "14:00 UTC", "20:00 UTC the day before" or "20:00 UTC 2 days before".
fn deadline_text(time: chrono::NaiveTime, cutoff_hours: u32) -> String {
    use chrono::Timelike;
    let minutes = i64::from(time.num_seconds_from_midnight() / 60) - i64::from(cutoff_hours) * 60;
    let days_before =
        (-minutes).max(0).div_euclid(1440) + i64::from(minutes < 0 && minutes % 1440 != 0);
    let at = format!(
        "{:02}:{:02} UTC",
        minutes.rem_euclid(1440) / 60,
        minutes.rem_euclid(60)
    );
    match days_before {
        0 => at,
        1 => format!("{at} the day before"),
        n => format!("{at} {n} days before"),
    }
}

/// "every day", "Monday to Friday" or "Tuesday to Saturday" for consecutive
/// days, otherwise the days listed.
fn weekdays(days: &[String]) -> String {
    const NAMES: &[(&str, &str)] = &[
        ("mon", "Monday"),
        ("tue", "Tuesday"),
        ("wed", "Wednesday"),
        ("thu", "Thursday"),
        ("fri", "Friday"),
        ("sat", "Saturday"),
        ("sun", "Sunday"),
    ];
    let lower: Vec<String> = days.iter().map(|d| d.to_lowercase()).collect();
    let mut idx: Vec<usize> = lower
        .iter()
        .filter_map(|d| NAMES.iter().position(|(k, _)| d.starts_with(k)))
        .collect();
    idx.sort_unstable();
    idx.dedup();
    if idx.len() == 7 {
        return "every day".into();
    }
    if idx.len() >= 3 && idx.len() == lower.len() && idx.windows(2).all(|w| w[1] == w[0] + 1) {
        return format!("{} to {}", NAMES[idx[0]].1, NAMES[idx[idx.len() - 1]].1);
    }
    let names: Vec<&str> = lower
        .iter()
        .map(|d| {
            NAMES
                .iter()
                .find(|(k, _)| d.starts_with(k))
                .map(|(_, n)| *n)
                .unwrap_or(d)
        })
        .collect();
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => names.join(""),
    }
}

pub async fn about(State(st): State<AppState>, MaybeUser(s): MaybeUser) -> Html<String> {
    let ctx = Ctx::new(&st, s);
    let cfg = &st.cfg;
    let times = cfg.announce.times_utc.join(" and ");
    // The deadline of each announcement time, as "HH:MM".
    let deadlines = cfg
        .announce
        .times_utc
        .iter()
        .filter_map(|t| chrono::NaiveTime::parse_from_str(t, "%H:%M").ok())
        .map(|t| deadline_text(t, cfg.announce.cutoff_hours))
        .collect::<Vec<_>>()
        .join(" and ");
    layout::page(
        &ctx,
        "About",
        html! {
            div.prose {
                h1 { "About prepaper" }
                p {
                    "As we are hurtling towards the singularity, most major results in theory are obtained with the help of AI. "
                    "So we often have the results before we actually understand them. "
                    "I believe " em { "human understanding" } ", both the author’s and the reader’s, should be the primary goal in writing a paper. "
                    "However, understanding and writing still take time—time in which either other researchers or proof mining operations can find and publish the same results, perhaps with less understanding. "
                    "While the issue of " em { "scooping" } " is not new, the situation has become much more asymmetric, as preparing a technically correct manuscript is significantly easier than actually understanding its contents. "
                    "For that reason, I believe it would be best to announce the results before writing the paper, and I propose " em { "prepaper" } " as the place for these announcements."
                }
                p {
                    "On prepaper, you announce your results with a short abstract and a technical note with formal statements. "
                    "You can mark your announcements as “Open to collaboration” or “Seeking collaborators” (see "
                    a href="/feed?range=all&collab=seeking" { "find collaborators" } "). By announcing and potentially merging projects early, we can hopefully avoid duplicating efforts "
                    "and having to rush a preprint onto arXiv after another group releases the same result."
                }
                p {
                    "On a technical level, prepaper is not special, and in fact it is significantly simpler than similar sites. We do not verify your Lean proofs, and we do not distribute PDF papers. "
                    "Instead, we ask authors to be selective with the results they post here. Announcements should be reserved for results the submitters are genuinely interested in understanding and writing a research paper about."
                }
                p { "— Dorian Rudolph" }
                h2 { "Status" }
                p {
                    "prepaper is currently a personal project. Do not rely on it for anything important (yet). If the community accepts this website, it should be transferred to an institutional host. "
                    "I’m interested in hearing your feedback by "
                    @if cfg.contact_email.is_empty() { "email" }
                    @else { a href={ "mailto:" (cfg.contact_email) } { "email" } }
                    @if cfg.source_url.starts_with("https://github.com/") {
                        " or on " a href=(cfg.source_url) { "GitHub" }
                    }
                    "."
                }
                h2 { "Endorsements" }
                p #endorsement {
                    "Submitting a new announcement requires " em { "endorsement" } ". During the initial pilot, there are few endorsed users. You may email me to request endorsement if I know you or know of you. "
                    "Anyone can read announcements. Co-authors can register and manage their own announcements."
                }
                h2 { "When announcements appear" }
                p {
                    "Announcements appear at " (times) " UTC, " (weekdays(&cfg.announce.weekdays)) ". "
                    @if cfg.announce.cutoff_hours > 0 {
                        @if cfg.announce.times_utc.len() == 1 { "The deadline is " }
                        @else { "The corresponding deadlines are " }
                        (deadlines) ". Replacing a submission after the deadline postpones publication. "
                    }
                    @if cfg.announce.review {
                        "An administrator reviews each submission and can approve it, put it on hold or return it for revision."
                    } @else {
                        "An administrator may put your submission on hold or ask you to revise it."
                    }
                }
                h2 { "Citing and updating an announcement" }
                p {
                    "Each announcement has a permanent identifier, such as " span.pid { "pp:20261204:0001" } ". "
                    "To cite a particular version, add the version number, as in " span.pid { "pp:20261204:0001v2" } "."
                }
                p {
                    "Use " em { "Edit" } " to add evidence, link to the finished paper or update your keywords, cross-lists, manuscript status or collaboration plans. "
                    "To change the title, abstract, main text or original evidence, choose " em { "Draft a new version" } "."
                }
                h2 #timestamps { "Independent timestamps" }
                p {
                    @if cfg.is_dev() {
                        "This development copy simulates timestamps using the local clock. The receipts provide no independent proof of time."
                    } @else {
                        @if cfg.dfn_timestamps {
                            "You can request a timestamp from the German Research Network (DFN) each time you submit an announcement or a revision. "
                            "If DFN is unavailable, we try again later without delaying publication. "
                        } @else { "New timestamp requests are disabled. " }
                        "A timestamp shows that the files existed by the time DFN signed their digital fingerprint. This may be later than the submission time. "
                        "It says nothing about who discovered the result or whether it is correct."
                    }
                }
                p {
                    "To download the receipt, open " em { "DFN timestamp" } " next to " em { "Submitted" } " on the announcement. "
                    @if !cfg.is_dev() {
                        "The ZIP includes verification instructions in " code { "proof/README.txt" } ". "
                    }
                    "A name correction replaces any existing receipts with newly dated ones. "
                    a href="/privacy#timestamps" { "What the receipt contains" }
                }
                h2 #authorship { "Authorship" }
                p {
                    "Each version lists the authors and shows who submitted it. Click a linked name to see that author’s announcements."
                }
                p {
                    "You don’t need an account to be listed as a co-author. After publication, ask the original submitter or an administrator for a private link to claim your byline. "
                    "Follow the link and sign in with your existing account, or register if you don’t have one. "
                    "Once you’ve claimed your byline, you can view pending revisions, edit the announcement, submit a new version, retract it or delete it."
                }
                @if cfg.orcid.enabled {
                    p {
                        "Each author can choose whether to " a href="/privacy#orcid" { "connect an ORCID iD" } " and whether to display it. "
                        "Verification only confirms that you control the ORCID account."
                    }
                }
                p {
                    "Changing your profile name leaves published announcements unchanged. To update your name on all versions of an announcement, "
                    "use " a href="/account#correction" { "Correct a published name" } " in your account. "
                    "You can also " a href="/privacy#coauthors" { "request a correction or removal without an account" } "."
                }
                h2 #moderation { "Retraction and deletion" }
                p {
                    "If you " a href="/rules#retraction" { "retract an announcement" } ", readers can still see it and your explanation. "
                    "Deleting an announcement removes all versions. We never reuse its identifier."
                }
            }
        },
    )
}

pub async fn rules(State(st): State<AppState>, MaybeUser(s): MaybeUser) -> Html<String> {
    let ctx = Ctx::new(&st, s);
    layout::page(
        &ctx,
        "Rules",
        html! {
            div.prose {
                h1 { "Rules" }
                p {
                    "By submitting an announcement or revision, you confirm that it follows these rules. "
                    "For writing guidance, see the " a href="/help" { "announcement format" } "."
                }
                h2 #new-results { "Choose results of genuine research interest" }
                p {
                    "Announce original results by the listed authors. Cite earlier work and explain why the advance matters to researchers in the field. "
                    "If you’ve already presented it in a talk or preprint, list that under Related publications."
                }
                h2 #manuscript { "Plan to write a paper that explains the result" }
                p {
                    "Announce a result if you intend to write a paper, alone or with collaborators, explaining why it holds. "
                    "One paper can cover several announcements. Plans can change, and there’s no deadline for finishing the paper."
                }
                h2 #true-claims { "State what you proved" }
                p {
                    "Check your results carefully and announce only claims you believe are correct. "
                    "State your assumptions and distinguish proven results from conjectures. "
                    "All authors should understand the claims, their assumptions and their scope. Familiarity with the details of the proof may vary."
                }
                h2 #authors { "Get your co-authors’ agreement" }
                p {
                    "List everyone who contributed to the result. Drafts save automatically, so send each co-author the "
                    a href="/privacy#coauthors" { "privacy notice" } " before entering their name. "
                    "Submit only once everyone agrees to the version you plan to publish."
                }
                h2 #conduct { "Professional conduct" }
                p {
                    "Treat others with respect. When disputing a result, focus on the claim and the reasoning behind it. "
                    "Personal attacks, harassment, discrimination and threats are unacceptable. "
                    "If someone asks you to stop contacting them, respect that request."
                }
                p {
                    "To report a concern, "
                    @if st.cfg.contact_email.is_empty() {
                        a href="/legal" { "contact the operator" }
                    } @else {
                        "write to " a href={ "mailto:" (st.cfg.contact_email) } { (st.cfg.contact_email) }
                    }
                    ". Describe what happened and include a link if relevant."
                }
                h2 #evidence { "Provide supporting evidence" }
                p {
                    "Include at least one piece of evidence with each announcement. You can share a proof sketch, code, data or research notes, "
                    "or describe how you checked the result. Archive linked material and update broken links. "
                    a href="/help#evidence" { "How to share evidence" } "."
                }
                h2 #retraction { "Retract incorrect results" }
                p {
                    "An honest mistake does not break these rules. If a result is wrong, retract the announcement and explain why. "
                    "Administrators can retract it if you do not act. They may delete spam and claims that authors knew were false or failed to check carefully."
                }
                h2 #license { "Check publication rights" }
                p {
                    "Make sure you can publish the announcement, including figures and files, under "
                    a href=(doc::LICENSE_URL) { (doc::LICENSE_NAME) } " and its metadata, including the abstract, under "
                    a href=(doc::METADATA_LICENSE_URL) { (doc::METADATA_LICENSE_NAME) } ". "
                    "Check permissions for reused material. " a href="/licenses" { "See the license terms" } "."
                }
            }
        },
    )
}

pub async fn privacy(State(st): State<AppState>, MaybeUser(s): MaybeUser) -> Html<String> {
    layout::page(&Ctx::new(&st, s), "Privacy", privacy_notice(&st.cfg))
}

fn privacy_notice(cfg: &crate::config::Config) -> maud::Markup {
    let email = &cfg.legal.email;
    let r = &cfg.retention;
    html! {
        div.prose {
            h1 { "Privacy at prepaper" }
            p {
                "You can read prepaper without an account. You can register with an invitation or a co-author link. "
                "Choose a username, a display name and either a passkey or a password. We don’t require an email address or an ORCID iD."
            }
            p {
                strong { "What becomes public? " }
                "Anyone can read and download published announcements, see the authors’ names and see who submitted each version. "
                "These credits normally remain public after you delete your account."
            }
            p.small {
                a href="#coauthors" { "Information for co-authors" } " · "
                a href="#timestamps" { "Timestamps" } " · "
                a href="#orcid" { "ORCID" } " · "
                a href="#retention" { "Corrections and deletion" } " · "
                a href="#rights" { "Your rights" } " · "
                a href="#object" { "Right to object" }
            }

            h2 #controller { "Who is responsible for your data?" }
            @if cfg.legal.is_set() {
                p { "The operator of prepaper is the controller under the EU General Data Protection Regulation (GDPR)." }
                (operator_block(&cfg.legal))
            } @else {
                p.notice { "This development copy has no operator contact configured." }
            }

            h2 #hosting { "Reading the site" }
            p {
                "We have a legitimate interest in serving pages reliably and preventing abuse (Article 6(1)(f) GDPR). "
                "The app’s request log records the time, request method, route pattern, response status and duration. "
                "It omits IP addresses, browser identifiers, search terms and individual page addresses."
            }
            @if !cfg.is_dev() {
                p {
                    "Hetzner Online GmbH hosts prepaper. Cloudflare, Inc. handles traffic and protects the site from attacks. "
                    "Cloudflare decrypts requests, so it can process your IP address, browser details, the pages you visit "
                    "and information you submit, including private drafts. "
                    a href="#transfers" { "See where this data may go." }
                }
            }

            h3 #cookies { "Cookies and browser storage" }
            p {
                "When you sign in, the " code { "pp_session" } " cookie keeps you signed in for up to "
                (r.session_days) " days. Signing out clears it. If you choose to sign in from an invitation or co-author link, "
                "your tab saves the code in session storage until you return to the link page or close the tab."
            }
            p {
                "To offer passkey sign-in, including browser autofill, we use a temporary " code { "pp_passkey" }
                " cookie. It ties a passkey request to your browser and expires after five minutes."
            }
            p {
                "We use this storage to provide the sign-in, invitation and claim features you request (§ 25(2) no. 2 TDDDG). "
                "The prepaper app sets no advertising or analytics cookies."
            }
            @if !cfg.is_dev() {
                p {
                    "Cloudflare may set security cookies to identify automated traffic or remember a completed security check. "
                    "For example, " code { "__cf_bm" } " expires after 30 minutes of inactivity. "
                    a href="https://developers.cloudflare.com/fundamentals/reference/policies-compliances/cloudflare-cookies/" { "Cloudflare’s cookie guide" } "."
                }
            }

            h2 #account { "Your account" }
            p {
                "Your username is private. We assign a permanent researcher ID and store your display name, "
                "account permissions, sign-in times and feed preferences. We store a salted hash of your password if you set one, "
                "and hashes of your recovery code and session tokens. Other readers see only the total number of interest marks on each announcement."
            }
            p {
                "For each passkey, we store its public key, identifiers, name, creation and last-use times, and technical details needed to verify sign-ins. "
                "Your device or password manager uses your username to identify the passkey. It holds the private key and may sync it across devices. We never receive your fingerprint, face scan or device PIN. "
                "You can manage passkeys in Account. Removing a passkey here disconnects it from prepaper. You can delete the saved copy in your password manager."
            }
            p {
                "We use these details to provide your account and its features (Article 6(1)(b) GDPR). "
                "Invitation and co-author links can be used once and are valid for up to " (crate::local_accounts::LINK_LIFETIME_DAYS) " days. "
                "We store a hash of the code, its expiry, who issued it and, for claims, the version and byline it covers."
            }
            p {
                "To protect accounts, we count sign-in attempts by a hash of the username in one-minute intervals. "
                "We keep a private history of sign-ins, submissions and corrections for " (r.activity_days) " days (Article 6(1)(f) GDPR)."
            }
            p {
                strong { "Optional contact email. " }
                "With your consent (Article 6(1)(a) GDPR), we store your address and when you saved it so the operator can contact you about your account or submissions. "
                "We keep the address private. We don’t verify it or use it for sign-in or account recovery. "
                "You can change it or withdraw consent by removing it in " a href="/account/contact-email" { "Account → Contact email" } "."
            }

            h2 #announcements { "From draft to publication" }
            p {
                "The editor saves drafts automatically. Only you can open your drafts through the site. "
                "Once submitted, a pending version is visible to administrators and linked authors. "
                "If an administrator returns it, the reason is saved with the affected drafts. "
                "We process submissions to review and publish your work (Article 6(1)(b) GDPR)."
            }
            p {
                "When you publish or claim a byline, your name links to a public author page listing the announcements you’ve submitted or claimed. "
                "The page address includes your researcher ID. The heading uses your most recently published name."
            }
            p {
                "Published versions include the text, source files, figures and references. Check them for personal details before submitting. "
                "Author names and abstracts also appear in feeds and bibliographic downloads. "
                "Others can reuse published material under our " a href="/licenses" { "publication licenses" }
                ". Copies outside prepaper may survive a correction or deletion."
            }

            h3 #coauthors { "If someone lists you as a co-author" }
            p {
                "Before adding your name to a draft, the submitter must give you this notice. "
                "When they submit, they confirm that they’ve done so and that you agreed to the submission. "
                "You don’t need to confirm receipt of this notice. "
                "You can be credited without registering. You can use a private claim link to register or sign in and manage that announcement. A separate invitation allows you to submit new announcements."
            }
            p {
                "If your name is wrong or you were listed without permission, "
                a href="#controller" { "contact the operator" } " with the announcement link or title. You can ask for a correction or removal "
                "and " a href="#object" { "object to publication of your name" } " even if you have no account."
            }

            h3 #timestamps { "Optional independent timestamps" }
            @if cfg.is_dev() {
                p {
                    "This development copy simulates timestamps locally and sends nothing to DFN. "
                    "The optional, unsigned receipt includes the submitted files, author names, submitter credit and local time. "
                    "Only linked authors and administrators can download it before publication. Anyone can download it afterwards."
                }
            } @else {
                p {
                    @if cfg.dfn_timestamps {
                        "The submitter can request a timestamp for each version by checking a box at submission. It starts unchecked. "
                    } @else {
                        "New timestamp requests are disabled. "
                    }
                    "For a requested timestamp, including before publication, "
                    "our server sends the " a href="https://doku.tid.dfn.de/de:dfnpki:zeitstempeldienst" { "DFN-Verein in Germany" }
                    " a randomized digital fingerprint of the submission. DFN sees our server’s IP address and the request time. "
                    "We send no names, account details or files to DFN. If the service is unavailable, we retry."
                }
                p {
                    "The receipt includes the submitted source, bibliography, figures, author names, submitter credit, submission time and DFN’s signed response. "
                    "Only linked authors and administrators can download it before publication. Once the version appears, anyone can download the receipt "
                    "and match the files to the fingerprint. We rely on our legitimate interest in providing independently verifiable research records "
                    "(Article 6(1)(f) GDPR). You can " a href="#object" { "object" } " even without an account."
                }
                p {
                    "We keep the receipt with the version. Linked authors and administrators can cancel a pending request or remove the receipt on the version page. "
                    "A byline correction or removal discards the old receipt and requests a new timestamp for the corrected files. "
                    "Deleting a version deletes its receipt. We cannot recall downloaded copies or a fingerprint already sent to DFN."
                }
            }
            h2 #orcid { "Optional ORCID verification" }
            @if cfg.orcid.enabled {
                p { "You decide whether to connect your ORCID iD. Each co-author makes that choice separately." }
                (super::orcid_link::transfer_notice(cfg.is_dev()))
            } @else {
                p { "New ORCID connections are disabled. Existing iDs are hidden from readers. You can still disconnect yours in Account." }
            }
            p {
                "We rely on your consent to store your iD and, separately, to show it publicly (Article 6(1)(a) GDPR). "
                "We keep the iD, consent and verification times, notice version and display preference until you disconnect or delete your account."
            }
            p {
                "Display is off by default. If you enable it, your iD appears on your author page and next to your name on every published version that links to that page. "
                "This also applies to announcements you submit later or link to your account as a co-author. "
                "We exclude linked iDs from public feeds, citations, source downloads and external metadata services. Readers can still copy a visible iD."
            }
            p {
                "In " a href="/account#orcid" { "Account" } ", you can hide the iD or disconnect it at any time. "
                "Disconnecting deletes the link and cancels pending requests. The consent event stays in your activity history without the iD. "
                "Your sign-in, bylines and author permissions stay the same."
            }

            @if !cfg.is_dev() {
                h2 #transfers { "Hosting and international transfers" }
                p {
                    "Cloudflare may process requests and keep security logs outside the European Economic Area, including in the United States. "
                    "For transfers covered by the EU–US Data Privacy Framework, Cloudflare relies on its certification (Article 45 GDPR). "
                    "Its " a href="https://www.cloudflare.com/cloudflare-customer-dpa/" { "data processing agreement" }
                    " provides for EU standard contractual clauses for other restricted transfers (Article 46 GDPR). "
                    "You can " a href="#controller" { "contact us" } " for a copy of the applicable safeguards. "
                    a href="https://www.cloudflare.com/privacypolicy/" { "Cloudflare’s privacy policy" } " describes its own processing."
                }
            }

            h2 #retention { "Corrections, deletion and retention" }
            p {
                "Changing your profile name affects new submissions. To update your own byline and submitter credit across all versions of one announcement, "
                "choose " a href="/account#correction" { "Correct a published name" } " in Account. The change log records the correction without giving your former name."
            }
            p {
                "Published announcements have no set expiry date. Authors and readers have a legitimate interest in an accurate record of who contributed and who submitted each version "
                "(Article 6(1)(f) GDPR). That’s why we normally keep these credits with the announcement, including for people who never registered or have deleted their account."
            }
            p {
                "You can discard drafts individually. Deleting your account removes your credentials, contact email, drafts, sessions, activity history, "
                "interest marks and ORCID connection from the live database. It withdraws any pending versions you submitted. "
                "We detach your researcher ID from your account. Your public author page continues to link your publication credits to one another."
            }
            p {
                "To remove your name from every version of a co-authored announcement, use "
                a href="/account/delete#remove-name" { "Remove or delete data" } " before deleting your account. "
                "If you are the only author of a version or no longer have an account, " a href="#controller" { "contact us" } "."
            }
            @if !cfg.is_dev() {
                p {
                    "Deleted data can remain in backups. Each successful nightly backup replaces the local copy. "
                    "Where encrypted remote backups are enabled, we retain up to 14 daily and four weekly snapshots. "
                    "We use these copies for recovery and honor deletion requests when restoring them."
                }
            }

            @if !email.is_empty() {
                h3 #email { "When you email us" }
                p {
                    "We use your address and message to answer your request and resolve the issue (Article 6(1)(f) GDPR). "
                    "We delete the correspondence once the matter is resolved."
                }
            }

            h2 #rights { "Your rights" }
            p {
                "You can " a href="/account/export" { "download your account data" } ", including draft text and moderation reasons. "
                "For copies of uploaded figures or other personal data, " a href="#controller" { "contact the operator" } "."
            }
            p {
                "You can ask for access, correction, erasure, restriction or a portable copy of your data where applicable "
                "(Articles 15–18 and 20 GDPR). You may withdraw consent at any time. Withdrawal does not affect the lawfulness "
                "of earlier processing based on that consent (Article 7(3) GDPR)."
            }
            p {
                "You can complain to a data protection supervisory authority, including one where you live or work or where you believe a violation occurred (Article 77 GDPR)."
            }

            h2 #object { "Your right to object" }
            p.notice {
                "You can object to processing based on legitimate interests for reasons relating to your particular situation (Article 21 GDPR). "
                @if !email.is_empty() {
                    "Write to " a href={ "mailto:" (email) } { (email) }
                } @else {
                    "Contact " a href="#controller" { "the operator" }
                }
                " and explain how the processing affects you. You do not need an account."
            }
        }
    }
}

/// The operator's name and address, for the legal notice and the privacy page.
fn operator_block(l: &crate::config::LegalConfig) -> maud::Markup {
    html! {
        @if l.is_set() {
            p {
                (l.name)
                @for line in &l.address { br; (line) }
                @if !l.email.is_empty() { br; "E-mail: " a href={ "mailto:" (l.email) } { (l.email) } }
                @if !l.phone.is_empty() { br; "Phone: " (l.phone) }
            }
        } @else {
            p.notice { "Operator contact details are unavailable on this test site." }
        }
    }
}

pub async fn legal(State(st): State<AppState>, MaybeUser(s): MaybeUser) -> Html<String> {
    let ctx = Ctx::new(&st, s);
    let l = &st.cfg.legal;
    layout::page(
        &ctx,
        "Legal notice",
        html! {
            div.prose {
            h1 { "Legal notice" }
            p.muted { "Impressum under § 5 DDG and § 18(1) MStV" }
            (operator_block(l))
            p { "prepaper is a non-commercial service." }
            h2 { "Announcements" }
            p {
                "Announcements are published by their authors, who are responsible for their content. "
                "To report an announcement that is illegal or breaks the " a href="/rules" { "rules" } ", "
                @if l.email.is_empty() { "contact the operator" } @else { "write to " a href={ "mailto:" (l.email) } { (l.email) } }
                " with its identifier and your reasons."
            }
            @if !l.email.is_empty() {
                h2 { "Contact point" }
                p {
                    "Single point of contact for authorities and users under Articles 11 and 12 of the Digital Services Act: "
                    a href={ "mailto:" (l.email) } { (l.email) } ", in German or English."
                }
            }
            p { "See also " a href="/privacy" { "Privacy" } " and " a href="/licenses" { "Licenses" } "." }
            }
        },
    )
}

pub async fn licenses(State(st): State<AppState>, MaybeUser(s): MaybeUser) -> Html<String> {
    let ctx = Ctx::new(&st, s);
    layout::page(
        &ctx,
        "Licenses",
        html! {
            div.prose {
            h1 { "Licenses" }
            h2 { "Announcements" }
            p {
                "Announcements, including their figures, bibliographies and other files, are published by their authors under the "
                a href=(doc::LICENSE_URL) { "Creative Commons Attribution 4.0 International License" } " (" (doc::LICENSE_NAME) "). "
                "Their metadata (" (doc::METADATA_ITEMS) "), on the site and in exports such as the Atom feeds and BibTeX entries, "
                "is released under " a href=(doc::METADATA_LICENSE_URL) { "CC0 1.0 Universal" } " (" (doc::METADATA_LICENSE_NAME) "), "
                "as far as it is protected by copyright or related rights. Where these rights cannot be waived, as in Germany, "
                "CC0 instead grants everyone an unconditional, irrevocable license to use the metadata for any purpose. "
                "When submitting, authors confirm that they have the right to publish both under these licenses."
            }
            p { "Optional ORCID links are displayed separately and excluded from the announcement metadata release." }
            h2 { "ORCID™" }
            p {
                "ORCID and the iD icon are trademarks of ORCID, Inc. We use the icon in accordance with "
                a href="https://info.orcid.org/brand-guidelines/" { "ORCID’s brand guidelines" } "."
            }
            h2 { "Software" }
            p {
                "The prepaper software is released under the " a href=(super::assets::url("LICENSE.txt")) { "MIT License" }
                @if let Some(url) = layout::source_url() { " (" a href=(url) { "source code" } ")" }
                ". The server uses open-source Rust libraries, including "
                a href="https://github.com/kanidm/webauthn-rs" { "webauthn-rs" }
                " under the Mozilla Public License 2.0."
            }
            h2 { "Fonts" }
            p {
                "IBM Plex Serif, Sans, Mono and Math, © IBM Corp., under the "
                a href=(super::assets::url("fonts/OFL-Plex.txt")) { "SIL Open Font License 1.1" } "."
            }
            h2 { "Math rendering" }
            p {
                "Math is converted to MathML on the server by " a href="https://github.com/tmke8/math-core" { "math-core" } " (MIT License). "
                "The " a href=(super::assets::url("mathmlfixes.css")) { "MathML stylesheet" } " (© 2020 Hiromu Sugiura) includes its MIT License."
            }
            h2 { "Mathematics Subject Classification" }
            p {
                "MSC2020 codes and their names are from the "
                a href="https://msc2020.org/" { "Mathematics Subject Classification 2020 (MSC2020)" }
                ", published jointly by Mathematical Reviews (American Mathematical Society) and zbMATH Open, "
                "under the "
                a href="https://creativecommons.org/licenses/by-nc-sa/4.0/" { "Creative Commons Attribution-NonCommercial-ShareAlike 4.0 International License" }
                " (CC BY-NC-SA 4.0). We use a corrected copy: the published file lacks some letters because of its "
                "character encoding (“Erd?s”, “?ech”), and our copy restores them (“Erdős”, “Čech”) and is otherwise unchanged. "
                "The corrected copy is available under the same license."
            }
            }
        },
    )
}

const EXAMPLE: &str = r#"---
format_version: 1
title: Repeated degrees in simple graphs
authors:
  - name: Alice Example
categories:
  primary: math.CO
keywords:
  - graph theory
  - vertex degrees
abstract: |
  We show that in any finite simple undirected graph with
  at least two vertices, two vertices have the same degree.
evidence:
  - type: other
    title: Proof by the pigeonhole principle
    description: |
      A vertex adjacent to every other vertex rules out an
      isolated vertex. So there are at most n − 1 possible
      degrees among the n vertices, and two must agree.
---

# Background

The degree of a vertex is the number of its neighbours.
Can every vertex have a different degree? We consider
undirected graphs without loops or multiple edges.

# Main result

**Theorem.** For every integer $n \ge 2$, every simple
undirected graph on $n$ vertices contains two distinct
vertices of equal degree.
"#;

pub async fn help(State(st): State<AppState>, MaybeUser(s): MaybeUser) -> Html<String> {
    let ctx = Ctx::new(&st, s);
    let lim = &st.cfg.limits;
    let vocab = |v: &[(&str, &str)]| -> maud::Markup {
        html! { @for (i, (k, l)) in v.iter().enumerate() { @if i > 0 { ", " } code { (k) } " (" (l) ")" } }
    };
    layout::page(
        &ctx,
        "Format",
        html! {
            div.prose {
            h1 { "Announcement format" }
            p {
                "Start with a short abstract that readers can understand on its own. "
                "It appears in listings alongside the title and author names."
            }
            h2 { "After the abstract" }
            p {
                "Explain the problem, what was already known and why the result matters. Define any terms readers need, then state exactly what you proved, "
                "under which assumptions and where the result applies. Label conjectures clearly."
            }
            p {
                "A brief proof sketch or a description of how you checked the result can help readers assess it. "
                "Keep the full paper separate and link to it under Related publications when it’s available."
            }
            h2 #example { "Example announcement" }
            p {
                "This example uses a familiar graph theory result. The form and source views edit the same Markdown file. "
                "In the source, the lines between " code { "---" } " markers contain the title, authors, abstract and other fields in YAML."
            }
            pre.code { (EXAMPLE) }
            h2 #evidence { "Supporting evidence" }
            p {
                "Include at least one item under Supporting evidence. Give it a title and choose a type. "
                "You can link to a proof, code, data or research notes. If you have no link, choose “Other” and "
                "give a proof sketch or describe how you checked the result in the Description field."
            }
            ul {
                li {
                    "For code or formal proofs, link to a specific commit. You can "
                    a href="https://archive.softwareheritage.org/save/" { "archive a public repository with Software Heritage" }
                    " and include the archive identifier (SWHID)."
                }
                li {
                    "For proofs and notes, consider " a href="https://arxiv.org/" { "arXiv" } " or " a href="https://hal.science/" { "HAL" }
                    ". " a href="https://zenodo.org/" { "Zenodo" } " also accepts data and code."
                }
            }
            p {
                "If a link breaks, add the new location on the Edit page. To replace the original evidence, submit a new version."
            }
            h2 { "Fields" }
            table.fields {
                tbody {
                    tr { th { code { "title" } } td { "One line of up to " (lim.title_chars) " characters. You can use inline math " code { "$...$" } "." } }
                    tr { th { code { "authors" } } td {
                        "Give each author’s " code { "name" } " in publication order. The form marks your name as “You”. "
                        "In the source, include your byline exactly once. Leave ORCID iDs out of the source. "
                        a href="/rules#authors" { "Before adding co-authors" } " · " a href="/about#authorship" { "How authorship works" }
                    } }
                    tr { th { code { "categories" } } td { "Choose one " code { "primary" } " and up to four " code { "secondary" } " categories using " a href="/categories" { "category identifiers" } " from the " a href="https://arxiv.org/category_taxonomy" { "arXiv taxonomy" } "." } }
                    tr { th { code { "keywords" } } td { "Add up to " (lim.keywords) " keywords to help readers find your announcement." } }
                    tr { th { code { "msc" } } td { "You can add up to " (crate::doc::validate::MAX_MSC) " " a href="https://msc2020.org/" { "MSC2020" } " codes, such as " code { "05C15" } ". Quote codes like " code { "'11E12'" } " so YAML reads them as text." } }
                    tr { th { code { "macros" } } td { "Define LaTeX commands for math, for example " code { "'\\eps': '\\varepsilon'" } ". Use " code { "#1" } " for the first argument." } }
                    tr { th { code { "abstract" } } td { "Summarize your result in up to " (lim.abstract_chars) " characters. You can use Markdown and math. A command like " code { "\\alpha" } " counts as one character. Braces, " code { "^" } " and " code { "_" } " don’t count." } }
                    tr { th { code { "bibliography" } } td { "Paste your BibTeX entries in the References tab and set this field to " code { "references.bib" } "." } }
                    tr { th { code { "evidence" } } td {
                        "Include at least one item. Give each a " code { "title" } " and a " code { "type" } " chosen from " (vocab(doc::EVIDENCE_KINDS)) ". "
                        "Provide a " code { "description" } ", a " code { "url" } " or a Software Heritage identifier (" code { "swhid" } "). "
                        "Use " code { "commit" } " for a commit hash."
                    } }
                    tr { th { code { "ai_disclosure" } } td { "Choose a " code { "status" } " from " (vocab(doc::AI_STATUSES)) ". If you choose " code { "disclosed" } ", explain how you used AI in " code { "description" } "." } }
                    tr { th { code { "manuscript" } } td { "Choose a " code { "status" } " from " (vocab(doc::MANUSCRIPT_STATUSES)) "." } }
                    tr { th { code { "collaboration" } } td { "Choose a " code { "status" } " from " (vocab(doc::COLLAB_STATUSES)) ". Use " code { "description" } " to say what help you’re looking for and how to reach you." } }
                    tr { th { code { "related_publications" } } td { "Give a " code { "citation" } " and choose a " code { "type" } " from " (vocab(doc::RELATED_KINDS)) ". Add a " code { "url" } " or " code { "identifier" } " if available." } }
                    tr { th { code { "additional_evidence" } } td { "You can add evidence such as an independent verification after publication. We date each addition without creating a new version." } }
                }
            }
            h2 { "Formatting the announcement text" }
            p {
                "The text after the abstract can contain up to " (lim.body_chars) " characters. Use Markdown (CommonMark) with tables and footnotes. "
                "Write inline math as " code { "$...$" } " and display math as " code { "$$...$$" } ". Raw HTML appears as plain text."
            }
            ul {
                li { "Use " code { "# Section" } " for a heading at the same level as the abstract and " code { "## Subsection" } " for a subheading." }
                li { "Cite a BibTeX entry with " code { "[@smith2025]" } " or use " code { "@smith2025" } " in a sentence. You can also cite several sources together, as in " code { "[see @smith2025, Thm. 3; @jones2024]" } ". The preview shows the citation labels and reference list." }
                li { "Place " code { "![Caption](figures/name.svg)" } " on its own line for a numbered figure. Upload up to " (lim.figures_per_announcement) " SVG, PNG, JPEG or WebP files of up to " (util::fmt_bytes(lim.figure_bytes as i64)) " each. External images won’t appear." }
                li { "Links can use HTTP, HTTPS or " code { "mailto:" } "." }
            }
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_example_works_without_extra_files() {
        let parsed = doc::parse_source(EXAMPLE);
        assert!(!doc::has_errors(&parsed.diags), "{:?}", parsed.diags);
        let checked = doc::validate::check(&doc::validate::Input {
            front: parsed.front.as_ref().unwrap(),
            body: &parsed.body,
            bib: "",
            figures: &Default::default(),
            limits: &crate::config::Config::default().limits,
        });
        assert!(!doc::has_errors(&checked.diags), "{:?}", checked.diags);
    }

    #[test]
    fn privacy_matches_the_deployment_and_linking_mode() {
        let mut cfg = crate::config::Config::default();
        cfg.orcid.enabled = true;
        let demo = privacy_notice(&cfg).into_string();
        assert!(demo.contains("sends nothing to ORCID"));
        assert!(demo.contains("sends nothing to DFN") && !demo.contains("dfn.de"));
        for real_service in ["United States", "Cloudflare", "Hetzner", "Article 49"] {
            assert!(!demo.contains(real_service));
        }

        cfg.mode = crate::config::Mode::Prod;
        cfg.legal.name = "Example Operator".into();
        cfg.legal.address = vec!["Example Street".into()];
        cfg.legal.email = "operator@example.org".into();
        cfg.retention.session_days = 7;
        cfg.retention.activity_days = 90;
        let live = privacy_notice(&cfg).into_string();
        assert!(live.contains("Article 49(1)(a)") && live.contains("Cloudflare"));
        assert!(!live.contains("simulates verification"));
        assert!(live.contains("7 days") && live.contains("90 days"));
        assert!(live.contains("mailto:operator@example.org"));
        assert!(live.contains("Correct a published name"));
        for anchor in [
            "account",
            "announcements",
            "coauthors",
            "orcid",
            "retention",
            "rights",
            "object",
        ] {
            assert_eq!(live.matches(&format!(r#"id="{anchor}""#)).count(), 1);
        }

        cfg.orcid.enabled = false;
        let disabled = privacy_notice(&cfg).into_string();
        assert!(disabled.contains("still disconnect"));
        assert!(!disabled.contains("Article 49") && !disabled.contains("redirect you to ORCID"));
    }

    #[test]
    fn consecutive_weekdays_are_named_as_a_range() {
        let d = |l: &[&str]| weekdays(&l.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(d(&["mon", "tue", "wed", "thu", "fri"]), "Monday to Friday");
        assert_eq!(
            d(&["tue", "wed", "thu", "fri", "sat"]),
            "Tuesday to Saturday"
        );
        assert_eq!(
            d(&["mon", "tue", "wed", "thu", "fri", "sat", "sun"]),
            "every day"
        );
        assert_eq!(d(&["mon", "wed", "fri"]), "Monday, Wednesday and Friday");
        assert_eq!(d(&["fri"]), "Friday");
    }

    #[test]
    fn deadlines_name_the_day_when_it_is_earlier() {
        let t = |s: &str| chrono::NaiveTime::parse_from_str(s, "%H:%M").unwrap();
        assert_eq!(deadline_text(t("20:00"), 6), "14:00 UTC");
        assert_eq!(deadline_text(t("20:00"), 0), "20:00 UTC");
        assert_eq!(deadline_text(t("20:00"), 24), "20:00 UTC the day before");
        assert_eq!(deadline_text(t("00:00"), 6), "18:00 UTC the day before");
        assert_eq!(deadline_text(t("20:00"), 30), "14:00 UTC the day before");
        assert_eq!(deadline_text(t("06:00"), 48), "06:00 UTC 2 days before");
        assert_eq!(deadline_text(t("06:00"), 54), "00:00 UTC 2 days before");
        assert_eq!(deadline_text(t("00:00"), 15), "09:00 UTC the day before");
    }
}
