//! Content-addressed files under the library's blobs.

use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
};

use sha2::{Digest, Sha256};

use super::model::Blob;

/// Copies `source` under `root/blobs`, once per content.
pub fn put(root: &Path, source: &Path) -> io::Result<Blob> {
    let mut input = fs::File::open(source)?;
    let blobs = root.join("blobs");
    fs::create_dir_all(&blobs)?;
    let mut temp = tempfile::NamedTempFile::new_in(&blobs)?;
    let mut hasher = Sha256::new();
    let mut size = 0i64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        temp.write_all(&buffer[..read])?;
        size += read as i64;
    }
    temp.as_file().sync_all()?;
    let sha256 = hex(hasher.finalize().as_slice());
    let path = format!("blobs/{}/{}/{}", &sha256[0..2], &sha256[2..4], sha256);
    let target = root.join(&path);
    if target.exists() {
        return Ok(Blob {
            sha256,
            size_bytes: size,
            path,
        });
    }
    if let Some(folder) = target.parent() {
        fs::create_dir_all(folder)?;
    }
    temp.persist(&target).map_err(|error| error.error)?;
    Ok(Blob {
        sha256,
        size_bytes: size,
        path,
    })
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}
