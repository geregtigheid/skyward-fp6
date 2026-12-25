//! A factory package: the zip a phone maker hands out for flashing every
//! partition by hand, which keeps each partition's image as a file in it.
//! Fairphone publishes its builds so, where the full update packages the
//! packer was first written for hold an update payload instead. The
//! recovery partition is read out of such a package where it lies on its
//! server: only the zip's directory and that one file are downloaded, a
//! few megabytes of a package of several gigabytes.

use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use ureq::http::{header, HeaderMap, StatusCode};
use zip::read::{ArchiveOffset, Config};
use zip::ZipArchive;

/// Where a factory package keeps the recovery partition, under the one
/// folder that holds the whole package.
const RECOVERY: &str = "images/recovery.img";

/// Take the recovery partition out of the factory package at `package`, on
/// its server, into a file in `work`, and return that file and its size
/// once its SHA-256 is `sha256`.
pub fn take_recovery(package: &str, sha256: &str, work: &Path) -> Result<(PathBuf, u64)> {
    let remote = Remote::open(package).with_context(|| format!("open {package}"))?;
    recovery_from(remote, sha256, work).with_context(|| format!("take {RECOVERY} out of {package}"))
}

/// Take the recovery partition out of the factory package `package` reads.
fn recovery_from<R: Read + Seek>(package: R, sha256: &str, work: &Path) -> Result<(PathBuf, u64)> {
    // A factory package starts with its archive; looking for another start
    // would read far into it.
    let mut zip = ZipArchive::with_config(Config { archive_offset: ArchiveOffset::Known(0) }, package).context("read the package's directory")?;
    let names: Vec<String> = zip.file_names().filter(|name| is_recovery(name)).map(str::to_string).collect();
    let [name] = &names[..] else { bail!("the package holds {} files named {RECOVERY}, where a factory package holds one", names.len()) };
    let mut image = zip.by_name(name).with_context(|| format!("find {name}"))?;
    let size = image.size();
    println!("taking {name} out of the package: {size} bytes, {} of them as the package keeps them", image.compressed_size());
    let path = work.join("recovery.img");
    let mut file = File::create(&path).with_context(|| format!("make {}", path.display()))?;
    let mut sum = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut written = 0u64;
    loop {
        // The zip holds the file's CRC against what it read once it
        // reaches the file's end.
        let n = image.read(&mut buf).with_context(|| format!("read {name}"))?;
        if n == 0 {
            break;
        }
        sum.update(&buf[..n]);
        file.write_all(&buf[..n]).with_context(|| format!("write {}", path.display()))?;
        written += n as u64;
    }
    ensure!(written == size, "{name} came out {written} bytes long, where the package says {size}");
    let sum = hex::encode(sum.finalize());
    ensure!(sum == sha256, "{name} has the SHA-256 {sum}, where the configuration names {sha256}");
    file.sync_all().with_context(|| format!("write {}", path.display()))?;
    Ok((path, size))
}

/// Whether `name` is the recovery partition's image: images/recovery.img at
/// the top of the package or in the one folder that holds it.
fn is_recovery(name: &str) -> bool {
    name == RECOVERY || name.split_once('/').is_some_and(|(top, rest)| !top.is_empty() && rest == RECOVERY)
}

/// How much is asked of the server at once.
const BLOCK: u64 = 1 << 20;
/// How many blocks are kept: the zip's directory is read back and forth at
/// the end of the package, and the file it names from its start onwards.
const KEPT: usize = 4;
/// How many times a request is made before its failure is the reading's.
const ATTEMPTS: u32 = 5;

/// A file on an HTTP(S) server, read where it is asked for with range
/// requests, a block at a time.
struct Remote {
    agent: ureq::Agent,
    url: String,
    size: u64,
    /// What the server says of the file's version, its ETag or when it was
    /// last changed, held against each answer: a file replaced on the
    /// server while it is read is not read as one.
    version: Option<String>,
    at: u64,
    /// The blocks read last, by their index, the one read last at the end.
    blocks: Vec<(u64, Vec<u8>)>,
}

/// Part of the file, as the server answered a request for it.
struct Part {
    data: Vec<u8>,
    size: u64,
    version: Option<String>,
}

/// Why a request failed: once more may do, or it will not.
enum Failure {
    Again(String),
    Not(String),
}

impl Remote {
    fn open(url: &str) -> Result<Self> {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .user_agent(concat!("skyward-pack/", env!("CARGO_PKG_VERSION")))
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .timeout_recv_body(Some(Duration::from_secs(300)))
            .build()
            .into();
        let mut remote = Self { agent, url: url.to_string(), size: 0, version: None, at: 0, blocks: Vec::new() };
        // The first answer says how large the file is.
        let first = remote.fetch(0, BLOCK, true)?;
        remote.size = first.size;
        remote.version = first.version;
        remote.blocks.push((0, first.data));
        Ok(remote)
    }

