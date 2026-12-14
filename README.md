# prepaper

[prepaper](https://prepaper.org) is a place to announce results in theoretical
computer science and mathematics before writing the full paper. Authors can
record a result, share supporting evidence and find collaborators.

The Rust server uses axum and stores its data in SQLite. It embeds the fonts,
stylesheets, scripts and classification data in one binary.

## Run locally

Use a Rust toolchain with support for the 2024 edition, Cargo and a C compiler
for the bundled SQLite library.

```sh
cargo run --locked
```

Open [the local site](http://localhost:3000). On first run, development mode
creates `prepaper-dev-v17.sqlite3` with example announcements, a pending
submission and four demo accounts. **Keep the demo on a private machine.**
The accounts share a publicly documented password.

Sign in as `alice`, `bob`, `carol` or `dan` with the password `prepaper-demo`.
Alice can review submissions and issue invitations. On **A separation in
quantum query complexity**, Alice can create a link for Bob to claim his
byline. Open that link in another browser profile to sign in as Bob or
register a new co-author account. The new account can edit that announcement
and needs a separate invitation to submit a new one.

Development mode simulates timestamps locally. Open version 2 of the same
announcement to download a sample receipt. To try ORCID linking with a
local simulation and a separate demo database, stop the first server and run

```sh
cargo run --locked --features orcid-linking -- -c orcid.demo.toml
```

Choose **Account → Connect ORCID**. The demo simulates authorization, token
exchange and revocation without contacting ORCID.

### Passkeys and account recovery

Use `localhost` for local WebAuthn testing. In production, set `base_url`
to the exact HTTPS origin where people will sign in. The hostname is the
relying party ID. Passkeys registered on one hostname will not work on a
different hostname. Pending challenges live in the server process for up
to five minutes, so send both requests to the same process.

New users can choose a discoverable passkey or a password. Existing users
can add passkeys under **Account → Manage passkeys**. Each passkey requires
user verification. Adding and removing keys or replacing a recovery code
requires the current password or a fresh passkey assertion.

Keep your username and recovery code somewhere you can reach if you lose
your device. Using the code sets a new password, revokes all passkeys and
sessions, and issues a replacement code. You can then register new passkeys.

An optional private contact email can be added at registration or under
**Account → Contact email**. Changing or removing it requires a password
or passkey. The site sends no automated email.

### Tests

```sh
cargo test --locked
cargo test --locked --features orcid-linking
```

The live DFN interoperability test is ignored by default. To send a synthetic
timestamp request to DFN, run `cargo test --locked dfn_interoperability -- --ignored`.

## Announcement format

An announcement consists of a Markdown file with YAML front matter, optional
figures and an optional `references.bib`. Authors can edit the source or use
the form. The server validates both and renders a preview. The [format
guide](http://localhost:3000/help) is available on the local site.

- Use `$...$` for inline math and `$$...$$` for display math. Titles allow
  inline math. The server uses math-core to render MathML.
- Cite BibTeX entries with `[@key]`, `[@key, Thm. 2]` or `@key`.
- Reference SVG, PNG, JPEG or WebP figures with `![caption](figures/name.svg)`.
- Each submission or revision needs at least one `evidence` item with a
  type, a title and a description, URL or Software Heritage ID. Authors can
  describe how they checked the result without linking to a separate file.

Changes to the title, abstract, main text or original evidence require a
new version. Authors can update categories, keywords, MSC2020 codes,
manuscript status, collaboration plans and publication links, or add
evidence, without a new version.

## Self-hosting

### Build and configure

```sh
cargo build --release --locked
cp prepaper.example.toml prepaper.toml
```

The executable is `target/release/prepaper`. If you want optional ORCID
linking, add `--features orcid-linking` to the build command. Use the same
build and configuration for the server and its administrative commands.

1. Edit `prepaper.toml`, your private copy of [the example](prepaper.example.toml).
   Keep `mode = "prod"` and `seed_demo_data = false`.
   Set the public HTTPS origin in `base_url`, your `contact_email` and the
   operator details under `[legal]`.
2. Set `database` to an absolute path in a private directory writable by the
   service account. Start with a new database. The application initializes
   schema 17 and refuses incompatible schemas. Keep development and
   production databases separate.
3. Review the [site text](src/web/pages.rs), including the About page,
   rules, privacy notice and legal notice. Adapt the descriptions of the
   operator, hosting providers, data retention and backups to your installation.
4. Run the server as an unprivileged user behind an HTTPS reverse proxy.
   Keep the default loopback binding when the proxy is on the same host.
   Preserve the public host and respect the application's cache headers.
   Keep authenticated requests out of shared caches. Restrict access to
   the configuration, database and backups.

```sh
./target/release/prepaper --config prepaper.toml serve
```

### Create the first account

In a second terminal, run the following command as the same service user.

```sh
./target/release/prepaper --config prepaper.toml invite
```

Open the printed link privately, register and save the recovery code. Each
invitation works once and expires after seven days. Replace `USERNAME` below
with your login name to grant review and invitation permissions separately.

```sh
./target/release/prepaper --config prepaper.toml admin USERNAME
./target/release/prepaper --config prepaper.toml inviter USERNAME
```

Admins review submissions at `/admin`. The `[announce]` section controls the
UTC schedule, submission cutoff and review requirement. Run
`./target/release/prepaper --help` for the other administrative commands.

To contact someone about their account or submissions, use
`./target/release/prepaper --config prepaper.toml contact USERNAME`.
The address is unverified. Keep messages free of private account or
submission details and recovery codes. Verify the account holder independently
before helping with recovery.

### Co-authors and profiles

Drafts save automatically. Submitters share the privacy notice with each
co-author before entering their name and confirm everyone's agreement
before submitting. Co-authors can be credited without an account.

After publication, the submitter or an administrator can use **Manage
co-author links** to issue a private link for an unclaimed byline. The link
works once and expires after seven days. Creating a new link for the same
byline and version invalidates the previous one. Claiming
a byline grants permission to manage that announcement, including editing,
retracting and deleting it. A co-author who later receives an invitation
can accept it while signed in to keep the same account and researcher ID.

Each researcher has a permanent internal ID. The profile at `/author/{id}`
becomes public with the first published credit. Until then, only the
account holder can preview it. Editing a display name affects future
submissions. **Account → Correct a published name** updates an author's own
credit across versions of a selected announcement.

### Optional ORCID linking

Register `{base_url}/auth/orcid/callback` for your ORCID Public API client.
Use a build with the `orcid-linking` feature, set `enabled = true` under
`[orcid]` and supply `client_id` and `client_secret` in the private configuration.

Users sign in locally. Connecting an iD requires explicit consent. The
server requests only `/authenticate` and revokes the tokens before saving the
verified iD. It stores no OAuth tokens and performs no periodic synchronization.
Public display is a separate choice. Disconnecting removes the association.

### Optional timestamps

Install the OpenSSL 3 or newer command-line tools and check the
[DFN service terms](https://doku.tid.dfn.de/de:dfnpki:zeitstempeldienst).
Set `dfn_timestamps = true` at the top level of the production configuration
to offer an unchecked option on each submission or revision.

The worker sends a randomized SHA-256 digest to DFN. Temporary failures
retry in the background without delaying review or publication. Check
`/admin` for delayed or blocked requests. To verify a receipt, extract
the ZIP and follow `proof/README.txt` from the directory containing
`receipt.txt`.

### Backups and recovery

Back up the database using SQLite's online backup facility and test
restoration in isolation. Keep backups private. They contain account data,
unpublished drafts and pending announcements.

Before restoring, stop the service and preserve the current database and
its write-ahead log. Check the restored copy with `PRAGMA integrity_check`.
Keep timestamping paused and reconcile deletions, name corrections, ORCID
withdrawals, contact email changes or removals, passkey removals, password resets, cancelled requests and
receipt removals against newer records.
Invalidate restored sessions, invitations and claim links before bringing
the service back online.

## Licenses and credits

The prepaper code is available under the [MIT License](LICENSE).
Bundled materials have their own terms.

- [MSC2020 data and corrections](data/msc2020/README.md) are distributed
  under CC BY-NC-SA 4.0.
- IBM Plex Serif, Sans, Mono and Math use the
  [SIL Open Font License](static/fonts/OFL-Plex.txt).
- [The MathML stylesheet](static/mathmlfixes.css) includes its MIT notice.
  Update it together with the math-core dependency.
- ORCID and the iD icon are trademarks of ORCID, Inc. See the
  [ORCID brand guidelines](https://info.orcid.org/brand-guidelines/).

The site's `/licenses` page describes the terms for published announcements
and their metadata.
