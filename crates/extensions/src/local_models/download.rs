//! Large files straight from the source (a GGUF on Hugging Face, the engine on GitHub): into a
//! `.part` file that a later try resumes, checked against the SHA-256 the manifest names before
//! it takes its real name.

use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use sha2::{Digest as _, Sha256};

const CHUNK: usize = 1 << 20;

pub(super) fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    dest.with_file_name(name)
}

/// Downloads `url` to `dest`, `size` bytes hashing to `sha256`. `progress` hears the bytes on disk
/// so far, at most a few times a second.
pub(super) fn fetch(url: &str, size: u64, sha256: &str, dest: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(u64)) -> Result<()> {
    if let Some(dir) = dest.parent() {
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let part = part_path(dest);
    let mut hasher = Sha256::new();
    let mut have = 0u64;
    // A partial download from an earlier try: hash what is there, and ask for the rest.
    if let Ok(mut existing) = File::open(&part) {
        let length = existing.metadata()?.len();
        if length <= size {
            let mut buffer = vec![0u8; CHUNK];
            loop {
                if cancel.load(Ordering::Relaxed) {
                    bail!("cancelled");
                }
                let read = existing.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                hasher.update(&buffer[..read]);
                have += read as u64;
            }
        }
    }
    if have > size {
        have = 0;
        hasher = Sha256::new();
    }
    progress(have);

    if have < size {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_body(None)
            .http_status_as_error(false)
            .build()
            .into();
        let mut request = agent.get(url);
        if have > 0 {
            request = request.header("range", format!("bytes={have}-"));
        }
        let mut response = request.call().with_context(|| format!("could not reach {}", host(url)))?;
        let status = response.status().as_u16();
        let mut file = OpenOptions::new().create(true).write(true).truncate(false).open(&part)?;
        match status {
            206 => {
                file.seek(SeekFrom::Start(have))?;
            }
            200 => {
                // The server sends the whole file: start over.
                have = 0;
                hasher = Sha256::new();
                file.set_len(0)?;
                file.seek(SeekFrom::Start(0))?;
            }
            401 | 403 => bail!("{} refused the download (HTTP {status}); the file may need a sign-in", host(url)),
            404 => bail!("the file is no longer at {url}"),
            _ => bail!("{} answered HTTP {status}", host(url)),
        }
        let mut reader = response.body_mut().with_config().limit(size - have + 1).reader();
        let mut buffer = vec![0u8; CHUNK];
        let mut last = Instant::now();
        loop {
            if cancel.load(Ordering::Relaxed) {
                file.flush()?;
                bail!("cancelled");
            }
            let read = reader.read(&mut buffer).with_context(|| format!("the download from {} broke off", host(url)))?;
            if read == 0 {
                break;
            }
            file.write_all(&buffer[..read])?;
            hasher.update(&buffer[..read]);
            have += read as u64;
            if have > size {
                bail!("the server sent more than the {size} bytes expected");
            }
            if last.elapsed() >= Duration::from_millis(200) {
                last = Instant::now();
                progress(have);
            }
        }
        file.sync_all()?;
        progress(have);
    }
    if have != size {
        bail!("the download stopped at {have} of {size} bytes; try again to resume it");
    }
    let digest = hex::encode(hasher.finalize());
    if !digest.eq_ignore_ascii_case(sha256) {
        let _ = fs::remove_file(&part);
        bail!("the downloaded file does not match its checksum; it was deleted, try again");
    }
    fs::rename(&part, dest).with_context(|| format!("moving the download to {}", dest.display()))?;
    Ok(())
}

fn host(url: &str) -> &str {
    url.split("://").nth(1).and_then(|rest| rest.split('/').next()).unwrap_or(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::installer::tests::serve;

    #[test]
    fn downloads_checks_and_refuses_a_bad_checksum() {
        let body = b"GGUF and some weights".to_vec();
        let sha = hex::encode(Sha256::digest(&body));
        let url = serve(vec![("/model.gguf", body.clone())]);
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("model.gguf");
        let mut seen = Vec::new();
        fetch(&format!("{url}/model.gguf"), body.len() as u64, &sha, &dest, &AtomicBool::new(false), &mut |have| seen.push(have)).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), body);
        assert_eq!(seen.last(), Some(&(body.len() as u64)));
        assert!(!part_path(&dest).exists());

        // A part left by a broken try is resumed; this server ignores ranges and sends it all,
        // which starts the file over.
        let other = dir.path().join("again.gguf");
        fs::write(part_path(&other), &body[..5]).unwrap();
        fetch(&format!("{url}/model.gguf"), body.len() as u64, &sha, &other, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(fs::read(&other).unwrap(), body);

        let bad = dir.path().join("bad.gguf");
        let error = fetch(&format!("{url}/model.gguf"), body.len() as u64, &"0".repeat(64), &bad, &AtomicBool::new(false), &mut |_| {}).unwrap_err();
        assert!(error.to_string().contains("checksum"));
        assert!(!bad.exists() && !part_path(&bad).exists());

        let missing = fetch(&format!("{url}/nope.gguf"), 3, &sha, &dir.path().join("x.gguf"), &AtomicBool::new(false), &mut |_| {}).unwrap_err();
        assert!(missing.to_string().contains("no longer"));
    }
}