    /// Bytes `start..end` of the file, asked for up to [`ATTEMPTS`] times.
    /// The first request, which does not know the file's size yet, may be
    /// answered with fewer when the file ends before `end`.
    fn fetch(&self, start: u64, end: u64, first: bool) -> io::Result<Part> {
        let mut wait = Duration::from_secs(1);
        for attempt in 1..=ATTEMPTS {
            match self.ask(start, end, first) {
                Ok(part) => return Ok(part),
                Err(Failure::Again(why)) if attempt < ATTEMPTS => {
                    eprintln!("{}: {why}; asking again in {} s", self.url, wait.as_secs());
                    std::thread::sleep(wait);
                    wait *= 2;
                }
                Err(Failure::Again(why) | Failure::Not(why)) => return Err(io::Error::other(why)),
            }
        }
        unreachable!("the last attempt returns")
    }

    fn ask(&self, start: u64, end: u64, first: bool) -> Result<Part, Failure> {
        let again = |e: ureq::Error| Failure::Again(e.to_string());
        let mut response = self.agent.get(self.url.as_str()).header(header::RANGE, format!("bytes={}-{}", start, end - 1)).call().map_err(again)?;
        let status = response.status();
        if status != StatusCode::PARTIAL_CONTENT {
            return Err(match status {
                StatusCode::OK => Failure::Not("the server does not answer requests for part of the file".into()),
                s if s.is_server_error() || s == StatusCode::TOO_MANY_REQUESTS || s == StatusCode::REQUEST_TIMEOUT => Failure::Again(format!("HTTP {s}")),
                s => Failure::Not(format!("HTTP {s}")),
            });
        }
        let headers = response.headers();
        let (from, to, size) = headers
            .get(header::CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(content_range)
            .ok_or_else(|| Failure::Not("the server's answer says no range of the file".into()))?;
        let whole = to + 1 == end || (first && to + 1 == size);
        if from != start || to >= end || !whole {
            return Err(Failure::Not(format!("asked for bytes {start}-{}, the server sent {from}-{to}", end - 1)));
        }
        let version = version_of(headers);
        let mut data = vec![0u8; (to + 1 - from) as usize];
        let mut body = response.body_mut().as_reader();
        body.read_exact(&mut data).map_err(|e| Failure::Again(e.to_string()))?;
        if body.read(&mut [0u8; 1]).map_err(|e| Failure::Again(e.to_string()))? != 0 {
            return Err(Failure::Not("the server sent more than the range it says".into()));
        }
        Ok(Part { data, size, version })
    }

    /// The block `index`, from those kept or from the server.
    fn block(&mut self, index: u64) -> io::Result<&[u8]> {
        if let Some(at) = self.blocks.iter().position(|(i, _)| *i == index) {
            let kept = self.blocks.remove(at);
            self.blocks.push(kept);
        } else {
            let start = index * BLOCK;
            let part = self.fetch(start, (start + BLOCK).min(self.size), false)?;
            let changed = part.size != self.size || (self.version.is_some() && part.version != self.version);
            if changed {
                return Err(io::Error::other(format!("{} changed on its server while it was read", self.url)));
            }
            if self.blocks.len() == KEPT {
                self.blocks.remove(0);
            }
            self.blocks.push((index, part.data));
        }
        Ok(&self.blocks.last().expect("a block was just kept").1)
    }
}

impl Read for Remote {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.at >= self.size {
            return Ok(0);
        }
        let index = self.at / BLOCK;
        let within = (self.at - index * BLOCK) as usize;
        let block = self.block(index)?;
        let n = (block.len() - within).min(buf.len());
        buf[..n].copy_from_slice(&block[within..within + n]);
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for Remote {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => self.size.checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = at.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a seek before the file's start"))?;
        Ok(self.at)
    }
}

/// `bytes from-to/size`, as a Content-Range header says it.
fn content_range(value: &str) -> Option<(u64, u64, u64)> {
    let (range, size) = value.strip_prefix("bytes ")?.split_once('/')?;
    let (from, to) = range.split_once('-')?;
    let (from, to, size) = (from.parse().ok()?, to.parse().ok()?, size.parse().ok()?);
    (from <= to && to < size).then_some((from, to, size))
}

fn version_of(headers: &HeaderMap) -> Option<String> {
    headers.get(header::ETAG).or_else(|| headers.get(header::LAST_MODIFIED)).and_then(|v| v.to_str().ok()).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Cursor};
    use std::net::TcpListener;
    use zip::write::SimpleFileOptions;
    use zip::CompressionMethod;

