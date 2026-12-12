use std::io::{Cursor, Write};

use anyhow::ensure;
use axum::extract::{Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use rusqlite::{Connection, OptionalExtension};
use zip::{ZipWriter, write::SimpleFileOptions};

use crate::error::{AppError, AppResult};
use crate::web::{AppState, auth::MaybeUser};
use crate::{db, papers, util};

// DFN timestamps the exact bytes of receipt.txt. Keep field order, line
// endings and filename order stable. Checksum tools skip the comment lines.
pub(super) struct Files {
    source: String,
    bib: String,
    figures: Vec<(String, String)>,
    manifest: String,
}

impl Files {
    pub fn load(c: &Connection, vid: i64, id: &str) -> anyhow::Result<Self> {
        let (version, submitted_at, submitted_by, source, bib) = c.query_row(
            "SELECT version,submitted_at,submitter_name,source,bib FROM paper_versions WHERE id = ?1",
            [vid],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )?;
        // Quote user input so a name can never introduce another checksum line.
        let submitter = match submitted_by {
            Some(name) => serde_json::to_string(&name)?,
            None => "Name removed".to_owned(),
        };
        let figures = papers::figure_pairs(c, vid)?;
        let mut manifest = format!(
            "# prepaper submission receipt (format 2)\n\
             #\n\
             # Version       {version}\n\
             # Submitted     {} UTC\n\
             # Submitted by  {submitter}\n\
             # Receipt ID    {id}\n\
             #\n\
             # SHA-256 checksums\n\
             {}  source.md\n{}  references.bib\n",
            util::ts(submitted_at).format("%Y-%m-%d %H:%M:%S"),
            util::sha256_hex(source.as_bytes()),
            util::sha256_hex(bib.as_bytes())
        );
        for (name, hash) in &figures {
            ensure!(
                name != "."
                    && name != ".."
                    && !name.is_empty()
                    && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
                "invalid figure name"
            );
            manifest.push_str(&format!("{hash}  figures/{name}\n"));
        }
        Ok(Self {
            source,
            bib,
            figures,
            manifest,
        })
    }

    pub fn imprint(&self) -> String {
        util::sha256_hex(self.manifest.as_bytes())
    }

    fn archive(&self, c: &Connection, tsr: &[u8], simulated: bool) -> anyhow::Result<Vec<u8>> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let mut add = |name: &str, data: &[u8]| -> anyhow::Result<()> {
            zip.start_file(
                name,
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
            )?;
            zip.write_all(data)?;
            Ok(())
        };
        add("receipt.txt", self.manifest.as_bytes())?;
        add("source.md", self.source.as_bytes())?;
        add("references.bib", self.bib.as_bytes())?;
        for (name, hash) in &self.figures {
            let bytes: Vec<u8> = c.query_row("SELECT data FROM blobs WHERE hash = ?1", [hash], |r| r.get(0))?;
            ensure!(util::sha256_hex(&bytes) == *hash, "figure checksum mismatch");
            add(&format!("figures/{name}"), &bytes)?;
        }
        if simulated {
            add("proof/simulated-timestamp.txt", tsr)?;
        } else {
            add("proof/README.txt", include_bytes!("verify.txt"))?;
            add("proof/dfn-root.pem", super::protocol::ROOT)?;
            add("proof/timestamp.tsr", tsr)?;
        }
        Ok(zip.finish()?.into_inner())
    }
}

pub fn receipt_filename(public_id: Option<&str>, paper_id: i64, version: i64) -> String {
    let stem = public_id
        .map(crate::ids::file_stem)
        .unwrap_or_else(|| format!("pp-pending-{paper_id}"));
    format!("{stem}v{version}-receipt.zip")
}

#[derive(serde::Deserialize)]
pub struct ReceiptPath {
    id: String,
    // Older links and first submissions awaiting a public ID use the bare URL.
    filename: Option<String>,
}

pub async fn download(
    State(st): State<AppState>,
    MaybeUser(s): MaybeUser,
    Path(ReceiptPath { id, filename }): Path<ReceiptPath>,
) -> AppResult<Response> {
    let simulated = st.cfg.is_dev();
    let (bytes, name) = db::run(&st.db, move |c| {
        let tx = c.transaction()?;
        let (vid, pid, announced, public_id, version, imprint, tsr) = tx
            .query_row(
                "SELECT v.id, v.paper_id, v.announced_at IS NOT NULL, p.public_id, v.version,
                    t.imprint, t.response FROM timestamps t
             JOIN paper_versions v ON v.id = t.version_id JOIN papers p ON p.id = v.paper_id
             WHERE t.receipt_id = ?1 AND t.response IS NOT NULL",
                [&id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get::<_, bool>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, Vec<u8>>(6)?,
                    ))
                },
            )
            .optional()?
            .ok_or(AppError::NotFound)?;
        if !announced || public_id.is_none() {
            let s = s.ok_or(AppError::NotFound)?;
            if !s.user.is_admin && !papers::is_author(&tx, pid, s.user.id)? {
                return Err(AppError::NotFound);
            }
        }
        let name = receipt_filename(public_id.as_deref(), pid, version);
        if filename.is_some_and(|requested| requested != name) {
            return Err(AppError::NotFound);
        }
        let files = Files::load(&tx, vid, &id)?;
        if files.imprint() != imprint {
            return Err(AppError::NotFound);
        }
        Ok((files.archive(&tx, &tsr, simulated)?, name))
    })
    .await?;
    let disposition = format!("attachment; filename=\"{name}\"");
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip"),
            (header::CONTENT_DISPOSITION, disposition.as_str()),
            (header::CACHE_CONTROL, "private, no-store"),
        ],
        bytes,
    )
        .into_response())
}
