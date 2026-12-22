use axum::body::Body;
use futures_util::{Stream, StreamExt};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufWriter};
use tokio_util::{io::ReaderStream, sync::CancellationToken};
use zip::{ZipWriter, write::SimpleFileOptions};

const BLOCK: usize = 256 * 1024;
pub type Counter = Arc<AtomicU64>;

pub async fn source(
    path: &Path,
    size: u64,
    count: Counter,
) -> io::Result<impl Stream<Item = io::Result<axum::body::Bytes>> + use<>> {
    let file = tokio::fs::File::open(path).await?;
    if file.metadata().await?.len() != size {
        return Err(io::Error::other("File size changed"));
    }
    Ok(
        ReaderStream::with_capacity(file.take(size), BLOCK).inspect(move |chunk| {
            if let Ok(data) = chunk {
                count.fetch_add(data.len() as u64, Ordering::Relaxed);
            }
        }),
    )
}

const RESERVE: u64 = 64 * 1024 * 1024;
fn check_space(dir: &Path, bytes: u64) -> io::Result<()> {
    if fs2::available_space(dir)?.saturating_sub(RESERVE) < bytes {
        return Err(io::Error::new(
            io::ErrorKind::StorageFull,
            "Insufficient disk space",
        ));
    }
    Ok(())
}

pub async fn receive(
    body: Body,
    target: &Path,
    expected: Option<u64>,
    count: Counter,
) -> io::Result<(PathBuf, u64, String)> {
    let parent = target
        .parent()
        .ok_or_else(|| io::Error::other("Missing directory"))?;
    tokio::fs::create_dir_all(parent).await?;
    check_space(parent, expected.unwrap_or(1))?;
    let mut next_check = 8 * 1024 * 1024;
    let mut hash = Sha256::new();
    // Same filesystem so publication never needs a second copy.
    let (file, mut temp) = tempfile::Builder::new()
        .suffix(".part")
        .tempfile_in(parent)?
        .into_parts();
    let mut writer = BufWriter::with_capacity(BLOCK, tokio::fs::File::from_std(file));
    let mut stream = body.into_data_stream();
    let mut written = 0;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(io::Error::other)?;
        if written + chunk.len() as u64 >= next_check {
            check_space(parent, chunk.len() as u64)?;
            next_check = written + 8 * 1024 * 1024;
        }
        writer.write_all(&chunk).await?;
        hash.update(&chunk);
        written += chunk.len() as u64;
        count.store(written, Ordering::Relaxed);
    }
    writer.flush().await?;
    drop(writer);
    if expected.is_some_and(|n| n != written) {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "Content-Length mismatch",
        ));
    }
    for _ in 0..32 {
        let path = crate::engine::get_non_conflicting_path(target.to_owned());
        match temp.persist_noclobber(&path) {
            Ok(()) => return Ok((path, written, format!("{:x}", hash.finalize()))),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => temp = e.path,
            Err(e) => return Err(e.error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "No free file name",
    ))
}

