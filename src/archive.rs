//! Comic book archives: `.cbz` (zip) and `.cbr` (RAR).
//!
//! The extension isn't trusted — plenty of `.cbr` files are really zips and
//! vice versa — so the container is identified by its first bytes.

use std::fs::File;
use std::io::Read as _;
use std::path::Path;

/// Extensions treated as comic archives.
pub const EXTENSIONS: &[&str] = &["cbz", "cbr"];

/// Refuse to unpack single pages larger than this (guards against zip bombs).
const MAX_PAGE_BYTES: u64 = 1 << 30;

/// A file inside an archive.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Position among the archive's entries, used to read it back.
    pub index: usize,
    /// Path inside the archive, e.g. `Chapter 1/003.jpg`.
    pub name: String,
}

#[derive(Clone, Copy)]
enum Kind {
    Zip,
    Rar,
}

pub fn is_archive(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

fn kind(path: &Path) -> Result<Kind, String> {
    let mut magic = [0u8; 7];
    let n = File::open(path)
        .and_then(|mut f| f.read(&mut magic))
        .map_err(|e| e.to_string())?;
    match &magic[..n] {
        [b'P', b'K', ..] => Ok(Kind::Zip),
        [b'R', b'a', b'r', b'!', 0x1a, 0x07, ..] => Ok(Kind::Rar),
        [b'7', b'z', 0xbc, 0xaf, ..] => Err("7-Zip comic archives aren’t supported".into()),
        _ => Err("Not a zip or RAR archive".into()),
    }
}

/// Every file in the archive, in stored order.
pub fn entries(path: &Path) -> Result<Vec<Entry>, String> {
    let mut entries = Vec::new();
    match kind(path)? {
        Kind::Zip => {
            let mut zip = open_zip(path)?;
            for index in 0..zip.len() {
                let file = zip.by_index_raw(index).map_err(|e| e.to_string())?;
                if file.is_file()
                    && let Ok(name) = file.name()
                {
                    entries.push(Entry {
                        index,
                        name: name.into_owned(),
                    });
                }
            }
        }
        Kind::Rar => {
            let listing = unrar::Archive::new(path)
                .open_for_listing()
                .map_err(rar_error)?;
            for (index, header) in listing.enumerate() {
                let header = header.map_err(rar_error)?;
                if header.is_file() {
                    entries.push(Entry {
                        index,
                        name: header.filename.to_string_lossy().replace('\\', "/"),
                    });
                }
            }
        }
    }
    Ok(entries)
}

/// The uncompressed contents of one entry.
pub fn read(path: &Path, entry: &Entry) -> Result<Vec<u8>, String> {
    match kind(path)? {
        Kind::Zip => {
            let mut zip = open_zip(path)?;
            let file = zip.by_index(entry.index).map_err(|e| e.to_string())?;
            if file.size() > MAX_PAGE_BYTES {
                return Err("Page is too large".into());
            }
            let mut bytes = Vec::with_capacity(file.size() as usize);
            // `size()` comes from the header and can lie, so cap the read too.
            file.take(MAX_PAGE_BYTES)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            Ok(bytes)
        }
        Kind::Rar => {
            // RAR has no random access: walk the headers up to the one we want.
            let mut archive = unrar::Archive::new(path)
                .open_for_processing()
                .map_err(rar_error)?;
            let mut index = 0;
            while let Some(header) = archive.read_header().map_err(rar_error)? {
                if index == entry.index {
                    if header.entry().unpacked_size > MAX_PAGE_BYTES {
                        return Err("Page is too large".into());
                    }
                    return header.read().map(|(bytes, _)| bytes).map_err(rar_error);
                }
                archive = header.skip().map_err(rar_error)?;
                index += 1;
            }
            Err("Page is missing from the archive".into())
        }
    }
}

fn open_zip(path: &Path) -> Result<zip::ZipArchive<File>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    zip::ZipArchive::new(file).map_err(|e| match e {
        zip::result::ZipError::Io(e) => e.to_string(),
        _ => "The archive appears to be damaged".into(),
    })
}

fn rar_error(error: unrar::error::UnrarError) -> String {
    use unrar::error::Code;
    match error.code {
        Code::MissingPassword | Code::BadPassword => "The archive is password-protected".into(),
        Code::BadData | Code::BadArchive | Code::EndArchive => {
            "The archive appears to be damaged".into()
        }
        _ => error.to_string(),
    }
}
