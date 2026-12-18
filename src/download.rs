//! Stream the server's archive as-is. Never unpack server-supplied paths.
use crate::{api::Api, cli::Kind, plain};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    io::{self, Read, Seek, SeekFrom, Write},
    path::PathBuf,
};

#[derive(Deserialize)]
struct ArchiveInfo {
    finished: bool,
    deleted: bool,
    upload_pgns: Option<String>,
}

pub fn run(api: &mut Api, id: u64, output: Option<PathBuf>) -> Result<()> {
    println!("{}", save(api, id, output)?);
    Ok(())
}

pub fn save(api: &mut Api, id: u64, output: Option<PathBuf>) -> Result<String> {
    let path = output.unwrap_or_else(|| format!("{id}.pgn.tar").into());
    ensure!(
        !path.try_exists()?,
        "{} already exists. Choose another --output file",
        path.display()
    );
    let info: ArchiveInfo = api.workload(Kind::DataGen, id)?;
    ensure!(!info.deleted, "DataGen #{id} was deleted");
    ensure!(
        info.finished,
        "DataGen #{id} is still active. Wait for it to finish before downloading"
    );
    ensure!(
        info.upload_pgns.as_deref() != Some("FALSE"),
        "PGN uploads were disabled for DataGen #{id}"
    );

    let directory = path.parent().context("Expected a destination file")?;
    let mut file = tempfile::NamedTempFile::new_in(directory)
        .with_context(|| format!("Cannot create a download in {}", directory.display()))?;
    let mut response = api.pgns(id)?;
    // OpenBench uses Python tarfile (USTAR/PAX). Check the header before
    // writing and the two end blocks before publishing even a chunked download.
    let mut header = [0; 512];
    response
        .read_exact(&mut header)
        .context("Missing or incomplete PGN archive header")?;
    ensure!(
        &header[257..262] == b"ustar",
        "Expected a PGN tar archive from OpenBench"
    );
    file.write_all(&header)?;
    let size = 512 + io::copy(&mut response, &mut file).context("Cannot finish PGN download")?;
    ensure!(size >= 1536 && size % 512 == 0, "Incomplete PGN archive");
    file.seek(SeekFrom::End(-1024))?;
    let mut end = [0; 1024];
    file.read_exact(&mut end)?;
    ensure!(end == [0; 1024], "Incomplete PGN archive");
    file.as_file().sync_all()?;
    file.persist_noclobber(&path)
        .with_context(|| format!("Cannot save {}", path.display()))?;
    Ok(format!(
        "Saved DataGen #{id} to {} ({size} bytes).",
        plain(&path.to_string_lossy())
    ))
}