    /// A zip of `files`, each its name and its bytes, deflated.
    fn package(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in files {
            zip.start_file(*name, SimpleFileOptions::default().compression_method(CompressionMethod::Deflated)).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn image() -> Vec<u8> {
        (0..300_000u32).flat_map(|i| (i % 251).to_le_bytes()).collect()
    }

    #[test]
    fn the_recovery_partition_is_the_one_file_in_images() {
        assert!(is_recovery("images/recovery.img"));
        assert!(is_recovery("FP6.QREL.16.115.0.20261009120337_WS1R-factory/images/recovery.img"));
        assert!(!is_recovery("/images/recovery.img"), "a folder with no name");
        assert!(!is_recovery("a/b/images/recovery.img"), "deeper than the package's own folder");
        assert!(!is_recovery("a/images/recovery.img.sha256"));
        assert!(!is_recovery("a/images/boot.img"));
    }

    #[test]
    fn the_recovery_partition_comes_out_whole_and_checked() {
        let image = image();
        let sum = hex::encode(Sha256::digest(&image));
        let zip = package(&[("FP6-factory/README.txt", b"flash me"), ("FP6-factory/images/recovery.img", &image), ("FP6-factory/images/boot.img", b"boot")]);
        let work = tempfile::tempdir().unwrap();
        let (path, size) = recovery_from(Cursor::new(&zip), &sum, work.path()).unwrap();
        assert_eq!((size, std::fs::read(&path).unwrap()), (image.len() as u64, image.clone()));
        let other = hex::encode(Sha256::digest(b"another"));
        assert!(recovery_from(Cursor::new(&zip), &other, work.path()).is_err(), "not the image the configuration names");
    }

    #[test]
    fn a_package_holds_one_recovery_partition() {
        let image = image();
        let sum = hex::encode(Sha256::digest(&image));
        let work = tempfile::tempdir().unwrap();
        let none = package(&[("FP6-factory/images/boot.img", b"boot")]);
        assert!(recovery_from(Cursor::new(&none), &sum, work.path()).is_err(), "none");
        let two = package(&[("a/images/recovery.img", &image), ("b/images/recovery.img", &image)]);
        assert!(recovery_from(Cursor::new(&two), &sum, work.path()).is_err(), "two, one of which may be another phone's");
    }

    #[test]
    fn a_range_is_read_as_content_range_says_it() {
        assert_eq!(content_range("bytes 0-15/3761791780"), Some((0, 15, 3_761_791_780)));
        assert_eq!(content_range("bytes 5-4/10"), None, "backwards");
        assert_eq!(content_range("bytes 0-10/10"), None, "past the end");
        assert_eq!(content_range("bytes */10"), None);
        assert_eq!(content_range("0-1/10"), None);
    }

    /// A server of `file` on this computer for as many requests as `answers`
    /// holds: each answer is whether to answer a range, as servers that
    /// answer requests for part of a file do. It returns where it serves.
    fn serve(file: Vec<u8>, answers: Vec<bool>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/package.zip", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for ranges in answers {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut range = None;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        let (from, to) = value.trim().split_once('-').unwrap();
                        let (from, to): (usize, usize) = (from.parse().unwrap(), to.parse().unwrap());
                        range = Some((from, to.min(file.len() - 1)));
                    }
                }
                let mut stream = stream;
                match range.filter(|_| ranges) {
                    Some((from, to)) => {
                        let head = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{to}/{}\r\nETag: \"1\"\r\nConnection: close\r\n\r\n",
                            to + 1 - from,
                            file.len()
                        );
                        stream.write_all(head.as_bytes()).unwrap();
                        stream.write_all(&file[from..=to]).unwrap();
                    }
                    None => {
                        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", file.len());
                        stream.write_all(head.as_bytes()).unwrap();
                        let _ = stream.write_all(&file);
                    }
                }
            }
        });
        url
    }

    #[test]
    fn a_file_on_a_server_is_read_where_it_is_asked_for() {
        let file: Vec<u8> = (0..(2 * BLOCK as usize + 1000)).map(|i| (i % 253) as u8).collect();
        let url = serve(file.clone(), vec![true; 3]);
        let mut remote = Remote::open(&url).unwrap();
        assert_eq!(remote.size, file.len() as u64);
        let mut tail = Vec::new();
        remote.seek(SeekFrom::End(-1500)).unwrap();
        remote.read_to_end(&mut tail).unwrap();
        assert_eq!(tail, file[file.len() - 1500..], "across the last two blocks");
        let mut start = [0u8; 100];
        remote.seek(SeekFrom::Start(10)).unwrap();
        remote.read_exact(&mut start).unwrap();
        assert_eq!(start[..], file[10..110], "from the block kept since the first answer");
    }

    #[test]
    fn a_server_that_sends_the_whole_file_is_not_read() {
        let url = serve(vec![7u8; 5000], vec![false]);
        assert!(Remote::open(&url).is_err());
    }
}