pub async fn archive(dir: PathBuf, cancel: CancellationToken) -> io::Result<tempfile::TempPath> {
    tokio::task::spawn_blocking(move || {
        let (file, path) = tempfile::NamedTempFile::new()?.into_parts();
        let mut zip = ZipWriter::new(std::io::BufWriter::with_capacity(BLOCK, file));
        let mut buf = vec![0; BLOCK];
        let mut dirs = vec![dir.clone()];
        let mut budget = 0;
        let output = path.canonicalize()?;
        while let Some(folder) = dirs.pop() {
            for entry in std::fs::read_dir(folder)? {
                if cancel.is_cancelled() {
                    return Err(io::Error::other("Cancelled"));
                }
                let entry = entry?;
                let kind = entry.file_type()?;
                let src = entry.path();
                if kind.is_symlink() || src.canonicalize()? == output {
                    continue;
                }
                let name = src
                    .strip_prefix(&dir)
                    .unwrap()
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                let options = SimpleFileOptions::default()
                    .unix_permissions(0o755)
                    .compression_method(zip::CompressionMethod::Deflated)
                    .compression_level(Some(1));
                if kind.is_dir() {
                    zip.add_directory(format!("{name}/"), options)?;
                    dirs.push(src);
                } else if kind.is_file() {
                    let mut input = std::fs::File::open(src)?;
                    zip.start_file(
                        name,
                        options.large_file(input.metadata()?.len() >= 0xffff_ffff),
                    )?;
                    loop {
                        if cancel.is_cancelled() {
                            return Err(io::Error::other("Cancelled"));
                        }
                        let n = input.read(&mut buf)?;
                        if n == 0 {
                            break;
                        }
                        if budget < n {
                            check_space(output.parent().unwrap(), 8 * 1024 * 1024)?;
                            budget = 8 * 1024 * 1024;
                        }
                        budget -= n;
                        zip.write_all(&buf[..n])?;
                    }
                }
            }
        }
        zip.finish()?.flush()?;
        Ok(path)
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, http::HeaderMap, routing::post};
    use sha2::{Digest, Sha256};
    use std::{fs, time::Instant};

    fn hash(mut input: impl Read) -> Vec<u8> {
        let mut h = Sha256::new();
        io::copy(&mut input, &mut h).unwrap();
        h.finalize().to_vec()
    }

    #[tokio::test]
    async fn interrupted_and_cancelled_writes_leave_no_partial_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("file");
        assert!(
            receive(Body::from("short"), &target, Some(10), Counter::default())
                .await
                .is_err()
        );
        let broken = futures_util::stream::iter([
            Ok(axum::body::Bytes::from_static(b"abc")),
            Err(io::Error::other("disconnect")),
        ]);
        assert!(
            receive(Body::from_stream(broken), &target, None, Counter::default())
                .await
                .is_err()
        );
        let pending = futures_util::stream::pending::<io::Result<axum::body::Bytes>>();
        let future = receive(
            Body::from_stream(pending),
            &target,
            None,
            Counter::default(),
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), future)
                .await
                .is_err()
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn zip_nested_file() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("nested")).unwrap();
        let src = dir.path().join("nested/file");
        fs::write(&src, vec![42; BLOCK * 5 + 9]).unwrap();
        let archive = archive(dir.path().into(), CancellationToken::new())
            .await
            .unwrap();
        let mut zip =
            zip::ZipArchive::new(fs::File::open(archive.as_ref() as &Path).unwrap()).unwrap();
        assert_eq!(
            hash(zip.by_name("nested/file").unwrap()),
            hash(fs::File::open(src).unwrap())
        );
    }

    #[tokio::test]
    async fn http_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("received");
        fs::write(&target, b"existing").unwrap();
        let dest = target.clone();
        let router = Router::new().route(
            "/api/upload",
            post(move |headers: HeaderMap, body: Body| async move {
                let size = headers["content-length"].to_str().unwrap().parse().unwrap();
                receive(body, &dest, Some(size), Counter::default())
                    .await
                    .unwrap();
                "ok"
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/upload", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let path = dir.path().join("source");
        let mib: u64 = std::env::var("MACDROP_TEST_MIB")
            .unwrap_or("8".into())
            .parse()
            .unwrap();
        for (index, size) in [0, mib * 1024 * 1024 + 17].into_iter().enumerate() {
            let mut output = fs::File::create(&path).unwrap();
            let mut buf = vec![0; BLOCK];
            for offset in (0..size).step_by(BLOCK) {
                buf[..8].copy_from_slice(&offset.to_le_bytes());
                output
                    .write_all(&buf[..(size - offset).min(BLOCK as u64) as usize])
                    .unwrap();
            }
            drop(output);
            let mut abandoned = source(&path, size, Counter::default()).await.unwrap();
            let _ = abandoned.next().await;
            drop(abandoned);
            let count = Counter::default();
            let start = Instant::now();
            let body =
                reqwest::Body::wrap_stream(source(&path, size, count.clone()).await.unwrap());
            client
                .post(&url)
                .header("content-length", size)
                .body(body)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap();
            eprintln!(
                "{size} bytes, {:.1} MB/s loopback",
                size as f64 / start.elapsed().as_secs_f64() / 1e6
            );
            assert_eq!(count.load(Ordering::Relaxed), size);
            let saved = dir.path().join(format!("received ({})", index + 1));
            assert_eq!(
                hash(fs::File::open(path.clone()).unwrap()),
                hash(fs::File::open(saved).unwrap())
            );
            assert_eq!(fs::read(&target).unwrap(), b"existing");
        }
        server.abort();
    }
}
